use super::*;
use crate::commands::status_name;
use anyhow::{Context, bail};
use rusqlite::{Row, ToSql};

pub(crate) fn collect(
    db: &Connection,
    sql: &str,
    args: &[&dyn ToSql],
    convert: impl FnMut(&Row<'_>) -> Result<Value>,
) -> Result<Value> {
    let mut statement = db.prepare_cached(sql)?;
    let mut rows = statement.query(args)?;
    let mut result = Vec::new();
    let mut convert = convert;
    while let Some(row) = rows.next()? {
        result.push(convert(row)?);
    }
    Ok(Value::Array(result))
}

pub(crate) fn parse(row: &Row<'_>, col: usize) -> Result<Value> {
    Ok(serde_json::from_str(&row.get::<_, String>(col)?)?)
}

fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key].as_str().with_context(|| format!("Missing {key}"))
}

impl Store {
    pub fn query(&self, name: &str, args: Value) -> Result<Value> {
        if name.starts_with("excel_") {
            return self.excel_query(name, args);
        }
        if name.starts_with("contract_") {
            return self.contract_query(name, args);
        }
        if name == "assistant_models" {
            return crate::opencode::models(
                &self.root,
                serde_json::from_value(args["configuration"].clone())?,
            );
        }
        if matches!(name, "rag" | "rag_document") {
            let _running = self
                .rag
                .try_lock()
                .map_err(|_| anyhow::anyhow!("외부 RAG 검색이 진행 중입니다"))?;
            let settings = self.settings()?;
            return if name == "rag" {
                opencode::search_rag(&self.root, &settings, text(&args, "q")?)
            } else {
                opencode::rag_document(&self.root, &settings, text(&args, "id")?)
            };
        }
        if name == "document" {
            let settings = self.settings()?;
            return Ok(
                json!({ "text": background::read_document(&settings, text(&args, "path")?)? }),
            );
        }
        let limit = args["limit"].as_i64().unwrap_or(50).clamp(1, 200);
        let offset = args["offset"]
            .as_i64()
            .unwrap_or(0)
            .clamp(0, i32::MAX.into());
        let q = args["q"].as_str().unwrap_or("");
        if name == "search" && !q.trim().is_empty() {
            let notes = self.notes(q)?;
            let skipped = notes.len() as i64;
            let mut hits: Vec<_> = notes
                .into_iter()
                .skip(offset as usize)
                .take(limit as usize)
                .map(|path| json!({"source":"NOTE","id":path,"title":path}))
                .collect();
            let remaining = limit - hits.len() as i64;
            if remaining > 0
                && let Value::Array(mut rest) =
                    search(&*self.db()?, q, false, remaining, (offset - skipped).max(0))?
            {
                hits.append(&mut rest);
            }
            return Ok(Value::Array(hits));
        }
        let guard = self.db()?;
        let db = &*guard;
        match name {
            "note_links" => {
                let path = text(&args,"path")?;
                Ok(json!({
                    "tasks":collect(db,"SELECT json_object('id',t.id,'title',t.body->>'title')
                        FROM resources r JOIN context_links c ON c.resource_id=r.id JOIN tasks t ON t.id=c.task_id
                        WHERE r.source_type='NOTE' AND r.source_key=?1 ORDER BY c.linked_at DESC,t.id",
                        &[&path], |r| parse(r,0))?,
                    "resources":collect(db,"SELECT json_object('id',r.id,'title',r.body->>'title',
                        'source_type',r.source_type,'resource_type',r.body->>'resource_type')
                        FROM note_attachments a JOIN resources r ON r.id=a.resource_id WHERE a.path=?1 ORDER BY a.rowid DESC",
                        &[&path], |r| parse(r,0))?
                }))
            }
            "resource_notes" => collect(db,"SELECT path FROM note_attachments WHERE resource_id=?1 ORDER BY path",
                &[&text(&args,"id")?],|r| Ok(Value::String(r.get(0)?))),
            "note_targets" => collect(db,"SELECT json_object('kind','task','id',id,'title',body->>'title') AS item,
                    body->>'updated_at' AS stamp FROM tasks WHERE status<>'ARCHIVED' AND (instr(lower(body->>'title'),lower(?1)) OR id=?1)
                UNION ALL SELECT json_object('kind',source_type,'id',id,'title',body->>'title'),body->>'created_at'
                    FROM resources WHERE source_type IN ('CAPTURE','EXCEL') AND (instr(lower(body->>'title'),lower(?1)) OR id=?1)
                ORDER BY stamp DESC,item LIMIT ?2 OFFSET ?3", &[&q,&limit,&offset], |r| parse(r,0)),
            "task_children" => collect(db, "SELECT json_object('id',t.id,'title',json_extract(t.body,'$.title'),
                'status',t.status,'parent_id',t.parent_id,'lifecycle',coalesce(json_extract(t.body,'$.lifecycle'),'finite'),
                'children',(SELECT count(*) FROM tasks c WHERE c.parent_id=t.id AND c.status<>'ARCHIVED'))
                FROM tasks t WHERE t.parent_id IS ?1 AND t.status<>'ARCHIVED'
                ORDER BY t.board_order,t.id LIMIT ?2 OFFSET ?3",
                &[&args["parent"].as_str(),&limit,&offset], |r| parse(r,0)),
            "task" => Ok(json!(task(db, text(&args, "id")?)?)),
            "task_choices" => collect(db, "SELECT json_object('id',id,'title',json_extract(body,'$.title'))
                FROM tasks WHERE instr(title_key,?1)>0 OR ?1='' OR id=?1
                ORDER BY json_extract(body,'$.updated_at') DESC,id LIMIT ?2 OFFSET ?3",
                &[&model::title_key(args["q"].as_str().unwrap_or("")),&limit,&offset], |r| parse(r,0)),
            "resource" => {
                let body: String = db.query_row("SELECT body FROM resources WHERE id=?1", [text(&args,"id")?], |r| r.get(0))?;
                Ok(serde_json::from_str(&body)?)
            }
            "check_summary" => contracts::check_summary(db,text(&args,"id")?),
            "task_picker" => collect(db, "SELECT json_object('id',id,'title',body->>'title') FROM tasks
                WHERE instr(lower(body->>'title'),lower(?1)) OR id=?1 ORDER BY rowid DESC LIMIT ?2 OFFSET ?3",
                &[&text(&args,"q")?,&limit,&offset], |r|parse(r,0)),
            "board" => {
                let status: Status = serde_json::from_value(args["status"].clone())?;
                let status = status_name(status);
                let project = args["project"].as_str();
                let priority = args["priority"].as_str();
                let day = args["day"].as_str();
                let start = args["day_start"].as_str();
                let end = args["day_end"].as_str();
                collect(db, "SELECT json_object('id',id,'title',json_extract(body,'$.title'),'project_id',project_id,
                    'status',status,'priority',priority,'revision',json_extract(body,'$.revision'),
                    'scheduled_at',scheduled_at,'due_at',due_at,'board_order',board_order,
                    'archived_from',body->>'archived_from','lifecycle',body->>'lifecycle','objective',body->>'objective',
                    'children',(SELECT count(*) FROM tasks c WHERE c.parent_id=tasks.id),
                    'completed',(SELECT count(*) FROM tasks c WHERE c.parent_id=tasks.id AND
                        (c.status='DONE' OR (c.status='ARCHIVED' AND c.body->>'archived_from'='DONE'))),
                    'resources',(SELECT count(*) FROM context_links WHERE task_id=tasks.id),
                    'new_context',EXISTS(SELECT 1 FROM context_links WHERE task_id=tasks.id AND linked_at>strftime('%Y-%m-%dT%H:%M:%fZ','now','-1 day')))
                    FROM tasks WHERE status=?1 AND (?2 IS NULL OR project_id=?2) AND (?3 IS NULL OR priority=?3)
                    AND (?4 IS NULL OR scheduled_at=?4 OR due_at=?4 OR (scheduled_at>=?5 AND scheduled_at<?6 AND length(scheduled_at)>10)
                        OR (due_at>=?5 AND due_at<?6 AND length(due_at)>10))
                    ORDER BY board_order,id LIMIT ?7 OFFSET ?8", &[&status,&project,&priority,&day,&start,&end,&limit,&offset], |r| {
                        let mut row = parse(r,0)?;
                        if args["checks"] == true {
                            row["summary"] = contracts::check_summary(db,text(&row,"id")?)?;
                        }
                        Ok(row)
                    })
            }
            "projects" => collect(db, "SELECT json_object('id',id,'title',title,'color',color) FROM projects ORDER BY title,id LIMIT ?1 OFFSET ?2",
                &[&limit,&offset], |r| parse(r,0)),
            "today" | "calendar" | "unscheduled" => {
                let start = args["start"].as_str().unwrap_or("");
                let end = args["end"].as_str().unwrap_or("");
                let first_day = args["first_day"].as_str().unwrap_or("");
                let last_day = args["last_day"].as_str().unwrap_or("");
                let state = args["state"].as_str().unwrap_or("");
                collect(db, "SELECT json_object('id',id,'title',json_extract(body,'$.title'),'status',status,'project_id',project_id,
                    'revision',json_extract(body,'$.revision'),'scheduled_at',scheduled_at,'due_at',due_at,
                    'recent',EXISTS(SELECT 1 FROM context_links WHERE task_id=tasks.id AND linked_at>strftime('%Y-%m-%dT%H:%M:%fZ','now','-1 day')),
                    'pending',EXISTS(SELECT 1 FROM proposals WHERE task_id=tasks.id AND state='PENDING'))
                    FROM tasks WHERE status NOT IN ('ARCHIVED','CANCELLED')
                    AND (?1='' OR (status='DONE')=(?1='done'))
                    AND (CASE ?2 WHEN 'unscheduled' THEN scheduled_at IS NULL
                    WHEN 'calendar' THEN (length(scheduled_at)=10 AND scheduled_at>=?5 AND scheduled_at<?6)
                        OR (length(due_at)=10 AND due_at>=?5 AND due_at<?6)
                        OR (length(scheduled_at)>10 AND scheduled_at>=?3 AND scheduled_at<?4)
                        OR (length(due_at)>10 AND due_at>=?3 AND due_at<?4)
                     ELSE (status<>'DONE' AND ((length(due_at)=10 AND due_at<?5) OR (length(due_at)>10 AND due_at<?3)))
                         OR (status<>'DONE' AND (due_at=?5 OR (length(due_at)>10 AND due_at>=?3 AND due_at<?4)))
                        OR scheduled_at=?5 OR (length(scheduled_at)>10 AND scheduled_at>=?3 AND scheduled_at<?4)
                        OR status IN ('IN_PROGRESS','WAITING')
                        OR EXISTS(SELECT 1 FROM context_links WHERE task_id=tasks.id AND linked_at>strftime('%Y-%m-%dT%H:%M:%fZ','now','-1 day'))
                        OR EXISTS(SELECT 1 FROM proposals WHERE task_id=tasks.id AND state='PENDING') END)
                    ORDER BY coalesce(scheduled_at,due_at,''),id LIMIT ?7 OFFSET ?8",
                    &[&state,&name,&start,&end,&first_day,&last_day,&limit,&offset], |r| parse(r,0))
            }
            "timeline" => collect(db, "SELECT event_id,entity_type,entity_id,event_type,actor_type,actor_id,occurred_at,previous_revision,new_revision,
                    before_payload,after_payload,correlation_id,idempotency_key FROM events WHERE entity_type='TASK' AND entity_id=?1 ORDER BY seq DESC LIMIT ?2 OFFSET ?3",
                &[&text(&args,"id")?,&limit,&offset], |r| Ok(json!({
                    "event_id":r.get::<_,String>(0)?, "entity_type":r.get::<_,String>(1)?,"entity_id":r.get::<_,String>(2)?,
                    "event_type":r.get::<_,String>(3)?, "actor_type":r.get::<_,String>(4)?,"actor_id":r.get::<_,String>(5)?,
                    "occurred_at":r.get::<_,String>(6)?, "previous_revision":r.get::<_,Option<i64>>(7)?,"new_revision":r.get::<_,Option<i64>>(8)?,
                    "before_payload":parse(r,9)?, "after_payload":parse(r,10)?, "correlation_id":r.get::<_,String>(11)?,
                    "idempotency_key":r.get::<_,Option<String>>(12)?,
                }))),
            "relations" => collect(db, "SELECT json_object('from',from_id,'to',to_id,'kind',kind,'from_title',json_extract(a.body,'$.title'),'to_title',json_extract(b.body,'$.title'))
                FROM (SELECT from_id,to_id,kind FROM relations WHERE from_id=?1 OR to_id=?1
                UNION ALL SELECT id,parent_id,'PARENT' FROM tasks WHERE parent_id IS NOT NULL AND (id=?1 OR parent_id=?1)) x
                JOIN tasks a ON a.id=x.from_id JOIN tasks b ON b.id=x.to_id ORDER BY from_id,to_id,kind LIMIT ?2 OFFSET ?3",
                &[&text(&args,"id")?,&limit,&offset], |r| parse(r,0)),
            "graph" => Ok(json!({
                "nodes": collect(db, "SELECT json_object('id',id,'title',json_extract(body,'$.title')) FROM tasks ORDER BY id LIMIT ?1 OFFSET ?2", &[&limit,&offset], |r| parse(r,0))?,
                "edges": collect(db, "WITH visible AS (SELECT id FROM tasks ORDER BY id LIMIT ?1 OFFSET ?2)
                    SELECT json_object('from',from_id,'to',to_id,'kind',kind) FROM (
                        SELECT from_id,to_id,kind FROM relations
                        UNION ALL SELECT id,parent_id,'PARENT' FROM tasks WHERE parent_id IS NOT NULL)
                    WHERE from_id IN visible AND to_id IN visible ORDER BY from_id,to_id,kind LIMIT 1000",
                    &[&limit,&offset], |r| parse(r,0))?
            })),
            "resources" => collect(db, "SELECT r.body FROM context_links c JOIN resources r ON r.id=c.resource_id WHERE c.task_id=?1
                ORDER BY c.linked_at DESC,r.id LIMIT ?2 OFFSET ?3", &[&text(&args,"id")?,&limit,&offset], |r| parse(r,0)),
            "captures" => collect(db, "SELECT body FROM resources r WHERE source_type='CAPTURE'
                AND (NOT ?1 OR NOT EXISTS(SELECT 1 FROM context_links c WHERE c.resource_id=r.id))
                ORDER BY rowid DESC LIMIT ?2 OFFSET ?3", &[&args["inbox"].as_bool().unwrap_or(false),&limit,&offset], |r| parse(r,0)),
            "context" => {
                let id = text(&args, "id")?;
                let mut snapshot = db.query_row("SELECT body FROM context_snapshots WHERE task_id=?1 ORDER BY rowid DESC LIMIT 1",
                    [id], |r| r.get::<_,String>(0)).optional()?.map(|s| serde_json::from_str::<Value>(&s)).transpose()?.unwrap_or(Value::Null);
                if !snapshot.is_null() {
                    snapshot["stale"] = json!(snapshot["revision"] != task(db, id)?.revision
                        || snapshot["context_signature"].as_str() != Some(background::context_signature(db, id)?.as_str()));
                }
                Ok(snapshot)
            },
            "proposals" => collect(db, "SELECT json_object('id',id,'state',state,'revision',revision,'body',json(body)) FROM proposals
                WHERE task_id=?1 ORDER BY rowid DESC LIMIT ?2 OFFSET ?3", &[&text(&args,"id")?,&limit,&offset], |r| parse(r,0)),
            "settings" => Ok(json!(read_settings(db)?)),
            "status" => Ok(json!({
                "db": "OK",
                "indexed": db.query_row("SELECT count(*) FROM vault_files", [], |r| r.get::<_,i64>(0))?,
                "queued": db.query_row("SELECT count(*) FROM jobs WHERE state IN ('queued','running')", [], |r| r.get::<_,i64>(0))?,
                "jobs": collect(db, "SELECT json_object('kind',kind,'target',target,'state',state,'updated_at',updated_at,'error',error)
                    FROM jobs ORDER BY updated_at DESC LIMIT 30", &[], |r| parse(r,0))?,
            })),
            "vault" | "search" => search(db, args["q"].as_str().unwrap_or(""), name == "vault", limit, offset),
            "duplicates" => duplicates(db, &args),
            _ => bail!("Unknown query {name}"),
        }
    }
}

fn match_terms(input: &str) -> String {
    input
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .take(12)
        .map(|word| format!("\"{}\"*", word.chars().take(64).collect::<String>()))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn search(
    db: &Connection,
    input: &str,
    vault_only: bool,
    limit: i64,
    offset: i64,
) -> Result<Value> {
    let query = match_terms(input);
    if query.is_empty() {
        if vault_only && input.trim().is_empty() {
            return collect(
                db,
                "SELECT json_object('source','VAULT','id',path,'title',path,'description','') FROM vault_files ORDER BY path LIMIT ?1 OFFSET ?2",
                &[&limit, &offset],
                |r| parse(r, 0),
            );
        }
        return Ok(json!([]));
    }
    let vault = "SELECT json_object('source','VAULT','id',path,'title',title,'description',snippet(vault_fts,2,'','',' … ',16)) AS item, rank
        FROM vault_fts WHERE vault_fts MATCH ?1";
    let sql = if vault_only {
        format!("{vault} ORDER BY rank LIMIT ?2 OFFSET ?3")
    } else {
        format!("SELECT item FROM ({vault}
            UNION ALL SELECT json_object('source','TASK','id',id,'title',title,'description',snippet(task_fts,-1,'','',' … ',16)),rank
                FROM task_fts WHERE task_fts MATCH ?1
            UNION ALL SELECT json_object('source','RESOURCE','id',id,'title',title,'description',snippet(resource_fts,-1,'','',' … ',16)),rank
                FROM resource_fts WHERE resource_fts MATCH ?1) ORDER BY rank LIMIT ?2 OFFSET ?3")
    };
    collect(db, &sql, &[&query, &limit, &offset], |r| parse(r, 0))
}

fn duplicates(db: &Connection, args: &Value) -> Result<Value> {
    let title = text(args, "title")?;
    let normalized = model::title_key(title);
    let objective = args["objective"].as_str().unwrap_or("");
    let query = match_terms(&format!("{title} {objective}"));
    let project = args["project"].as_str();
    let resource = args["resource"].as_str();
    let related = args["related"].as_str();
    if normalized.is_empty()
        && query.is_empty()
        && project.is_none()
        && resource.is_none()
        && related.is_none()
    {
        return Ok(json!([]));
    }
    collect(db, "WITH candidates(id,score) AS (
        SELECT id,2 FROM task_fts WHERE ?2<>'' AND task_fts MATCH ?2
        UNION ALL SELECT id,10 FROM tasks WHERE title_key=?1
        UNION ALL SELECT id,1 FROM tasks WHERE project_id=?3
        UNION ALL SELECT task_id,4 FROM context_links WHERE resource_id=?4
        UNION ALL SELECT to_id,3 FROM relations WHERE from_id=?5
        UNION ALL SELECT from_id,3 FROM relations WHERE to_id=?5)
        SELECT json_object('id',t.id,'title',json_extract(t.body,'$.title'),'status',t.status,
            'archived_from',json_extract(t.body,'$.archived_from'),'revision',json_extract(t.body,'$.revision'),'score',sum(c.score))
        FROM candidates c JOIN tasks t ON t.id=c.id GROUP BY t.id ORDER BY sum(c.score) DESC,t.id LIMIT 8",
        &[&normalized,&query,&project,&resource,&related], |r| parse(r,0))
}
