use super::*;
use notify::{
    Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
    event::{AccessKind, AccessMode},
};
use std::{
    collections::HashMap,
    fs,
    io::{self, Read},
    path::Component,
    time::UNIX_EPOCH,
};
use walkdir::WalkDir;

const MAX_DOC: u64 = 512 * 1024;
const BATCH: usize = 32;

#[derive(Default)]
pub(super) struct Vault {
    path: String,
    watcher: Option<RecommendedWatcher>,
    dirty: Arc<AtomicBool>,
    last_scan: Option<Instant>,
    retry_at: Option<Instant>,
    retry_delay: Duration,
}

fn visible(path: &Path) -> bool {
    path.components()
        .all(|part| matches!(part, Component::Normal(s) if !s.as_encoded_bytes().starts_with(b".")))
}

// A rename can cross the hidden/visible boundary in either direction. Unknown
// paths and lost events must still reconcile the whole tree.
pub(super) fn relevant(root: &Path, event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    if event.kind.is_access()
        && !matches!(
            event.kind,
            EventKind::Access(AccessKind::Close(AccessMode::Write))
        )
    {
        return false;
    }
    event.paths.is_empty()
        || event
            .paths
            .iter()
            .any(|path| match path.strip_prefix(root) {
                Ok(relative) => visible(relative),
                Err(_) => true,
            })
}

