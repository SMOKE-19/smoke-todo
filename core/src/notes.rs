//! The notebook is a tree of ordinary, externally editable UTF-8 files.
use crate::Store;
use anyhow::{Context, Result, bail, ensure};
use chrono::{NaiveDateTime, TimeDelta, Utc};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::MutexGuard,
};
use uuid::Uuid;

mod search;
pub(crate) use search::SearchIndex;

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_HISTORY: usize = 20;
const MAX_DEPTH: usize = 16;
const MAX_PATH: usize = 240;
const VERSION_TIME: &str = "%Y-%m-%d %H-%M-%S%.3fZ";
const CONFLICT: &str =
    "원본 노트가 변경되었거나 삭제되었습니다. 초안을 보관하고 원본을 다시 불러오세요.";

fn portable_name(name: &str) -> bool {
    if name.is_empty()
        || name.trim() != name
        || name.starts_with('.')
        || name.ends_with('.')
        || name.contains(['\\', ':', '*', '?', '"', '<', '>', '|', '[', ']'])
        || name.chars().any(char::is_control)
    {
        return false;
    }
    // Windows treats device names as reserved even when followed by an extension.
    let base = name.split('.').next().unwrap_or_default().trim_end();
    !["CON", "PRN", "AUX", "NUL", "CLOCK$", "CONIN$", "CONOUT$"]
        .iter()
        .any(|device| base.eq_ignore_ascii_case(device))
        && !base.split_at_checked(3).is_some_and(|(prefix, number)| {
            (prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT"))
                && matches!(
                    number,
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        })
}

fn document_parts(path: &str) -> Option<(&str, &'static str)> {
    [".md", ".excalidraw"]
        .into_iter()
        .find_map(|ext| path.strip_suffix(ext).map(|stem| (stem, ext)))
}

fn valid_document(stem: &str, ext: &str) -> bool {
    stem.len() + ext.len() <= MAX_PATH
        && stem
            .split('/')
            .enumerate()
            .all(|(i, name)| i < MAX_DEPTH && portable_name(name))
}

pub(crate) fn validate_path(path: &str) -> Result<()> {
    ensure!(
        document_parts(path).is_some_and(|(stem, ext)| valid_document(stem, ext)),
        "노트 이름을 확인하세요. 폴더는 /로 구분하고 .md 또는 .excalidraw로 끝나야 합니다."
    );
    Ok(())
}

fn targets(body: &str) -> impl Iterator<Item = (Range<usize>, &str, &'static str)> {
    // Splitting at openers also recovers the next link after an unmatched `[[`.
    let mut pieces = body.split("[[");
    let mut offset = pieces.next().unwrap_or_default().len();
    pieces.filter_map(move |piece| {
        let start = offset;
        offset += 2 + piece.len();
        let (inner, _) = piece.split_once("]]")?;
        if inner.contains(['\r', '\n', '[', ']']) || body[..start].ends_with('\\') {
            return None;
        }
        let name = inner.split('|').next()?.trim();
        let (stem, ext) = document_parts(name).unwrap_or((name, ".md"));
        valid_document(stem, ext).then_some((start..start + inner.len() + 4, stem, ext))
    })
}

/// UTF-8 byte ranges include both brackets and any display alias.
pub fn wiki_link_spans(body: &str) -> impl Iterator<Item = (Range<usize>, String)> + '_ {
    targets(body).map(|(range, stem, ext)| (range, format!("{stem}{ext}")))
}

/// Unique, notebook-root-relative targets in first appearance order.
pub fn wiki_links(body: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    targets(body)
        .filter(|&(_, stem, ext)| seen.insert((stem, ext)))
        .map(|(_, stem, ext)| format!("{stem}{ext}"))
        .collect()
}

pub(crate) fn is_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn open_entry(path: &Path, directory: bool) -> io::Result<(File, Metadata)> {
    let mut opts = File::options();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(
            libc::O_NOFOLLOW
                | if directory {
                    libc::O_DIRECTORY
                } else {
                    libc::O_NONBLOCK
                },
        );
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
        if directory {
            // Deny rename/delete while descendants are in use.
            opts.share_mode(0x1 | 0x2);
        }
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    let expected_type = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if is_link(&meta) || !expected_type {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "노트 경로에 링크나 특수 파일을 사용할 수 없습니다.",
        ));
    }
    Ok((file, meta))
}

