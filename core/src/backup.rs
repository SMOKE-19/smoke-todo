use super::*;
use crate::{
    assets::png_hash,
    model::{Resource, id, now},
};
use anyhow::Context;
use rusqlite::OpenFlags;
use std::{collections::HashSet, fs, path::Component};

pub(super) const DATABASE: &str = "database/work.sqlite";
const MANIFEST_LIMIT: u64 = 32 * 1024 * 1024;
const MANAGED_FILES: [&str; 3] = ["workspaces", "Notes", "note-history"];

fn sync_file(path: &Path) -> Result<()> {
    // Windows FlushFileBuffers requires a handle opened with write access.
    fs::OpenOptions::new().write(true).open(path)?.sync_all()?;
    Ok(())
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    })?
    .sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn publish(staging: &Path, destination: &Path) -> Result<()> {
    #[cfg(unix)]
    for entry in walkdir::WalkDir::new(staging).contents_first(true) {
        let entry = entry?;
        if entry.file_type().is_dir() {
            sync_directory(entry.path())?;
        }
    }
    ensure!(!destination.try_exists()?, "대상에 이미 데이터가 있습니다.");
    fs::rename(staging, destination)?;
    sync_directory(destination.parent().context("Missing parent directory")?)
}

fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(metadata) => {
            ensure!(
                !notes::is_link(&metadata),
                "링크된 위치는 사용할 수 없습니다: {}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

pub(super) fn create_directory(root: &Path, relative: &str) -> Result<()> {
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
        if present(&path)? {
            ensure!(path.is_dir(), "폴더가 아닙니다: {}", path.display());
        } else {
            fs::create_dir(&path)?;
        }
    }
    Ok(())
}

fn lock_path(root: &Path) -> Result<PathBuf> {
    let name = root
        .file_name()
        .context("데이터 폴더를 지정하세요.")?
        .to_string_lossy();
    ensure!(
        !name.ends_with(".restore-pending")
            && !name.ends_with(".restore-previous")
            && !name.starts_with("smoke-todo-backup-")
            && !name.starts_with(".import-")
            && !name.starts_with(".restore-"),
        "백업 또는 복구용 폴더를 직접 열 수 없습니다."
    );
    Ok(root.with_extension("desktop.lock"))
}

pub(super) struct WorkspaceLock(pub(super) fs::File);

impl Drop for WorkspaceLock {
    fn drop(&mut self) {
        // A child between fork and exec can still hold a duplicate descriptor.
        // Release the lock when our last Store closes, not when that child execs.
        let _ = self.0.unlock();
    }
}

pub(super) fn lock(root: &Path) -> Result<WorkspaceLock> {
    let path = lock_path(root)?;
    present(&path)?;
    let file = fs::File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock()
        .context("워크스페이스가 다른 창에서 사용 중입니다.")?;
    Ok(WorkspaceLock(file))
}

fn check_schema(db: &Connection) -> Result<i64> {
    let version = db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?;
    ensure!(
        (1..=4).contains(&version),
        "지원하지 않는 백업 DB 버전입니다."
    );
    for query in &[
        "SELECT tasks.body,resources.source_key,events.seq,settings.body,jobs.state,relations.kind,
         context_links.task_id FROM tasks,resources,events,settings,jobs,relations,context_links LIMIT 0",
        "SELECT task_contracts.spec_id,spec_revisions.digest,verification_runs.state,
         verifier_plugins.directory,evidence.path,workspace_checkpoints.body
         FROM task_contracts,spec_revisions,verification_runs,verifier_plugins,evidence,workspace_checkpoints LIMIT 0",
        "SELECT excel_assets.current_version,excel_versions.files,excel_evidence.version_id
         FROM excel_assets,excel_versions,excel_evidence LIMIT 0",
        "SELECT path,resource_id FROM note_attachments LIMIT 0",
    ][..version as usize] {
        db.prepare(query).context("Smoke Todo 업무 데이터가 아닙니다.")?;
    }
    Ok(version)
}

fn open_snapshot(root: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(
        checked_file(root, DATABASE)?,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    check_schema(&db)?;
    ensure!(
        db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok",
        "백업 DB 무결성 검사에 실패했습니다"
    );
    ensure!(
        !db.prepare("PRAGMA foreign_key_check")?.exists([])?,
        "백업 DB에 끊어진 참조가 있습니다"
    );
    Ok(db)
}

fn asset_path(resource: &Resource) -> Result<&str> {
    let relative = resource
        .local_path
        .as_deref()
        .context("이미지 경로가 없습니다")?;
    let path = Path::new(relative);
    ensure!(
        path.starts_with("assets/captures")
            && path.components().all(|c| matches!(c, Component::Normal(_))),
        "잘못된 백업 이미지 경로입니다"
    );
    Ok(relative)
}

fn checked_file(root: &Path, relative: &str) -> Result<PathBuf> {
    crate::verifier::relative_file(root, relative)
}

fn check_assets(db: &Connection, root: &Path, destination: Option<&Path>) -> Result<()> {
    let mut statement = db.prepare(
        "SELECT body FROM resources WHERE json_extract(body,'$.local_path') IS NOT NULL",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let resource: Resource = serde_json::from_str(&row.get::<_, String>(0)?)?;
        let relative = asset_path(&resource)?;
        let path = checked_file(root, relative)?;
        ensure!(
            resource.content_hash.as_deref() == Some(png_hash(&path)?.as_str()),
            "백업 이미지 검증 실패: {relative}"
        );
        if let Some(destination) = destination {
            let target = destination.join(relative);
            fs::create_dir_all(target.parent().context("Missing asset directory")?)?;
            fs::copy(path, &target)?;
            sync_file(&target)?;
        }
    }
    check_contract_assets(db, root, destination)?;
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 3 {
        let mut stmt=db.prepare("SELECT DISTINCT json_extract(f.value,'$.path'),json_extract(f.value,'$.digest') FROM excel_versions v,json_each(v.files) f")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            copy_asset(
                root,
                &row.get::<_, String>(0)?,
                &row.get::<_, String>(1)?,
                destination,
            )?;
        }
    }
    Ok(())
}

fn copy_asset(root: &Path, relative: &str, digest: &str, destination: Option<&Path>) -> Result<()> {
    ensure!(
        relative.starts_with("assets/evidence/")
            || relative.starts_with("assets/verifiers/")
            || relative.starts_with("assets/excel/"),
        "Invalid contract asset path"
    );
    let path = crate::verifier::relative_file(root, relative)?;
    ensure!(
        crate::verifier::hash_file(&path)? == digest,
        "Contract asset checksum mismatch: {relative}"
    );
    if let Some(destination) = destination {
        let target = destination.join(relative);
        fs::create_dir_all(target.parent().context("Missing asset parent")?)?;
        fs::copy(path, &target)?;
        sync_file(&target)?;
        ensure!(
            crate::verifier::hash_file(&target)? == digest,
            "Contract asset changed during backup"
        );
    }
    Ok(())
}

fn check_contract_assets(db: &Connection, root: &Path, destination: Option<&Path>) -> Result<()> {
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 2 {
        return Ok(());
    }
    let mut statement = db.prepare(
        "SELECT path,digest FROM evidence UNION
        SELECT json_extract(j.value,'$.path'),json_extract(j.value,'$.digest')
        FROM workspace_checkpoints c,json_each(c.body) j",
    )?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        copy_asset(
            root,
            &row.get::<_, String>(0)?,
            &row.get::<_, String>(1)?,
            destination,
        )?;
    }
    let mut statement = db.prepare("SELECT directory,digest FROM verifier_plugins")?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let directory: String = row.get(0)?;
        let digest: String = row.get(1)?;
        ensure!(
            directory.starts_with("assets/verifiers/")
                && !directory.contains('\\')
                && Path::new(&directory)
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))),
            "Invalid plugin path"
        );
        let source = root.join(&directory);
        ensure!(
            source.canonicalize()?.starts_with(root.canonicalize()?),
            "Plugin path escapes backup"
        );
        ensure!(
            crate::verifier::package_digest(&source)? == digest,
            "Plugin checksum mismatch"
        );
        for name in crate::verifier::package_files(&source)? {
            let relative = format!("{directory}/{name}");
            copy_asset(
                root,
                &relative,
                &crate::verifier::hash_file(&root.join(&relative))?,
                destination,
            )?;
        }
        if let Some(destination) = destination {
            ensure!(
                crate::verifier::package_digest(&destination.join(directory))? == digest,
                "Plugin changed during backup"
            );
        }
    }
    Ok(())
}

