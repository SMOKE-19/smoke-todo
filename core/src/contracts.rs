use super::*;
use crate::{
    assets::read_bounded,
    model::{id, now},
    verifier::{self, Input, Request},
};
use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Specification {
    pub schema_version: u32,
    pub title: String,
    pub objective: String,
    pub contents: String,
    pub acceptance: Vec<Check>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub id: String,
    pub description: String,
    pub required: bool,
    pub verifier: Option<PluginRef>,
    pub params: Value,
    pub inputs: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PluginRef {
    pub id: String,
    pub version: String,
}

fn specification(value: Value) -> Result<Specification> {
    ensure!(
        value.to_string().len() <= 200_000,
        "명세는 200KB 이하여야 합니다"
    );
    verifier::validate_document(verifier::SPEC_SCHEMA, &value)?;
    let spec: Specification = serde_json::from_value(value)?;
    ensure!(!spec.title.trim().is_empty(), "명세 제목을 입력하세요");
    let mut ids = HashSet::new();
    for check in &spec.acceptance {
        ensure!(ids.insert(&check.id), "완료 조건 ID가 중복되었습니다");
        ensure!(
            !check.description.trim().is_empty(),
            "완료 조건 설명을 입력하세요"
        );
        for name in check.inputs.keys() {
            ensure!(
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "입력 이름은 영문·숫자·밑줄·하이픈을 사용하세요"
            );
        }
    }
    Ok(spec)
}

pub(crate) fn seed(db: &Connection, task: &Task) -> Result<()> {
    let spec = json!({
        "schema_version":1,"title":task.title,"objective":task.objective,"contents":task.description,
        "acceptance":task.completion_criteria.iter().enumerate().map(|(index,item)| json!({
            "id":format!("AC-{}",index+1),"description":item.text,"required":true,
            "verifier":null,"params":{},"inputs":{}
        })).collect::<Vec<_>>()
    });
    let spec_id = insert_spec(db, &task.id, &spec)?;
    db.execute(
        "INSERT INTO task_contracts VALUES(?1,?2)",
        params![task.id, spec_id],
    )?;
    Ok(())
}

fn insert_spec(db: &Connection, task_id: &str, body: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    let spec_id = id();
    let body = body.to_string();
    let digest = format!("{:x}", Sha256::digest(body.as_bytes()));
    db.execute(
        "INSERT INTO spec_revisions(id,task_id,number,body,digest,created_at)
        SELECT ?1,?2,coalesce(max(number),0)+1,?3,?4,?5 FROM spec_revisions WHERE task_id=?2",
        params![spec_id, task_id, body, digest, now()],
    )?;
    Ok(spec_id)
}

// Read the latest attempt and last valid report in the same adopted revision.
// finish_summary checks the pinned bytes only after the caller releases the DB.
pub(crate) fn check_summary(db: &Connection, task_id: &str) -> Result<Value> {
    let spec_id = bound_spec(db, task_id)?;
    let number: i64 = db.query_row(
        "SELECT number FROM spec_revisions WHERE id=?1",
        [&spec_id],
        |r| r.get(0),
    )?;
    let checks = queries::collect(
        db,
        "SELECT json_object(
        'check_id',c.value->>'id','description',c.value->>'description',
        'configured',json(CASE WHEN EXISTS(SELECT 1 FROM verifier_plugins p
            WHERE p.id=c.value->>'$.verifier.id' AND p.version=c.value->>'$.verifier.version')
            THEN 'true' ELSE 'false' END),
        'inputs',json((SELECT json_group_array(json_object('name',coalesce(e.name,'연결 끊김'),
            'path',e.path,'digest',e.digest,'size',e.size,'matches',
            e.id IS NOT NULL AND (x.digest IS NULL OR x.digest=e.digest) AND
            (r.id IS NULL OR (a.value->>'evidence_id'=e.id AND a.value->>'sha256'=e.digest
                AND a.value->>'path'=e.path))))
            FROM json_each(c.value,'$.inputs') i
            LEFT JOIN evidence e ON e.id=i.value AND e.task_id=?1
            LEFT JOIN excel_evidence x ON x.evidence_id=e.id
            LEFT JOIN json_each(r.request,'$.inputs') a ON a.key=i.key)),
        'input_count',(SELECT count(*) FROM json_each(r.request,'$.inputs')),
        'last_verdict',json((SELECT json_object('id',v.id,'verdict',v.result->>'$.report.verdict',
            'time',v.finished_at) FROM verification_runs v
            WHERE v.task_id=?1 AND v.spec_id=?2 AND v.check_id=c.value->>'id' AND v.state='finished'
              AND v.result->>'$.report.verdict' IN ('PASS','FAIL','UNKNOWN')
            ORDER BY v.rowid DESC LIMIT 1)),
        'run',CASE WHEN r.id IS NOT NULL THEN json_object('id',r.id,'state',r.state,
            'verdict',r.result->>'$.report.verdict','error',r.result->>'error',
            'time',coalesce(r.finished_at,r.started_at,r.created_at)) END)
        FROM spec_revisions s JOIN json_each(s.body,'$.acceptance') c
        LEFT JOIN verification_runs r ON r.rowid=(SELECT a.rowid FROM verification_runs a
            WHERE a.task_id=?1 AND a.spec_id=?2 AND a.check_id=c.value->>'id'
            ORDER BY a.rowid DESC LIMIT 1)
        WHERE s.id=?2",
        &[&task_id, &spec_id],
        |r| queries::parse(r, 0),
    )?;
    let mut summary = json!({"number":number});
    summary["checks"] = checks;
    Ok(summary)
}

