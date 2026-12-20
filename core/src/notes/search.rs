//! The filesystem is authoritative. Reconcile the directory on each query so a missed
//! watcher event cannot hide a move, and never hold workspace_io while walking it.
use super::*;
use std::{collections::HashMap, time::SystemTime};

const CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_ENTRY: usize = 512 * 1024;

#[derive(PartialEq)]
struct Stamp {
    bytes: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Stamp {
    fn from_file(meta: &Metadata) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            bytes: meta.len(),
            modified: meta.modified().ok()?,
            created: meta.created().ok(),
            #[cfg(unix)]
            identity: (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()),
        })
    }
}

struct Entry {
    stamp: Stamp,
    seen: u64,
    name: String,
    text: String,
    links: Vec<String>,
    bytes: usize,
}

#[derive(Default)]
pub(crate) struct SearchIndex {
    entries: HashMap<String, Entry>,
    bytes: usize,
    generation: u64,
}

pub(super) enum Query<'a> {
    Text(&'a str),
    Backlink(&'a str),
}

impl Query<'_> {
    fn matches(&self, entry: &Entry) -> bool {
        match self {
            Self::Text(q) => entry.name.contains(q) || entry.text.contains(q),
            Self::Backlink(path) => entry.links.iter().any(|link| link == path),
        }
    }

    fn scan(&self, name: &str, file: &Path) -> io::Result<bool> {
        Ok(match self {
            Self::Text(q) => {
                name.to_lowercase().contains(q) || read_text(file)?.to_lowercase().contains(q)
            }
            Self::Backlink(path) => targets(&read_text(file)?)
                .any(|(_, stem, ext)| path.strip_suffix(ext) == Some(stem)),
        })
    }
}

impl SearchIndex {
    fn inspect(
        &mut self,
        query: &Query<'_>,
        name: &str,
        file: &Path,
        meta: &Metadata,
    ) -> io::Result<bool> {
        let stamp = Stamp::from_file(meta);
        if let Some(entry) = self.entries.get_mut(name) {
            if stamp.as_ref() == Some(&entry.stamp) {
                entry.seen = self.generation;
                return Ok(query.matches(entry));
            }
            self.bytes -= entry.bytes;
            self.entries.remove(name);
        }
        let Some(stamp) = stamp.filter(|s| {
            s.bytes <= MAX_ENTRY as u64 && self.bytes + s.bytes as usize <= CACHE_BYTES
        }) else {
            return query.scan(name, file);
        };
        let folded = name.to_lowercase();
        let body = match read_text(file) {
            Ok(body) => body,
            Err(e) if e.kind() == ErrorKind::InvalidData => {
                return Ok(matches!(query, Query::Text(q) if folded.contains(q)));
            }
            Err(e) => return Err(e),
        };
        let links = if name.ends_with(".md") {
            wiki_links(&body)
        } else {
            Vec::new()
        };
        let text = body.to_lowercase();
        let bytes = name.len()
            + folded.capacity()
            + text.capacity()
            + size_of::<Entry>()
            + links.capacity() * size_of::<String>()
            + links.iter().map(String::capacity).sum::<usize>();
        let entry = Entry {
            stamp,
            seen: self.generation,
            name: folded,
            text,
            links,
            bytes,
        };
        let matched = query.matches(&entry);
        if self.bytes + bytes <= CACHE_BYTES {
            self.entries.insert(name.to_owned(), entry);
            self.bytes += bytes;
        }
        Ok(matched)
    }
}

impl Store {
    pub(super) fn search_notes(&self, query: Query<'_>) -> Result<Vec<String>> {
        let mut found = Vec::new();
        let mut index = self
            .note_index
            .lock()
            .map_err(|_| anyhow::anyhow!("노트 색인 잠금 오류"))?;
        index.generation += 1;
        let current = index.generation;
        let mut inspect = |name: &str, file: &Path, meta: &Metadata| {
            let skipped = match query {
                Query::Backlink(target) if name == target || !name.ends_with(".md") => false,
                Query::Text("") => true,
                _ => return index.inspect(&query, name, file, meta),
            };
            if let Some(entry) = index.entries.get_mut(name) {
                entry.seen = current;
            }
            Ok(skipped)
        };
        in_directory(self.root(), "Notes", false, |dir| {
            visit_notes(dir, "", 1, &mut inspect, &mut found)
        })?;
        let SearchIndex {
            entries,
            bytes,
            generation,
        } = &mut *index;
        entries.retain(|_, e| {
            if e.seen == *generation {
                return true;
            }
            *bytes -= e.bytes;
            false
        });
        drop(index);
        found.sort_unstable();
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_edits_moves_and_rebuild_keep_substrings_and_links() -> Result<()> {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::open(root.clone())?;
        let dir = root.join("Notes");
        store.save_document("자료.md", None, "평면도 [[회의|이전]]")?;
        assert_eq!(store.notes("면도")?, ["자료.md"]);
        assert_eq!(store.backlinks("회의.md")?, ["자료.md"]);
        fs::write(dir.join("자료.md"), "평면도 [[결정|수정]]")?;
        assert!(store.backlinks("회의.md")?.is_empty());
        assert_eq!(store.notes("수정")?, ["자료.md"]);
        fs::rename(dir.join("자료.md"), dir.join("이동.md"))?;
        fs::write(dir.join("자료.md"), b"[[\xff]]")?;
        let expected = store.backlinks("결정.md")?;
        assert_eq!(expected, ["이동.md"]);
        assert_eq!(store.notes("면")?, expected);
        drop(store);
        let store = Store::open(root.clone())?;
        assert_eq!(store.backlinks("결정.md")?, expected);
        fs::remove_file(dir.join("이동.md"))?;
        assert!(store.notes("면")?.is_empty());
        assert!(store.backlinks("결정.md")?.is_empty());
        drop(store);
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn large_documents_remain_searchable_without_caching() -> Result<()> {
        let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
        let store = Store::open(root.clone())?;
        store.save_document("긴 문서.md", None, &("x".repeat(MAX_ENTRY) + "끝 [[도면]]"))?;
        assert_eq!(store.notes("끝")?, ["긴 문서.md"]);
        assert_eq!(store.backlinks("도면.md")?, ["긴 문서.md"]);
        assert_eq!(store.note_index.lock().unwrap().bytes, 0);
        drop(store);
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