impl Vault {
    fn watch(&self, wake: SyncSender<()>) -> notify::Result<RecommendedWatcher> {
        let root = PathBuf::from(&self.path);
        let dirty = self.dirty.clone();
        let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(event) = result
                && !relevant(&root, &event)
            {
                return;
            }
            if !dirty.swap(true, Ordering::AcqRel) {
                let _ = wake.try_send(());
            }
        })?;
        watcher.watch(Path::new(&self.path), RecursiveMode::Recursive)?;
        Ok(watcher)
    }

    pub(super) fn poll(&mut self, store: &Store) {
        let Ok(settings) = store.settings() else {
            return;
        };
        let now = Instant::now();
        let age = self
            .last_scan
            .map_or(Duration::MAX, |last| now.duration_since(last));
        let changed = self.path != settings.vault;
        if changed {
            self.path = settings.vault;
            self.watcher = None;
            self.retry_at = None;
            self.retry_delay = Duration::ZERO;
        }
        if self.path.is_empty() {
            return;
        }
        let retry = self.retry_at.is_some_and(|deadline| now >= deadline);
        if changed || (self.watcher.is_none() && (retry || age >= Duration::from_secs(60))) {
            self.watcher = self.watch(store.wake.clone()).ok();
            self.dirty.store(true, Ordering::Release);
        }
        if self.dirty.swap(false, Ordering::AcqRel) || retry || age >= Duration::from_secs(900) {
            self.last_scan = Some(now);
            self.retry_at = None;
            if store.db().and_then(|db| queue(&db, "vault", "")).is_err() {
                self.retry();
            }
        }
    }

    // Retry even when releasing a sharing lock produces no filesystem event.
    // Keep other jobs runnable and back off once per scan, not once per file.
    fn retry(&mut self) {
        self.retry_delay =
            (self.retry_delay * 2).clamp(Duration::from_millis(250), Duration::from_secs(60));
        self.retry_at = Some(Instant::now() + self.retry_delay);
    }

    pub(super) fn timeout(&self) -> Duration {
        let idle = Duration::from_secs(15);
        self.retry_at.map_or(idle, |deadline| {
            deadline.saturating_duration_since(Instant::now()).min(idle)
        })
    }

    pub(super) fn refresh(&mut self, store: &Store) -> Result<()> {
        let result = store
            .settings()
            .and_then(|settings| Self::scan(store, &settings.vault));
        if result.is_err() {
            // A watcher bound to a vanished directory cannot observe a new
            // directory later mounted or created at the same path.
            if !Path::new(&self.path).is_dir() {
                self.watcher = None;
            }
            self.retry();
        } else {
            self.retry_at = None;
            self.retry_delay = Duration::ZERO;
        }
        result
    }

    fn scan(store: &Store, vault: &str) -> Result<()> {
        if vault.is_empty() {
            return Ok(());
        }
        let root = Path::new(vault)
            .canonicalize()
            .context("Vault is unavailable")?;
        ensure!(root.is_dir(), "Vault must be a directory");
        let mut remaining = indexed_files(store)?;
        let generation = id();
        let mut changes = Vec::new();
        let mut bytes = 0;
        let mut incomplete = false;
        let mut walk_failed = false;
        for entry in WalkDir::new(&root)
            .max_open(8)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !e.file_name().as_encoded_bytes().starts_with(b"."))
        {
            let Ok(file) = entry else {
                walk_failed = true;
                continue;
            };
            if !file.file_type().is_file() || !is_markdown(file.path()) {
                continue;
            }
            let Some(relative) = file.path().strip_prefix(&root)?.to_str() else {
                continue;
            };
            let Ok(metadata) = file.metadata() else {
                remaining.remove(relative);
                incomplete = true;
                continue;
            };
            if metadata.len() > MAX_DOC {
                continue;
            }
            let old = remaining.remove_entry(relative);
            let stamp = stamp(&metadata)?;
            if old.as_ref().is_some_and(|(_, previous)| previous == &stamp) {
                continue;
            }
            let Ok(content) = read_document_path(&root, relative, Some(&stamp)) else {
                // Keep this row and its old stamp so the next pass tries again.
                incomplete = true;
                continue;
            };
            bytes += content.len();
            changes.push(Change::Put {
                path: old.map_or_else(|| relative.to_owned(), |(path, _)| path),
                stamp,
                content,
            });
            if changes.len() >= BATCH || bytes >= MAX_DOC as usize {
                if !Self::apply(store, vault, &generation, &mut changes)? {
                    return Ok(());
                }
                bytes = 0;
            }
        }
        // A failed directory listing can hide an entire subtree. File-level
        // failures above, unlike walk failures, need not retain unrelated ghosts.
        if !walk_failed {
            for path in remaining.into_keys() {
                changes.push(Change::Remove(path));
                if changes.len() >= BATCH && !Self::apply(store, vault, &generation, &mut changes)? {
                    return Ok(());
                }
            }
        }
        if !changes.is_empty() {
            Self::apply(store, vault, &generation, &mut changes)?;
        }
        ensure!(
            !incomplete && !walk_failed,
            "Some Vault entries could not be read; existing index entries were retained"
        );
        Ok(())
    }

    fn apply(
        store: &Store,
        vault: &str,
        generation: &str,
        changes: &mut Vec<Change>,
    ) -> Result<bool> {
        let mut db = store.db()?;
        let tx = db.transaction()?;
        if read_settings(&tx)?.vault != vault {
            return Ok(false);
        }
        for change in changes.iter() {
            let path = match change {
                Change::Put {
                    path,
                    stamp,
                    content,
                } => {
                    let rowid: i64 = tx.prepare_cached(
                        "INSERT INTO vault_files(path,modified,generation) VALUES(?1,?2,?3)
                         ON CONFLICT(path) DO UPDATE SET modified=excluded.modified,generation=excluded.generation RETURNING rowid",
                    )?.query_row(params![path, stamp, generation], |r| r.get(0))?;
                    let title = Path::new(path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(path);
                    tx.prepare_cached("INSERT OR REPLACE INTO vault_fts(rowid,path,title,content) VALUES(?1,?2,?3,?4)")?
                        .execute(params![rowid, path, title, content])?;
                    path
                }
                Change::Remove(path) => {
                    tx.prepare_cached("DELETE FROM vault_fts WHERE rowid=(SELECT rowid FROM vault_files WHERE path=?1)")?.execute([path])?;
                    tx.prepare_cached("DELETE FROM vault_files WHERE path=?1")?
                        .execute([path])?;
                    path
                }
            };
            queue_vault_context(&tx, vault, path)?;
        }
        tx.commit()?;
        changes.clear();
        Ok(true)
    }
}

