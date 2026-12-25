//! Stable identities belong to files, not their names or contents. Only our own
//! atomic save and a verified workspace copy may transfer an identity to a new file.
use super::*;
use crate::model::{id, now};
use rusqlite::{Connection, OptionalExtension, params};

mod links;
pub(crate) use links::{link_document, pin_if_needed};

#[cfg(unix)]
fn identity(_: &File, meta: &Metadata) -> Result<String> {
    use std::os::unix::fs::MetadataExt;
    ensure!(
        meta.nlink() == 1,
        "하드 링크가 여러 개인 문서는 구분할 수 없습니다."
    );
    // An inode alone can be recycled immediately after unlink. Don't guess on a
    // filesystem that cannot supply the generation (birth time) of a file.
    let birth = meta
        .created()
        .context("문서 생성 시각을 확인할 수 없습니다.")?;
    Ok(format!("{}:{}:{birth:?}", meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn identity(file: &File, _: &Metadata) -> Result<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns this handle for the call; info is writable and correctly sized.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(
        info.nNumberOfLinks == 1,
        "하드 링크가 여러 개인 문서는 구분할 수 없습니다."
    );
    ensure!(
        info.nFileIndexHigh != 0 || info.nFileIndexLow != 0,
        "문서 식별자를 확인할 수 없습니다."
    );
    Ok(format!(
        "{}:{}:{}:{}:{}",
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.ftCreationTime.dwHighDateTime,
        info.ftCreationTime.dwLowDateTime
    ))
}

pub(super) fn file_key(file: &Path) -> Result<String> {
    let (handle, meta) = open_entry(file, false)?;
    identity(&handle, &meta)
}

fn digest(body: &str) -> String {
    format!("{:x}", Sha256::digest(body.as_bytes()))
}

struct Source {
    key: String,
    body: String,
    hash: String,
}

fn source(root: &Path, path: &str) -> Result<Source> {
    validate_path(path)?;
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    in_directory(root, &format!("Notes/{folder}"), false, |dir| {
        let target = dir.join(name);
        #[cfg(windows)]
        ensure!(
            target.canonicalize()?.ends_with(path),
            "문서 이름의 대소문자를 확인하세요."
        );
        let key = file_key(&target)?;
        let body = read_text(&target)?;
        let hash = digest(&body);
        check_current(&target, &body)?;
        ensure!(key == file_key(&target)?, CONFLICT);
        Ok(Source { key, body, hash })
    })?
    .context(CONFLICT)
}

pub(super) struct Document {
    pub(super) id: String,
    pub(super) revision: String,
    pub(super) history: String,
}

fn allocate(db: &Connection, path: &str) -> Result<Document> {
    let id = id();
    // Retain v4 history in place. No subsequent occupant can inherit this directory.
    let claimed: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM documents WHERE history_key=?1)",
        [path],
        |r| r.get(0),
    )?;
    let history = if claimed { &id } else { path };
    db.execute(
        "INSERT INTO documents(document_id,path,history_key,live) VALUES(?1,?2,?3,0)",
        params![id, path, history],
    )?;
    Ok(Document {
        history: history_dir(history),
        id,
        revision: String::new(),
    })
}

fn disconnect(db: &Connection, doc: &str) -> Result<()> {
    if db.execute(
        "UPDATE documents SET live=0 WHERE document_id=?1 AND live=1",
        [doc],
    )? > 0
    {
        links::update_latest(db, doc)?;
    }
    Ok(())
}

fn observe(db: &Connection, path: &str, file: &Source) -> Result<Document> {
    let existing = db
        .query_row(
            "SELECT d.document_id,d.revision_id,d.history_key,d.path,d.live,r.content_hash
        FROM documents d JOIN document_revisions r USING(revision_id) WHERE d.file_key=?1",
            [&file.key],
            |r| {
                Ok((
                    Document {
                        id: r.get(0)?,
                        revision: r.get(1)?,
                        history: history_dir(&r.get::<_, String>(2)?),
                    },
                    r.get::<_, String>(3)?,
                    r.get::<_, bool>(4)?,
                    r.get::<_, String>(5)?,
                ))
            },
        )
        .optional()?;
    let (mut doc, changed) = if let Some((doc, old_path, live, hash)) = existing {
        if live && path == old_path && hash == file.hash {
            return Ok(doc);
        }
        (doc, hash != file.hash)
    } else {
        (allocate(db, path)?, true)
    };
    publish(
        db,
        &mut doc,
        path,
        &file.key,
        changed.then_some((&file.hash, file.body.len())),
    )?;
    Ok(doc)
}

