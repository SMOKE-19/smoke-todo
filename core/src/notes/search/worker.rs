use super::*;
use notify::{Config, Event, RecommendedWatcher, RecursiveMode, Watcher};
use rusqlite::{Connection, OpenFlags, OptionalExtension};

const BATCH: usize = 32;

fn stamp(meta: &Metadata) -> io::Result<String> {
    let modified = meta.modified()?;
    let value = format!("{}:{modified:?}:{:?}", meta.len(), meta.created().ok());
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(format!(
            "{value}:{}:{}:{}:{}",
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec()
        ))
    }
    #[cfg(not(unix))]
    Ok(value)
}

fn event(notes: &Path, shared: &Shared, result: notify::Result<Event>) {
    let Ok(event) = result else {
        return shared.invalidate(false);
    };
    if event.need_rescan() || event.paths.is_empty() {
        return shared.invalidate(false);
    }
    if event.kind.is_access() {
        return;
    }
    for path in event.paths {
        let Ok(rel) = path.strip_prefix(notes) else {
            continue;
        };
        if rel
            .components()
            .any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
        {
            continue;
        }
        if let Some(name) = rel.to_str() {
            let name = name.replace(std::path::MAIN_SEPARATOR, "/");
            if validate_path(&name).is_ok()
                && !matches!(
                    event.kind,
                    notify::EventKind::Create(notify::event::CreateKind::Folder)
                        | notify::EventKind::Remove(notify::event::RemoveKind::Folder)
                )
            {
                shared.changed(&name);
                continue;
            }
        }
        // A missing or moved directory can invalidate an entire subtree. Re-arm
        // the recursive watch too, including when Notes itself was replaced.
        if !event.kind.is_modify()
            || matches!(
                event.kind,
                notify::EventKind::Modify(notify::event::ModifyKind::Name(_))
            )
            || rel.as_os_str().is_empty()
        {
            return shared.invalidate(false);
        }
    }
}

fn watch(root: &Path, shared: &Arc<Shared>) -> Result<RecommendedWatcher> {
    let root = std::path::absolute(root)?;
    let notes = root.join("Notes");
    let callback_root = notes.clone();
    let callback_shared = shared.clone();
    let mut watcher = RecommendedWatcher::new(
        move |e| event(&callback_root, &callback_shared, e),
        Config::default().with_follow_symlinks(false),
    )?;
    watcher.watch(&root, RecursiveMode::NonRecursive)?;
    in_directory(&root, "Notes", false, |_| {
        watcher.watch(&notes, RecursiveMode::Recursive)?;
        Ok(())
    })?;
    Ok(watcher)
}

fn inventory(root: &Path, shared: &Shared, cache: &cache::Cache, epoch: u64) -> Result<()> {
    let mut previous = cache.inventory()?;
    let mut changed = Vec::new();
    shared.scans.fetch_add(1, Ordering::Relaxed);
    in_directory(root, "Notes", false, |dir| {
        visit_notes(
            dir,
            "",
            1,
            &mut |name, _, meta| Ok(previous.remove(name).as_ref() != Some(&stamp(meta)?)),
            &mut changed,
        )
    })?;
    let mut state = shared.lock();
    if state.epoch == epoch {
        // Never clear a change that arrived during enumeration or on a failed batch.
        let generation = state.generation;
        for name in changed.into_iter().chain(previous.into_keys()) {
            state.dirty.entry(name).or_insert(generation);
        }
        state.failed = false;
        state.unknown = false;
        state.due = Instant::now();
    }
    Ok(())
}