/// Visit one component at a time, keeping the ancestor handles alive. Only a
/// validated relative path (or an internal history key) may enter this helper.
fn in_directory<T>(
    path: &Path,
    relative: &str,
    create: bool,
    visit: impl FnOnce(&Path) -> Result<T>,
) -> Result<Option<T>> {
    let _dir = match open_entry(path, true) {
        Ok((dir, _)) => dir,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(e).context("노트 폴더를 열 수 없습니다. 링크나 접근 권한을 확인하세요.");
        }
    };
    // Anchor child operations to this exact directory, not a path that another
    // process could have replaced since we opened it.
    #[cfg(target_os = "linux")]
    let anchor = {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", _dir.as_raw_fd()))
    };
    #[cfg(target_os = "linux")]
    let path = anchor.as_path();
    if relative.is_empty() {
        return visit(path).map(Some);
    }
    let (name, rest) = relative.split_once('/').unwrap_or((relative, ""));
    let next = path.join(name);
    if create
        && let Err(e) = fs::create_dir(&next)
        && e.kind() != ErrorKind::AlreadyExists
    {
        return Err(e).context("노트 폴더를 만들 수 없습니다.");
    }
    in_directory(&next, rest, create, visit)
}

fn read_text(path: &Path) -> io::Result<String> {
    let (file, meta) = open_entry(path, false)?;
    let size = meta.len();
    let too_large = || io::Error::new(ErrorKind::InvalidData, "노트가 8 MiB를 초과합니다.");
    if size > MAX_BYTES as u64 {
        return Err(too_large());
    }
    let mut text = String::with_capacity(size as usize + 1);
    file.take(MAX_BYTES as u64 + 1).read_to_string(&mut text)?;
    if text.len() > MAX_BYTES {
        return Err(too_large());
    }
    Ok(text)
}

fn check_current(path: &Path, expected: &str) -> Result<()> {
    let (mut file, meta) = open_entry(path, false).context(CONFLICT)?;
    ensure!(meta.len() == expected.len() as u64, CONFLICT);
    let mut buffer = [0; 16 * 1024];
    for chunk in expected.as_bytes().chunks(buffer.len()) {
        let bytes = &mut buffer[..chunk.len()];
        file.read_exact(bytes).context(CONFLICT)?;
        ensure!(bytes == chunk, CONFLICT);
    }
    ensure!(
        file.read(&mut buffer[..1]).context(CONFLICT)? == 0,
        CONFLICT
    );
    Ok(())
}

fn visit_notes(
    dir: &Path,
    prefix: &str,
    depth: usize,
    matches: &mut impl FnMut(&str, &Path, &Metadata) -> io::Result<bool>,
    found: &mut Vec<String>,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !portable_name(&name) || prefix.len() + name.len() > MAX_PATH {
            continue;
        }
        let meta = match entry.metadata() {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        if is_link(&meta) {
            continue;
        }
        let mut relative = format!("{prefix}{name}");
        if meta.is_dir() && depth < MAX_DEPTH {
            relative.push('/');
            in_directory(&entry.path(), "", false, |subdir| {
                visit_notes(subdir, &relative, depth + 1, matches, found)
            })?;
        } else if meta.is_file()
            && document_parts(&relative).is_some_and(|(stem, ext)| valid_document(stem, ext))
        {
            match matches(&relative, &entry.path(), &meta) {
                Ok(true) => found.push(relative),
                Ok(false) => {}
                // An invalid external file must not block search or opening other notes.
                Err(e) if matches!(e.kind(), ErrorKind::InvalidData | ErrorKind::NotFound) => {}
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("노트를 검색할 수 없습니다: {relative}"));
                }
            }
        }
    }
    Ok(())
}

fn history_dir(path: &str) -> String {
    format!("note-history/{:x}", Sha256::digest(path.as_bytes()))
}

