#[cfg(windows)]
pub mod clipboard;
pub mod html;

use super::*;
use crate::{
    assets::read_bounded,
    model::{Resource, id, now},
};
use anyhow::{Context, bail};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor};

#[derive(Clone, Serialize, Deserialize)]
pub struct Paste {
    pub key: String,
    pub task: String,
    pub title: String,
    pub replace: Option<String>,
    pub revision: Option<i64>,
    #[serde(default = "archive_default")]
    pub archive: bool,
}
fn archive_default() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
struct FileAsset {
    name: String,
    path: String,
    digest: String,
    size: u64,
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .with_context(|| format!("Missing {key}"))
}
fn version(
    db: &Connection,
    asset: &str,
    selected: Option<&str>,
) -> Result<(String, i64, Vec<FileAsset>)> {
    let (id,number,body):(String,i64,String)=db.query_row(
        "SELECT v.id,v.number,v.files FROM excel_versions v JOIN excel_assets a ON a.resource_id=v.resource_id
         WHERE a.resource_id=?1 AND v.id=coalesce(?2,a.current_version)",params![asset,selected],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    Ok((id, number, serde_json::from_str(&body)?))
}
fn revision(db: &Connection, asset: &str, expected: i64) -> Result<()> {
    let actual: i64 = db.query_row(
        "SELECT revision FROM excel_assets WHERE resource_id=?1",
        [asset],
        |r| r.get(0),
    )?;
    ensure!(
        actual == expected,
        "REVISION_CONFLICT: Excel 표가 변경되었습니다. 새로 불러오세요"
    );
    Ok(())
}
fn linked(db: &Connection, asset: &str, task: &str) -> Result<()> {
    ensure!(
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM context_links WHERE resource_id=?1 AND task_id=?2)",
            params![asset, task],
            |r| r.get::<_, bool>(0)
        )?,
        "이 업무에 연결된 Excel 표를 선택하세요"
    );
    Ok(())
}
fn bytes(root: &Path, file: &FileAsset) -> Result<Vec<u8>> {
    let path = crate::verifier::relative_file(root, &file.path)?;
    let value = read_bounded(&path, 64 * 1024 * 1024)?;
    ensure!(
        format!("{:x}", Sha256::digest(&value)) == file.digest,
        "Excel 자산 체크섬이 다릅니다"
    );
    Ok(value)
}
fn blob(root: &Path, name: &str, value: &[u8]) -> Result<FileAsset> {
    let digest = format!("{:x}", Sha256::digest(value));
    let extension = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .context("Missing extension")?;
    let path = format!("assets/excel/{digest}.{extension}");
    let destination = root.join(&path);
    if destination.exists() {
        ensure!(
            crate::verifier::hash_file(&destination)? == digest,
            "Excel 자산이 손상되었습니다"
        );
    } else {
        let staging = root.join("cache/staging").join(id());
        crate::verifier::write_new(&staging, value)?;
        let result = fs::hard_link(&staging, &destination);
        let _ = fs::remove_file(staging);
        result?;
    }
    Ok(FileAsset {
        name: name.into(),
        path,
        digest,
        size: value.len() as u64,
    })
}
fn old_files(db: &Connection, asset: &str) -> Result<Vec<FileAsset>> {
    let mut stmt = db.prepare("SELECT files FROM excel_versions WHERE resource_id=?1")?;
    let mut result = Vec::new();
    for row in stmt.query_map([asset], |r| r.get::<_, String>(0))? {
        result.extend(serde_json::from_str::<Vec<FileAsset>>(&row?)?);
    }
    Ok(result)
}
fn audit_tasks(
    db: &Connection,
    audit: &Audit<'_>,
    asset: &str,
    kind: &str,
    value: &Value,
) -> Result<()> {
    let mut stmt = db.prepare("SELECT task_id FROM context_links WHERE resource_id=?1")?;
    for row in stmt.query_map([asset], |r| r.get::<_, String>(0))? {
        let task = row?;
        audit.write(db, ("TASK", &task), kind, &Value::Null, value)?;
        queue_context(db, &task)?;
    }
    Ok(())
}

