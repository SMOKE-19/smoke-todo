pub mod application;
mod assets;
mod background;
mod backup;
mod commands;
mod contracts;
pub mod excel;
mod model;
pub mod notes;
pub mod omp;
pub mod opencode;
mod queries;
pub mod verifier;

pub use model::{Settings, Status, Task};

use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{SyncSender, sync_channel},
    },
    time::Duration,
};

#[derive(Clone)]
pub struct Store {
    root: Arc<PathBuf>,
    // Join the read-only indexer before closing the last writable WAL connection.
    note_index: Arc<notes::SearchIndex>,
    db: Arc<Mutex<Connection>>,
    rag: Arc<Mutex<()>>,
    workspace_io: Arc<Mutex<()>>,
    evidence_cache: Arc<contracts::EvidenceCache>,
    wake: SyncSender<()>,
    worker: Option<Arc<background::Worker>>,
    // Keep the 0.2.5 desktop lock until the last connection (including the worker) closes.
    _lock: Arc<backup::WorkspaceLock>,
}

impl Store {
    pub fn open(root: PathBuf) -> Result<Self> {
        Self::open_with_job_observer(root, |_, _| {})
    }

    pub fn open_with_job_observer(
        root: PathBuf,
        observer: impl Fn(i64, i64) + Send + 'static,
    ) -> Result<Self> {
        Self::start(root, true, observer)
    }

    /// A saved workspace disappearing between selection and startup must not become a new one.
    pub fn resume_with_job_observer(
        root: PathBuf,
        observer: impl Fn(i64, i64) + Send + 'static,
    ) -> Result<Self> {
        Self::start(root, false, observer)
    }

    fn start(
        root: PathBuf,
        allow_create: bool,
        observer: impl Fn(i64, i64) + Send + 'static,
    ) -> Result<Self> {
        if allow_create && let Some(parent) = root.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let lock = backup::lock(&root)?;
        // A successful first open leaves a persistent marker in the existing lock file.
        // A missing drive or a deleted DB must not silently become a new empty store.
        let first = lock.0.metadata()?.len() == 0;
        let db = backup::open_workspace(&root, allow_create && first)?;
        if first {
            lock.0.set_len(1)?;
            lock.0.sync_all()?;
        }
        let (wake, receiver) = sync_channel(1);
        let mut store = Self {
            note_index: Arc::new(notes::SearchIndex::start(&root)),
            root: Arc::new(root),
            db: Arc::new(Mutex::new(db)),
            rag: Arc::new(Mutex::new(())),
            workspace_io: Arc::new(Mutex::new(())),
            evidence_cache: Default::default(),
            wake,
            worker: None,
            _lock: Arc::new(lock),
        };
        store.worker = Some(Arc::new(background::start(&store, receiver, observer)?));
        Ok(store)
    }

    fn open_database(root: &Path, create: bool) -> Result<Connection> {
        for dir in [
            "database",
            "assets/captures",
            "cache/thumbnails",
            "cache/context",
            "cache/staging",
            "logs",
            "backups",
            "workspaces",
            "assets/evidence",
            "assets/verifiers",
            "assets/excel",
            "cache/verification",
        ] {
            backup::create_directory(root, dir)?;
        }
        let mut flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE;
        if create {
            flags |= rusqlite::OpenFlags::SQLITE_OPEN_CREATE;
        }
        let db = Connection::open_with_flags(root.join(backup::DATABASE), flags)?;
        db.busy_timeout(Duration::from_secs(3))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
                          PRAGMA cache_size=-2048; PRAGMA mmap_size=0;",
        )?;
        Self::migrate(&db, root, create)?;
        // Never silently repeat a verifier with possible external side effects after a crash.
        db.execute("UPDATE verification_runs SET state='errored',finished_at=?1,
            result='{\"error\":\"INTERRUPTED: application stopped during verification\"}'
            WHERE state='running' OR (state='queued' AND EXISTS(
                SELECT 1 FROM jobs WHERE kind='verification' AND target=verification_runs.id AND state='running'))",
            [model::now()])?;
        db.execute("UPDATE jobs SET state='failed',error='INTERRUPTED' WHERE kind='verification' AND state='running'",[])?;
        contracts::recover_workspaces(root, &db)?;
        db.execute(
            "UPDATE jobs SET state='queued',rerun=0 WHERE state='running'",
            [],
        )?;
        Ok(db)
    }

    fn migrate(db: &Connection, root: &Path, create: bool) -> Result<()> {
        let version: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(
            (1..=4).contains(&version) || (create && version == 0),
            "지원하지 않거나 초기화되지 않은 Smoke Todo 데이터입니다."
        );
        if version == 0 {
            // Schema and version must commit together.
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(include_str!("schema.sql"))?;
            tx.commit()?;
        }
        if version < 2 {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(include_str!("contracts.sql"))?;
            {
                let mut statement = tx.prepare("SELECT body FROM tasks ORDER BY rowid")?;
                let mut rows = statement.query([])?;
                while let Some(row) = rows.next()? {
                    contracts::seed(
                        &tx,
                        &serde_json::from_str::<Task>(&row.get::<_, String>(0)?)?,
                    )?;
                }
            }
            tx.commit()?;
        }
        if version < 3 {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(include_str!("excel.sql"))?;
            tx.commit()?;
        }
        if version < 4 {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(
                "CREATE TABLE note_attachments (
                    path TEXT NOT NULL, resource_id TEXT NOT NULL REFERENCES resources(id) ON DELETE CASCADE,
                    PRIMARY KEY(path,resource_id)
                );
                CREATE INDEX attachments_resource ON note_attachments(resource_id);
                PRAGMA user_version=4;",
            )?;
            tx.commit()?;
        }
        notes::migrate_documents(db, root)?;
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn db(&self) -> Result<MutexGuard<'_, Connection>> {
        self.db
            .lock()
            .map_err(|_| anyhow::anyhow!("Database lock unavailable"))
    }

    fn notify(&self) {
        let _ = self.wake.try_send(());
    }

    pub fn settings(&self) -> Result<Settings> {
        read_settings(&*self.db()?)
    }
}

