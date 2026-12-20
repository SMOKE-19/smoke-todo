use super::*;
use crate::{
    Audit, commands, contracts,
    model::{DocumentMode, Resource},
    queries,
};
use serde_json::{Value, json};

pub(super) fn update_latest(db: &Connection, doc: &str) -> Result<()> {
    db.execute(
        "UPDATE resources SET body=json_set(body,
        '$.source_key', d.document_id,'$.document_id',d.document_id,'$.mode','latest',
        '$.revision_id',r.revision_id,'$.content_hash',r.content_hash,'$.path',d.path,
        '$.link_state',CASE WHEN d.live THEN 'live' ELSE 'broken' END,
        '$.title',CASE WHEN d.live THEN '최신본 · ' ELSE '연결 끊김 · ' END || d.path)
        FROM documents d LEFT JOIN document_revisions r USING(revision_id)
        WHERE source_type='NOTE' AND source_key=d.document_id AND d.document_id=?1",
        [doc],
    )?;
    Ok(())
}

// Every way of attaching a pinned resource to a task (including merge and
// re-link) must carry the same immutable provenance, once per task/revision.
pub(crate) fn pin_if_needed(db: &Connection, task: &str, resource: &str) -> Result<()> {
    let eid = id();
    let count = db.execute("INSERT INTO evidence
        SELECT ?1,?2,'deliverable',r.body->>'title','assets/evidence/'||v.content_hash,v.content_hash,v.byte_size,?3
        FROM resources r JOIN document_revisions v ON v.revision_id=r.source_key
        WHERE r.id=?4 AND r.source_type='NOTE' AND NOT EXISTS(
            SELECT 1 FROM document_evidence p JOIN evidence e ON e.id=p.evidence_id
            WHERE p.revision_id=v.revision_id AND e.task_id=?2)", params![eid,task,now(),resource])?;
    if count != 0 {
        db.execute("INSERT INTO document_evidence SELECT ?1,source_key,body->>'path' FROM resources WHERE id=?2",
            params![eid,resource])?;
    }
    Ok(())
}

impl Store {
    pub(crate) fn prepare_link(
        &self,
        path: &str,
        mode: &DocumentMode,
        expected: Option<&str>,
    ) -> Result<String> {
        let (doc, _, body) = self.tracked(path)?;
        ensure!(expected.is_none_or(|rev| rev == doc.revision), CONFLICT);
        if *mode == DocumentMode::Pinned {
            ensure!(expected.is_some(), "고정할 저장본을 다시 불러오세요.");
            // Snapshot the exact bytes already read through the anchored file
            // handle. A later path swap must not change what gets pinned.
            let staged = Staged::write(&self.root().join("cache/staging"), &body)?;
            let asset = contracts::snapshot(self.root(), &staged.0)?;
            ensure!(asset["digest"] == digest(&body), CONFLICT);
            Ok(doc.revision)
        } else {
            Ok(doc.id)
        }
    }

    pub(crate) fn note_links(&self, path: &str, include_text: bool) -> Result<Value> {
        let _guard = self.notes_lock()?;
        let (doc, _, body) = self.tracked(path)?;
        let db = self.db()?;
        let tasks = queries::collect(&db,"SELECT json_object('id',t.id,'title',t.body->>'title',
            'mode',r.body->>'mode','resource_id',r.id,'revision_id',r.body->>'revision_id')
            FROM resources r JOIN context_links c ON c.resource_id=r.id JOIN tasks t ON t.id=c.task_id
            WHERE r.source_type='NOTE' AND (r.source_key=?1 OR r.source_key IN
            (SELECT revision_id FROM document_revisions WHERE document_id=?1)) ORDER BY c.linked_at DESC,t.id,r.id",
            &[&doc.id], |r| queries::parse(r,0))?;
        let resources = queries::collect(&db,"SELECT json_object('id',r.id,'title',r.body->>'title',
            'source_type',r.source_type,'resource_type',r.body->>'resource_type')
            FROM document_attachments a JOIN resources r ON r.id=a.resource_id WHERE a.document_id=?1 ORDER BY a.rowid DESC",
            &[&doc.id], |r| queries::parse(r,0))?;
        let hash: String = db.query_row(
            "SELECT content_hash FROM document_revisions WHERE revision_id=?1",
            [&doc.revision],
            |r| r.get(0),
        )?;
        let mut result =
            json!({"document_id":doc.id,"revision_id":doc.revision,"content_hash":hash});
        result["tasks"] = tasks;
        result["resources"] = resources;
        if include_text {
            result["text"] = Value::String(body);
        }
        Ok(result)
    }

    pub(crate) fn linked_documents(
        &self,
        name: &str,
        target: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Value> {
        let _guard = self.notes_lock()?;
        let db = self.db()?;
        let select = match name {
            "resource_notes" => "SELECT document_id FROM document_attachments WHERE resource_id=?1",
            "resource" => {
                "SELECT source_key FROM resources WHERE id=?1 AND source_type='NOTE' AND body->>'mode'='latest'"
            }
            _ => {
                "SELECT source_key FROM resources r JOIN context_links c ON c.resource_id=r.id
                WHERE c.task_id=?1 AND source_type='NOTE' AND body->>'mode'='latest'"
            }
        };
        let mut stmt = db.prepare_cached(select)?;
        for id in stmt.query_map([target], |r| r.get::<_, String>(0))? {
            refresh(&db, self.root(), &id?)?;
        }
        match name {
            "resource_notes" => queries::collect(&db,"SELECT json_object('path',d.path,'document_id',d.document_id,
                'link_state',CASE WHEN d.live THEN 'live' ELSE 'broken' END,'revision_id',d.revision_id)
                FROM document_attachments a JOIN documents d USING(document_id) WHERE resource_id=?1 ORDER BY path",
                &[&target], |r| queries::parse(r,0)),
            "resource" => {
                let mut result = resource_value(&db,target)?;
                if result["source_type"]=="NOTE" && result["mode"]=="pinned" {
                    let hash = result["content_hash"].as_str().context("고정본 해시가 없습니다.")?;
                    ensure!(hash.len()==64 && hash.bytes().all(|b| b.is_ascii_hexdigit()), "잘못된 고정본 해시입니다.");
                    let body = in_directory(self.root(), "assets/evidence", false, |dir| {
                        Ok(read_text(&dir.join(hash))?)
                    })?.context("고정본을 찾을 수 없습니다.")?;
                    ensure!(digest(&body)==hash,"문서 고정본이 손상되었습니다.");
                    result["description"] = Value::String(body);
                }
                Ok(result)
            }
            _ => queries::collect(&db, "SELECT r.body FROM context_links c JOIN resources r ON r.id=c.resource_id WHERE c.task_id=?1
                ORDER BY c.linked_at DESC,r.id LIMIT ?2 OFFSET ?3", &[&target,&limit,&offset], |r| queries::parse(r,0)),
        }
    }
}