impl Store {
    // workspace_io serializes publication, purge, pin, export and backup. Hashing
    // and encoding happen without a DB write transaction.
    pub fn save_excel(
        &self,
        request: Paste,
        source: &str,
        image: Option<&DynamicImage>,
    ) -> Result<Value> {
        checked_key(&request.key)?;
        ensure!(
            !request.title.trim().is_empty() && request.title.len() <= 512,
            "표 제목을 입력하세요"
        );
        let source = html::extract(source)?;
        let table = html::inspect(&source)?;
        let _guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Asset lock unavailable"))?;
        let mut files = vec![
            blob(&self.root, "table.html", source.as_bytes())?,
            blob(&self.root, "table.search.md", table.markdown.as_bytes())?,
        ];
        if let Some(image) = image {
            ensure!(
                u64::from(image.width()) * u64::from(image.height()) <= 32_000_000,
                "표 이미지 해상도 한도 초과"
            );
            let mut png = Cursor::new(Vec::new());
            image.write_to(&mut png, ImageFormat::Png)?;
            ensure!(
                png.get_ref().len() <= 64 * 1024 * 1024,
                "표 이미지 크기 한도 초과"
            );
            files.push(blob(&self.root, "table.png", png.get_ref())?);
        }
        let fingerprint = json!({"paste":request,"files":files}).to_string();
        let mut db = self.db()?;
        let tx = db.transaction()?;
        if let Some(result) = previous_result(&tx, &request.key, &fingerprint)? {
            return Ok(result);
        }
        task(&tx, &request.task)?;
        let audit = Audit {
            key: Some(&request.key),
            correlation: &request.key,
            actor: "USER",
        };
        let asset = request.replace.clone().unwrap_or_else(id);
        let created = now();
        let new_version = id();
        let number;
        let mut removed = Vec::new();
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&files)?));
        let body = Resource {
            id: asset.clone(),
            resource_type: "EXCEL".into(),
            source_type: "EXCEL".into(),
            source_key: asset.clone(),
            local_path: None,
            content_hash: Some(digest),
            title: request.title.clone(),
            description: table.text.chars().take(16_000).collect(),
            created_at: created.clone(),
            captured_at: Some(created.clone()),
            indexing_status: "INDEXED".into(),
        };
        if request.replace.is_some() {
            let expected = request.revision.context("Missing Excel revision")?;
            revision(&tx, &asset, expected)?;
            linked(&tx, &asset, &request.task)?;
            number = expected + 1;
            let before: String =
                tx.query_row("SELECT body FROM resources WHERE id=?1", [&asset], |r| {
                    r.get(0)
                })?;
            let mut body = body;
            body.created_at = serde_json::from_str::<Resource>(&before)?.created_at;
            tx.execute(
                "UPDATE resources SET body=?1 WHERE id=?2",
                params![json!(body).to_string(), asset],
            )?;
            tx.execute("DELETE FROM resource_fts WHERE id=?1", [&asset])?;
            tx.execute(
                "INSERT INTO resource_fts VALUES(?1,?2,?3)",
                params![asset, body.title, table.text],
            )?;
            if !request.archive {
                removed = old_files(&tx, &asset)?;
                tx.execute("DELETE FROM excel_versions WHERE resource_id=?1", [&asset])?;
            }
            tx.execute(
                "UPDATE excel_assets SET revision=?1,current_version=?2 WHERE resource_id=?3",
                params![number, new_version, asset],
            )?;
        } else {
            number = 1;
            commands::save_resource(&tx, &audit, body, Some(&request.task))?;
            tx.execute("DELETE FROM resource_fts WHERE id=?1", [&asset])?;
            tx.execute(
                "INSERT INTO resource_fts VALUES(?1,?2,?3)",
                params![asset, request.title, table.text],
            )?;
            tx.execute(
                "INSERT INTO excel_assets VALUES(?1,1,?2)",
                params![asset, new_version],
            )?;
        }
        tx.execute(
            "INSERT INTO excel_versions VALUES(?1,?2,?3,?4,?5)",
            params![
                new_version,
                asset,
                number,
                created,
                json!(files).to_string()
            ],
        )?;
        let value = json!({"id":asset,"revision":number,"version_id":new_version,"has_image":image.is_some()});
        audit_tasks(
            &tx,
            &audit,
            &asset,
            if request.replace.is_some() {
                "EXCEL_REPLACED"
            } else {
                "EXCEL_PASTED"
            },
            &json!({"asset":value,"preserve_history":request.archive}),
        )?;
        remember(&tx, &request.key, &fingerprint, &value)?;
        tx.commit()?;
        drop(db);
        self.purge_excel_files(&removed);
        self.notify();
        Ok(value)
    }

    fn purge_excel_files(&self, files: &[FileAsset]) {
        // Only unreferenced working assets are removed; evidence has separate paths.
        for file in files {
            let referenced=self.db().and_then(|db|Ok(db.query_row(
                "SELECT EXISTS(SELECT 1 FROM excel_versions v,json_each(v.files) f WHERE json_extract(f.value,'$.path')=?1)",
                [&file.path],|r|r.get::<_,bool>(0))?));
            if matches!(referenced, Ok(false)) && file.path.starts_with("assets/excel/") {
                let _ = fs::remove_file(self.root.join(&file.path));
                if file.name == "table.png" {
                    let _ = fs::remove_file(
                        self.root
                            .join("cache/thumbnails")
                            .join(format!("excel-{}.png", file.digest)),
                    );
                }
            }
        }
    }

    pub fn excel_image(&self, asset: &str, selected: Option<&str>) -> Result<Vec<u8>> {
        self.excel_picture(asset, selected, false)
    }

    pub fn excel_thumbnail(&self, asset: &str, selected: Option<&str>) -> Result<Vec<u8>> {
        self.excel_picture(asset, selected, true)
    }

    fn excel_picture(&self, asset: &str, selected: Option<&str>, thumb: bool) -> Result<Vec<u8>> {
        let _guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Asset lock unavailable"))?;
        let (_, _, files) = version(&*self.db()?, asset, selected)?;
        let file = files
            .iter()
            .find(|f| f.name == "table.png")
            .context("표 이미지가 없습니다")?;
        if !thumb {
            return bytes(&self.root, file);
        }
        let cached = self
            .root
            .join("cache/thumbnails")
            .join(format!("excel-{}.png", file.digest));
        if cached.exists() {
            return read_bounded(&cached, 4 * 1024 * 1024);
        }
        let mut reader =
            ImageReader::new(Cursor::new(bytes(&self.root, file)?)).with_guessed_format()?;
        let mut limits = Limits::default();
        limits.max_alloc = Some(128 * 1024 * 1024);
        reader.limits(limits);
        let decoder = reader.into_decoder()?;
        let (width, height) = decoder.dimensions();
        ensure!(
            u64::from(width) * u64::from(height) <= 32_000_000,
            "표 이미지 해상도 한도 초과"
        );
        let mut result = Cursor::new(Vec::new());
        DynamicImage::from_decoder(decoder)?
            .thumbnail(1000, 600)
            .write_to(&mut result, ImageFormat::Png)?;
        let temporary = self.root.join("cache/staging").join(id());
        let saved = (|| -> Result<()> {
            crate::verifier::write_new(&temporary, result.get_ref())?;
            fs::rename(&temporary, cached)?;
            Ok(())
        })();
        let _ = fs::remove_file(temporary);
        saved?;
        Ok(result.into_inner())
    }

    pub fn excel_clipboard(&self, asset: &str, selected: Option<&str>) -> Result<(String, String)> {
        let _guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Asset lock unavailable"))?;
        let (_, _, files) = version(&*self.db()?, asset, selected)?;
        let source = String::from_utf8(bytes(
            &self.root,
            files
                .iter()
                .find(|f| f.name == "table.html")
                .context("Missing HTML")?,
        )?)?;
        let plain = html::inspect(&source)?.text;
        Ok((source, plain))
    }

    pub(crate) fn excel_query(&self, name: &str, args: Value) -> Result<Value> {
        let _guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Asset lock unavailable"))?;
        let db = self.db()?;
        let limit = args["limit"].as_i64().unwrap_or(20).clamp(1, 50);
        let offset = args["offset"]
            .as_i64()
            .unwrap_or(0)
            .clamp(0, i32::MAX.into());
        match name {
            "excel_list"=>queries::collect(&db,
                "SELECT json_object('id',a.resource_id,'revision',a.revision,'title',json_extract(r.body,'$.title'))
                 FROM excel_assets a JOIN resources r ON r.id=a.resource_id JOIN context_links c ON c.resource_id=a.resource_id
                 WHERE c.task_id=?1 ORDER BY c.linked_at,a.resource_id LIMIT ?2 OFFSET ?3",
                &[&text(&args,"task")?,&limit,&offset],|r|queries::parse(r,0)),
            "excel_detail"=>{
                let asset=text(&args,"id")?;
                let (selected,number,files)=version(&db,asset,args["version"].as_str())?;
                let (rev,title):(i64,String)=db.query_row(
                    "SELECT a.revision,json_extract(r.body,'$.title') FROM excel_assets a JOIN resources r ON r.id=a.resource_id WHERE a.resource_id=?1",
                    [asset],|r|Ok((r.get(0)?,r.get(1)?)))?;
                let history=queries::collect(&db,
                    "SELECT json_object('id',id,'number',number,'created_at',created_at,
                     'latest',id=(SELECT current_version FROM excel_assets WHERE resource_id=?1),
                     'pinned',EXISTS(SELECT 1 FROM excel_evidence WHERE version_id=excel_versions.id))
                     FROM excel_versions WHERE resource_id=?1 ORDER BY number DESC LIMIT ?2 OFFSET ?3",
                    &[&asset,&limit,&offset],|r|queries::parse(r,0))?;
                drop(db);
                let source=String::from_utf8(bytes(&self.root,files.iter().find(|f|f.name=="table.html").context("Missing HTML")?)?)?;
                let table=html::inspect(&source)?;
                Ok(json!({"id":asset,"revision":rev,"title":title,"version_id":selected,"number":number,
                    "has_image":files.iter().any(|f|f.name=="table.png"),"rows":table.rows,"total_rows":table.total_rows,
                    "history":history}))
            }
            _=>bail!("Unknown Excel query"),
        }
    }

    pub(crate) fn excel_command(&self, request: Value) -> Result<Value> {
        ensure!(
            request.to_string().len() <= 32 * 1024,
            "Excel command limit"
        );
        let key = text(&request, "key")?;
        checked_key(key)?;
        let fingerprint = request.to_string();
        let _guard = self
            .workspace_io
            .lock()
            .map_err(|_| anyhow::anyhow!("Asset lock unavailable"))?;
        if let Some(result) = previous_result(&*self.db()?, key, &fingerprint)? {
            return Ok(result);
        }
        let asset = text(&request, "id")?;
        let op = text(&request, "op")?;
        let expected = request["revision"]
            .as_i64()
            .context("Missing Excel revision")?;
        revision(&*self.db()?, asset, expected)?;
        let (version_id, number, files) =
            version(&*self.db()?, asset, request["version"].as_str())?;
        let task_id = text(&request, "task")?;
        linked(&*self.db()?, asset, task_id)?;
        let mut prepared = Vec::new();
        let mut exported = None;
        if op == "excel_pin" {
            for file in &files {
                bytes(&self.root, file)?;
                let snapshot = crate::contracts::snapshot(&self.root, &self.root.join(&file.path))?;
                prepared.push((file, snapshot));
            }
        } else if op == "excel_export" {
            let parent = Path::new(text(&request, "directory")?);
            ensure!(
                parent.is_absolute() && parent.is_dir(),
                "내보낼 폴더를 선택하세요"
            );
            let target = parent.join(format!("excel-{asset}-v{number}-{key}"));
            let staging = parent.join(format!(".excel-export-{}", id()));
            fs::create_dir(&staging)?;
            let result = (|| -> Result<()> {
                for file in &files {
                    crate::verifier::write_new(
                        &staging.join(&file.name),
                        &bytes(&self.root, file)?,
                    )?;
                }
                let meta = json!({"type":"excel-html-paste","version":1,"html":"table.html","search":"table.search.md",
                    "image":if files.iter().any(|f|f.name=="table.png"){Some("table.png")}else{None},
                    "createdAt":now(),"smokeTodo":{"resource_id":asset,"version_id":version_id,"number":number}});
                crate::verifier::write_new(
                    &staging.join("meta.json"),
                    &serde_json::to_vec_pretty(&meta)?,
                )?;
                if target.exists() {
                    for file in &files {
                        ensure!(
                            crate::verifier::hash_file(&target.join(&file.name))? == file.digest,
                            "내보내기 폴더가 변경되었습니다"
                        );
                    }
                } else {
                    fs::rename(&staging, &target)?;
                }
                Ok(())
            })();
            let _ = fs::remove_dir_all(staging);
            result?;
            exported = Some(target);
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        if let Some(result) = previous_result(&tx, key, &fingerprint)? {
            return Ok(result);
        }
        revision(&tx, asset, expected)?;
        linked(&tx, asset, task_id)?;
        let audit = Audit {
            key: Some(key),
            correlation: key,
            actor: "USER",
        };
        let mut removed = Vec::new();
        let result = match op {
            "excel_pin" => {
                let mut evidence = Vec::new();
                for (file, snapshot) in prepared {
                    let eid = id();
                    tx.execute(
                        "INSERT INTO evidence VALUES(?1,?2,'deliverable',?3,?4,?5,?6,?7)",
                        params![
                            eid,
                            task_id,
                            format!("Excel v{number} · {}", file.name),
                            snapshot["path"].as_str(),
                            file.digest,
                            file.size,
                            now()
                        ],
                    )?;
                    tx.execute(
                        "INSERT INTO excel_evidence VALUES(?1,?2,?3,?4,?5,?6)",
                        params![eid, asset, version_id, number, file.name, file.digest],
                    )?;
                    evidence.push(json!({"name":file.name,"evidence_id":eid}));
                }
                json!({"version_id":version_id,"evidence":evidence})
            }
            "excel_export" => json!({"directory":exported}),
            "excel_delete" => {
                removed = old_files(&tx, asset)?;
                audit_tasks(
                    &tx,
                    &audit,
                    asset,
                    "EXCEL_DELETED",
                    &json!({"id":asset,"revision":expected}),
                )?;
                tx.execute("DELETE FROM context_links WHERE resource_id=?1", [asset])?;
                tx.execute("DELETE FROM excel_versions WHERE resource_id=?1", [asset])?;
                tx.execute("DELETE FROM excel_assets WHERE resource_id=?1", [asset])?;
                tx.execute("DELETE FROM resource_fts WHERE id=?1", [asset])?;
                tx.execute("DELETE FROM resources WHERE id=?1", [asset])?;
                json!({"id":asset,"deleted":true})
            }
            _ => bail!("Unknown Excel command"),
        };
        if op != "excel_delete" {
            audit.write(
                &tx,
                ("TASK", task_id),
                op,
                &Value::Null,
                &json!({"resource_id":asset,"version_id":version_id,"result":result}),
            )?;
        }
        remember(&tx, key, &fingerprint, &result)?;
        tx.commit()?;
        drop(db);
        self.purge_excel_files(&removed);
        self.notify();
        Ok(result)
    }
}