fn version_time(id: &str) -> Option<NaiveDateTime> {
    let (stamp, nonce) = id.rsplit_once('-')?;
    if stamp.len() != 24
        || !stamp
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b' ' | b'.' | b'Z'))
        || nonce.len() != 32
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    NaiveDateTime::parse_from_str(stamp, VERSION_TIME).ok()
}

fn versions(dir: &Path) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if let Some(id) = name.strip_suffix(".txt")
            && version_time(id).is_some()
        {
            let meta = entry.metadata()?;
            if meta.is_file() && !is_link(&meta) {
                ids.push(id.to_owned());
            }
        }
    }
    ids.sort_unstable_by(|a, b| b.cmp(a));
    Ok(ids)
}

struct Staged(PathBuf);

impl Staged {
    fn write(dir: &Path, text: &str) -> Result<Self> {
        let path = dir.join(format!(".{}.tmp", Uuid::new_v4()));
        let mut file = File::create_new(&path)?;
        let staged = Self(path);
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(staged)
    }

    fn rename(mut self, destination: &Path) -> io::Result<()> {
        fs::rename(&self.0, destination)?;
        self.0.clear();
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.0);
        }
    }
}

mod documents;
pub(crate) use documents::{
    link_document, migrate_documents, pin_if_needed, rebind_documents, refresh_documents,
};

