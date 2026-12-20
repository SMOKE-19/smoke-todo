use super::*;
use crate::model::{Command, Request, Resource, id, now, title_key};
use anyhow::{Context, bail};

const EDITABLE: &[&str] = &[
    "project_id",
    "parent_id",
    "title",
    "objective",
    "description",
    "priority",
    "completion_criteria",
    "next_action",
    "scheduled_at",
    "due_at",
    "estimated_minutes",
    "lifecycle",
    "required_child",
];

impl Store {
    pub fn command(&self, request: Value) -> Result<Value> {
        if request["op"]
            .as_str()
            .is_some_and(|op| op.starts_with("excel_"))
        {
            return self.excel_command(request);
        }
        if request["op"]
            .as_str()
            .is_some_and(|op| op.starts_with("contract_"))
        {
            return self.contract_command(request);
        }
        let fingerprint = request.to_string();
        ensure!(
            fingerprint.len() <= 256 * 1024,
            "Command exceeded size limit"
        );
        let Request { key, command } = serde_json::from_value(request)?;
        checked_key(&key)?;
        if let Command::LinkDocument {
            path,
            remove: false,
            ..
        } = &command
        {
            notes::validate_path(path)?;
            crate::verifier::relative_file(self.root(), &format!("Notes/{path}"))?;
        }
        let mut db = self.db()?;
        let tx = db.transaction()?;
        if let Some(result) = previous_result(&tx, &key, &fingerprint)? {
            return Ok(result);
        }
        let audit = Audit {
            key: Some(&key),
            correlation: &key,
            actor: "USER",
        };
        let result = dispatch(&tx, &audit, command)?;
        remember(&tx, &key, &fingerprint, &result)?;
        tx.commit()?;
        drop(db);
        self.notify();
        Ok(result)
    }
}

