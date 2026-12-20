use super::*;
use crate::{
    assets::png_hash,
    model::{Resource, id, now},
};
use anyhow::Context;
use rusqlite::OpenFlags;
use std::{fs, path::Component};

const DATABASE: &str = "database/work.sqlite";
const MANIFEST_LIMIT: u64 = 32 * 1024 * 1024;
const MANAGED_FILES: [&str; 3] = ["workspaces", "Notes", "note-history"];

fn sync_file(path: &Path) -> Result<()> {
    // Windows FlushFileBuffers requires a handle opened with write access.
    fs::OpenOptions::new().write(true).open(path)?.sync_all()?;
    Ok(())
}

fn open_snapshot(root: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(root.join(DATABASE), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    ensure!(
        matches!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            1..=4
        ),
        "지원하지 않는 백업 DB 버전입니다"
    );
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
    let path = root.join(relative);
    ensure!(
        path.canonicalize()?.starts_with(root.canonicalize()?) && path.is_file(),
        "백업 파일이 폴더 밖을 참조합니다"
    );
    Ok(path)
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
            directory.starts_with("assets/verifiers/"),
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

fn copy_workspaces(root: &Path, destination: &Path) -> Result<Value> {
    let mut files = Vec::new();
    let target_root = destination.canonicalize()?;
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
        ensure!(
            !target_root.starts_with(directory.canonicalize()?),
            "문서 및 작업 파일 폴더 안에 백업을 저장할 수 없습니다."
        );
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
            let target = destination.join(relative);
            fs::create_dir_all(target.parent().context("Missing workspace parent")?)?;
            fs::copy(&source, &target)?;
            sync_file(&target)?;
            ensure!(
                crate::verifier::hash_file(&target)? == digest
                    && crate::verifier::hash_file(&source)? == digest,
                "Workspace changed during backup"
            );
            files.push(json!({"path":relative,"digest":digest}));
        }
    }
    Ok(Value::Array(files))
}

fn check_workspaces(root: &Path, manifest: &Value, destination: Option<&Path>) -> Result<()> {
    if let Some(files) = manifest["workspace_files"].as_array() {
        for item in files {
            let relative = item["path"].as_str().context("Missing workspace path")?;
            ensure!(
                relative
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
    Ok(())
}

fn validate(root: &Path) -> Result<Value> {
    let manifest: Value = serde_json::from_slice(&assets::read_bounded(
        &root.join("backup.json"),
        MANIFEST_LIMIT,
    )?)?;
    ensure!(manifest["format"] == 1, "지원하지 않는 백업 형식입니다");
    let database = checked_file(root, DATABASE)?;
    ensure!(
        manifest["database_sha256"].as_str() == Some(png_hash(&database)?.as_str()),
        "백업 DB 체크섬이 일치하지 않습니다"
    );
    let db = open_snapshot(root)?;
    check_assets(&db, root, None)?;
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? >= 4 {
        ensure!(
            manifest["workspace_files"].is_array(),
            "백업 문서 목록이 없습니다."
        );
    }
    check_workspaces(root, &manifest, None)?;
    Ok(manifest)
}

fn pending_path(root: &Path) -> Result<PathBuf> {
    let name = root
        .file_name()
        .context("Missing data directory name")?
        .to_string_lossy();
    Ok(root.with_file_name(format!("{name}.restore-pending")))
}

impl Store {
    /// Check the selected database without creating or migrating an unrelated SQLite file.
    pub fn check_data_directory(root: &Path) -> Result<()> {
        let db = Connection::open_with_flags(
            checked_file(root, DATABASE)?,
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )?;
        ensure!(
            (1..=4).contains(&db.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))?)
                && db
                    .prepare(
                        "SELECT tasks.body, resources.source_key FROM tasks, resources LIMIT 0"
                    )
                    .is_ok(),
            "Smoke Todo 업무 데이터가 아닙니다."
        );
        Ok(())
    }

    /// Import a closed installation without starting its background workers. The desktop
    /// holds both directory locks until the verified copy has been published.
    pub fn copy_closed_data(source: &Path, destination: &Path) -> Result<()> {
        ensure!(
            !pending_path(source)?.try_exists()?,
            "기존 위치에서 예약된 복원을 먼저 완료하세요."
        );
        ensure!(!destination.try_exists()?, "대상에 이미 데이터가 있습니다.");
        let staging = destination.with_file_name(format!(".import-{}", id()));
        fs::create_dir(&staging)?;
        let result = (|| {
            fs::create_dir(staging.join("database"))?;
            let db = open_snapshot(source)?;
            db.backup(rusqlite::MAIN_DB, staging.join(DATABASE), None)?;
            finish_snapshot(source, &staging)?;
            fs::remove_file(staging.join("backup.json"))?;
            for name in ["theme", "terminal-font"] {
                if source.join(name).try_exists()? {
                    fs::copy(checked_file(source, name)?, staging.join(name))?;
                }
            }
            fs::rename(&staging, destination)?;
            Ok(())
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
            // Preserve rowids used to join the content tables to their FTS indexes.
            db.backup(rusqlite::MAIN_DB, staging.join(DATABASE), None)?;
            drop(db);
            // Originals are immutable: copy only references from the snapshot, without
            // keeping the live database locked during potentially long file copies.
            finish_snapshot(&self.root, &staging)?;
            fs::rename(&staging, &destination)?;
            Ok(destination)
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(staging);
        }
        result
    }

    /// Stage a verified copy. The live database is only replaced before opening it on restart.
    pub fn prepare_restore(&self, backup: &Path) -> Result<()> {
        let manifest = validate(backup)?;
        let pending = pending_path(&self.root)?;
        ensure!(
            !pending.exists(),
            "이미 복원이 예약되어 있습니다. 앱을 다시 시작하세요"
        );
        let staging = self.root.with_file_name(format!(".restore-{}", id()));
        fs::create_dir(&staging)?;
        let result = (|| {
            fs::create_dir(staging.join("database"))?;
            fs::copy(backup.join(DATABASE), staging.join(DATABASE))?;
            fs::copy(backup.join("backup.json"), staging.join("backup.json"))?;
            check_assets(&open_snapshot(&staging)?, backup, Some(&staging))?;
            check_workspaces(backup, &manifest, Some(&staging))?;
            validate(&staging)?;
            sync_file(&staging.join(DATABASE))?;
            sync_file(&staging.join("backup.json"))?;
            fs::rename(&staging, pending)?;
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
    let workspace_files = copy_workspaces(source, staging)?;
    let manifest = json!({
        "format":1, "created_at":now(),
        "database_sha256":png_hash(&staging.join(DATABASE))?,
        "workspace_files":workspace_files,
    });
    fs::write(
        staging.join("backup.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    sync_file(&staging.join("backup.json"))?;
    sync_file(&staging.join(DATABASE))?;
    validate(staging).map(|_| ())
}

pub(crate) fn apply_pending(root: &Path) -> Result<()> {
    let pending = pending_path(root)?;
    if !pending.exists() {
        return Ok(());
    }
    validate(&pending)?;
    let previous = root.with_file_name(format!("data-before-restore-{}", id()));
    let had_root = root.exists();
    if had_root {
        fs::rename(root, &previous)?;
    }
    if let Err(error) = fs::rename(&pending, root) {
        if had_root {
            fs::rename(&previous, root)?;
        }
        return Err(error.into());
    }
    Ok(())
}