fn resource_value(db: &Connection, id: &str) -> Result<Value> {
    let body: String =
        db.query_row("SELECT body FROM resources WHERE id=?1", [id], |r| r.get(0))?;
    Ok(serde_json::from_str(&body)?)
}

pub(crate) fn link_document(
    db: &Connection,
    audit: &Audit<'_>,
    key: &str,
    task: Option<&str>,
    resource: Option<&str>,
    remove: bool,
) -> Result<Value> {
    match (task, resource) {
        (Some(task), None) => {
            if remove {
                let rid: String = db.query_row(
                    "SELECT id FROM resources WHERE source_type='NOTE' AND source_key=?1",
                    [key],
                    |r| r.get(0),
                )?;
                return commands::link(db, audit, task, &rid, false);
            }
            let (doc,revision,hash,path): (String,String,String,String) = db.query_row(
                "SELECT d.document_id,d.revision_id,r.content_hash,d.path FROM documents d JOIN document_revisions r USING(revision_id)
                 WHERE d.live=1 AND (d.document_id=?1 OR d.revision_id=?1)", [key], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            let pinned = key == revision;
            let title = if pinned {
                format!("증거 고정본 · {path} · {}", &revision[..8])
            } else {
                format!("최신본 · {path}")
            };
            let resource = Resource {
                id: id(),
                resource_type: "DOCUMENT".into(),
                source_type: "NOTE".into(),
                title,
                source_key: key.into(),
                local_path: None,
                content_hash: Some(hash),
                created_at: now(),
                captured_at: pinned.then(now),
                description: String::new(),
                indexing_status: "LOCAL".into(),
            };
            let value = commands::save_resource(db, audit, resource, None)?;
            let rid = value["id"].as_str().context("Missing resource ID")?;
            if pinned {
                db.execute("UPDATE resources SET body=json_set(body,'$.mode','pinned','$.document_id',?1,
                    '$.revision_id',?2,'$.path',?3,'$.link_state','pinned') WHERE id=?4 AND body->>'mode' IS NULL",
                    params![doc,revision,path,rid])?;
            } else {
                update_latest(db, &doc)?;
            }
            commands::link(db, audit, task, rid, true)?;
            resource_value(db, rid)
        }
        (None, Some(resource)) => {
            let count = if remove {
                db.execute(
                    "DELETE FROM document_attachments WHERE document_id=?1 AND resource_id=?2",
                    params![key, resource],
                )?
            } else {
                let valid: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM resources WHERE id=?1 AND source_type IN ('CAPTURE','EXCEL'))", [resource], |r| r.get(0))?;
                ensure!(valid, "캡처 또는 Excel 자료를 선택하세요.");
                db.execute(
                    "INSERT OR IGNORE INTO document_attachments VALUES(?1,?2)",
                    params![key, resource],
                )?
            };
            let value = json!({"document_id":key,"resource":resource,"mode":"latest"});
            if count > 0 {
                let (kind, before, after) = if remove {
                    ("NOTE_DETACHED", &value, &Value::Null)
                } else {
                    ("NOTE_ATTACHED", &Value::Null, &value)
                };
                audit.write(db, ("RESOURCE", resource), kind, before, after)?;
            }
            Ok(value)
        }
        _ => bail!("연결할 업무나 자료 하나를 선택하세요."),
    }
}
