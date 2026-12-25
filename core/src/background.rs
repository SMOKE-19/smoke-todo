use super::*;
use crate::model::{id, now};
use anyhow::{Context, bail};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::Instant,
};

mod vault;
use vault::{Vault, read_document_once};

// Only foreground clones own this handle. A restart must not race the previous
// worker closing its WAL connection or recovering a verifier it is still running.
pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    wake: SyncSender<()>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(handle) = self.handle.take()
            && handle.thread().id() != std::thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

pub(crate) fn start(
    store: &Store,
    rx: Receiver<()>,
    observer: impl Fn(i64, i64) + Send + 'static,
) -> Result<Worker> {
    let store = store.clone();
    let wake = store.wake.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = stop.clone();
    let mut vault = Vault::default();
    let handle = std::thread::Builder::new()
        .name("work-console-worker".into())
        .stack_size(1024 * 1024)
        .spawn(move || {
            let mut previous_status = None;
            while !stopping.load(Ordering::Acquire) {
                vault.poll(&store);
                if let Ok(counts) = job_counts(&store)
                    && previous_status != Some(counts)
                {
                    previous_status = Some(counts);
                    observer(counts.0, counts.1);
                }
                if stopping.load(Ordering::Acquire) {
                    break;
                }
                if run_one(&store, &mut vault).unwrap_or(false) {
                    continue;
                }
                let _ = rx.recv_timeout(vault.timeout());
            }
        })?;
    Ok(Worker {
        stop,
        wake,
        handle: Some(handle),
    })
}

fn job_counts(store: &Store) -> Result<(i64, i64)> {
    let db = store.db()?;
    let count = |state| {
        db.query_row("SELECT count(*) FROM jobs WHERE state=?1", [state], |row| {
            row.get::<_, i64>(0)
        })
    };
    Ok((count("queued")? + count("running")?, count("failed")?))
}