fn snapshot_workspaces(root: &Path, destination: Option<&Path>) -> Result<Value> {
    let mut files = Vec::new();
    let target_root = destination.map(Path::canonicalize).transpose()?;
    for name in MANAGED_FILES {
        let directory = root.join(name);
        match directory.symlink_metadata() {
            Ok(meta) => ensure!(
                meta.is_dir() && !notes::is_link(&meta),
                "작업 폴더가 아니거나 링크된 위치입니다: {name}"
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        }
        // Never descend through a junction, or into a backup being created here.
        if let Some(target) = &target_root {
            ensure!(
                !target.starts_with(directory.canonicalize()?),
                "문서 및 작업 파일 폴더 안에 백업을 저장할 수 없습니다."
            );
        }
        for entry in walkdir::WalkDir::new(&directory).follow_root_links(false) {
            let entry = entry?;
            let metadata = entry.path().symlink_metadata()?;
            ensure!(
                !notes::is_link(&metadata),
                "링크된 폴더 또는 파일은 백업할 수 없습니다: {}",
                entry.path().display()
            );
            if metadata.is_dir() {
                continue;
            }
            ensure!(metadata.is_file(), "지원하지 않는 작업 파일입니다.");
            let relative = entry
                .path()
                .strip_prefix(root)?
                .to_str()
                .context("UTF-8 작업 파일 경로가 필요합니다.")?;
            #[cfg(windows)]
            let portable = relative.replace('\\', "/");
            #[cfg(windows)]
            let relative = portable.as_str();
            let source = crate::verifier::relative_file(root, relative)?;
            let digest = crate::verifier::hash_file(&source)?;
            if let Some(destination) = destination {
                let target = destination.join(relative);
                fs::create_dir_all(target.parent().context("Missing workspace parent")?)?;
                fs::copy(&source, &target)?;
                sync_file(&target)?;
                ensure!(
                    crate::verifier::hash_file(&target)? == digest
                        && crate::verifier::hash_file(&source)? == digest,
                    "Workspace changed during backup"
                );
            }
            files.push(json!({"path":relative,"digest":digest}));
        }
    }
    Ok(Value::Array(files))
}

fn check_workspaces(root: &Path, manifest: &Value, destination: Option<&Path>) -> Result<()> {
    let mut listed = HashSet::new();
    if let Some(files) = manifest["workspace_files"].as_array() {
        for item in files {
            let relative = item["path"].as_str().context("Missing workspace path")?;
            ensure!(
                listed.insert(relative)
                    && relative
                        .split_once('/')
                        .is_some_and(|(dir, _)| MANAGED_FILES.contains(&dir)),
                "Invalid workspace backup path"
            );
            let source = crate::verifier::relative_file(root, relative)?;
            ensure!(
                Some(crate::verifier::hash_file(&source)?.as_str()) == item["digest"].as_str(),
                "Workspace checksum mismatch"
            );
            if let Some(destination) = destination {
                let target = destination.join(relative);
                fs::create_dir_all(target.parent().context("Missing workspace parent")?)?;
                fs::copy(source, &target)?;
                sync_file(&target)?;
            }
        }
    }
    // An accidentally truncated list must not turn an existing notebook into an empty one.
    for name in MANAGED_FILES {
        let path = root.join(name);
        if !present(&path)? {
            continue;
        }
        for entry in walkdir::WalkDir::new(path).follow_root_links(false) {
            let entry = entry?;
            let metadata = entry.path().symlink_metadata()?;
            ensure!(!notes::is_link(&metadata), "백업에 링크가 있습니다.");
            if metadata.is_dir() {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(root)?
                .to_str()
                .context("Invalid backup path")?;
            #[cfg(windows)]
            let portable = relative.replace('\\', "/");
            #[cfg(windows)]
            let relative = portable.as_str();
            ensure!(
                listed.remove(relative),
                "백업 목록에 빠진 파일이 있습니다: {relative}"
            );
        }
    }
    ensure!(listed.is_empty(), "백업 파일 목록이 일치하지 않습니다.");
    Ok(())
}

fn read_manifest(root: &Path) -> Result<Value> {
    ensure!(present(root)?, "백업 폴더를 찾지 못했습니다.");
    let manifest: Value = serde_json::from_slice(&assets::read_bounded(
        &checked_file(root, "backup.json")?,
        MANIFEST_LIMIT,
    )?)?;
    ensure!(manifest["format"] == 1, "지원하지 않는 백업 형식입니다");
    let database = checked_file(root, DATABASE)?;
    ensure!(
        manifest["database_sha256"].as_str() == Some(png_hash(&database)?.as_str()),
        "백업 DB 체크섬이 일치하지 않습니다"
    );
    present(&root.join("database/work.sqlite-shm"))?;
    for name in ["database/work.sqlite-wal", "database/work.sqlite-journal"] {
        if present(&root.join(name))? {
            ensure!(
                checked_file(root, name)?.metadata()?.len() == 0,
                "백업 DB에 별도 변경 기록이 있습니다."
            );
        }
    }
    Ok(manifest)
}

fn validate(root: &Path) -> Result<Option<uuid::Uuid>> {
    let manifest = read_manifest(root)?;
    let db = open_snapshot(root)?;
    check_assets(&db, root, None)?;
    ensure!(
        manifest["workspace_files"].is_array(),
        "백업 문서 목록이 없습니다."
    );
    check_workspaces(root, &manifest, None)?;
    Ok(restore_id(&manifest))
}

fn restore_id(manifest: &Value) -> Option<uuid::Uuid> {
    manifest["restore_id"].as_str()?.parse().ok()
}

fn archive_path(root: &Path, restore: uuid::Uuid) -> Result<PathBuf> {
    sibling(root, &format!("-before-restore-{restore}"))
}

// After the archive rename the restore is committed, even if cleanup failed.
// Never delete an unrelated backup.json in an ordinary workspace.
fn finish_committed_restore(root: &Path) -> Result<()> {
    let path = root.join("backup.json");
    if !path.try_exists()? {
        return Ok(());
    }
    if let Ok(file) = checked_file(root, "backup.json")
        && let Ok(bytes) = assets::read_bounded(&file, MANIFEST_LIMIT)
        && let Ok(manifest) = serde_json::from_slice::<Value>(&bytes)
        && let Some(restore) = restore_id(&manifest)
        && present(&archive_path(root, restore)?)?
    {
        fs::remove_file(path)?;
        sync_directory(root)?;
    }
    Ok(())
}

fn sibling(root: &Path, suffix: &str) -> Result<PathBuf> {
    let mut name = root
        .file_name()
        .context("Missing data directory name")?
        .to_os_string();
    name.push(suffix);
    Ok(root.with_file_name(name))
}

// A truncation exactly at an earlier commit looks like a complete WAL. If the
// original SQLite wal-index survived, its duplicated native-endian header can
// witness a later commit. Never open SQLite on the source or import the index.
fn indexed_frames(source: &Path, wal: &Path, bytes: u64) -> Result<u32> {
    use std::io::Read;
    let name = "database/work.sqlite-shm";
    if !present(&source.join(name))? {
        return Ok(0);
    }
    let mut index = fs::File::open(checked_file(source, name)?)?;
    let mut header = [0; 96];
    if index.metadata()?.len() < header.len() as u64 {
        return Ok(0);
    }
    index.read_exact(&mut header)?;
    if header[..48] != header[48..] || header[..4] != 3_007_000_u32.to_ne_bytes() || header[12] != 1
    {
        return Ok(0);
    }
    if bytes >= 32 {
        let mut wal_header = [0; 32];
        fs::File::open(wal)?.read_exact(&mut wal_header)?;
        if header[32..40] != wal_header[16..24] {
            return Ok(0);
        }
    }
    Ok(u32::from_ne_bytes(header[16..20].try_into().unwrap()))
}

// Copy the closed main DB and its crash journal under the same lock used by 0.2.5.
// Opening the original even READ_ONLY can create or update -wal and -shm files.
fn copy_closed_database(source: &Path, staging: &Path) -> Result<()> {
    for name in [
        DATABASE,
        "database/work.sqlite-wal",
        "database/work.sqlite-journal",
    ] {
        if name == DATABASE || present(&source.join(name))? {
            let from = checked_file(source, name)?;
            let to = staging.join(name);
            fs::copy(&from, &to)?;
            ensure!(
                png_hash(&from)? == png_hash(&to)?,
                "복사 도중 DB가 변경되었습니다."
            );
        }
    }
    let wal = staging.join("database/work.sqlite-wal");
    let wal_bytes = if wal.try_exists()? {
        wal.metadata()?.len()
    } else {
        0
    };
    let committed = indexed_frames(source, &wal, wal_bytes)?;
    let db =
        Connection::open_with_flags(staging.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    check_schema(&db)?;
    if wal_bytes != 0 || committed != 0 {
        // SQLite can otherwise silently ignore a damaged WAL header and return
        // an older (sometimes empty) yet internally consistent main database.
        let (busy, frames, written): (i64, i64, i64) =
            db.query_row("PRAGMA wal_checkpoint(FULL)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        // FULL counts only SQLite's valid prefix. A torn or corrupt later
        // commit can otherwise look like a successful, older snapshot.
        let page_size: u64 = db.query_row("PRAGMA page_size", [], |row| row.get(0))?;
        ensure!(
            busy == 0
                && frames > 0
                && written == frames
                && frames >= i64::from(committed)
                && wal_bytes == 32 + frames as u64 * (24 + page_size),
            "DB 변경 기록 전체를 복구할 수 없습니다. 원래 앱에서 확인한 뒤 다시 복사하세요."
        );
    }
    db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA foreign_keys=ON;")?;
    // Resolve offline moves against the original file identities, writing only to the copy.
    notes::refresh_documents(&db, source)?;
    db.close().map_err(|(_, e)| e)?;
    Ok(())
}

fn migrate_copy(staging: &Path, restore: bool) -> Result<()> {
    let db =
        Connection::open_with_flags(staging.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;")?;
    notes::rebind_documents(&db, staging)?;
    if restore {
        // First open switches the DB to WAL and resolves interrupted jobs. Do
        // that on the private copy, with no workers, before sealing its hash.
        // A crash during the subsequent live open can then be revalidated.
        db.close().map_err(|(_, e)| e)?;
        Store::open_database(staging, false)?
            .close()
            .map_err(|(_, e)| e)?;
    } else {
        Store::migrate(&db, staging, false)?;
        db.close().map_err(|(_, e)| e)?;
    }
    sync_file(&staging.join(DATABASE))
}

impl Store {
    /// Check the selected database without creating or migrating an unrelated SQLite file.
    pub fn check_data_directory(root: &Path) -> Result<()> {
        ensure!(present(root)?, "워크스페이스가 없습니다.");
        for name in [
            "database/work.sqlite-wal",
            "database/work.sqlite-shm",
            "database/work.sqlite-journal",
        ] {
            present(&root.join(name))?;
        }
        let db = Connection::open_with_flags(
            checked_file(root, DATABASE)?,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        check_schema(&db)?;
        Ok(())
    }

    /// Import and migrate only the staged copy, without starting background workers.
    pub fn copy_closed_data(source: &Path, destination: &Path) -> Result<()> {
        ensure!(
            present(source)? && source.is_dir(),
            "원본 데이터 폴더가 없습니다."
        );
        let absolute = std::path::absolute(destination)?;
        let parent = absolute.parent().context("대상 폴더를 지정하세요.")?;
        ensure!(
            !parent.canonicalize()?.starts_with(source.canonicalize()?),
            "기존 데이터 폴더 밖을 선택하세요."
        );
        // A detached copy may not have a desktop lock at all. Do not create one in
        // its original folder: both desktop versions create it before their first write.
        let source_lock = lock_path(source)?;
        let guard = present(&source_lock)?.then(|| lock(source)).transpose()?;
        let target_lock = lock(destination)?;
        for root in [source, destination] {
            ensure!(
                !present(&sibling(root, ".restore-pending")?)?
                    && !present(&sibling(root, ".restore-previous")?)?,
                "예약된 복원을 먼저 완료하세요."
            );
        }
        ensure!(!present(destination)?, "대상에 이미 데이터가 있습니다.");
        // A crash leaves no published root. An ordinary open must not materialize a
        // new, empty store here; only another explicit import may finish this move.
        if target_lock.0.metadata()?.len() == 0 {
            target_lock.0.set_len(1)?;
            target_lock.0.sync_all()?;
        }
        let staging = destination.with_file_name(format!(".import-{}", id()));
        fs::create_dir(&staging)?;
        let result = (|| {
            fs::create_dir(staging.join("database"))?;
            copy_closed_database(source, &staging)?;
            finish_snapshot(source, &staging)?;
            migrate_copy(&staging, false)?;
            open_snapshot(&staging)?;
            fs::remove_file(staging.join("backup.json"))?;
            for name in ["theme", "terminal-font"] {
                if present(&source.join(name))? {
                    fs::copy(checked_file(source, name)?, staging.join(name))?;
                    sync_file(&staging.join(name))?;
                }
            }
            ensure!(
                guard.is_some() || !present(&source_lock)?,
                "복사 중 원본이 열렸습니다."
            );
            publish(&staging, destination)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(staging);
        }
        result
    }

    /// A portable directory containing a consistent SQLite snapshot and referenced originals.
    pub fn create_backup(&self, directory: &Path) -> Result<PathBuf> {
        let _workspace_guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Workspace lock unavailable"))?;
        ensure!(directory.is_dir(), "백업을 저장할 폴더를 선택하세요");
        let name = format!("smoke-todo-backup-{}", id());
        let staging = directory.join(format!(".{name}.part"));
        let destination = directory.join(name);
        fs::create_dir(&staging)?;
        let result = (|| {
            fs::create_dir(staging.join("database"))?;
            let db = self.db()?;
            notes::refresh_documents(&db, &self.root)?;
            // Preserve rowids used to join the content tables to their FTS indexes.
            db.backup(rusqlite::MAIN_DB, staging.join(DATABASE), None)?;
            drop(db);
            // Originals are immutable: copy only references from the snapshot, without
            // keeping the live database locked during potentially long file copies.
            finish_snapshot(&self.root, &staging)?;
            publish(&staging, &destination)?;
            Ok(destination)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(staging);
        }
        result
    }

    /// Stage a verified copy. The live database is only replaced before opening it on restart.
    pub fn prepare_restore(&self, backup: &Path) -> Result<()> {
        let _guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Workspace lock unavailable"))?;
        let pending = sibling(&self.root, ".restore-pending")?;
        ensure!(
            !present(&pending)?,
            "이미 복원이 예약되어 있습니다. 앱을 다시 시작하세요"
        );
        let staging = self.root.with_file_name(format!(".restore-{}", id()));
        fs::create_dir(&staging)?;
        let result = (|| {
            fs::create_dir(staging.join("database"))?;
            let mut manifest = read_manifest(backup)?;
            fs::copy(checked_file(backup, DATABASE)?, staging.join(DATABASE))?;
            ensure!(
                manifest["database_sha256"] == png_hash(&staging.join(DATABASE))?,
                "복사 도중 DB가 변경되었습니다."
            );
            let db = open_snapshot(&staging)?;
            if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 1
                && manifest.get("workspace_files").is_none()
            {
                manifest["workspace_files"] = json!([]);
            }
            ensure!(
                manifest["workspace_files"].is_array(),
                "백업 문서 목록이 없습니다."
            );
            check_assets(&db, backup, Some(&staging))?;
            drop(db);
            check_workspaces(backup, &manifest, Some(&staging))?;
            let recovering_files =
                manifest["workspace_files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|file| {
                        file["path"].as_str().is_some_and(|p| {
                            p.starts_with("workspaces/.closing-") && p.ends_with(".json")
                        })
                    });
            if recovering_files {
                check_workspaces(&staging, &manifest, None)?;
            }
            migrate_copy(&staging, true)?;
            if recovering_files {
                // Startup can finish an interrupted workspace close, moving
                // or removing the journal and its staged files.
                manifest["workspace_files"] = snapshot_workspaces(&staging, None)?;
            }
            manifest["database_sha256"] = json!(png_hash(&staging.join(DATABASE))?);
            manifest["restore_id"] = json!(id());
            write_manifest(&staging, &manifest)?;
            publish(&staging, &pending)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(staging);
        }
        result
    }
}

fn finish_snapshot(source: &Path, staging: &Path) -> Result<()> {
    check_assets(&open_snapshot(staging)?, source, Some(staging))?;
    let workspace_files = snapshot_workspaces(source, Some(staging))?;
    let manifest = json!({
        "format":1, "created_at":now(),
        "database_sha256":png_hash(&staging.join(DATABASE))?,
        "workspace_files":workspace_files,
    });
    sync_file(&staging.join(DATABASE))?;
    write_manifest(staging, &manifest)
}

fn write_manifest(staging: &Path, manifest: &Value) -> Result<()> {
    fs::write(
        staging.join("backup.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    sync_file(&staging.join("backup.json"))?;
    validate(staging)?;
    Ok(())
}

fn rollback(root: &Path, previous: &Path) -> Result<()> {
    let parent = root.parent().context("Missing parent directory")?;
    if present(root)? {
        fs::rename(root, sibling(root, &format!(".restore-failed-{}", id()))?)?;
        sync_directory(parent)?;
    }
    fs::rename(previous, root)?;
    sync_directory(parent)?;
    Ok(())
}

// The deterministic previous directory is the swap journal. Do not archive it until
// SQLite, schema migration and workspace recovery have all succeeded on the new root.
pub(super) fn open_workspace(root: &Path, allow_create: bool) -> Result<Connection> {
    let pending = sibling(root, ".restore-pending")?;
    let previous = sibling(root, ".restore-previous")?;
    let parent = root.parent().context("Missing parent directory")?;
    let mut restore = None;
    if present(&previous)? {
        Store::check_data_directory(&previous).context("직전 복구 폴더가 올바르지 않습니다.")?;
        if !present(root)? {
            rollback(root, &previous)?;
        } else {
            ensure!(!present(&pending)?, "복구 중인 데이터가 충돌합니다.");
            restore = match validate(root) {
                Ok(restore) => restore,
                Err(err) => {
                    rollback(root, &previous)?;
                    return Err(
                        err.context("복원이 중단되어 직전 데이터로 되돌렸습니다. 다시 여세요.")
                    );
                }
            };
        }
    } else if present(root)? {
        finish_committed_restore(root)?;
    }
    if present(&pending)? {
        restore = validate(&pending).with_context(|| format!(
            "복원 데이터가 손상되었습니다. 기존 데이터를 열려면 {} 폴더를 다른 곳으로 옮기세요.",
            pending.display()
        ))?;
        let had_root = present(root)?;
        if had_root {
            Store::check_data_directory(root)?;
            fs::rename(root, &previous)?;
            sync_directory(parent)?;
        }
        if let Err(error) = fs::rename(&pending, root) {
            if had_root {
                fs::rename(&previous, root)?;
                sync_directory(parent)?;
            }
            return Err(error.into());
        }
        sync_directory(parent)?;
    }
    let restoring = present(&previous)?;
    let result = (|| {
        let new = !present(root)? || fs::read_dir(root)?.next().is_none();
        if new {
            ensure!(
                allow_create && !restoring,
                "이전 워크스페이스를 찾을 수 없습니다."
            );
            fs::create_dir_all(root)?;
        } else {
            Store::check_data_directory(root)?;
        }
        let db = Store::open_database(root, new)?;
        if restoring {
            let archive = archive_path(root, restore.unwrap_or_else(uuid::Uuid::new_v4))?;
            ensure!(
                !present(&archive)?,
                "직전 데이터 보관 폴더가 이미 있습니다."
            );
            fs::rename(&previous, archive)?;
        }
        Ok(db)
    })();
    if restoring {
        if result.is_err() {
            rollback(root, &previous)
                .context("직전 데이터 복원에 실패했습니다. 복구 폴더를 보존하세요.")?;
        } else {
            // The archive rename commits the swap. Never roll back a cleanup
            // failure or discard the manifest before that point.
            sync_directory(parent)?;
            fs::remove_file(root.join("backup.json"))?;
            sync_directory(root)?;
        }
    }
    result
}