fn publish(
    db: &Connection,
    doc: &mut Document,
    path: &str,
    key: &str,
    change: Option<(&str, usize)>,
) -> Result<()> {
    if let Some(other) = db
        .query_row(
            "SELECT document_id FROM documents WHERE live=1 AND path=?1 AND document_id<>?2",
            params![path, doc.id],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        disconnect(db, &other)?;
    }
    if let Some((hash, size)) = change {
        doc.revision = id();
        db.execute(
            "INSERT INTO document_revisions VALUES(?1,?2,?3,?4,?5)",
            params![doc.revision, doc.id, hash, size, now()],
        )?;
    }
    db.execute(
        "UPDATE documents SET path=?1,file_key=?2,revision_id=?3,live=1 WHERE document_id=?4",
        params![path, key, doc.revision, doc.id],
    )?;
    links::update_latest(db, &doc.id)
}

pub(super) fn save(
    store: &Store,
    path: &str,
    previous: Option<Document>,
    key: String,
    body: &str,
    replace: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let hash = digest(body);
    let db = store.db()?;
    let tx = db.unchecked_transaction()?;
    let mut doc = match previous {
        Some(doc) => doc,
        None => allocate(&tx, path)?,
    };
    publish(&tx, &mut doc, path, &key, Some((&hash, body.len())))?;
    replace()?;
    // Once the file is published an older cache row must not mask it, even
    // if the metadata transaction itself ends up failing.
    store.note_index.changed(path);
    tx.commit()?;
    Ok(())
}

impl Store {
    pub(super) fn tracked(&self, path: &str) -> Result<(Document, String, String)> {
        let file = source(self.root(), path)?;
        let db = self.db()?;
        let tx = db.unchecked_transaction()?;
        let doc = observe(&tx, path, &file)?;
        tx.commit()?;
        Ok((doc, file.key, file.body))
    }

    pub(super) fn document_history(&self, path: &str) -> Result<Option<String>> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let key = in_directory(
            self.root(),
            &format!("Notes/{folder}"),
            false,
            |dir| match file_key(&dir.join(name)) {
                Ok(key) => Ok(Some(key)),
                Err(e)
                    if e.downcast_ref::<io::Error>()
                        .is_some_and(|e| e.kind() == ErrorKind::NotFound) =>
                {
                    Ok(None)
                }
                Err(e) => Err(e),
            },
        )?
        .flatten();
        let Some(key) = key else { return Ok(None) };
        let db = self.db()?;
        if let Some(history) = db
            .query_row(
                "SELECT history_key FROM documents WHERE file_key=?1",
                [&key],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(Some(history_dir(&history)));
        }
        drop(db);
        Ok(Some(self.tracked(path)?.0.history))
    }
}

fn installed(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='documents')",
        [],
        |r| r.get(0),
    )?)
}