fn dispatch(db: &Connection, audit: &Audit<'_>, command: Command) -> Result<Value> {
    match command {
        Command::CreateJobTree { job, parent_id } => {
            let inherited = parent_id
                .as_deref()
                .map(|parent| task(db, parent))
                .transpose()?
                .and_then(|parent| parent.project_id);
            let mut count = 0;
            create_job(
                db,
                audit,
                job,
                parent_id.as_deref(),
                inherited.as_deref(),
                0,
                &mut count,
            )
        }
        Command::CreateTask { fields } => {
            let template = Task {
                id: id(),
                created_at: now(),
                required_child: true,
                ..Task::default()
            };
            let mut created = edit_fields(db, &template, fields)?;
            created.board_order = end_order(db, created.status)?;
            save_task(db, audit, created, Value::Null, "TASK_CREATED")
        }
        Command::EditTask {
            id,
            revision,
            fields,
        } => {
            let old = current(db, &id, revision)?;
            let changed = edit_fields(db, &old, fields)?;
            let kind = if (old.scheduled_at.as_ref(), old.due_at.as_ref())
                != (changed.scheduled_at.as_ref(), changed.due_at.as_ref())
            {
                "TASK_RESCHEDULED"
            } else {
                "TASK_UPDATED"
            };
            save_task(db, audit, changed, json!(old), kind)
        }
        Command::MoveTask {
            id,
            revision,
            status,
            before_id,
            confirmed,
        } => move_task(
            db,
            audit,
            current(db, &id, revision)?,
            status,
            before_id.as_deref(),
            confirmed,
        ),
        Command::CreateProject { title, color } => {
            let title = title.trim();
            ensure!(
                !title.is_empty() && title.len() <= 128,
                "프로젝트 이름을 확인하세요"
            );
            ensure!(
                color.len() == 7
                    && color.starts_with('#')
                    && color[1..].bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid project color"
            );
            let project = id();
            db.execute(
                "INSERT INTO projects VALUES(?1,?2,?3)",
                params![project, title, color],
            )?;
            let value = json!({ "id": project, "title": title, "color": color });
            audit.write(
                db,
                ("PROJECT", &project),
                "PROJECT_CREATED",
                &Value::Null,
                &value,
            )?;
            Ok(value)
        }
        Command::AddRelation { from, to, kind } => relation(db, audit, &from, &to, &kind),
        Command::MergeTask { id, revision, into } => {
            let mut source = current(db, &id, revision)?;
            ensure!(
                id != into && source.status != Status::Archived,
                "병합할 업무를 확인하세요"
            );
            task(db, &into)?;
            relation(db, audit, &id, &into, "MERGED_INTO")?;
            let mut stmt = db.prepare("SELECT resource_id FROM context_links WHERE task_id=?1")?;
            let resources = stmt.query_map([&id], |r| r.get::<_, String>(0))?;
            for resource in resources {
                link(db, audit, &into, &resource?, true)?;
            }
            if !matches!(source.status, Status::Done | Status::Cancelled) {
                let before = json!(source);
                let kind = source.transition(Status::Cancelled, false)?;
                source.board_order = end_order(db, source.status)?;
                save_task(db, audit, source, before, kind)?;
                source = task(db, &id)?;
            }
            let before = json!(source);
            source.transition(Status::Archived, false)?;
            source.board_order = end_order(db, source.status)?;
            let result = save_task(db, audit, source, before, "TASK_ARCHIVED")?;
            audit.write(
                db,
                ("TASK", &id),
                "TASK_MERGED",
                &Value::Null,
                &json!({ "into": into }),
            )?;
            Ok(result)
        }
        Command::Link { task, resource } => link(db, audit, &task, &resource, true),
        Command::Unlink { task, resource } => link(db, audit, &task, &resource, false),
        Command::SaveNote { title, text, task } => {
            let note = id();
            let resource = Resource {
                id: note.clone(),
                resource_type: "TEXT".into(),
                source_type: "CAPTURE".into(),
                source_key: note,
                local_path: None,
                content_hash: None,
                created_at: now(),
                captured_at: Some(now()),
                title,
                description: text,
                indexing_status: "INDEXED".into(),
            };
            save_resource(db, audit, resource, task.as_deref())
        }
        Command::LinkDocument {
            path,
            task,
            resource,
            remove,
        } => {
            notes::validate_path(&path)?;
            match (task, resource) {
                (Some(task), None) => {
                    if remove {
                        let rid: String = db.query_row(
                            "SELECT id FROM resources WHERE source_type='NOTE' AND source_key=?1",
                            [&path],
                            |row| row.get(0),
                        )?;
                        link(db, audit, &task, &rid, false)
                    } else {
                        let resource = Resource {
                            id: id(),
                            resource_type: "DOCUMENT".into(),
                            source_type: "NOTE".into(),
                            title: path.rsplit('/').next().unwrap_or(&path).to_owned(),
                            source_key: path,
                            local_path: None,
                            content_hash: None,
                            created_at: now(),
                            captured_at: None,
                            description: String::new(),
                            indexing_status: "LOCAL".into(),
                        };
                        save_resource(db, audit, resource, Some(&task))
                    }
                }
                (None, Some(resource)) => {
                    let count = if remove {
                        db.execute(
                            "DELETE FROM note_attachments WHERE path=?1 AND resource_id=?2",
                            params![path, resource],
                        )?
                    } else {
                        let valid: bool = db.query_row(
                            "SELECT EXISTS(SELECT 1 FROM resources WHERE id=?1 AND source_type IN ('CAPTURE','EXCEL'))",
                            [&resource], |row| row.get(0))?;
                        ensure!(valid, "캡처 또는 Excel 자료를 선택하세요.");
                        db.execute(
                            "INSERT OR IGNORE INTO note_attachments VALUES(?1,?2)",
                            params![path, resource],
                        )?
                    };
                    let value = json!({"path":path,"resource":resource});
                    if count > 0 {
                        if remove {
                            audit.write(
                                db,
                                ("RESOURCE", &resource),
                                "NOTE_DETACHED",
                                &value,
                                &Value::Null,
                            )?;
                        } else {
                            audit.write(
                                db,
                                ("RESOURCE", &resource),
                                "NOTE_ATTACHED",
                                &Value::Null,
                                &value,
                            )?;
                        }
                    }
                    Ok(value)
                }
                _ => bail!("연결할 업무나 자료 하나를 선택하세요."),
            }
        }
        Command::SaveExternal {
            source,
            mut source_key,
            title,
            description,
            task,
        } => {
            ensure!(
                matches!(source.as_str(), "VAULT" | "RAG"),
                "Invalid resource source"
            );
            if source == "VAULT" {
                let indexed: bool = db.query_row(
                    "SELECT EXISTS(SELECT 1 FROM vault_files WHERE path=?1)",
                    [&source_key],
                    |r| r.get(0),
                )?;
                ensure!(indexed, "Vault document is no longer indexed");
                source_key = format!("{}\n{source_key}", read_settings(db)?.vault);
            } else {
                source_key = opencode::rag_key(&read_settings(db)?, &source_key)?;
            }
            let resource = Resource {
                id: id(),
                resource_type: "DOCUMENT".into(),
                source_type: source,
                source_key,
                local_path: None,
                content_hash: None,
                created_at: now(),
                captured_at: None,
                title,
                description,
                indexing_status: "INDEXED".into(),
            };
            save_resource(db, audit, resource, task.as_deref())
        }
        Command::RefreshContext { task: task_id } => {
            task(db, &task_id)?;
            let settings = read_settings(db)?;
            settings.opencode.context_model()?;
            queue(db, "context", &task_id)?;
            Ok(json!({ "queued": true }))
        }
        Command::DecideProposal {
            id,
            accept,
            confirmed,
        } => decide(db, audit, &id, accept, confirmed),
        Command::SaveSettings { settings } => {
            crate::opencode::validate_executable(&settings.opencode.executable)?;
            settings.opencode.validate_search()?;
            ensure!(
                matches!(
                    settings.opencode.provider.as_str(),
                    "opencode" | "opencode_local"
                ),
                "제안 엔진을 확인하세요"
            );
            ensure!(
                settings.opencode.local_oc_model.len() <= 256
                    && !settings
                        .opencode
                        .local_oc_model
                        .chars()
                        .any(char::is_control)
                    && settings.opencode.llama_model.len() <= 256
                    && settings.opencode.mail_search_tool.len() <= 128
                    && settings.opencode.messenger_search_tool.len() <= 128,
                "모델·MCP 도구 이름이 너무 깁니다"
            );
            ensure!(
                matches!(
                    settings.opencode.runtime.as_str(),
                    "auto" | "wsl" | "powershell"
                ) && settings.opencode.wsl_distribution.len() <= 128
                    && !settings
                        .opencode
                        .wsl_distribution
                        .chars()
                        .any(char::is_control),
                "OpenCode 실행 환경을 확인하세요"
            );
            ensure!(
                settings.vault.is_empty() || Path::new(&settings.vault).is_absolute(),
                "Vault에는 절대 경로를 입력하세요"
            );
            ensure!(
                settings.capture_folder.is_empty()
                    || (Path::new(&settings.capture_folder).is_absolute()
                        && !settings.capture_folder.chars().any(char::is_control)),
                "캡처 자동 저장 폴더는 절대 경로로 지정하세요."
            );
            ensure!(
                settings.shortcuts.len() <= 10
                    && settings.shortcuts.iter().all(|(key, value)| {
                        matches!(
                            key.as_str(),
                            "todo"
                                | "board"
                                | "search"
                                | "capture"
                                | "region"
                                | "repeat"
                                | "note"
                                | "palette"
                                | "quick"
                                | "suggest"
                        ) && value.len() <= 64
                    }),
                "Invalid shortcut settings"
            );
            for url in [
                &settings.rag_url,
                &settings.llm_url,
                &settings.opencode.llama_base_url,
                &settings.opencode.mail_mcp_url,
                &settings.opencode.messenger_mcp_url,
            ] {
                ensure!(
                    url.is_empty()
                        || ((url.starts_with("http://") || url.starts_with("https://"))
                            && url.len() <= 2048),
                    "HTTP(S) API URL required"
                );
            }
            let old = read_settings(db)?;
            let body = json!(settings);
            db.execute("INSERT INTO settings VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET body=excluded.body", [body.to_string()])?;
            if old.vault != settings.vault {
                db.execute_batch("DELETE FROM vault_files; DELETE FROM vault_fts;")?;
                queue(db, "vault", "")?;
            }
            if old.vault != settings.vault
                || old.opencode.context_profile() != settings.opencode.context_profile()
            {
                db.execute(
                    "UPDATE proposals SET state='SUPERSEDED' WHERE state='PENDING'",
                    [],
                )?;
            }
            Ok(body)
        }
    }
}