fn load(root: &Path, db: &Connection, shared: &Shared, path: &str) -> Result<Option<Indexed>> {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let result = in_directory(root, &format!("Notes/{folder}"), false, |dir| {
        let file = dir.join(name);
        let meta = match file.symlink_metadata() {
            Ok(meta) if !is_link(&meta) && meta.is_file() => meta,
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        #[cfg(windows)]
        if !file.canonicalize()?.ends_with(path) {
            return Ok(None);
        }
        let version = stamp(&meta)?;
        shared.reads.fetch_add(1, Ordering::Relaxed);
        let body = match read_text(&file) {
            Ok(text) => {
                ensure!(meta.len() == text.len() as u64, CONFLICT);
                text
            }
            // Match the authoritative scanner: retain the path, never a partial body.
            Err(e) if e.kind() == ErrorKind::InvalidData => String::new(),
            Err(e) => return Err(e.into()),
        };
        let document_id = if let Ok(key) = documents::file_key(&file) {
            db.prepare_cached("SELECT document_id FROM documents WHERE file_key=?1")?
                .query_row([key], |r| r.get(0))
                .optional()?
        } else {
            None
        };
        ensure!(stamp(&file.symlink_metadata()?)? == version, CONFLICT);
        let links = if path.ends_with(".md") {
            wiki_links(&body)
        } else {
            Vec::new()
        };
        Ok(Some(Indexed {
            path: path.to_owned(),
            stamp: version,
            document_id,
            body,
            links,
        }))
    })?;
    Ok(result.flatten())
}

fn flush(
    root: &Path,
    db: &Connection,
    shared: &Shared,
    cache: &mut cache::Cache,
    epoch: u64,
    batch: Vec<(String, u64)>,
) -> Result<()> {
    let mut updates = Vec::new();
    let mut deletions = Vec::new();
    let mut bytes = 0;
    let mut used = 0;
    for (name, _) in &batch {
        if let Some(row) = load(root, db, shared, name)? {
            bytes += row.body.len();
            updates.push(row);
        } else {
            deletions.push(name.clone());
        }
        used += 1;
        if bytes >= 1024 * 1024 {
            break;
        }
    }
    let current = |state: &State, name: &str| {
        batch[..used]
            .iter()
            .any(|(n, g)| n == name && state.dirty.get(n) == Some(g))
    };
    {
        let state = shared.lock();
        if state.stop || state.epoch != epoch {
            return Ok(());
        }
        updates.retain(|row| current(&state, &row.path));
        deletions.retain(|name| current(&state, name));
    }
    // No shared lock while committing. A racing save continues to shadow its
    // previous version until the next transaction publishes the new generation.
    cache.apply(&updates, &deletions)?;
    let mut state = shared.lock();
    if state.epoch == epoch {
        for (name, generation) in batch.into_iter().take(used) {
            if state.dirty.get(&name) == Some(&generation) {
                state.dirty.remove(&name);
            }
        }
    }
    Ok(())
}

fn serve(root: &Path, shared: &Arc<Shared>, epoch: u64, rebuild: bool) -> Result<()> {
    let _watcher = watch(root, shared)?;
    let mut cache = cache::Cache::open(root, rebuild)?;
    // Never hold the application's database mutex during enumeration or file reads.
    let db = Connection::open_with_flags(
        root.join(crate::backup::DATABASE),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    db.busy_timeout(Duration::from_millis(100))?;
    inventory(root, shared, &cache, epoch)?;
    let mut next = Instant::now() + RECONCILE;
    loop {
        let state = shared.lock();
        if state.stop || state.epoch != epoch {
            return Ok(());
        }
        let now = Instant::now();
        if now >= next {
            drop(state);
            inventory(root, shared, &cache, epoch)?;
            next = Instant::now() + RECONCILE;
        } else if !state.dirty.is_empty() && state.due <= now {
            let batch = state
                .dirty
                .iter()
                .take(BATCH)
                .map(|(p, g)| (p.clone(), *g))
                .collect();
            drop(state);
            flush(root, &db, shared, &mut cache, epoch, batch)?;
        } else {
            let until = if state.dirty.is_empty() {
                next
            } else {
                next.min(state.due)
            };
            drop(shared.wake.wait_timeout(state, until - now).unwrap());
        }
    }
}

pub(super) fn run(root: &Path, shared: &Arc<Shared>) {
    loop {
        let (epoch, rebuild) = {
            let mut state = shared.lock();
            if state.stop {
                return;
            }
            (state.epoch, std::mem::take(&mut state.rebuild))
        };
        if serve(root, shared, epoch, rebuild).is_err() {
            let mut state = shared.lock();
            state.failed = true;
            state.unknown = true;
            state.rebuild |= rebuild;
            drop(
                shared
                    .wake
                    .wait_timeout_while(state, DEBOUNCE, |s| !s.stop && s.epoch == epoch)
                    .unwrap(),
            );
        }
    }
}
