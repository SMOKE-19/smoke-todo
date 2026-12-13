CREATE TABLE spec_revisions (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    number INTEGER NOT NULL, body TEXT NOT NULL CHECK(json_valid(body)),
    digest TEXT NOT NULL, created_at TEXT NOT NULL,
    UNIQUE(task_id,number)
);
CREATE TABLE task_contracts (
    task_id TEXT PRIMARY KEY REFERENCES tasks(id),
    spec_id TEXT NOT NULL REFERENCES spec_revisions(id)
);
CREATE TABLE verifier_plugins (
    id TEXT NOT NULL, version TEXT NOT NULL, digest TEXT NOT NULL,
    directory TEXT NOT NULL, manifest TEXT NOT NULL CHECK(json_valid(manifest)),
    created_at TEXT NOT NULL, PRIMARY KEY(id,version)
);
CREATE TABLE evidence (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    role TEXT NOT NULL, name TEXT NOT NULL, path TEXT NOT NULL,
    digest TEXT NOT NULL, size INTEGER NOT NULL, created_at TEXT NOT NULL
);
CREATE INDEX evidence_task ON evidence(task_id,created_at,id);
CREATE TABLE workspace_checkpoints (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    created_at TEXT NOT NULL, body TEXT NOT NULL CHECK(json_valid(body))
);
CREATE INDEX checkpoint_task ON workspace_checkpoints(task_id,created_at DESC,id);
CREATE TRIGGER checkpoint_no_update BEFORE UPDATE ON workspace_checkpoints BEGIN SELECT RAISE(ABORT,'checkpoints are immutable'); END;
CREATE TRIGGER checkpoint_no_delete BEFORE DELETE ON workspace_checkpoints BEGIN SELECT RAISE(ABORT,'checkpoints are immutable'); END;
CREATE TABLE verification_runs (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    spec_id TEXT NOT NULL REFERENCES spec_revisions(id), check_id TEXT NOT NULL,
    plugin_id TEXT NOT NULL, plugin_version TEXT NOT NULL,
    plugin_digest TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('queued','running','finished','cancelled','errored')),
    cancel_requested INTEGER NOT NULL DEFAULT 0,
    request TEXT NOT NULL CHECK(json_valid(request)),
    result TEXT CHECK(result IS NULL OR json_valid(result)),
    created_at TEXT NOT NULL, started_at TEXT, finished_at TEXT,
    FOREIGN KEY(plugin_id,plugin_version) REFERENCES verifier_plugins(id,version)
);
CREATE INDEX verification_task ON verification_runs(task_id,created_at DESC,id);
CREATE UNIQUE INDEX verification_active ON verification_runs(task_id,check_id)
    WHERE state IN ('queued','running');
CREATE TRIGGER spec_no_update BEFORE UPDATE ON spec_revisions BEGIN SELECT RAISE(ABORT,'spec revisions are immutable'); END;
CREATE TRIGGER spec_no_delete BEFORE DELETE ON spec_revisions BEGIN SELECT RAISE(ABORT,'spec revisions are immutable'); END;
CREATE TRIGGER evidence_no_update BEFORE UPDATE ON evidence BEGIN SELECT RAISE(ABORT,'evidence is immutable'); END;
CREATE TRIGGER evidence_no_delete BEFORE DELETE ON evidence BEGIN SELECT RAISE(ABORT,'evidence is immutable'); END;
CREATE TRIGGER plugin_no_update BEFORE UPDATE ON verifier_plugins BEGIN SELECT RAISE(ABORT,'plugin versions are immutable'); END;
CREATE TRIGGER plugin_no_delete BEFORE DELETE ON verifier_plugins BEGIN SELECT RAISE(ABORT,'plugin versions are immutable'); END;
CREATE TRIGGER run_terminal_no_update BEFORE UPDATE ON verification_runs
    WHEN OLD.state IN ('finished','cancelled','errored')
    BEGIN SELECT RAISE(ABORT,'completed runs are immutable'); END;
CREATE TRIGGER run_no_delete BEFORE DELETE ON verification_runs BEGIN SELECT RAISE(ABORT,'verification history is immutable'); END;
PRAGMA user_version=2;