pub use image;

fn read_settings(db: &Connection) -> Result<Settings> {
    let body: Option<String> = db
        .query_row("SELECT body FROM settings WHERE id=1", [], |r| r.get(0))
        .optional()?;
    Ok(body
        .map(|body| serde_json::from_str(&body))
        .transpose()?
        .unwrap_or_default())
}

fn task(db: &Connection, id: &str) -> Result<Task> {
    let body: String = db.query_row("SELECT body FROM tasks WHERE id=?1", [id], |r| r.get(0))?;
    Ok(serde_json::from_str(&body)?)
}

struct Audit<'a> {
    key: Option<&'a str>,
    correlation: &'a str,
    actor: &'a str,
}

impl Audit<'_> {
    fn write(
        &self,
        db: &Connection,
        entity: (&str, &str),
        kind: &str,
        before: &Value,
        after: &Value,
    ) -> Result<()> {
        db.execute(
            "INSERT INTO events(event_id,entity_type,entity_id,event_type,actor_type,actor_id,occurred_at,previous_revision,new_revision,before_payload,after_payload,correlation_id,idempotency_key)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![model::id(), entity.0, entity.1, kind, self.actor, if self.actor == "USER" { "local" } else { "context-worker" },
                model::now(), before.get("revision").and_then(Value::as_i64), after.get("revision").and_then(Value::as_i64),
                before.to_string(), after.to_string(), self.correlation, self.key],
        )?;
        Ok(())
    }
}

fn queue(db: &Connection, kind: &str, target: &str) -> Result<()> {
    db.execute(
        "INSERT INTO jobs(id,kind,target,state,updated_at) VALUES(?1,?2,?3,'queued',?4)
         ON CONFLICT(kind,target) DO UPDATE SET
         state=CASE WHEN state='running' THEN state ELSE 'queued' END,
         rerun=(state='running'), updated_at=excluded.updated_at, error=NULL",
        params![model::id(), kind, target, model::now()],
    )?;
    Ok(())
}

fn queue_context(db: &Connection, task: &str) -> Result<()> {
    db.execute(
        "UPDATE proposals SET state='SUPERSEDED' WHERE task_id=?1 AND state='PENDING'",
        [task],
    )?;
    let settings = read_settings(db)?;
    if settings.auto_context && settings.opencode.enabled {
        queue(db, "context", task)?;
    }
    Ok(())
}

fn checked_key(key: &str) -> Result<()> {
    ensure!(uuid::Uuid::parse_str(key).is_ok(), "Invalid command key");
    Ok(())
}

fn previous_result(db: &Connection, key: &str, request: &str) -> Result<Option<Value>> {
    let previous: Option<(String, String)> = db
        .query_row(
            "SELECT request,result FROM commands WHERE key=?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    previous
        .map(|(saved, result)| {
            ensure!(
                saved == request,
                "Command key was already used for a different request"
            );
            Ok(serde_json::from_str(&result)?)
        })
        .transpose()
}

fn remember(db: &Connection, key: &str, request: &str, result: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO commands VALUES(?1,?2,?3)",
        params![key, request, result.to_string()],
    )?;
    Ok(())
}
