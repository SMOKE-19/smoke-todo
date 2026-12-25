//! Disposable per-workspace database. Only the index worker holds a writer;
//! searches use independent, short-lived WAL snapshots.
use super::{Indexed, Query};
use crate::notes::{in_directory, is_link, validate_path};
use anyhow::{Context, Result, ensure};
use rusqlite::{
    Connection, ErrorCode, OpenFlags, OptionalExtension, TransactionBehavior, config::DbConfig,
    params,
};
use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: i64 = 1;
const DATABASE: &str = "cache/search.sqlite";
const SCHEMA: &str = "
    CREATE TABLE notes (
        id INTEGER PRIMARY KEY,
        path TEXT NOT NULL UNIQUE,
        stamp TEXT NOT NULL,
        document_id TEXT
    );
    CREATE VIRTUAL TABLE terms USING fts5(name, body, tokenize='trigram case_sensitive 1');
    CREATE TABLE links (
        source INTEGER NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
        target TEXT NOT NULL,
        PRIMARY KEY(source, target)
    ) WITHOUT ROWID;
    CREATE INDEX backlinks ON links(target);";

// SQLite may write the sidecars even when opening an existing database. Never
// let a cache rebuild write through a link into Notes or the workspace DB.
fn check_files(root: &Path, create: bool) -> Result<()> {
    in_directory(root, "cache", create, |dir| {
        for name in [
            "search.sqlite",
            "search.sqlite-wal",
            "search.sqlite-shm",
            "search.sqlite-journal",
        ] {
            let path = dir.join(name);
            let meta = match path.symlink_metadata() {
                Ok(meta) => meta,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            ensure!(
                meta.is_file() && !is_link(&meta),
                "잘못된 노트 색인 파일입니다."
            );
            // On Unix, opening and closing another descriptor for a live SQLite
            // file would release the process's POSIX locks on that file.
            #[cfg(unix)]
            let links = std::os::unix::fs::MetadataExt::nlink(&meta);
            #[cfg(windows)]
            let links = {
                use std::os::windows::io::AsRawHandle;
                use windows_sys::Win32::Storage::FileSystem::{
                    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
                };
                let (file, _) = crate::notes::open_entry(&path, false)?;
                let mut info = BY_HANDLE_FILE_INFORMATION::default();
                // SAFETY: file owns the handle and info is valid for the call.
                if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
                    return Err(std::io::Error::last_os_error().into());
                }
                info.nNumberOfLinks
            };
            ensure!(links == 1, "하드 링크된 노트 색인은 사용할 수 없습니다.");
        }
        Ok(())
    })?
    .context("노트 색인 폴더가 없습니다.")
}

fn connect(root: &Path, write: bool) -> Result<Connection> {
    check_files(root, write)?;
    let mode = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db = Connection::open_with_flags(
        root.join(DATABASE),
        mode | OpenFlags::SQLITE_OPEN_NOFOLLOW | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(Duration::ZERO)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")?;
    Ok(db)
}

fn current(db: &Connection) -> rusqlite::Result<bool> {
    db.query_row("PRAGMA user_version", [], |r| {
        Ok(r.get::<_, i64>(0)? == VERSION)
    })
}

fn reusable(db: &mut Connection, rebuild: bool) -> rusqlite::Result<bool> {
    // Probe the writer lock before treating any schema problem as recoverable.
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if rebuild || !current(&tx)? {
        return Ok(false);
    }
    if let Err(error) = tx.prepare(
        "SELECT notes.id,path,stamp,document_id,terms.rowid,name,body,source,target
         FROM notes,terms,links WHERE terms MATCH ?1 LIMIT 0",
    ) {
        // SQLITE_ERROR here means a required table/column is absent.
        if error.sqlite_error_code() == Some(ErrorCode::Unknown)
            || matches!(error, rusqlite::Error::SqlInputError { .. })
        {
            return Ok(false);
        }
        return Err(error);
    }
    // Bundled SQLite also validates FTS5's inverted index in quick_check.
    Ok(
        tx.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))? == "ok"
            && tx.query_row(
                "SELECT (SELECT count(*) FROM notes) = (SELECT count(*) FROM terms)",
                [],
                |r| r.get(0),
            )?,
    )
}

pub(super) struct Cache {
    db: Connection,
    root: PathBuf,
}