fn run_one(store: &Store, vault: &mut Vault) -> Result<bool> {
    let (job, kind, target) = {
        let mut db = store.db()?;
        let tx = db.transaction()?;
        let next: Option<(String, String, String)> = tx.query_row(
            "SELECT id,kind,target FROM jobs WHERE state='queued' ORDER BY updated_at,id LIMIT 1", [],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
        ).optional()?;
        let Some((job, kind, target)) = next else {
            return Ok(false);
        };
        tx.execute(
            "UPDATE jobs SET state='running',updated_at=?1 WHERE id=?2",
            params![now(), job],
        )?;
        tx.commit()?;
        (job, kind, target)
    };
    let result = match kind.as_str() {
        "vault" => vault.refresh(store),
        "context" => refresh_context(store, &job, &target),
        "verification" => crate::contracts::run_verification(store, &target),
        "checkpoint" => crate::contracts::checkpoint_completed(store, &target),
        _ => Err(anyhow::anyhow!("Unknown job kind")),
    };
    let error = result
        .err()
        .map(|err| err.to_string().chars().take(500).collect::<String>());
    store.db()?.execute("UPDATE jobs SET state=CASE WHEN rerun=1 THEN 'queued' WHEN ?1 IS NULL THEN 'done' ELSE 'failed' END,
        rerun=0,updated_at=?2,error=?1 WHERE id=?3", params![error,now(),job])?;
    Ok(true)
}

// The interactive reader owns no database lock. A save may briefly remove the
// original name or deny sharing; never sleep in a context signature transaction.
pub(crate) fn read_document(settings: &Settings, path: &str) -> Result<String> {
    let mut result = read_document_once(settings, path);
    for delay in [10, 40] {
        if !result.as_ref().is_err_and(vault::transient) {
            break;
        }
        std::thread::sleep(Duration::from_millis(delay));
        result = read_document_once(settings, path);
    }
    result
}

pub(crate) fn context_signature(db: &Connection, target: &str) -> Result<String> {
    use sha2::{Digest, Sha256};
    let settings = read_settings(db)?;
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&json!([
        settings.vault,
        settings.opencode.context_profile()
    ]))?);
    let mut statement = db.prepare(
        "SELECT r.body,c.linked_at FROM context_links c JOIN resources r ON r.id=c.resource_id
         WHERE c.task_id=?1 ORDER BY r.id",
    )?;
    let mut rows = statement.query([target])?;
    while let Some(row) = rows.next()? {
        let body: String = row.get(0)?;
        let linked_at: String = row.get(1)?;
        hash.update(serde_json::to_vec(&json!([body, linked_at]))?);
        let resource: model::Resource = serde_json::from_str(&body)?;
        if resource.source_type == "VAULT" {
            let content = resource
                .source_key
                .split_once('\n')
                .filter(|(root, _)| *root == settings.vault)
                .map(|(_, relative)| read_document_once(&settings, relative).ok());
            hash.update(serde_json::to_vec(&content)?);
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn refresh_context(store: &Store, job: &str, target: &str) -> Result<()> {
    let (settings, source, resources, signature) = {
        let db = store.db()?;
        let settings = read_settings(&db)?;
        settings.opencode.context_model()?;
        let source = task(&db, target)?;
        let resources = queries::collect(&db, "SELECT json_object('id',r.id,'source',r.source_type,'source_key',r.source_key,
            'title',json_extract(body,'$.title'),'excerpt',substr(json_extract(body,'$.description'),1,1500))
            FROM context_links c JOIN resources r ON r.id=c.resource_id WHERE task_id=?1 ORDER BY linked_at DESC,r.id LIMIT 12",
            &[&target], |r| queries::parse(r,0))?;
        let signature = context_signature(&db, target)?;
        (settings, source, resources, signature)
    };
    let mut material = resources.clone();
    if let Some(rows) = material.as_array_mut() {
        for row in rows {
            if row["source"] == "VAULT"
                && let Some((root, relative)) =
                    row["source_key"].as_str().and_then(|s| s.split_once('\n'))
                && root == settings.vault
                && let Ok(text) = read_document(&settings, relative)
            {
                row["excerpt"] = json!(text.chars().take(1500).collect::<String>());
            }
            if let Some(fields) = row.as_object_mut() {
                fields.remove("source_key");
            }
        }
    }
    let output = opencode::summarize(
        store.root(),
        &settings,
        &json!({
            "title": source.title, "objective": source.objective.chars().take(2200).collect::<String>(),
            "description": source.description.chars().take(2200).collect::<String>(), "status": source.status,
            "next_action": source.next_action, "scheduled_at": source.scheduled_at, "due_at": source.due_at,
            "resources": material,
        }),
    )?;
    let summary = output["summary"]
        .as_str()
        .context("OpenCode 응답에 요약이 없습니다.")?
        .chars()
        .take(6000)
        .collect::<String>();
    ensure!(!summary.trim().is_empty(), "OpenCode 요약이 비어 있습니다.");
    let correlation = id();
    let audit = Audit {
        key: None,
        correlation: &correlation,
        actor: "SYSTEM",
    };
    let mut db = store.db()?;
    let tx = db.transaction()?;
    let active = read_settings(&tx)?;
    if active.opencode.context_profile() != settings.opencode.context_profile() {
        bail!("컨텍스트 갱신 중 OpenCode 설정이 변경되었습니다.");
    }
    let rerun: bool = tx.query_row("SELECT rerun FROM jobs WHERE id=?1", [job], |r| r.get(0))?;
    if rerun {
        return Ok(());
    }
    let current = task(&tx, target)?;
    if current.revision != source.revision || context_signature(&tx, target)? != signature {
        queue(&tx, "context", target)?;
        tx.commit()?;
        return Ok(());
    }
    let snapshot = id();
    let created = now();
    let body = json!({
        "id": snapshot, "task_id": target, "revision": source.revision, "created_at": created,
        "summary": summary, "sources": resources.as_array().map(|items| items.iter().map(|r| &r["id"]).collect::<Vec<_>>()).unwrap_or_default(),
        "model": settings.opencode.context_model()?, "context_signature": signature,
    });
    tx.execute(
        "INSERT INTO context_snapshots VALUES(?1,?2,?3,?4,?5)",
        params![snapshot, target, source.revision, created, body.to_string()],
    )?;
    tx.execute(
        "UPDATE proposals SET state='SUPERSEDED' WHERE task_id=?1 AND state='PENDING'",
        [target],
    )?;
    if let Some(proposals) = output["proposals"].as_array() {
        for proposal in proposals.iter().take(5) {
            let Some(value) = proposal["value"].as_str() else {
                continue;
            };
            let kind = match proposal["kind"].as_str() {
                Some("next_action")
                    if !value.trim().is_empty()
                        && value.len() <= 4096
                        && source.next_action.as_deref() != Some(value) =>
                {
                    "next_action"
                }
                Some("status")
                    if serde_json::from_value::<Status>(json!(value))
                        .is_ok_and(|status| source.status.allows(status)) =>
                {
                    "status"
                }
                _ => continue,
            };
            tx.execute(
                "INSERT INTO proposals VALUES(?1,?2,?3,'PENDING',?4)",
                params![
                    id(),
                    target,
                    source.revision,
                    json!({ "kind":kind,"value":value,"snapshot_id":snapshot,
                        "context_signature":signature })
                    .to_string()
                ],
            )?;
        }
    }
    audit.write(
        &tx,
        ("TASK", target),
        "CONTEXT_REFRESHED",
        &Value::Null,
        &json!({ "id":snapshot,"revision":source.revision,"sources":body["sources"] }),
    )?;
    tx.commit()?;
    Ok(())
}