// Content-addressed pins never follow the latest working Excel/document version.
// Cache positive reads per Store, not across restores; the worker always hashes
// its own input copy independently of this display cache.
#[derive(Default)]
pub(crate) struct EvidenceCache(Mutex<BTreeMap<String, EvidenceStamp>>);

#[derive(PartialEq)]
struct EvidenceStamp {
    modified: std::time::SystemTime,
    created: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

fn evidence_stamp(path: &Path, expected_size: u64) -> Option<EvidenceStamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;

    let metadata = fs::metadata(path).ok()?;
    (metadata.len() == expected_size).then_some(EvidenceStamp {
        modified: metadata.modified().ok()?,
        created: metadata.created().ok(),
        #[cfg(unix)]
        identity: (metadata.ino(), metadata.ctime(), metadata.ctime_nsec()),
    })
}

impl EvidenceCache {
    fn matches(&self, root: &Path, pin: &Value) -> bool {
        let (Some(relative), Some(digest), Some(size)) = (
            pin["path"].as_str(),
            pin["digest"].as_str(),
            pin["size"].as_u64(),
        ) else {
            return false;
        };
        if pin["matches"] != 1 || relative.strip_prefix("assets/evidence/") != Some(digest) {
            return false;
        }
        let Ok(path) = verifier::relative_file(root, relative) else {
            return false;
        };
        let Some(stamp) = evidence_stamp(&path, size) else {
            return false;
        };
        if self
            .0
            .lock()
            .is_ok_and(|cache| cache.get(digest) == Some(&stamp))
        {
            return true;
        }
        if verifier::hash_file(&path).ok().as_deref() != Some(digest)
            || evidence_stamp(&path, size).as_ref() != Some(&stamp)
        {
            return false;
        }
        if let Ok(mut cache) = self.0.lock() {
            if cache.len() >= 4096 {
                cache.clear();
            }
            cache.insert(digest.to_owned(), stamp);
        }
        true
    }
}

fn current_state(check: &Value, inputs_match: bool) -> &'static str {
    let run = &check["run"];
    if check["configured"] != true {
        return "unconfigured";
    }
    if !inputs_match
        || matches!(
            run["error"].as_str(),
            Some("INPUT_CHANGED" | "EVIDENCE_CHANGED")
        )
    {
        return "evidence_mismatch";
    }
    match run["state"].as_str() {
        None => "not_run",
        Some("queued") => "queued",
        Some("running") => "running",
        Some("finished") => match run["verdict"].as_str() {
            Some("PASS") => "PASS",
            Some("FAIL") => "FAIL",
            Some("UNKNOWN") => "UNKNOWN",
            _ => "recheck",
        },
        _ => "recheck",
    }
}

pub(crate) fn finish_summary(store: &Store, summary: &mut Value) -> Result<()> {
    let mut counts = BTreeMap::new();
    for check in summary["checks"].as_array_mut().context("Missing checks")? {
        let expected = check
            .as_object_mut()
            .and_then(|c| c.remove("input_count"))
            .context("Missing input count")?;
        let not_run = check["run"].is_null();
        let inputs = check["inputs"]
            .as_array_mut()
            .context("Missing input pins")?;
        let mut matches = not_run || expected == inputs.len();
        for pin in inputs {
            matches = matches && store.evidence_cache.matches(&store.root, pin);
            *pin = pin["name"].take();
        }
        let current = current_state(check, matches);
        *counts.entry(current).or_insert(0) += 1;
        check["current"] = json!(current);
        check["verdict"] = if matches!(current, "PASS" | "FAIL" | "UNKNOWN") {
            json!(current)
        } else {
            Value::Null
        };
    }
    summary["counts"] = json!(counts);
    Ok(())
}

fn bound_spec(db: &Connection, task_id: &str) -> Result<String> {
    Ok(db.query_row(
        "SELECT spec_id FROM task_contracts WHERE task_id=?1",
        [task_id],
        |r| r.get(0),
    )?)
}
fn spec_body(db: &Connection, task_id: &str, spec_id: &str) -> Result<Value> {
    Ok(serde_json::from_str(&db.query_row::<String, _, _>(
        "SELECT body FROM spec_revisions WHERE id=?1 AND task_id=?2",
        params![spec_id, task_id],
        |r| r.get(0),
    )?)?)
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value[key]
        .as_str()
        .with_context(|| format!("Missing {key}"))
}