pub(crate) fn migrate_documents(db: &Connection, root: &Path) -> Result<()> {
    if installed(db)? {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(include_str!("documents.sql"))?;
    {
        let mut paths = tx.prepare(
            "SELECT source_key FROM legacy_note_resources UNION SELECT path FROM note_attachments",
        )?;
        for path in paths.query_map([], |r| r.get::<_, String>(0))? {
            let path = path?;
            // A path-only reference proves nothing about any past revision. Only
            // register a live target when we can identify the file present now.
            let doc = match source(root, &path) {
                Ok(file) => observe(&tx, &path, &file)?,
                Err(_) => allocate(&tx, &path)?,
            };
            tx.execute(
                "UPDATE resources SET source_key=?1 WHERE source_type='NOTE' AND source_key=?2",
                params![doc.id, path],
            )?;
            links::update_latest(&tx, &doc.id)?;
            tx.execute("INSERT INTO document_attachments SELECT ?1,resource_id FROM note_attachments WHERE path=?2", params![doc.id,path])?;
        }
    }
    tx.commit()?;
    Ok(())
}

// Search only after a registered file disappeared. Neither a matching hash nor a
// case/Unicode-folded path proves a rename. Multi-link files are never candidates.
fn locate(root: &Path, path: &str, key: &str) -> Result<Option<(String, Source)>> {
    if let Ok(file) = source(root, path)
        && file.key == key
    {
        return Ok(Some((path.to_owned(), file)));
    }
    let mut found = Vec::new();
    in_directory(root, "Notes", false, |dir| {
        visit_notes(
            dir,
            "",
            1,
            &mut |candidate, target, _| {
                Ok(
                    document_parts(candidate).map(|p| p.1) == document_parts(path).map(|p| p.1)
                        && file_key(target).is_ok_and(|k| k == key),
                )
            },
            &mut found,
        )
    })?;
    if found.len() == 1
        && let Ok(file) = source(root, &found[0])
        && file.key == key
    {
        return Ok(Some((found.pop().unwrap(), file)));
    }
    Ok(None)
}

fn refresh(db: &Connection, root: &Path, doc: &str) -> Result<()> {
    let (path, key): (String, Option<String>) = db.query_row(
        "SELECT path,file_key FROM documents WHERE document_id=?1",
        [doc],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let Some(key) = key else { return Ok(()) };
    let current = locate(root, &path, &key)?;
    let tx = db.unchecked_transaction()?;
    match current {
        Some((path, file)) => {
            observe(&tx, &path, &file)?;
        }
        None => disconnect(&tx, doc)?,
    }
    tx.commit()?;
    Ok(())
}

pub(crate) fn refresh_documents(db: &Connection, root: &Path) -> Result<()> {
    if !installed(db)? {
        return Ok(());
    }
    // A renamed directory can invalidate thousands of cached paths. Walk once
    // instead of performing a full notebook search for each missing document.
    let mut docs =
        db.prepare("SELECT file_key,document_id FROM documents WHERE file_key IS NOT NULL")?;
    let mut unseen = docs
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
    if unseen.is_empty() {
        return Ok(());
    }
    in_directory(root, "Notes", false, |dir| {
        visit_notes(
            dir,
            "",
            1,
            &mut |path, target, _| {
                if let Ok(key) = file_key(target)
                    && unseen.contains_key(&key)
                    && let Ok(file) = source(root, path)
                    && file.key == key
                {
                    let tx = db.unchecked_transaction().map_err(io::Error::other)?;
                    observe(&tx, path, &file).map_err(io::Error::other)?;
                    tx.commit().map_err(io::Error::other)?;
                    unseen.remove(&key);
                }
                Ok(false)
            },
            &mut Vec::new(),
        )
    })?;
    let tx = db.unchecked_transaction()?;
    for doc in unseen.values() {
        disconnect(&tx, doc)?;
    }
    tx.commit()?;
    Ok(())
}

/// Called only on the final verified staging copy, never on ordinary startup.
pub(crate) fn rebind_documents(db: &Connection, root: &Path) -> Result<()> {
    if !installed(db)? {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    {
        let mut docs = tx.prepare("SELECT document_id,path,content_hash FROM documents JOIN document_revisions USING(document_id,revision_id) WHERE live=1")?;
        let mut rows = docs.query([])?;
        tx.execute("UPDATE documents SET file_key=NULL,live=0 WHERE live=0", [])?;
        while let Some(row) = rows.next()? {
            let doc: String = row.get(0)?;
            let path: String = row.get(1)?;
            let hash: String = row.get(2)?;
            if let Ok(file) = source(root, &path)
                && file.hash == hash
            {
                tx.execute(
                    "UPDATE documents SET file_key=?1 WHERE document_id=?2",
                    params![file.key, doc],
                )?;
            } else {
                disconnect(&tx, &doc)?;
                tx.execute(
                    "UPDATE documents SET file_key=NULL WHERE document_id=?1",
                    [&doc],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}