impl Store {
    fn notes_lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("노트 저장소 잠금을 가져올 수 없습니다."))
    }

    pub fn notes(&self, q: &str) -> Result<Vec<String>> {
        self.search_notes(search::Query::Text(&q.trim().to_lowercase()))
    }

    pub fn backlinks(&self, path: &str) -> Result<Vec<String>> {
        validate_path(path)?;
        self.search_notes(search::Query::Backlink(path))
    }

    pub fn note(&self, path: &str) -> Result<String> {
        validate_path(path)?;
        let _guard = self.notes_lock()?;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        in_directory(self.root(), &format!("Notes/{folder}"), false, |dir| {
            read_text(&dir.join(name))
                .context("노트를 읽을 수 없습니다. 8 MiB 이하의 UTF-8 파일인지 확인하세요.")
        })?
        .context("노트 폴더가 없습니다.")
    }

    pub fn note_versions(&self, path: &str) -> Result<Vec<String>> {
        validate_path(path)?;
        let _guard = self.notes_lock()?;
        let Some(history) = self.document_history(path)? else {
            return Ok(Vec::new());
        };
        let mut ids = in_directory(self.root(), &history, false, versions)?.unwrap_or_default();
        ids.truncate(MAX_HISTORY);
        Ok(ids)
    }

    pub fn note_version(&self, path: &str, version: &str) -> Result<String> {
        validate_path(path)?;
        ensure!(version_time(version).is_some(), "잘못된 노트 버전입니다.");
        let _guard = self.notes_lock()?;
        let history = self
            .document_history(path)?
            .context("노트 이력이 없습니다.")?;
        in_directory(self.root(), &history, false, |dir| {
            read_text(&dir.join(format!("{version}.txt"))).context("노트 버전을 읽을 수 없습니다.")
        })?
        .context("노트 이력이 없습니다.")
    }

    /// `None` is create-only. Updates compare exact text, including BOM and line endings.
    pub fn save_document(&self, path: &str, expected: Option<&str>, body: &str) -> Result<()> {
        self.write_document(path, expected, None, body)
    }

    /// Reject stale editor drafts even if the replacement has identical text.
    pub fn save_document_revision(
        &self,
        path: &str,
        expected: &str,
        revision: &str,
        body: &str,
    ) -> Result<()> {
        self.write_document(path, Some(expected), Some(revision), body)
    }

    fn write_document(
        &self,
        path: &str,
        expected: Option<&str>,
        revision: Option<&str>,
        body: &str,
    ) -> Result<()> {
        validate_path(path)?;
        ensure!(
            body.len() <= MAX_BYTES && expected.is_none_or(|old| old.len() <= MAX_BYTES),
            "노트는 8 MiB까지 저장할 수 있습니다."
        );
        let _guard = self.notes_lock()?;
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        in_directory(
            self.root(),
            &format!("Notes/{folder}"),
            expected.is_none(),
            |dir| {
                let target = dir.join(name);
                let Some(old) = expected else {
                    let new = Staged::write(dir, body)?;
                    // Linking a complete sibling file publishes it atomically without clobbering.
                    return documents::save(
                        self,
                        path,
                        None,
                        documents::file_key(&new.0)?,
                        body,
                        || match fs::hard_link(&new.0, target) {
                            Ok(()) => Ok(()),
                            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                                bail!("같은 이름의 노트가 이미 있습니다.")
                            }
                            Err(e) => Err(e).context("새 노트를 저장할 수 없습니다."),
                        },
                    );
                };
                let (doc, key, current) = self.tracked(path).context(CONFLICT)?;
                ensure!(
                    current == old && revision.is_none_or(|rev| rev == doc.revision),
                    CONFLICT
                );
                drop(current);
                if old == body {
                    return Ok(());
                }
                let new = Staged::write(dir, body)?;
                let history_dir = doc.history.clone();
                in_directory(self.root(), &history_dir, true, |history| {
                    let ids = versions(history)?;
                    let mut now = Utc::now().naive_utc();
                    if let Some(last) = ids.first().and_then(|id| version_time(id)) {
                        // Keep rapid saves and clock adjustments in the correct order.
                        now = now.max(last + TimeDelta::milliseconds(1));
                    }
                    let snapshot = history.join(format!(
                        "{}-{}.txt",
                        now.format(VERSION_TIME),
                        Uuid::new_v4().simple()
                    ));
                    let previous = Staged::write(history, old)?;
                    // External editors do not take workspace_io. Recheck after both slow writes.
                    check_current(&target, old)?;
                    // Retry any interrupted pruning before allowing the history to grow.
                    for id in ids.iter().skip(MAX_HISTORY) {
                        fs::remove_file(history.join(format!("{id}.txt")))?;
                    }
                    documents::save(
                        self,
                        path,
                        Some(doc),
                        documents::file_key(&new.0)?,
                        body,
                        || {
                            ensure!(documents::file_key(&target)? == key, CONFLICT);
                            check_current(&target, old)?;
                            previous
                                .rename(&snapshot)
                                .context("이전 노트 버전을 보관할 수 없습니다.")?;
                            if let Err(e) = new.rename(&target) {
                                let _ = fs::remove_file(snapshot);
                                return Err(e).context("노트를 교체할 수 없습니다.");
                            }
                            Ok(())
                        },
                    )?;
                    // Only evict an old revision once its replacement has committed.
                    if let Some(id) = ids.get(MAX_HISTORY - 1) {
                        let _ = fs::remove_file(history.join(format!("{id}.txt")));
                    }
                    Ok(())
                })?
                .context("노트 이력 폴더가 없습니다.")
            },
        )?
        .context(CONFLICT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn open() -> Result<(Self, Store)> {
            let folder = Self(std::env::temp_dir().join(format!("smoke-notes-{}", Uuid::new_v4())));
            let store = Store::open(folder.0.join("data"))?;
            Ok((folder, store))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn nested_notes_boards_and_aliased_links_use_the_same_root() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        let source = "기획/회의 1.md";
        let body = "참조 [[foo]] 및 [[기획/결정|별칭]] [[foo.md]] [[도면.excalidraw]]\n\
                    [[../금지]] \\[[무시]] [[깨진 [[기획/회의 1]]";
        let spans: Vec<_> = wiki_link_spans(body).map(|(span, _)| &body[span]).collect();
        assert_eq!(
            spans,
            [
                "[[foo]]",
                "[[기획/결정|별칭]]",
                "[[foo.md]]",
                "[[도면.excalidraw]]",
                "[[기획/회의 1]]"
            ]
        );
        assert_eq!(
            wiki_links(body),
            ["foo.md", "기획/결정.md", "도면.excalidraw", source]
        );
        store.save_document(source, None, body)?;
        store.save_document("기획/결정.md", None, "검토한 Details")?;
        store.save_document("foo.md", None, "")?;
        store.save_document("도면.excalidraw", None, r#"{"text":"WireFrame"}"#)?;
        assert_eq!(store.notes("  Foo ")?, ["foo.md", source]);
        assert_eq!(store.notes("검토한 details")?, ["기획/결정.md"]);
        assert_eq!(store.notes("wireframe")?, ["도면.excalidraw"]);
        assert_eq!(store.backlinks("foo.md")?, [source]);
        assert_eq!(store.backlinks("도면.excalidraw")?, [source]);
        assert!(store.backlinks(source)?.is_empty());
        store.save_document(source, Some(body), "새 본문")?;
        assert!(store.backlinks("기획/결정.md")?.is_empty());
        Ok(())
    }

    #[test]
    fn unsafe_or_ambiguous_names_never_create_files() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        for path in [
            "",
            "/outside.md",
            "../outside.md",
            "a//b.md",
            "a/./b.md",
            "a/../b.md",
            "C:/a.md",
            "a\\b.md",
            "x.md:stream.md",
            "bad#\0.md",
            "a\nb.md",
            "x?.md",
            ".hidden/a.md",
            "x./a.md",
            "a /b.md",
            " .md",
            ".md",
            "con.md",
            "AUX.txt.md",
            "NUL /b.md",
            "lPt9/a.md",
            "COM¹.md",
            "bad.txt",
            "x.md/",
            "x.md ",
        ] {
            assert!(store.save_document(path, None, "x").is_err(), "{path:?}");
            assert!(store.note(path).is_err(), "{path:?}");
        }
        assert!(store.notes("")?.is_empty());
        assert!(!store.root().join("outside.md").exists());
        assert!(
            wiki_links("[[/absolute]] [[../outside]] [[CoN]] [[a\\b]] [[a//b]] [[|alias]]")
                .is_empty()
        );
        Ok(())
    }

    #[test]
    fn optimistic_updates_preserve_external_edits_and_deletions() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        let name = "외부.md";
        let original = "\u{feff}첫 줄\r\n다음 줄\r\n";
        store.save_document(name, None, original)?;
        assert_eq!(store.note(name)?, original);
        assert!(store.save_document(name, None, "중복").is_err());
        store.save_document(name, Some(original), original)?;
        let file = store.root().join("Notes").join(name);
        let external = original.replace("\r\n", "\n");
        fs::write(&file, &external)?;
        assert!(store.save_document(name, Some(original), "수정").is_err());
        assert!(store.save_document(name, Some(original), original).is_err());
        assert_eq!(store.note(name)?, external);
        fs::remove_file(file)?;
        assert!(store.save_document(name, Some(&external), "다시").is_err());
        assert!(store.note_versions(name)?.is_empty());
        assert!(store.notes("")?.is_empty());
        Ok(())
    }

    #[test]
    fn two_editors_cannot_both_replace_the_same_revision() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        let path = "편집.md";
        store.save_document(path, None, "원본")?;
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            let a = scope.spawn(|| {
                barrier.wait();
                store.save_document(path, Some("원본"), "A")
            });
            barrier.wait();
            let b = store.save_document(path, Some("원본"), "B");
            assert_ne!(a.join().unwrap().is_ok(), b.is_ok());
        });
        let ids = store.note_versions(path)?;
        assert_eq!(ids.len(), 1);
        assert_eq!(store.note_version(path, &ids[0])?, "원본");
        assert!(matches!(store.note(path)?.as_str(), "A" | "B"));
        Ok(())
    }

    #[test]
    fn history_is_bounded_newest_first_and_scoped_to_one_path() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        let path = "팀/그림.excalidraw";
        store.save_document(path, None, "0")?;
        store.save_document(path, Some("0"), "1")?;
        let oldest = store.note_versions(path)?.remove(0);
        for i in 1..=MAX_HISTORY + 1 {
            store.save_document(path, Some(&i.to_string()), &(i + 1).to_string())?;
        }
        let ids = store.note_versions(path)?;
        assert_eq!(ids.len(), MAX_HISTORY);
        assert_eq!(
            store.note_version(path, &ids[0])?,
            (MAX_HISTORY + 1).to_string()
        );
        assert_eq!(store.note_version(path, ids.last().unwrap())?, "2");
        assert!(store.note_version(path, &oldest).is_err());
        assert!(store.note_version("다른/그림.excalidraw", &ids[0]).is_err());
        assert!(store.note_version(path, &format!("../{}", ids[0])).is_err());
        Ok(())
    }

    #[test]
    fn search_never_uses_partial_or_lossy_file_contents() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        store.save_document("ok.md", None, "needle")?;
        let dir = store.root().join("Notes");
        fs::write(dir.join("invalid.md"), b"needle [[ok]]\xff")?;
        let mut oversized = File::create(dir.join("large.md"))?;
        oversized.write_all(b"needle [[ok]]")?;
        oversized.set_len(MAX_BYTES as u64 + 1)?;
        assert!(store.note("invalid.md").is_err());
        assert!(store.note("large.md").is_err());
        assert_eq!(store.notes("needle")?, ["ok.md"]);
        assert!(store.backlinks("ok.md")?.is_empty());
        assert!(
            store
                .save_document("ok.md", Some("needle"), &"a".repeat(MAX_BYTES + 1))
                .is_err()
        );
        assert_eq!(store.note("ok.md")?, "needle");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn linked_roots_directories_files_and_history_are_not_followed() -> Result<()> {
        use std::os::unix::fs::symlink;
        let (fixture, store) = Fixture::open()?;
        let external = fixture.0.join("outside");
        fs::create_dir(&external)?;
        let outside = external.join("file.md");
        fs::write(&outside, "[[safe]]")?;
        let notes = store.root().join("Notes");
        if notes.exists() {
            fs::remove_dir(&notes)?;
        }
        symlink(&external, &notes)?;
        assert!(store.notes("").is_err());
        assert!(store.save_document("new.md", None, "x").is_err());
        fs::remove_file(&notes)?;
        store.save_document("safe.md", None, "before")?;
        symlink(&external, notes.join("folder"))?;
        symlink(&outside, notes.join("linked.md"))?;
        assert_eq!(store.notes("")?, ["safe.md"]);
        assert!(store.backlinks("safe.md")?.is_empty());
        assert!(store.note("folder/file.md").is_err());
        assert!(store.save_document("folder/new.md", None, "x").is_err());
        assert!(
            store
                .save_document("linked.md", Some("[[safe]]"), "x")
                .is_err()
        );
        assert_eq!(fs::read_to_string(&outside)?, "[[safe]]");
        assert!(!external.join("new.md").exists());
        let history = store.root().join("note-history");
        if history.exists() {
            fs::remove_dir(&history)?;
        }
        symlink(&external, &history)?;
        assert!(
            store
                .save_document("safe.md", Some("before"), "after")
                .is_err()
        );
        assert_eq!(store.note("safe.md")?, "before");
        fs::remove_file(&history)?;
        store.save_document("safe.md", Some("before"), "after")?;
        let id = store.note_versions("safe.md")?.remove(0);
        let snapshot = store
            .root()
            .join(history_dir("safe.md"))
            .join(format!("{id}.txt"));
        fs::remove_file(&snapshot)?;
        symlink(&outside, &snapshot)?;
        assert!(store.note_versions("safe.md")?.is_empty());
        assert!(store.note_version("safe.md", &id).is_err());
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn windows_junction_cannot_redirect_notebook_writes() -> Result<()> {
        let (_fixture, store) = Fixture::open()?;
        fs::create_dir(store.root().join("outside"))?;
        let notes = store.root().join("Notes");
        if notes.exists() {
            fs::remove_dir(notes)?;
        }
        let status = std::process::Command::new("cmd.exe")
            .current_dir(store.root())
            .args(["/d", "/c", "mklink", "/J", "Notes", "outside"])
            .status()?;
        assert!(status.success());
        assert!(store.save_document("new.md", None, "x").is_err());
        assert!(!store.root().join("outside/new.md").exists());
        Ok(())
    }
}