fn current(db: &Connection, id: &str, revision: i64) -> Result<Task> {
    let current = task(db, id)?;
    ensure!(
        current.revision == revision,
        "REVISION_CONFLICT: 업무를 다시 불러오세요"
    );
    Ok(current)
}

fn create_job(
    db: &Connection,
    audit: &Audit<'_>,
    job: model::JobDraft,
    parent: Option<&str>,
    inherited_project: Option<&str>,
    depth: usize,
    count: &mut usize,
) -> Result<Value> {
    *count += 1;
    ensure!(
        depth < 8 && *count <= 100,
        "업무 트리는 최대 8단계·100개까지 저장할 수 있습니다"
    );
    ensure!(
        job.related_subjects.len() <= 20,
        "업무당 관련 자료는 최대 20개입니다"
    );
    let project = job.project_id.as_deref().or(inherited_project);
    let mut created = edit_fields(
        db,
        &Task {
            id: id(),
            created_at: now(),
            ..Task::default()
        },
        json!({
            "title":job.job_title, "description":job.job_contents, "parent_id":parent,
            "project_id":project, "priority":job.priority.unwrap_or_default(),
            "scheduled_at":job.scheduled_at, "due_at":job.due_at,
            "lifecycle":job.lifecycle, "required_child":job.required_child,
        }),
    )?;
    created.board_order = end_order(db, created.status)?;
    let result = save_task(db, audit, created, Value::Null, "TASK_CREATED")?;
    let task_id = result["id"].as_str().context("Missing task ID")?;
    for subject in job.related_subjects {
        subject.validate()?;
        save_resource(
            db,
            audit,
            Resource {
                id: id(),
                resource_type: "DOCUMENT".into(),
                source_type: "RAG".into(),
                source_key: format!(
                    "mcp\n{}",
                    json!([subject.kind, subject.locator, subject.id])
                ),
                local_path: None,
                content_hash: None,
                created_at: now(),
                captured_at: None,
                title: subject.title,
                description: format!(
                    "{}\n\n출처: {}\n종류: {}\n관련성: {}",
                    subject.excerpt, subject.locator, subject.kind, subject.reason
                ),
                indexing_status: "INDEXED".into(),
            },
            Some(task_id),
        )?;
    }
    let mut children = Vec::new();
    for child in job.sub_jobs {
        children.push(create_job(
            db,
            audit,
            child,
            Some(task_id),
            project,
            depth + 1,
            count,
        )?);
    }
    Ok(json!({"id":task_id, "title":result["title"], "sub_jobs":children}))
}