fn workspace(root: &Path, task_id: &str) -> Result<PathBuf> {
    checked_key(task_id)?;
    let path = root.join("workspaces").join(task_id);
    if path.exists() {
        ensure!(
            !fs::symlink_metadata(&path)?.file_type().is_symlink(),
            "Workspace symlink is not supported"
        );
        ensure!(
            path.canonicalize()?.starts_with(root.canonicalize()?),
            "Workspace escapes app data"
        );
    }
    Ok(path)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct WorkspaceDocument {
    workspace_version: u32,
    job_id: String,
    base_spec_revision_id: String,
    specification: Value,
}

fn read_workspace(root: &Path, task_id: &str) -> Result<WorkspaceDocument> {
    let path = verifier::relative_file(&workspace(root, task_id)?, "job.yaml")?;
    let doc: WorkspaceDocument = serde_yaml_ng::from_slice(&read_bounded(&path, 200_000)?)?;
    ensure!(
        doc.workspace_version == 1 && doc.job_id == task_id,
        "작업 파일의 업무 ID·버전을 확인하세요"
    );
    specification(doc.specification.clone())?;
    Ok(doc)
}

/// Copy before hashing: every referenced path is immutable and content addressed.
pub(crate) fn snapshot(root: &Path, source: &Path) -> Result<Value> {
    ensure!(source.is_file(), "증거 파일을 선택하세요");
    let source_hash = verifier::hash_file(source)?;
    let staging = root.join("cache/staging").join(id());
    fs::copy(source, &staging)?;
    let result = (|| {
        let hash = verifier::hash_file(&staging)?;
        ensure!(
            hash == source_hash && verifier::hash_file(source)? == hash,
            "복사 중 원본이 변경되었습니다. 다시 시도하세요"
        );
        let relative = format!("assets/evidence/{hash}");
        let target = root.join(&relative);
        if target.exists() {
            ensure!(
                verifier::hash_file(&target)? == hash,
                "저장된 증거가 손상되었습니다"
            );
        } else {
            // Atomic no-overwrite publication, also under concurrent imports.
            match fs::hard_link(&staging, &target) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    ensure!(
                        verifier::hash_file(&target)? == hash,
                        "저장된 증거가 손상되었습니다"
                    );
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(json!({"path":relative,"digest":hash,"size":fs::metadata(&target)?.len()}))
    })();
    let _ = fs::remove_file(staging);
    result
}

fn insert_evidence(
    db: &Connection,
    task_id: &str,
    role: &str,
    name: &str,
    asset: &Value,
) -> Result<String> {
    let evidence_id = id();
    db.execute(
        "INSERT INTO evidence VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            evidence_id,
            task_id,
            role,
            name,
            text(asset, "path")?,
            text(asset, "digest")?,
            asset["size"].as_u64(),
            now()
        ],
    )?;
    Ok(evidence_id)
}

impl Store {
    fn contract_commit(
        &self,
        request: &Value,
        operation: impl FnOnce(&Connection, &Audit<'_>) -> Result<Value>,
    ) -> Result<Value> {
        let key = text(request, "key")?;
        checked_key(key)?;
        let fingerprint = request.to_string();
        let mut db = self.db()?;
        let tx = db.transaction()?;
        if let Some(result) = previous_result(&tx, key, &fingerprint)? {
            return Ok(result);
        }
        let audit = Audit {
            key: Some(key),
            correlation: key,
            actor: "USER",
        };
        let result = operation(&tx, &audit)?;
        remember(&tx, key, &fingerprint, &result)?;
        tx.commit()?;
        drop(db);
        self.notify();
        Ok(result)
    }

    pub(crate) fn contract_command(&self, request: Value) -> Result<Value> {
        ensure!(
            request.to_string().len() <= 256 * 1024,
            "Command exceeded size limit"
        );
        checked_key(text(&request, "key")?)?;
        if let Some(result) =
            previous_result(&*self.db()?, text(&request, "key")?, &request.to_string())?
        {
            return Ok(result);
        }
        let op = text(&request, "op")?;
        let _workspace_guard = if matches!(
            op,
            "contract_open_workspace"
                | "contract_import_workspace"
                | "contract_checkpoint_workspace"
                | "contract_archive_workspace"
        ) {
            Some(
                self.workspace_io
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Workspace lock unavailable"))?,
            )
        } else {
            None
        };
        if op == "contract_register_plugin" {
            let source = PathBuf::from(text(&request, "directory")?);
            let manifest = verifier::load_plugin(&source)?;
            let digest = verifier::package_digest(&source)?;
            let relative = format!(
                "assets/verifiers/{}/{}/{}",
                manifest.id, manifest.version, digest
            );
            let target = self.root.join(&relative);
            let staging = self.root.join("cache/staging").join(id());
            fs::create_dir(&staging)?;
            let copied = (|| -> Result<()> {
                for name in verifier::package_files(&source)? {
                    let destination = staging.join(&name);
                    fs::create_dir_all(destination.parent().context("Missing plugin parent")?)?;
                    fs::copy(verifier::relative_file(&source, &name)?, destination)?;
                }
                ensure!(
                    verifier::package_digest(&staging)? == digest,
                    "등록 중 플러그인이 변경되었습니다"
                );
                if target.exists() {
                    ensure!(
                        verifier::package_digest(&target)? == digest,
                        "플러그인 저장소가 손상되었습니다"
                    );
                } else {
                    fs::create_dir_all(target.parent().context("Missing plugin parent")?)?;
                    fs::rename(&staging, &target)?;
                }
                Ok(())
            })();
            let _ = fs::remove_dir_all(&staging);
            copied?;
            return self.contract_commit(&request, |db, audit| {
                let old: Option<String> = db
                    .query_row(
                        "SELECT digest FROM verifier_plugins WHERE id=?1 AND version=?2",
                        params![manifest.id, manifest.version],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(old) = old {
                    ensure!(
                        old == digest,
                        "이미 등록된 버전은 변경할 수 없습니다. 플러그인 version을 올리세요"
                    );
                } else {
                    db.execute(
                        "INSERT INTO verifier_plugins VALUES(?1,?2,?3,?4,?5,?6)",
                        params![
                            manifest.id,
                            manifest.version,
                            digest,
                            relative,
                            json!(manifest).to_string(),
                            now()
                        ],
                    )?;
                    audit.write(
                        db,
                        ("VERIFIER", &manifest.id),
                        "VERIFIER_REGISTERED",
                        &Value::Null,
                        &json!({"version":manifest.version,"digest":digest}),
                    )?;
                }
                Ok(json!({"id":manifest.id,"version":manifest.version,"digest":digest}))
            });
        }
        if op == "contract_init_plugin" {
            let directory = PathBuf::from(text(&request, "directory")?);
            verifier::init_python(&directory, Path::new(text(&request, "interpreter")?))?;
            return self.contract_commit(&request, |_, _| Ok(json!({"directory":directory})));
        }
        if op == "contract_cancel_run" {
            let run_id = text(&request, "run_id")?;
            return self.contract_commit(&request,|db,audit| {
                let (task_id,state): (String,String) = db.query_row("SELECT task_id,state FROM verification_runs WHERE id=?1",[run_id],|r|Ok((r.get(0)?,r.get(1)?)))?;
                if state == "queued" {
                    db.execute("UPDATE verification_runs SET state='cancelled',cancel_requested=1,finished_at=?1,result='{\"error\":\"CANCELLED\"}' WHERE id=?2",
                        params![now(),run_id])?;
                    db.execute("UPDATE jobs SET state='done' WHERE kind='verification' AND target=?1",[run_id])?;
                } else if state == "running" {
                    db.execute("UPDATE verification_runs SET cancel_requested=1 WHERE id=?1",[run_id])?;
                }
                audit.write(db,("TASK",&task_id),"VERIFICATION_CANCEL_REQUESTED",&Value::Null,&json!({"run_id":run_id}))?;
                Ok(json!({"run_id":run_id}))
            });
        }
        let task_id = text(&request, "task")?;
        task(&*self.db()?, task_id)?;
        match op {
            "contract_publish_spec" | "contract_import_workspace" => {
                let expected = text(&request, "expected_spec")?;
                let body = if op == "contract_import_workspace" {
                    let doc = read_workspace(&self.root, task_id)?;
                    spec_body(&*self.db()?, task_id, &doc.base_spec_revision_id)?;
                    doc.specification
                } else {
                    request["specification"].clone()
                };
                let body = json!(specification(body)?);
                self.contract_commit(&request, |db, audit| {
                    ensure!(
                        bound_spec(db, task_id)? == expected,
                        "SPEC_CONFLICT: 채택 명세가 변경되었습니다"
                    );
                    let spec_id = insert_spec(db, task_id, &body)?;
                    audit.write(
                        db,
                        ("TASK", task_id),
                        "SPEC_REVISION_CREATED",
                        &Value::Null,
                        &json!({"spec_id":spec_id}),
                    )?;
                    Ok(json!({"spec_id":spec_id}))
                })
            }
            "contract_adopt_spec" => {
                let spec_id = text(&request, "spec_id")?;
                let expected = text(&request, "expected_spec")?;
                self.contract_commit(&request, |db, audit| {
                    ensure!(
                        bound_spec(db, task_id)? == expected,
                        "SPEC_CONFLICT: 채택 명세가 변경되었습니다"
                    );
                    let body = spec_body(db, task_id, spec_id)?;
                    specification(body)?;
                    db.execute(
                        "UPDATE task_contracts SET spec_id=?1 WHERE task_id=?2",
                        params![spec_id, task_id],
                    )?;
                    audit.write(
                        db,
                        ("TASK", task_id),
                        "SPEC_ADOPTED",
                        &json!({"spec_id":expected}),
                        &json!({"spec_id":spec_id}),
                    )?;
                    Ok(json!({"spec_id":spec_id}))
                })
            }
            "contract_open_workspace" => {
                let (spec_id, body) = {
                    let db = self.db()?;
                    let spec_id = bound_spec(&db, task_id)?;
                    let body = spec_body(&db, task_id, &spec_id)?;
                    (spec_id, body)
                };
                let directory = workspace(&self.root, task_id)?;
                ensure!(
                    !close_marker(&self.root, task_id).exists(),
                    "작업 디렉터리 정리가 진행 중입니다"
                );
                if !directory.exists() {
                    let saved: Option<String> = self.db()?.query_row(
                        "SELECT body FROM workspace_checkpoints WHERE task_id=?1 ORDER BY rowid DESC LIMIT 1",[task_id],|r|r.get(0)).optional()?;
                    if let Some(saved) = saved {
                        let staging = self.root.join("cache/staging").join(id());
                        fs::create_dir(&staging)?;
                        let restore = (|| -> Result<()> {
                            for file in serde_json::from_str::<Vec<Value>>(&saved)? {
                                let name = text(&file, "name")?;
                                ensure!(
                                    !name.contains('\\')
                                        && Path::new(name)
                                            .components()
                                            .all(|c| matches!(c, std::path::Component::Normal(_))),
                                    "Invalid checkpoint filename"
                                );
                                let source =
                                    verifier::relative_file(&self.root, text(&file, "path")?)?;
                                ensure!(
                                    verifier::hash_file(&source)? == text(&file, "digest")?,
                                    "Checkpoint asset is damaged"
                                );
                                let target = staging.join(name);
                                fs::create_dir_all(
                                    target.parent().context("Missing checkpoint parent")?,
                                )?;
                                fs::copy(source, &target)?;
                            }
                            fs::rename(&staging, &directory)?;
                            Ok(())
                        })();
                        if restore.is_err() {
                            let _ = fs::remove_dir_all(staging);
                        }
                        restore?;
                    }
                }
                fs::create_dir_all(&directory)?;
                let file = directory.join("job.yaml");
                if !file.exists() {
                    let doc = WorkspaceDocument {
                        workspace_version: 1,
                        job_id: task_id.into(),
                        base_spec_revision_id: spec_id,
                        specification: body,
                    };
                    verifier::write_new(&file, serde_yaml_ng::to_string(&doc)?.as_bytes())?;
                }
                for name in ["inputs", "outputs"] {
                    fs::create_dir_all(directory.join(name))?;
                }
                let notes = directory.join("notes.md");
                if !notes.exists() {
                    verifier::write_new(&notes, b"")?;
                }
                let guidance = directory.join("AGENTS.md");
                if !guidance.exists() {
                    verifier::write_new(&guidance,b"# Job workspace\n\nEdit job.yaml specification as a proposal; never change job_id or base_spec_revision_id. Use the app's import then adopt actions to bind a new revision. Notes do not change the adopted contract. Put work products in outputs/. Register verifier packages separately; verification never changes job status. Inputs used in verification are immutable evidence snapshots, not these live files.\n")?;
                }
                self.contract_commit(&request, |_, _| Ok(json!({"directory":directory})))
            }
            "contract_add_evidence" => {
                let role = text(&request, "role")?;
                ensure!(
                    matches!(
                        role,
                        "requirement" | "reference" | "deliverable" | "verification"
                    ),
                    "자료 역할을 확인하세요"
                );
                let path = Path::new(text(&request, "path")?);
                let name = path
                    .file_name()
                    .context("Missing filename")?
                    .to_string_lossy();
                let asset = snapshot(&self.root, path)?;
                self.contract_commit(&request, |db, audit| {
                    let evidence_id = insert_evidence(db, task_id, role, &name, &asset)?;
                    audit.write(
                        db,
                        ("TASK", task_id),
                        "EVIDENCE_CAPTURED",
                        &Value::Null,
                        &json!({"evidence_id":evidence_id,"role":role,"digest":asset["digest"]}),
                    )?;
                    Ok(json!({"evidence_id":evidence_id}))
                })
            }
            "contract_checkpoint_workspace" => {
                let files = checkpoint_files(&self.root, task_id)?;
                self.contract_commit(&request,|db,audit| {
                    let checkpoint = id();
                    db.execute("INSERT INTO workspace_checkpoints VALUES(?1,?2,?3,?4)",params![checkpoint,task_id,now(),files.to_string()])?;
                    audit.write(db,("TASK",task_id),"WORKSPACE_CHECKPOINTED",&Value::Null,&json!({"checkpoint_id":checkpoint}))?;
                    Ok(json!({"checkpoint_id":checkpoint,"files":files.as_array().map_or(0,Vec::len)}))
                })
            }
            "contract_archive_workspace" => {
                ensure!(
                    matches!(
                        task(&*self.db()?, task_id)?.status,
                        Status::Done | Status::Cancelled | Status::Archived
                    ),
                    "완료·취소·보관 업무만 작업 디렉터리를 정리할 수 있습니다"
                );
                let directory = workspace(&self.root, task_id)?;
                ensure!(directory.exists(), "작업 디렉터리가 없습니다");
                let marker = close_marker(&self.root, task_id);
                let staging = close_directory(&self.root, task_id);
                let checkpoint = id();
                verifier::write_new(
                    &marker,
                    &serde_json::to_vec(&json!({"task":task_id,"checkpoint":checkpoint}))?,
                )?;
                let result = (|| {
                    fs::rename(&directory, &staging)?;
                    let files = checkpoint_directory(&self.root, &staging)?;
                    self.contract_commit(&request, |db, audit| {
                        ensure!(
                            matches!(
                                task(db, task_id)?.status,
                                Status::Done | Status::Cancelled | Status::Archived
                            ),
                            "업무가 다시 진행 중입니다"
                        );
                        db.execute(
                            "INSERT INTO workspace_checkpoints VALUES(?1,?2,?3,?4)",
                            params![checkpoint, task_id, now(), files.to_string()],
                        )?;
                        audit.write(
                            db,
                            ("TASK", task_id),
                            "WORKSPACE_ARCHIVED",
                            &Value::Null,
                            &json!({"checkpoint_id":checkpoint}),
                        )?;
                        Ok(json!({"checkpoint_id":checkpoint}))
                    })
                })();
                recover_one(&self.root, &*self.db()?, &marker)?;
                result
            }
            "contract_run_check" => {
                let check_id = text(&request, "check_id")?;
                let expected = text(&request, "expected_spec")?;
                // All input and plugin metadata below are immutable. Heavy hashing happens in the worker.
                self.contract_commit(&request,|db,audit| {
                    let spec_id = bound_spec(db,task_id)?;
                    ensure!(spec_id == expected,"SPEC_CONFLICT: 채택 명세가 변경되었습니다");
                    let spec = specification(spec_body(db,task_id,&spec_id)?)?;
                    let check = spec.acceptance.iter().find(|c| c.id == check_id).context("완료 조건을 찾을 수 없습니다")?;
                    let plugin = check.verifier.as_ref().context("검증기 미구현: 이 조건에 등록된 플러그인을 연결하세요")?;
                    let (digest,directory,manifest):(String,String,String) = db.query_row(
                        "SELECT digest,directory,manifest FROM verifier_plugins WHERE id=?1 AND version=?2",
                        params![plugin.id,plugin.version],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))
                        .context("등록되지 않은 검증기 버전입니다")?;
                    let mut inputs = BTreeMap::new();
                    for (name,evidence_id) in &check.inputs {
                        let (path,digest):(String,String) = db.query_row("SELECT path,digest FROM evidence WHERE id=?1 AND task_id=?2",
                            params![evidence_id,task_id],|r|Ok((r.get(0)?,r.get(1)?))).context("이 업무에 연결된 증거 ID를 사용하세요")?;
                        inputs.insert(name.clone(),Input { evidence_id:evidence_id.clone(),path,sha256:digest });
                    }
                    let run_id = id();
                    let run = Request { protocol_version:1,run_id:run_id.clone(),job_id:task_id.into(),
                        spec_revision_id:spec_id.clone(),check_id:check_id.into(),inputs,params:check.params.clone(),output_dir:"output".into() };
                    verifier::validate_request(&self.root.join(directory),&serde_json::from_str(&manifest)?,&run)?;
                    db.execute("INSERT INTO verification_runs(id,task_id,spec_id,check_id,plugin_id,plugin_version,plugin_digest,state,request,created_at)
                        VALUES(?1,?2,?3,?4,?5,?6,?7,'queued',?8,?9)",
                        params![run_id,task_id,spec_id,check_id,plugin.id,plugin.version,digest,json!(run).to_string(),now()])
                        .context("이미 이 조건의 검증이 대기·실행 중입니다")?;
                    queue(db,"verification",&run_id)?;
                    audit.write(db,("TASK",task_id),"VERIFICATION_QUEUED",&Value::Null,&json!({"run_id":run_id,"spec_id":spec_id,"check_id":check_id}))?;
                    Ok(json!({"run_id":run_id,"queued":true}))
                })
            }
            _ => bail!("Unknown contract command {op}"),
        }
    }

    pub(crate) fn contract_query(&self, name: &str, args: Value) -> Result<Value> {
        let db = self.db()?;
        let limit = args["limit"].as_i64().unwrap_or(30).clamp(1, 100);
        let offset = args["offset"]
            .as_i64()
            .unwrap_or(0)
            .clamp(0, i32::MAX.into());
        match name {
            "contract_plugins" => queries::collect(
                &db,
                "SELECT json_object('id',id,'version',version,'digest',digest,'manifest',json(manifest)) FROM verifier_plugins ORDER BY id,version LIMIT ?1 OFFSET ?2",
                &[&limit, &offset],
                |r| queries::parse(r, 0),
            ),
            "contract_schema" => Ok(json!({
                "specification":serde_json::from_str::<Value>(verifier::SPEC_SCHEMA)?,
                "request":serde_json::from_str::<Value>(verifier::REQUEST_SCHEMA)?,
                "report":serde_json::from_str::<Value>(verifier::REPORT_SCHEMA)?,
                "manifest":serde_json::from_str::<Value>(verifier::MANIFEST_SCHEMA)?
            })),
            "contract_run" => {
                let run_id = text(&args, "id")?;
                let body: String = db.query_row("SELECT json_object('id',id,'request',json(request),'result',json(result),'state',state,
                    'plugin_digest',plugin_digest,'plugin_id',plugin_id,'plugin_version',plugin_version,'started_at',started_at,'finished_at',finished_at)
                    FROM verification_runs WHERE id=?1",[run_id],|r|r.get(0))?;
                Ok(serde_json::from_str(&body)?)
            }
            "contract_detail" => {
                let task_id = text(&args, "id")?;
                let spec_id = bound_spec(&db, task_id)?;
                let current = spec_body(&db, task_id, &spec_id)?;
                let revisions = queries::collect(&db,"SELECT json_object('id',id,'number',number,'created_at',created_at) FROM spec_revisions
                    WHERE task_id=?1 ORDER BY number DESC LIMIT ?2 OFFSET ?3",&[&task_id,&limit,&offset],|r|queries::parse(r,0))?;
                let evidence = queries::collect(&db,"SELECT json_object('id',id,'role',role,'name',name,'digest',digest,'size',size) FROM evidence
                    WHERE task_id=?1 ORDER BY created_at DESC,id LIMIT ?2 OFFSET ?3",&[&task_id,&limit,&offset],|r|queries::parse(r,0))?;
                let runs = queries::collect(&db,"SELECT json_object('id',id,'check_id',check_id,'spec_id',spec_id,'state',state,'created_at',created_at,
                    'verdict',json_extract(result,'$.report.verdict'),'error',json_extract(result,'$.error'),
                    'time',coalesce(finished_at,started_at,created_at),
                    'adopted_spec',json(CASE WHEN spec_id=?2 THEN 'true' ELSE 'false' END)) FROM verification_runs WHERE task_id=?1 ORDER BY rowid DESC LIMIT ?3 OFFSET ?4",
                    &[&task_id,&spec_id,&limit,&offset],|r|queries::parse(r,0))?;
                let mut summary = check_summary(&db, task_id)?;
                let pending_children: i64 = db.query_row("SELECT count(*) FROM tasks WHERE parent_id=?1
                    AND coalesce(json_extract(body,'$.required_child'),1)=1
                    AND status<>'DONE' AND NOT (status='ARCHIVED' AND json_extract(body,'$.archived_from')='DONE')",
                    [task_id],|r|r.get(0))?;
                let checkpoints = queries::collect(&db,"SELECT json_object('id',id,'created_at',created_at,'files',json_array_length(body))
                    FROM workspace_checkpoints WHERE task_id=?1 ORDER BY rowid DESC LIMIT 10",&[&task_id],|r|queries::parse(r,0))?;
                drop(db);
                finish_summary(self, &mut summary)?;
                let directory = workspace(&self.root, task_id)?;
                let workspace = if directory.exists() {
                    match read_workspace(&self.root, task_id) {
                        Ok(doc) => {
                            json!({"directory":directory,"exists":true,"changed":doc.specification != current,
                            "base_spec_revision_id":doc.base_spec_revision_id})
                        }
                        Err(error) => {
                            json!({"directory":directory,"exists":true,"error":error.to_string()})
                        }
                    }
                } else {
                    json!({"directory":directory,"exists":false})
                };
                summary["spec_id"] = Value::String(spec_id);
                summary["specification"] = current;
                summary["revisions"] = revisions;
                summary["evidence"] = evidence;
                summary["runs"] = runs;
                summary["pending_children"] = json!(pending_children);
                summary["workspace"] = workspace;
                summary["checkpoints"] = checkpoints;
                Ok(summary)
            }
            "contract_spec" => spec_body(&db, text(&args, "task")?, text(&args, "id")?),
            _ => bail!("Unknown contract query {name}"),
        }
    }
}

fn checkpoint_files(root: &Path, task_id: &str) -> Result<Value> {
    let directory = workspace(root, task_id)?;
    checkpoint_directory(root, &directory)
}

fn checkpoint_directory(root: &Path, directory: &Path) -> Result<Value> {
    ensure!(directory.is_dir(), "작업 디렉터리가 없습니다");
    let names = verifier::package_files(directory)?;
    let mut files = Vec::new();
    for name in &names {
        let mut asset = snapshot(root, &verifier::relative_file(directory, name)?)?;
        asset["name"] = json!(name);
        files.push(asset);
    }
    ensure!(
        verifier::package_files(directory)? == names,
        "체크포인트 중 작업 파일 목록이 변경되었습니다"
    );
    for file in &files {
        ensure!(
            verifier::hash_file(&verifier::relative_file(directory, text(file, "name")?)?)?
                == text(file, "digest")?,
            "체크포인트 중 작업 파일이 변경되었습니다"
        );
    }
    Ok(json!(files))
}

fn close_marker(root: &Path, task: &str) -> PathBuf {
    root.join("workspaces")
        .join(format!(".closing-{task}.json"))
}
fn close_directory(root: &Path, task: &str) -> PathBuf {
    root.join("workspaces").join(format!(".closing-{task}"))
}

fn recover_one(root: &Path, db: &Connection, marker: &Path) -> Result<()> {
    let value = verifier::read_json(marker)?;
    let task_id = text(&value, "task")?;
    checked_key(task_id)?;
    let checkpoint = text(&value, "checkpoint")?;
    checked_key(checkpoint)?;
    ensure!(
        marker == close_marker(root, task_id),
        "Invalid workspace recovery journal"
    );
    let staging = close_directory(root, task_id);
    let original = workspace(root, task_id)?;
    if staging.exists() {
        ensure!(
            !fs::symlink_metadata(&staging)?.file_type().is_symlink(),
            "Invalid staged workspace"
        );
        let saved: Option<String> = db
            .query_row(
                "SELECT body FROM workspace_checkpoints WHERE id=?1 AND task_id=?2",
                params![checkpoint, task_id],
                |r| r.get(0),
            )
            .optional()?;
        let unchanged = saved
            .map(|body| -> Result<bool> {
                let files: Vec<Value> = serde_json::from_str(&body)?;
                let names = verifier::package_files(&staging)?;
                if names.len() != files.len() {
                    return Ok(false);
                }
                for (name, file) in names.iter().zip(&files) {
                    if name != text(file, "name")?
                        || verifier::hash_file(&verifier::relative_file(&staging, name)?)?
                            != text(file, "digest")?
                    {
                        return Ok(false);
                    }
                }
                Ok(true)
            })
            .transpose()?
            .unwrap_or(false);
        if unchanged {
            fs::remove_dir_all(&staging)?;
        } else {
            ensure!(
                !original.exists(),
                "복구할 작업 폴더가 충돌합니다. .closing 폴더를 보존하고 확인하세요"
            );
            fs::rename(&staging, &original)?;
        }
    }
    fs::remove_file(marker)?;
    Ok(())
}

pub(crate) fn recover_workspaces(root: &Path, db: &Connection) -> Result<()> {
    for entry in fs::read_dir(root.join("workspaces"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".closing-") && name.ends_with(".json") {
            recover_one(root, db, &entry.path())?;
        }
    }
    Ok(())
}

pub(crate) fn checkpoint_completed(store: &Store, task_id: &str) -> Result<()> {
    let _guard = store
        .workspace_io
        .lock()
        .map_err(|_| anyhow::anyhow!("Workspace lock unavailable"))?;
    if !workspace(&store.root, task_id)?.exists() {
        return Ok(());
    }
    let files = checkpoint_files(&store.root, task_id)?;
    let key = id();
    let db = store.db()?;
    if !matches!(task(&db, task_id)?.status, Status::Done | Status::Archived) {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO workspace_checkpoints VALUES(?1,?2,?3,?4)",
        params![key, task_id, now(), files.to_string()],
    )?;
    Audit {
        key: None,
        correlation: &key,
        actor: "SYSTEM",
    }
    .write(
        &tx,
        ("TASK", task_id),
        "WORKSPACE_CHECKPOINTED",
        &Value::Null,
        &json!({"checkpoint_id":key}),
    )?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn run_verification(store: &Store, run_id: &str) -> Result<()> {
    let (mut request, directory, digest) = {
        let db = store.db()?;
        let changed = db.execute("UPDATE verification_runs SET state='running',started_at=?1 WHERE id=?2 AND state='queued'",
            params![now(),run_id])?;
        if changed == 0 {
            return Ok(());
        }
        db.query_row("SELECT r.request,p.directory,r.plugin_digest FROM verification_runs r JOIN verifier_plugins p
            ON p.id=r.plugin_id AND p.version=r.plugin_version WHERE r.id=?1",[run_id],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?)))?
    };
    let mut decoded: Request = serde_json::from_str(&request)?;
    let task_id = decoded.job_id.clone();
    let directory = store.root.join(directory);
    let run_root = store.root.join("cache/verification").join(run_id);
    let mut artifacts = Vec::new();
    let outcome = (|| -> Result<Value> {
        ensure!(
            verifier::package_digest(&directory)? == digest,
            "PLUGIN_CHANGED"
        );
        fs::create_dir(&run_root)?;
        fs::create_dir(run_root.join("inputs"))?;
        fs::create_dir(run_root.join("outputs"))?;
        decoded.output_dir = run_root.join("outputs").to_string_lossy().into_owned();
        for (name, input) in &mut decoded.inputs {
            let original = verifier::relative_file(&store.root, &input.path)?;
            let destination = run_root.join("inputs").join(name);
            fs::copy(&original, &destination)?;
            ensure!(
                verifier::hash_file(&destination)? == input.sha256,
                "EVIDENCE_CHANGED"
            );
            input.path = destination.to_string_lossy().into_owned();
        }
        let execution = verifier::execute(&directory, &decoded, || {
            store
                .db()
                .and_then(|db| {
                    Ok(db.query_row(
                        "SELECT cancel_requested FROM verification_runs WHERE id=?1",
                        [run_id],
                        |r| r.get::<_, bool>(0),
                    )?)
                })
                .unwrap_or(true)
        })?;
        ensure!(
            verifier::package_digest(&directory)? == digest,
            "PLUGIN_CHANGED"
        );
        let mut result = json!(execution);
        if let Some(report) = &execution.report {
            let mut total = 0;
            for item in report["artifacts"]
                .as_array()
                .context("Missing artifacts")?
            {
                let source =
                    verifier::relative_file(Path::new(&decoded.output_dir), text(item, "path")?)?;
                total += fs::metadata(&source)?.len();
                ensure!(total <= 64 * 1024 * 1024, "ARTIFACT_LIMIT");
                let asset = snapshot(&store.root, &source)?;
                artifacts.push((text(item, "title")?.to_owned(), asset));
            }
        }
        // Keep the portable request in SQLite, never transient absolute sandbox paths.
        result["stderr"] = json!(execution.stderr.chars().take(65536).collect::<String>());
        Ok(result)
    })();
    let _ = fs::remove_dir_all(&run_root);
    let mut result = outcome.unwrap_or_else(|error| json!({"error":error.to_string()}));
    let mut db = store.db()?;
    let tx = db.transaction()?;
    let cancelled: bool = tx.query_row(
        "SELECT cancel_requested FROM verification_runs WHERE id=?1",
        [run_id],
        |r| r.get(0),
    )?;
    let state = if cancelled || result["error"] == "CANCELLED" {
        result = json!({"error":"CANCELLED"});
        "cancelled"
    } else if result["error"].is_string() {
        "errored"
    } else {
        "finished"
    };
    if state == "finished" {
        let mut refs = Vec::new();
        for (name, asset) in artifacts {
            refs.push(insert_evidence(
                &tx,
                &task_id,
                "verification",
                &name,
                &asset,
            )?);
        }
        result["artifact_evidence_ids"] = json!(refs);
    }
    tx.execute("UPDATE verification_runs SET state=?1,result=?2,finished_at=?3 WHERE id=?4 AND state='running'",
        params![state,result.to_string(),now(),run_id])?;
    Audit { key:None,correlation:run_id,actor:"SYSTEM" }.write(&tx,("TASK",&task_id),"VERIFICATION_FINISHED",&Value::Null,
        &json!({"run_id":run_id,"spec_id":decoded.spec_revision_id,"state":state,"verdict":result["report"]["verdict"]}))?;
    tx.commit()?;
    request.clear();
    if state == "errored" {
        bail!("{}", result["error"]);
    }
    Ok(())
}