impl Cache {
    pub(super) fn open(root: &Path, rebuild: bool) -> Result<Self> {
        let mut db = connect(root, true)?;
        let reuse = match reusable(&mut db, rebuild) {
            Ok(valid) => valid,
            Err(e)
                if matches!(
                    e.sqlite_error_code(),
                    Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
                ) =>
            {
                false
            }
            Err(e) => return Err(e.into()),
        };
        if !reuse {
            // Reset through SQLite rather than unlinking an open or locked DB
            // (or accidentally replaying its WAL against a replacement file).
            db.set_db_config(DbConfig::SQLITE_DBCONFIG_RESET_DATABASE, true)?;
            db.execute_batch("VACUUM")?;
            db.set_db_config(DbConfig::SQLITE_DBCONFIG_RESET_DATABASE, false)?;
        }
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;",
        )?;
        if !reuse {
            let tx = db.transaction()?;
            tx.execute_batch(SCHEMA)?;
            tx.pragma_update(None, "user_version", VERSION)?;
            tx.commit()?;
        }
        Ok(Self {
            db,
            root: root.to_owned(),
        })
    }

    pub(super) fn inventory(&self) -> Result<HashMap<String, String>> {
        let mut stmt = self.db.prepare("SELECT path,stamp FROM notes")?;
        let mut rows = stmt.query([])?;
        let mut paths = HashMap::new();
        while let Some(row) = rows.next()? {
            let path: String = row.get(0)?;
            // The worker may use an old inventory key for a filesystem read.
            validate_path(&path)?;
            paths.insert(path, row.get(1)?);
        }
        Ok(paths)
    }

    pub(super) fn apply(&mut self, upserts: &[Indexed], deletions: &[String]) -> Result<()> {
        if upserts.is_empty() && deletions.is_empty() {
            return Ok(());
        }
        check_files(&self.root, false)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        ensure!(current(&tx)?, "노트 색인 버전이 변경되었습니다.");
        {
            let mut remove = tx.prepare_cached("DELETE FROM notes WHERE path=?1 RETURNING id")?;
            let mut deindex = tx.prepare_cached("DELETE FROM terms WHERE rowid=?1")?;
            let mut delete = |path: &str| -> rusqlite::Result<()> {
                if let Some(id) = remove
                    .query_row([path], |r| r.get::<_, i64>(0))
                    .optional()?
                {
                    deindex.execute([id])?;
                }
                Ok(())
            };
            for path in deletions {
                delete(path)?;
            }
            let mut add =
                tx.prepare_cached("INSERT INTO notes(path,stamp,document_id) VALUES(?1,?2,?3)")?;
            let mut index =
                tx.prepare_cached("INSERT INTO terms(rowid,name,body) VALUES(?1,?2,?3)")?;
            let mut link = tx.prepare_cached("INSERT INTO links(source,target) VALUES(?1,?2)")?;
            for row in upserts {
                delete(&row.path)?;
                let id = add.insert(params![row.path, row.stamp, row.document_id])?;
                index.execute(params![
                    id,
                    row.path.to_lowercase(),
                    row.body.to_lowercase()
                ])?;
                for target in &row.links {
                    if target != &row.path {
                        link.execute(params![id, target])?;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn lookup(root: &Path, query: Query<'_>) -> Result<Vec<String>> {
    let mut db = connect(root, false)?;
    let tx = db.transaction()?;
    ensure!(current(&tx)?, "노트 색인 버전이 일치하지 않습니다.");
    let (sql, key) = match query {
        Query::Text("") => ("SELECT path FROM notes", None),
        Query::Backlink(target) => (
            "SELECT path FROM links JOIN notes ON notes.id=links.source WHERE target=?1",
            Some(target),
        ),
        // FTS5 quotes double inside a quoted phrase. Bound the number of
        // postings lists for long queries and verify literal substrings: the
        // trigram tokenizer skips NULs, unlike Rust's str::contains.
        Query::Text(q) if q.chars().nth(2).is_some() && !q.contains('\0') => (
            r#"SELECT path FROM terms JOIN notes ON notes.id=terms.rowid
               WHERE terms MATCH ('"' || replace(substr(?1,1,32),'"','""') || '"')
                 AND (instr(name,?1) OR instr(body,?1))"#,
            Some(q),
        ),
        Query::Text(q) => (
            "SELECT path FROM terms JOIN notes ON notes.id=terms.rowid
             WHERE instr(name,?1) OR instr(body,?1)",
            Some(q),
        ),
    };
    let mut stmt = tx.prepare(sql)?;
    Ok(stmt
        .query_map(rusqlite::params_from_iter(key), |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Result<Self> {
            let dir = std::env::temp_dir().join(Uuid::new_v4().to_string());
            fs::create_dir(&dir)?;
            Ok(Self(dir))
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn note(path: &str, body: &str) -> Indexed {
        Indexed {
            path: path.into(),
            stamp: "initial".into(),
            document_id: Some("doc".into()),
            body: body.into(),
            links: crate::notes::wiki_links(body),
        }
    }

    #[test]
    fn queries_are_literal_in_both_fields() -> Result<()> {
        let root = Temp::new()?;
        let mut cache = Cache::open(&root.0, false)?;
        let name = "자료/ABC.md";
        let body = "평면도 CD/TG \"OR\" +: * % _ x\0yz [[소스|별칭]] [[자료/ABC]]";
        cache.apply(
            &[
                note(name, body),
                note("other.md", "OR 0123456789abcdef0123456789abcdef0"),
            ],
            &[],
        )?;
        for term in [
            "면",
            "면도",
            "평면도",
            "cd/tg",
            "\"or\"",
            "+: * % _",
            "x\0yz",
            "abc.md",
            "별칭",
        ] {
            assert_eq!(lookup(&root.0, Query::Text(term))?, [name]);
        }
        let mut short = lookup(&root.0, Query::Text("cd"))?;
        short.sort_unstable();
        assert_eq!(short, ["other.md", name]);
        for term in ["xyz", "cd or tg", "0123456789abcdef0123456789abcdefx"] {
            assert!(lookup(&root.0, Query::Text(term))?.is_empty());
        }
        assert_eq!(lookup(&root.0, Query::Backlink("소스.md"))?, [name]);
        assert!(lookup(&root.0, Query::Backlink(name))?.is_empty());
        Ok(())
    }

    #[test]
    fn failed_batch_preserves_previous_search_and_inventory() -> Result<()> {
        let root = Temp::new()?;
        let mut cache = Cache::open(&root.0, false)?;
        cache.apply(
            &[note("a.md", "before [[old]]"), note("b.md", "retain")],
            &[],
        )?;
        let mut replacement = note("a.md", "after [[new]]");
        replacement.stamp = "changed".into();
        let updates = [replacement];
        let removals = ["b.md".to_owned()];
        cache.db.execute_batch("CREATE TEMP TRIGGER reject BEFORE INSERT ON links BEGIN SELECT RAISE(ABORT,'reject'); END;")?;
        assert!(cache.apply(&updates, &removals).is_err());
        assert_eq!(cache.inventory()?["a.md"], "initial");
        assert_eq!(lookup(&root.0, Query::Text("retain"))?, ["b.md"]);
        assert_eq!(lookup(&root.0, Query::Backlink("old.md"))?, ["a.md"]);
        assert!(lookup(&root.0, Query::Text("after"))?.is_empty());
        cache.db.execute_batch("DROP TRIGGER reject")?;
        cache.apply(&updates, &removals)?;
        drop(cache);
        let cache = Cache::open(&root.0, false)?;
        assert_eq!(
            cache.inventory()?,
            HashMap::from([("a.md".into(), "changed".into())])
        );
        assert_eq!(lookup(&root.0, Query::Text("after"))?, ["a.md"]);
        assert!(lookup(&root.0, Query::Text("before"))?.is_empty());
        assert!(lookup(&root.0, Query::Backlink("old.md"))?.is_empty());
        assert_eq!(lookup(&root.0, Query::Backlink("new.md"))?, ["a.md"]);
        Ok(())
    }

    #[test]
    fn rebuild_rejects_writer_lock_and_recovers_bad_cache() -> Result<()> {
        let root = Temp::new()?;
        let mut cache = Cache::open(&root.0, false)?;
        cache.apply(&[note("a.md", "body")], &[])?;
        let writer = cache
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        assert!(Cache::open(&root.0, true).is_err());
        assert_eq!(lookup(&root.0, Query::Text("body"))?, ["a.md"]);
        writer.rollback()?;
        cache.db.pragma_update(None, "user_version", VERSION + 1)?;
        assert!(lookup(&root.0, Query::Text("")).is_err());
        drop(cache);
        assert!(Cache::open(&root.0, false)?.inventory()?.is_empty());
        let mut cache = Cache::open(&root.0, false)?;
        cache.apply(&[note("b.md", "other")], &[])?;
        cache
            .db
            .execute_batch("ALTER TABLE notes RENAME COLUMN stamp TO old_stamp")?;
        drop(cache);
        assert!(Cache::open(&root.0, false)?.inventory()?.is_empty());
        fs::write(root.0.join(DATABASE), b"not a sqlite database")?;
        assert!(lookup(&root.0, Query::Text("")).is_err());
        assert!(Cache::open(&root.0, false)?.inventory()?.is_empty());
        Ok(())
    }

    #[test]
    fn links_to_other_files_are_never_rebuilt() -> Result<()> {
        let root = Temp::new()?;
        let dir = root.0.join("cache");
        fs::create_dir(&dir)?;
        let original = root.0.join("source.md");
        fs::write(&original, "preserve")?;
        for name in [
            "search.sqlite",
            "search.sqlite-wal",
            "search.sqlite-shm",
            "search.sqlite-journal",
        ] {
            let path = dir.join(name);
            fs::hard_link(&original, &path)?;
            assert!(Cache::open(&root.0, true).is_err());
            assert!(lookup(&root.0, Query::Text("")).is_err());
            fs::remove_file(path)?;
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&original, dir.join("search.sqlite-wal"))?;
            assert!(Cache::open(&root.0, true).is_err());
        }
        assert_eq!(fs::read_to_string(original)?, "preserve");
        Ok(())
    }
}