fn edit_fields(db: &Connection, old: &Task, fields: Value) -> Result<Task> {
    let fields = fields
        .as_object()
        .context("Task fields must be an object")?;
    let mut payload = json!(old);
    for (name, value) in fields {
        ensure!(
            EDITABLE.contains(&name.as_str()),
            "Unknown task field: {name}"
        );
        payload[name] = value.clone();
    }
    let mut result: Task = serde_json::from_value(payload)?;
    result.validate()?;
    if let Some(parent) = &result.parent_id {
        let cycle: bool = db.query_row(
            "WITH RECURSIVE ancestors(id) AS (VALUES(?1) UNION SELECT t.parent_id FROM tasks t JOIN ancestors a ON t.id=a.id WHERE t.parent_id IS NOT NULL)
             SELECT EXISTS(SELECT 1 FROM ancestors WHERE id=?2)", params![parent, result.id], |row| row.get(0),
        )?;
        ensure!(!cycle, "순환 부모 관계를 만들 수 없습니다");
    }
    Ok(result)
}

fn save_task(
    db: &Connection,
    audit: &Audit<'_>,
    mut changed: Task,
    before: Value,
    kind: &str,
) -> Result<Value> {
    let candidate = json!(changed);
    if candidate == before {
        return Ok(before);
    }
    changed.revision += 1;
    changed.updated_at = now();
    let after = json!(changed);
    let rowid: i64 = db.query_row("INSERT INTO tasks(id,title_key,body) VALUES(?1,?2,?3)
        ON CONFLICT(id) DO UPDATE SET title_key=excluded.title_key,body=excluded.body RETURNING rowid",
        params![changed.id, title_key(&changed.title), after.to_string()], |r| r.get(0))?;
    if before.is_null()
        || ["title", "objective", "description"]
            .iter()
            .any(|key| before[key] != after[key])
    {
        db.execute("DELETE FROM task_fts WHERE rowid=?1", [rowid])?;
        db.execute(
            "INSERT INTO task_fts(rowid,id,title,objective,description) VALUES(?1,?2,?3,?4,?5)",
            params![
                rowid,
                changed.id,
                changed.title,
                changed.objective,
                changed.description
            ],
        )?;
    }
    audit.write(db, ("TASK", &changed.id), kind, &before, &after)?;
    if before.is_null() {
        crate::contracts::seed(db, &changed)?;
    }
    if changed.status == Status::Done && before["status"] != "DONE" {
        queue(db, "checkpoint", &changed.id)?;
    }
    if kind != "TASK_REORDERED" {
        queue_context(db, &changed.id)?;
    }
    Ok(after)
}

