CREATE TABLE IF NOT EXISTS projects (
    id TEXT PRIMARY KEY, title TEXT NOT NULL, color TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS tasks (
    id TEXT PRIMARY KEY, title_key TEXT NOT NULL, body TEXT NOT NULL CHECK(json_valid(body)),
    project_id TEXT GENERATED ALWAYS AS (json_extract(body,'$.project_id')) REFERENCES projects(id),
    parent_id TEXT GENERATED ALWAYS AS (json_extract(body,'$.parent_id')) REFERENCES tasks(id),
    status TEXT GENERATED ALWAYS AS (json_extract(body,'$.status')),
    priority TEXT GENERATED ALWAYS AS (json_extract(body,'$.priority')),
    board_order INTEGER GENERATED ALWAYS AS (json_extract(body,'$.board_order')),
    scheduled_at TEXT GENERATED ALWAYS AS (json_extract(body,'$.scheduled_at')),
    due_at TEXT GENERATED ALWAYS AS (json_extract(body,'$.due_at'))
);
CREATE INDEX IF NOT EXISTS tasks_board ON tasks(status, board_order, id);
CREATE INDEX IF NOT EXISTS tasks_title ON tasks(title_key);
CREATE INDEX IF NOT EXISTS tasks_project ON tasks(project_id);
CREATE INDEX IF NOT EXISTS tasks_parent ON tasks(parent_id);
CREATE INDEX IF NOT EXISTS tasks_scheduled ON tasks(scheduled_at);
CREATE INDEX IF NOT EXISTS tasks_due ON tasks(due_at);
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY, event_id TEXT NOT NULL UNIQUE,
    entity_type TEXT NOT NULL, entity_id TEXT NOT NULL, event_type TEXT NOT NULL,
    actor_type TEXT NOT NULL, actor_id TEXT NOT NULL, occurred_at TEXT NOT NULL,
    previous_revision INTEGER, new_revision INTEGER, before_payload TEXT, after_payload TEXT,
    correlation_id TEXT NOT NULL, idempotency_key TEXT
);
CREATE INDEX IF NOT EXISTS events_entity ON events(entity_type, entity_id, seq DESC);
CREATE TRIGGER IF NOT EXISTS events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER IF NOT EXISTS events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TABLE IF NOT EXISTS commands (
    key TEXT PRIMARY KEY, request TEXT NOT NULL, result TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS relations (
    from_id TEXT REFERENCES tasks(id), to_id TEXT REFERENCES tasks(id), kind TEXT,
    PRIMARY KEY(from_id,to_id,kind), CHECK(from_id <> to_id)
);
CREATE TABLE IF NOT EXISTS resources (
    id TEXT PRIMARY KEY, source_type TEXT NOT NULL, source_key TEXT NOT NULL,
    body TEXT NOT NULL CHECK(json_valid(body)), UNIQUE(source_type, source_key)
);
CREATE INDEX IF NOT EXISTS resources_source ON resources(source_type,id);
CREATE TABLE IF NOT EXISTS context_links (
    task_id TEXT REFERENCES tasks(id), resource_id TEXT REFERENCES resources(id),
    linked_at TEXT NOT NULL, PRIMARY KEY(task_id,resource_id)
);
CREATE INDEX IF NOT EXISTS links_resource ON context_links(resource_id);
CREATE TABLE IF NOT EXISTS context_snapshots (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL,
    created_at TEXT NOT NULL, body TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS snapshots_task ON context_snapshots(task_id, created_at DESC);
CREATE TABLE IF NOT EXISTS proposals (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    revision INTEGER NOT NULL, state TEXT NOT NULL, body TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS proposals_task ON proposals(task_id,state);
CREATE TABLE IF NOT EXISTS jobs (
    id TEXT PRIMARY KEY, kind TEXT NOT NULL, target TEXT NOT NULL,
    state TEXT NOT NULL, updated_at TEXT NOT NULL, error TEXT,
    rerun INTEGER NOT NULL DEFAULT 0, UNIQUE(kind,target)
);
CREATE INDEX IF NOT EXISTS jobs_state ON jobs(state, updated_at);
CREATE TABLE IF NOT EXISTS settings (id INTEGER PRIMARY KEY CHECK(id=1), body TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS vault_files (
    path TEXT PRIMARY KEY, modified TEXT NOT NULL, generation TEXT NOT NULL
);
CREATE VIRTUAL TABLE IF NOT EXISTS vault_fts USING fts5(path UNINDEXED, title, content, tokenize='unicode61');
CREATE VIRTUAL TABLE IF NOT EXISTS task_fts USING fts5(id UNINDEXED, title, objective, description, tokenize='unicode61');
CREATE VIRTUAL TABLE IF NOT EXISTS resource_fts USING fts5(id UNINDEXED, title, description, tokenize='unicode61');
PRAGMA user_version = 1;
