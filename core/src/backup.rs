use super::*;
use crate::{
    assets::png_hash,
    model::{Resource, id, now},
};
use anyhow::Context;
use rusqlite::OpenFlags;
use std::{fs, path::Component};

const DATABASE: &str = "database/work.sqlite";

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
            1..=3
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
    let directory = root.join("workspaces");
    if !directory.exists() {
        return Ok(json!(files));
    }
    for name in crate::verifier::package_files(&directory)? {
        let relative = format!("workspaces/{name}");
        let source = crate::verifier::relative_file(root, &relative)?;
        let digest = crate::verifier::hash_file(&source)?;
        let target = destination.join(&relative);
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
    Ok(json!(files))
}

fn check_workspaces(root: &Path, manifest: &Value, destination: Option<&Path>) -> Result<()> {
    if let Some(files) = manifest["workspace_files"].as_array() {
        for item in files {
            let relative = item["path"].as_str().context("Missing workspace path")?;
            ensure!(
                relative.starts_with("workspaces/"),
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

fn validate(root: &Path) -> Result<()> {
    let manifest: Value = serde_json::from_slice(&assets::read_bounded(
        &root.join("backup.json"),
        1024 * 1024,
    )?)?;
    ensure!(manifest["format"] == 1, "지원하지 않는 백업 형식입니다");
    let database = checked_file(root, DATABASE)?;
    ensure!(
        manifest["database_sha256"].as_str() == Some(png_hash(&database)?.as_str()),
        "백업 DB 체크섬이 일치하지 않습니다"
    );
    check_assets(&open_snapshot(root)?, root, None)?;
    check_workspaces(root, &manifest, None)
}

fn pending_path(root: &Path) -> Result<PathBuf> {
    let name = root
        .file_name()
        .context("Missing data directory name")?
        .to_string_lossy();
    Ok(root.with_file_name(format!("{name}.restore-pending")))
}

impl Store {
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
            check_assets(&open_snapshot(&staging)?, &self.root, Some(&staging))?;
            let workspace_files = copy_workspaces(&self.root, &staging)?;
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
            validate(&staging)?;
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
        validate(backup)?;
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
            let manifest = crate::verifier::read_json(&backup.join("backup.json"))?;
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