fn end_order(db: &Connection, status: Status) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(board_order),0)+1024 FROM tasks WHERE status=?1",
        [status_name(status)],
        |r| r.get(0),
    )?)
}

pub(crate) fn status_name(status: Status) -> String {
    json!(status)
        .as_str()
        .expect("status serializes as string")
        .to_owned()
}

fn move_task(
    db: &Connection,
    audit: &Audit<'_>,
    mut changed: Task,
    status: Status,
    before_id: Option<&str>,
    confirmed: bool,
) -> Result<Value> {
    let before = json!(changed);
    if before_id == Some(&changed.id) {
        ensure!(changed.status == status, "Invalid ordering target");
        return Ok(before);
    }
    let kind = if changed.status == status {
        "TASK_REORDERED"
    } else {
        changed.transition(status, confirmed)?
    };
    changed.board_order = if let Some(anchor) = before_id {
        let anchor = task(db, anchor)?;
        ensure!(
            anchor.status == status,
            "Drop target is no longer in the column"
        );
        let name = status_name(status);
        let lower: i64 = db.query_row(
            "SELECT coalesce(max(board_order), ?3-1024) FROM tasks WHERE status=?1 AND id<>?2 AND board_order<?3",
            params![name, changed.id, anchor.board_order], |r| r.get(0),
        )?;
        if anchor.board_order - lower > 1 {
            lower + (anchor.board_order - lower) / 2
        } else {
            // Shift from the tail without buffering a column of task bodies.
            let mut upper = None::<i64>;
            loop {
                let next: Option<String> = db.query_row(
                    "SELECT id FROM tasks WHERE status=?1 AND id<>?2 AND board_order>=?3 AND (?4 IS NULL OR board_order<?4)
                     ORDER BY board_order DESC LIMIT 1",
                    params![name, changed.id, anchor.board_order, upper], |r| r.get(0),
                ).optional()?;
                let Some(next) = next else { break };
                let mut shifted = task(db, &next)?;
                upper = Some(shifted.board_order);
                let previous = json!(shifted);
                shifted.board_order += 1024;
                save_task(db, audit, shifted, previous, "TASK_REORDERED")?;
            }
            anchor.board_order
        }
    } else {
        end_order(db, status)?
    };
    save_task(db, audit, changed, before, kind)
}

fn relation(db: &Connection, audit: &Audit<'_>, from: &str, to: &str, kind: &str) -> Result<Value> {
    ensure!(
        from != to
            && matches!(
                kind,
                "DEPENDS_ON"
                    | "RELATED_TO"
                    | "DERIVED_FROM"
                    | "SUPERSEDES"
                    | "DUPLICATE_OF"
                    | "MERGED_INTO"
            ),
        "Invalid task relation"
    );
    if matches!(kind, "DEPENDS_ON" | "MERGED_INTO") {
        let cycle: bool = db.query_row(
            "WITH RECURSIVE successors(id) AS (VALUES(?1) UNION SELECT r.to_id FROM relations r JOIN successors s
             ON r.from_id=s.id WHERE r.kind=?3) SELECT EXISTS(SELECT 1 FROM successors WHERE id=?2)",
            params![to, from, kind], |r| r.get(0),
        )?;
        ensure!(!cycle, "순환 관계를 만들 수 없습니다");
    }
    let value = json!({ "from": from, "to": to, "kind": kind });
    if db.execute(
        "INSERT INTO relations VALUES(?1,?2,?3) ON CONFLICT DO NOTHING",
        params![from, to, kind],
    )? > 0
    {
        for task in [from, to] {
            audit.write(
                db,
                ("TASK", task),
                "TASK_RELATION_ADDED",
                &Value::Null,
                &value,
            )?;
            queue_context(db, task)?;
        }
    }
    Ok(value)
}

pub(crate) fn link(
    db: &Connection,
    audit: &Audit<'_>,
    task: &str,
    resource: &str,
    add: bool,
) -> Result<Value> {
    let value = json!({ "task": task, "resource": resource });
    let count = if add {
        db.execute(
            "INSERT INTO context_links VALUES(?1,?2,?3) ON CONFLICT DO NOTHING",
            params![task, resource, now()],
        )?
    } else {
        db.execute(
            "DELETE FROM context_links WHERE task_id=?1 AND resource_id=?2",
            params![task, resource],
        )?
    };
    if count > 0 {
        let (before, after, kind) = if add {
            (Value::Null, value.clone(), "RESOURCE_LINKED")
        } else {
            (value.clone(), Value::Null, "RESOURCE_UNLINKED")
        };
        audit.write(db, ("TASK", task), kind, &before, &after)?;
        queue_context(db, task)?;
    }
    Ok(value)
}

