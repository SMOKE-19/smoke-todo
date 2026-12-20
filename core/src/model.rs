use anyhow::{Result, ensure};
use chrono::{DateTime, NaiveDate, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub fn id() -> String {
    Uuid::new_v4().to_string()
}

pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn title_key(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Status {
    #[default]
    Inbox,
    Todo,
    InProgress,
    Waiting,
    Done,
    Cancelled,
    Archived,
}

impl Status {
    pub fn allows(self, to: Self) -> bool {
        use Status::*;
        matches!(
            (self, to),
            (Inbox, Todo | InProgress | Cancelled)
                | (Todo, InProgress | Waiting | Cancelled)
                | (InProgress, Todo | Waiting | Done | Cancelled)
                | (Waiting, Todo | InProgress | Done | Cancelled)
                | (Done, InProgress | Archived)
                | (Cancelled, Todo | Archived)
        )
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
    Urgent,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Criterion {
    pub text: String,
    pub done: bool,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Task {
    pub id: String,
    pub project_id: Option<String>,
    pub parent_id: Option<String>,
    pub title: String,
    pub objective: String,
    pub description: String,
    pub status: Status,
    pub priority: Priority,
    pub completion_criteria: Vec<Criterion>,
    pub next_action: Option<String>,
    pub scheduled_at: Option<String>,
    pub due_at: Option<String>,
    pub estimated_minutes: Option<u32>,
    pub created_at: String,
    pub updated_at: String,
    pub completed_at: Option<String>,
    pub archived_at: Option<String>,
    pub revision: i64,
    pub board_order: i64,
    pub archived_from: Option<Status>,
    #[serde(default)]
    pub lifecycle: Lifecycle,
    #[serde(default = "required_child")]
    pub required_child: bool,
}

fn required_child() -> bool {
    true
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Lifecycle {
    #[default]
    Finite,
    Persistent,
}

impl Task {
    pub fn validate(&mut self) -> Result<()> {
        self.title = self.title.trim().to_owned();
        ensure!(
            !self.title.is_empty() && self.title.len() <= 512,
            "제목은 1~512바이트여야 합니다"
        );
        ensure!(
            self.objective.len() <= 16_384 && self.description.len() <= 65_536,
            "업무 내용이 너무 깁니다"
        );
        ensure!(
            self.next_action
                .as_ref()
                .is_none_or(|text| text.len() <= 4096),
            "다음 실행 항목이 너무 깁니다"
        );
        ensure!(
            self.completion_criteria.len() <= 64
                && self.completion_criteria.iter().all(|criterion| {
                    !criterion.text.trim().is_empty() && criterion.text.len() <= 1024
                }),
            "완료 조건을 확인하세요"
        );
        for value in [&mut self.scheduled_at, &mut self.due_at]
            .into_iter()
            .flatten()
        {
            if value.len() == 10 && NaiveDate::parse_from_str(value, "%Y-%m-%d").is_ok() {
                continue;
            }
            *value = DateTime::parse_from_rfc3339(value)?
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Millis, true);
        }
        Ok(())
    }

    pub fn transition(&mut self, to: Status, _confirmed: bool) -> Result<&'static str> {
        let from = self.status;
        if from == Status::Archived {
            ensure!(
                self.archived_from == Some(to),
                "보관 직전 상태로만 복원할 수 있습니다"
            );
            self.archived_at = None;
            self.archived_from = None;
            self.status = to;
            return Ok("TASK_RESTORED");
        }
        ensure!(from.allows(to), "허용되지 않는 상태 전이입니다");
        let event = match to {
            Status::Done => {
                self.completed_at = Some(now());
                "TASK_STATUS_CHANGED"
            }
            Status::Archived => {
                self.archived_at = Some(now());
                self.archived_from = Some(from);
                "TASK_ARCHIVED"
            }
            _ if from == Status::Done || from == Status::Cancelled => {
                self.completed_at = None;
                "TASK_REOPENED"
            }
            _ => "TASK_STATUS_CHANGED",
        };
        self.status = to;
        Ok(event)
    }
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum DocumentMode {
    #[default]
    Latest,
    Pinned,
}

#[derive(Debug, Deserialize)]
pub struct Request {
    pub key: String,
    #[serde(flatten)]
    pub command: Command,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    CreateJobTree {
        job: JobDraft,
        parent_id: Option<String>,
    },
    CreateTask {
        fields: Value,
    },
    EditTask {
        id: String,
        revision: i64,
        fields: Value,
    },
    MoveTask {
        id: String,
        revision: i64,
        status: Status,
        before_id: Option<String>,
        #[serde(default)]
        confirmed: bool,
    },
    CreateProject {
        title: String,
        color: String,
    },
    AddRelation {
        from: String,
        to: String,
        kind: String,
    },
    MergeTask {
        id: String,
        revision: i64,
        into: String,
    },
    Link {
        task: String,
        resource: String,
    },
    Unlink {
        task: String,
        resource: String,
    },
    SaveNote {
        title: String,
        text: String,
        task: Option<String>,
    },
    LinkDocument {
        path: String,
        task: Option<String>,
        resource: Option<String>,
        #[serde(default)]
        mode: DocumentMode,
        expected_revision: Option<String>,
        #[serde(default)]
        remove: bool,
    },
    SaveExternal {
        source: String,
        source_key: String,
        title: String,
        description: String,
        task: Option<String>,
    },
    RefreshContext {
        task: String,
    },
    DecideProposal {
        id: String,
        accept: bool,
        #[serde(default)]
        confirmed: bool,
    },
    SaveSettings {
        settings: Box<Settings>,
    },
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub vault: String,
    // Retained for settings/backup round trips. Only OpenCode executes requests.
    pub rag_url: String,
    pub rag_mode: RagMode,
    pub llm_url: String,
    pub llm_model: String,
    pub auto_context: bool,
    pub capture_auto_save: bool,
    pub capture_folder: String,
    pub shortcuts: std::collections::BTreeMap<String, String>,
    pub autostart: bool,
    pub opencode: OpenCodeSettings,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct OpenCodeSettings {
    pub enabled: bool,
    #[serde(deserialize_with = "assistant_provider")]
    pub provider: String,
    pub local_oc_model: String,
    pub search_models: Vec<String>,
    pub directory: String,
    pub rag_mcp: String,
    pub rag_tool: String,
    pub rag_agent: String,
    pub runtime: String,
    pub executable: String,
    pub wsl_distribution: String,
    pub llama_base_url: String,
    pub llama_model: String,
    pub mail_mcp_url: String,
    pub mail_search_tool: String,
    pub messenger_mcp_url: String,
    pub messenger_search_tool: String,
}

fn assistant_provider<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    Ok(if value == "llamacpp" {
        "opencode_local".into()
    } else {
        value
    })
}

impl Default for OpenCodeSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: "opencode".into(),
            local_oc_model: String::new(),
            search_models: Vec::new(),
            directory: String::new(),
            rag_mcp: String::new(),
            rag_tool: String::new(),
            rag_agent: String::new(),
            runtime: "auto".into(),
            executable: String::new(),
            wsl_distribution: String::new(),
            llama_base_url: String::new(),
            llama_model: String::new(),
            mail_mcp_url: String::new(),
            mail_search_tool: String::new(),
            messenger_mcp_url: String::new(),
            messenger_search_tool: String::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobDraft {
    #[serde(alias = "job_tilte")]
    pub job_title: String,
    #[serde(default)]
    pub job_contents: String,
    #[serde(default)]
    pub related_subjects: Vec<RelatedSubject>,
    #[serde(default)]
    pub sub_jobs: Vec<JobDraft>,
    pub project_id: Option<String>,
    pub priority: Option<Priority>,
    pub scheduled_at: Option<String>,
    pub due_at: Option<String>,
    #[serde(default)]
    pub lifecycle: Lifecycle,
    #[serde(default = "required_child")]
    pub required_child: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RelatedSubject {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub locator: String,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default)]
    pub reason: String,
}

impl RelatedSubject {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.kind.as_str(), "mail" | "messenger" | "document"),
            "자료 종류는 mail, messenger 또는 document여야 합니다"
        );
        for (value, max) in [(&self.id, 2048), (&self.title, 512), (&self.locator, 4096)] {
            ensure!(
                !value.trim().is_empty() && value.len() <= max,
                "자료 ID·제목·원본 위치를 확인하세요"
            );
        }
        ensure!(
            self.excerpt.len() <= 8000 && self.reason.len() <= 2000,
            "자료 요약이 너무 깁니다"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RagMode {
    #[default]
    Http,
    MailMcp,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Resource {
    pub id: String,
    pub resource_type: String,
    pub source_type: String,
    pub source_key: String,
    pub local_path: Option<String>,
    pub content_hash: Option<String>,
    pub created_at: String,
    pub captured_at: Option<String>,
    pub title: String,
    pub description: String,
    pub indexing_status: String,
}
