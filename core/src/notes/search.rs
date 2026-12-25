//! Notes are authoritative. Only use the disposable cache for paths covered by a
//! completed inventory; an outstanding change always shadows its old cache row.
use super::*;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

mod cache;
mod worker;

const DEBOUNCE: Duration = Duration::from_secs(3);
const RECONCILE: Duration = Duration::from_secs(60);

struct Indexed {
    path: String,
    stamp: String,
    document_id: Option<String>,
    body: String,
    links: Vec<String>,
}

#[derive(Clone, Copy)]
pub(super) enum Query<'a> {
    Text(&'a str),
    Backlink(&'a str),
}

impl Query<'_> {
    fn matches(self, name: &str, file: &Path, shared: &Shared) -> io::Result<bool> {
        match self {
            Self::Text(q) if q.is_empty() || name.to_lowercase().contains(q) => return Ok(true),
            Self::Backlink(target) if name == target || !name.ends_with(".md") => return Ok(false),
            _ => {}
        }
        shared.reads.fetch_add(1, Ordering::Relaxed);
        let body = read_text(file)?;
        Ok(match self {
            Self::Text(q) => body.to_lowercase().contains(q),
            Self::Backlink(path) => {
                targets(&body).any(|(_, stem, ext)| path.strip_suffix(ext) == Some(stem))
            }
        })
    }
}

struct State {
    stop: bool,
    failed: bool,
    // Until an inventory is available we cannot limit the source scan to known paths.
    unknown: bool,
    rebuild: bool,
    epoch: u64,
    generation: u64,
    dirty: HashMap<String, u64>,
    due: Instant,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    scans: AtomicU64,
    reads: AtomicU64,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self, path: &str) {
        let mut state = self.lock();
        state.generation += 1;
        let generation = state.generation;
        state.dirty.insert(path.to_owned(), generation);
        if !state.unknown {
            state.due = Instant::now() + DEBOUNCE;
        }
        self.wake.notify_one();
    }

    fn invalidate(&self, rebuild: bool) {
        let mut state = self.lock();
        state.epoch += 1;
        state.unknown = true;
        state.rebuild |= rebuild;
        state.due = Instant::now();
        self.wake.notify_one();
    }
}

pub(crate) struct SearchIndex {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl SearchIndex {
    pub(crate) fn start(root: &Path) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                stop: false,
                failed: false,
                unknown: true,
                rebuild: false,
                epoch: 0,
                generation: 0,
                dirty: HashMap::new(),
                due: Instant::now(),
            }),
            wake: Condvar::new(),
            scans: AtomicU64::new(0),
            reads: AtomicU64::new(0),
        });
        let handle = shared.clone();
        let root = root.to_path_buf();
        let worker = std::thread::Builder::new()
            .name("notes-index".into())
            .spawn(move || worker::run(&root, &handle))
            .ok();
        if worker.is_none() {
            shared.lock().failed = true;
        }
        Self { shared, worker }
    }

    pub(super) fn changed(&self, path: &str) {
        self.shared.changed(path);
    }
}

impl Drop for SearchIndex {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.wake.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Store {
    /// Only counts, never search terms, paths or file contents.
    pub fn note_index_status(&self) -> Value {
        let shared = &self.note_index.shared;
        let state = shared.lock();
        json!({
            "ready": !state.unknown && !state.failed && state.dirty.is_empty(),
            "error": state.failed, "scanning": state.unknown,
            "pending": state.dirty.len(),
            "scans": shared.scans.load(Ordering::Relaxed),
            "reads": shared.reads.load(Ordering::Relaxed),
        })
    }

    /// Invalidate synchronously, rebuild from files on the worker. Searches made
    /// immediately after this call are never served by the old inventory.
    pub fn refresh_note_index(&self) {
        self.note_index.shared.invalidate(true);
    }

    fn source_search(&self, query: Query<'_>) -> Result<Vec<String>> {
        let shared = &self.note_index.shared;
        shared.scans.fetch_add(1, Ordering::Relaxed);
        let mut found = Vec::new();
        in_directory(self.root(), "Notes", false, |dir| {
            visit_notes(
                dir,
                "",
                1,
                &mut |name, file, _| query.matches(name, file, shared),
                &mut found,
            )
        })?;
        found.sort_unstable();
        Ok(found)
    }

    pub(super) fn search_notes(&self, query: Query<'_>) -> Result<Vec<String>> {
        let shared = &self.note_index.shared;
        let dirty = {
            let state = shared.lock();
            if state.unknown || state.failed {
                drop(state);
                return self.source_search(query);
            }
            state.dirty.keys().cloned().collect::<HashSet<_>>()
        };
        // Do not serve a deleted or redirected root, even before notify catches up.
        if in_directory(self.root(), "Notes", false, |_| Ok(()))?.is_none() {
            return Ok(Vec::new());
        }
        let Ok(mut found) = cache::lookup(self.root(), query) else {
            shared.invalidate(false);
            return self.source_search(query);
        };
        found.retain(|path| !dirty.contains(path));
        for path in dirty {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let matched = in_directory(self.root(), &format!("Notes/{folder}"), false, |dir| {
                let file = dir.join(name);
                match file.symlink_metadata() {
                    Ok(meta) if meta.is_file() && !is_link(&meta) => match query
                        .matches(&path, &file, shared)
                    {
                        Ok(hit) => Ok(hit),
                        Err(e)
                            if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::NotFound) =>
                        {
                            Ok(false)
                        }
                        Err(e) => Err(e.into()),
                    },
                    Ok(_) => Ok(false),
                    Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
                    Err(e) => Err(e.into()),
                }
            });
            match matched {
                Ok(Some(true)) => found.push(path),
                Ok(_) => (),
                Err(_) => return self.source_search(query),
            }
        }
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }
}