pub(crate) fn save_resource(
    db: &Connection,
    audit: &Audit<'_>,
    mut resource: Resource,
    task: Option<&str>,
) -> Result<Value> {
    resource.title = resource.title.trim().to_owned();
    ensure!(
        !resource.title.is_empty()
            && resource.title.len() <= 512
            && resource.description.len() <= 65_536
            && !resource.source_key.is_empty()
            && resource.source_key.len() <= 8192,
        "자료 제목 또는 내용이 유효하지 않습니다"
    );
    let value = json!(resource);
    let value = if db.execute(
        "INSERT INTO resources VALUES(?1,?2,?3,?4) ON CONFLICT(source_type,source_key) DO NOTHING",
        params![
            resource.id,
            resource.source_type,
            resource.source_key,
            value.to_string()
        ],
    )? == 0
    {
        let body: String = db.query_row(
            "SELECT body FROM resources WHERE source_type=?1 AND source_key=?2",
            params![resource.source_type, resource.source_key],
            |r| r.get(0),
        )?;
        let before: Value = serde_json::from_str(&body)?;
        if before["indexing_status"] == "SKIPPED" && resource.indexing_status == "INDEXED" {
            let mut saved: Resource = serde_json::from_value(before.clone())?;
            saved.indexing_status = resource.indexing_status;
            let after = json!(saved);
            db.execute(
                "UPDATE resources SET body=?1 WHERE id=?2",
                params![after.to_string(), saved.id],
            )?;
            db.execute(
                "INSERT INTO resource_fts VALUES(?1,?2,?3)",
                params![saved.id, saved.title, saved.description],
            )?;
            audit.write(
                db,
                ("RESOURCE", &saved.id),
                "RESOURCE_INDEXED",
                &before,
                &after,
            )?;
            after
        } else {
            before
        }
    } else {
        if resource.indexing_status == "INDEXED" {
            db.execute(
                "INSERT INTO resource_fts VALUES(?1,?2,?3)",
                params![resource.id, resource.title, resource.description],
            )?;
        }
        audit.write(
            db,
            ("RESOURCE", &resource.id),
            "RESOURCE_CREATED",
            &Value::Null,
            &value,
        )?;
        value
    };
    if let Some(task) = task {
        link(
            db,
            audit,
            task,
            value["id"].as_str().context("Missing resource ID")?,
            true,
        )?;
    }
    Ok(value)
}

fn decide(
    db: &Connection,
    audit: &Audit<'_>,
    proposal: &str,
    accept: bool,
    confirmed: bool,
) -> Result<Value> {
    let (id, revision, state, body): (String, i64, String, String) = db.query_row(
        "SELECT task_id,revision,state,body FROM proposals WHERE id=?1",
        [proposal],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    ensure!(state == "PENDING", "제안은 이미 처리되었습니다");
    let body: Value = serde_json::from_str(&body)?;
    if accept {
        ensure!(
            body["context_signature"].as_str()
                == Some(background::context_signature(db, &id)?.as_str()),
            "STALE_CONTEXT: 근거 자료가 변경되었습니다. 컨텍스트를 다시 생성하세요"
        );
        let old = current(db, &id, revision)?;
        match body["kind"].as_str() {
            Some("next_action") => {
                let changed = edit_fields(db, &old, json!({ "next_action": body["value"] }))?;
                save_task(db, audit, changed, json!(old), "TASK_UPDATED")?;
            }
            Some("status") => {
                let status = serde_json::from_value(body["value"].clone())?;
                ensure!(old.status != status, "제안과 현재 상태가 같습니다");
                move_task(db, audit, old, status, None, confirmed)?;
            }
            _ => bail!("Unknown proposal type"),
        }
    }
    let (state, kind) = if accept {
        ("ACCEPTED", "PROPOSAL_ACCEPTED")
    } else {
        ("REJECTED", "PROPOSAL_REJECTED")
    };
    db.execute(
        "UPDATE proposals SET state=?1 WHERE id=?2",
        params![state, proposal],
    )?;
    let result = json!({ "id": proposal, "state": state, "body": body });
    audit.write(
        db,
        ("TASK", &id),
        kind,
        &json!({ "id": proposal, "state": "PENDING" }),
        &result,
    )?;
    Ok(result)
}