enum Change {
    Put {
        path: String,
        stamp: String,
        content: String,
    },
    Remove(String),
}

// Only the worker writes this index, except for a settings change (which clears
// and requeues it). Page reads to release the foreground mutex between chunks.
fn indexed_files(store: &Store) -> Result<HashMap<String, String>> {
    let mut files = HashMap::new();
    let mut last = 0i64;
    loop {
        let db = store.db()?;
        let mut statement = db.prepare_cached(
            "SELECT rowid,path,modified FROM vault_files WHERE rowid>?1 ORDER BY rowid LIMIT 256",
        )?;
        let mut rows = statement.query([last])?;
        let mut count = 0;
        while let Some(row) = rows.next()? {
            last = row.get(0)?;
            files.insert(row.get(1)?, row.get(2)?);
            count += 1;
        }
        if count < 256 {
            return Ok(files);
        }
    }
}

fn queue_vault_context(db: &Connection, vault: &str, relative: &str) -> Result<()> {
    let mut select = db.prepare_cached(
        "SELECT c.task_id FROM resources r JOIN context_links c ON c.resource_id=r.id
        WHERE r.source_type='VAULT' AND r.source_key=?1",
    )?;
    for target in select.query_map([format!("{vault}\n{relative}")], |r| r.get::<_, String>(0))? {
        queue_context(db, &target?)?;
    }
    Ok(())
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("md"))
}

// A replacement can preserve both byte length and mtime. Include identity and
// change time where available, including after an offline replacement.
fn stamp(metadata: &fs::Metadata) -> io::Result<String> {
    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{modified}:{}:{}:{}:{}:{}",
            metadata.len(),
            metadata.dev(),
            metadata.ino(),
            metadata.ctime(),
            metadata.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    {
        let created = metadata
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .unwrap_or_default();
        Ok(format!(
            "{modified}:{}:{}",
            metadata.len(),
            created.as_nanos()
        ))
    }
}

pub(super) fn transient(error: &anyhow::Error) -> bool {
    error.downcast_ref::<io::Error>().is_some_and(|error| {
        #[cfg(windows)]
        if matches!(error.raw_os_error(), Some(32 | 33)) {
            return true;
        }
        matches!(
            error.kind(),
            io::ErrorKind::WouldBlock
                | io::ErrorKind::Interrupted
                | io::ErrorKind::PermissionDenied
                | io::ErrorKind::NotFound
        )
    })
}

pub(super) fn read_document_once(settings: &Settings, path: &str) -> Result<String> {
    ensure!(!settings.vault.is_empty(), "Vault is not configured");
    read_document_path(&Path::new(&settings.vault).canonicalize()?, path, None)
}

fn read_document_path(root: &Path, relative: &str, expected: Option<&str>) -> Result<String> {
    let path = Path::new(relative);
    ensure!(visible(path), "Invalid Vault document path");
    let target = root.join(path).canonicalize()?;
    ensure!(
        target.strip_prefix(root).is_ok_and(visible) && is_markdown(&target),
        "Invalid Vault document"
    );
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(&target)?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Invalid Vault document");
    ensure!(metadata.len() <= MAX_DOC, "File exceeded size limit");
    let before = stamp(&metadata)?;
    let changed = || {
        io::Error::new(
            io::ErrorKind::WouldBlock,
            "Vault document changed while reading",
        )
    };
    if expected.is_some_and(|stamp| stamp != before) {
        return Err(changed().into());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize + 1);
    file.take(MAX_DOC + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() || stamp(&fs::metadata(&target)?)? != before {
        return Err(changed().into());
    }
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned()))
}
