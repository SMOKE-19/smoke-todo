use anyhow::{Context, Result, ensure};
use chrono::{Datelike, Days, Local, Months, NaiveDate, SecondsFormat, TimeZone, Utc};
use serde_json::{Value, json};
use smoke_todo_core::Store;

pub const PAGE: usize = 30;
pub const STATUSES: &[&str] = &[
    "INBOX",
    "TODO",
    "IN_PROGRESS",
    "WAITING",
    "DONE",
    "CANCELLED",
    "ARCHIVED",
];

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Page {
    Today,
    Tree(Option<String>),
    Board(String),
    Calendar(NaiveDate),
    Projects,
    Search {
        scope: &'static str,
        text: String,
    },
    Captures,
    Graph,
    Queue,
    Task(String),
    Resource(String),
    Document(String),
    Notes(String),
    Note(String),
    LinkedNote {
        path: String,
        document_id: String,
    },
    Mail(String),
    Excel {
        task: Option<String>,
        id: String,
        version: Option<String>,
        full: bool,
    },
    Contract(String),
    Spec {
        task: String,
        id: String,
    },
    History(String),
    TaskTab {
        id: String,
        tab: &'static str,
    },
    Run {
        id: String,
        task: String,
    },
    Palette,
    Settings,
    Compose(Option<String>),
}

pub fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

pub fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

#[derive(Default)]
pub struct Snapshot {
    pub days: std::collections::HashMap<NaiveDate, Vec<usize>>,
    pub projects: Value,
    pub task: Value,
    pub summary: Value,
    pub children: Value,
    pub queued: u64,
    pub data: Value,
    pub resources: Value,
    pub tables: Value,
    pub image: Option<Vec<u8>>,
    pub inline_tables: Vec<(String, Option<ArcImage>, String)>,
}
type ArcImage = std::sync::Arc<gpui_kit::Image>;

/// Whole weeks, Sunday through Saturday. The end is exclusive, like the store query.
pub fn month_grid(day: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = day.with_day(1).unwrap();
    let next = first + Months::new(1);
    let start = first - Days::new(first.weekday().num_days_from_sunday().into());
    let end = next + Days::new(((7 - next.weekday().num_days_from_sunday()) % 7).into());
    (start, end)
}

pub(super) fn local_day(value: &Value) -> Option<NaiveDate> {
    let date = value.as_str()?;
    date.parse().ok().or_else(|| {
        chrono::DateTime::parse_from_rfc3339(date)
            .ok()
            .map(|d| d.with_timezone(&Local).date_naive())
    })
}

impl Page {
    pub fn task_id(&self) -> Option<&str> {
        match self {
            Self::Task(id)
            | Self::TaskTab { id, .. }
            | Self::Contract(id)
            | Self::History(id)
            | Self::Spec { task: id, .. }
            | Self::Run { task: id, .. } => Some(id),
            _ => None,
        }
    }
    pub fn title(&self) -> &'static str {
        match self {
            Self::Today => "오늘의 업무",
            Self::Tree(_) => "업무 트리",
            Self::Board(_) => "업무 보드",
            Self::Calendar(_) => "캘린더",
            Self::Projects => "프로젝트",
            Self::Search { scope: "vault", .. } => "외부 Vault",
            Self::Notes(_) => "문서 · 보드",
            Self::Note(path) if path.ends_with(".excalidraw") => "화이트보드",
            Self::Note(_) => "Markdown 문서",
            Self::LinkedNote { .. } => "연결 문서",
            Self::Search { .. } => "통합 검색",
            Self::Captures => "캡처함",
            Self::Graph => "관계 그래프",
            Self::Queue => "작업 상태",
            Self::Task(_) => "업무 상세",
            Self::Resource(_) | Self::Document(_) | Self::Mail(_) => "자료 상세",
            Self::Excel { .. } => "Excel 표",
            Self::Contract(_) => "명세 및 검증",
            Self::Spec { .. } => "명세 버전 상세",
            Self::History(_) => "업무 이력",
            Self::Settings => "설정",
            Self::Compose(_) => "업무 추가",
            Self::TaskTab { tab, .. } => tab,
            Self::Run { .. } => "검증 실행 상세",
            Self::Palette => "빠른 실행",
        }
    }

    pub fn load(&self, store: &Store, offset: usize) -> Result<Snapshot> {
        let query = |name: &str, mut args: Value| {
            args["limit"] = json!(PAGE + 1);
            args["offset"] = json!(offset);
            store.query(name, args)
        };
        let mut result = Snapshot {
            projects: store.query("projects", json!({"limit":200}))?,
            queued: store.query("status", json!({}))?["queued"]
                .as_u64()
                .unwrap_or_default(),
            ..Default::default()
        };
        if let Some(id) = self.task_id() {
            result.task = store.query("task", json!({"id":id}))?;
            if !matches!(self, Self::Contract(_)) {
                result.summary = store.query("check_summary", json!({"id":id}))?;
            }
        }
        result.data = match self {
            Self::Today | Self::Calendar(_) => {
                let (start, end) = if let Self::Calendar(month) = self {
                    month_grid(*month)
                } else {
                    let today = Local::now().date_naive();
                    (today, today + Days::new(1))
                };
                let midnight = |day: chrono::NaiveDate| -> Result<String> {
                    let local = Local
                        .from_local_datetime(&day.and_hms_opt(0, 0, 0).unwrap())
                        .earliest()
                        .context("날짜 범위 오류")?;
                    Ok(local
                        .with_timezone(&Utc)
                        .to_rfc3339_opts(SecondsFormat::Millis, true))
                };
                let mut args = json!({"first_day":start,"last_day":end,"start":midnight(start)?,"end":midnight(end)?});
                if matches!(self, Self::Today) {
                    query("today", args)?
                } else {
                    result.resources = query("unscheduled", json!({}))?;
                    // Paging the unassigned list must not hide dates on the grid.
                    let mut tasks = Vec::new();
                    args["limit"] = json!(200);
                    loop {
                        args["offset"] = json!(tasks.len());
                        let Value::Array(batch) = store.query("calendar", args.clone())? else {
                            anyhow::bail!("일정 목록을 읽을 수 없습니다");
                        };
                        let count = batch.len();
                        for task in batch {
                            let scheduled = local_day(&task["scheduled_at"]);
                            let due =
                                local_day(&task["due_at"]).filter(|day| Some(*day) != scheduled);
                            for day in scheduled.into_iter().chain(due) {
                                if (start..end).contains(&day) {
                                    result.days.entry(day).or_default().push(tasks.len());
                                }
                            }
                            tasks.push(task);
                        }
                        if count < 200 {
                            break;
                        }
                    }
                    Value::Array(tasks)
                }
            }
            Self::Tree(parent) => query("task_children", json!({"parent":parent}))?,
            Self::Board(project) => {
                let mut columns = json!({});
                for status in STATUSES {
                    columns[*status] = query(
                        "board",
                        json!({"status":status,"checks":true,"project":if project=="INBOX"{None}else{Some(project)}}),
                    )?;
                }
                columns
            }
            Self::Projects => query("projects", json!({}))?,
            Self::Search { scope, text } => query(scope, json!({"q":text}))?,
            Self::Graph => query("graph", json!({}))?,
            Self::Captures => {
                result.resources = query("settings", json!({}))?;
                query("captures", json!({}))?
            }
            Self::Queue => query("status", json!({}))?,
            Self::Task(id) => {
                result.children = query("task_children", json!({"parent":id}))?;
                result.resources = query("resources", json!({"id":id}))?;
                result.tables = query("excel_list", json!({"task":id}))?;
                for table in rows(&result.tables).take(4) {
                    let asset = text(table, "id");
                    let detail = store.query("excel_detail", json!({"id":asset,"limit":1}))?;
                    let thumbnail = if detail["has_image"] == true {
                        Some(std::sync::Arc::new(gpui_kit::Image::from_bytes(
                            gpui_kit::ImageFormat::Png,
                            store.excel_thumbnail(asset, detail["version_id"].as_str())?,
                        )))
                    } else {
                        None
                    };
                    let preview = rows(&detail["rows"])
                        .take(5)
                        .map(|r| {
                            rows(r)
                                .take(8)
                                .map(|c| text(c, "text"))
                                .collect::<Vec<_>>()
                                .join(" │ ")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    result
                        .inline_tables
                        .push((asset.into(), thumbnail, preview));
                }
                result.task.clone()
            }
            Self::Resource(id) => {
                result.resources = store.query("resource_notes", json!({"id":id}))?;
                let resource = query("resource", json!({"id":id}))?;
                if resource["resource_type"] == "IMAGE" {
                    result.image = Some(store.asset(id, true)?);
                } else if resource["source_type"] == "EXCEL" {
                    let detail = store.query("excel_detail", json!({"id":id,"limit":1}))?;
                    if detail["has_image"] == true {
                        result.image =
                            Some(store.excel_thumbnail(id, detail["version_id"].as_str())?);
                    } else {
                        result.tables = detail["rows"].clone();
                    }
                }
                resource
            }
            Self::Notes(q) => json!(store.notes(q)?),
            Self::Note(path) | Self::LinkedNote { path, .. } => {
                let mut links =
                    store.query("note_links", json!({"path":path,"include_text":true}))?;
                if let Self::LinkedNote { document_id, .. } = self {
                    ensure!(
                        links["document_id"] == document_id.as_str(),
                        "문서가 바뀌었습니다. 연결 목록을 다시 불러오세요."
                    );
                }
                if path.ends_with(".md") {
                    for capture in
                        rows(&links["resources"]).filter(|r| r["resource_type"] == "IMAGE")
                    {
                        let id = text(capture, "id");
                        if let Ok(bytes) = store.asset(id, true) {
                            let image =
                                gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, bytes);
                            result.inline_tables.push((
                                id.into(),
                                Some(std::sync::Arc::new(image)),
                                text(capture, "title").into(),
                            ));
                        }
                    }
                }
                links["path"] = json!(path);
                links["versions"] = json!(store.note_versions(path)?);
                links["backlinks"] = json!(store.backlinks(path)?);
                links
            }
            Self::Document(path) => query("document", json!({"path":path}))?,
            Self::Mail(id) => query("rag_document", json!({"id":id}))?,
            Self::Excel {
                id, version, full, ..
            } => {
                result.resources = store.query("resource_notes", json!({"id":id}))?;
                let detail = query("excel_detail", json!({"id":id,"version":version}))?;
                if detail["has_image"] == true {
                    let selected = detail["version_id"].as_str();
                    result.image = Some(if *full {
                        store.excel_image(id, selected)?
                    } else {
                        store.excel_thumbnail(id, selected)?
                    });
                }
                detail
            }
            Self::Contract(id) => {
                result.resources = store.query("contract_plugins", json!({"limit":100}))?;
                query("contract_detail", json!({"id":id}))?
            }
            Self::Spec { task, id } => query("contract_spec", json!({"task":task,"id":id}))?,
            Self::History(id) => query("timeline", json!({"id":id}))?,
            Self::TaskTab {
                id,
                tab: "하위 업무",
            } => query("task_children", json!({"parent":id}))?,
            Self::TaskTab { id, tab } => query(
                match *tab {
                    "관계" => "relations",
                    "컨텍스트" => "context",
                    "제안" => "proposals",
                    _ => "resources",
                },
                json!({"id":id}),
            )?,
            Self::Run { id, .. } => query("contract_run", json!({"id":id}))?,
            Self::Settings => query("settings", json!({}))?,
            Self::Compose(_) | Self::Palette => Value::Null,
        };
        Ok(result)
    }
}

pub const EMPTY_JOB: &str = "job_title: ''\njob_contents: ''\nrelated_subjects: []\nsub_jobs: []\n";

pub fn parse_job(source: &str) -> Result<Value> {
    ensure!(source.len() <= 200_000, "YAML은 최대 200KB입니다");
    for item in granit_parser::Parser::new_from_str(source) {
        let (event, _) = item.map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(
            !matches!(event, granit_parser::Event::Alias(_)),
            "업무 YAML에는 별칭을 사용할 수 없습니다"
        );
    }
    // Mapping deserialization rejects duplicate keys before converting into JSON.
    let yaml: serde_yaml_ng::Value = serde_yaml_ng::from_str(source)?;
    let job = serde_json::to_value(yaml)?;
    ensure!(job.is_object(), "업무는 YAML 맵이어야 합니다");
    ensure!(
        !(job.get("job_title").is_some() && job.get("job_tilte").is_some()),
        "job_title과 job_tilte를 함께 사용할 수 없습니다"
    );
    Ok(job)
}

pub fn job_node<'a>(mut job: &'a mut Value, path: &[usize]) -> Result<&'a mut Value> {
    for &index in path {
        job = job
            .get_mut("sub_jobs")
            .and_then(|v| v.get_mut(index))
            .context("선택한 하위 업무가 없습니다")?;
    }
    ensure!(job.is_object(), "선택한 업무는 맵이어야 합니다");
    Ok(job)
}

pub fn value_edit(source: &str, path: &[usize], title: &str, contents: &str) -> Result<String> {
    let mut job = parse_job(source)?;
    let node = job_node(&mut job, path)?;
    let key = if node.get("job_tilte").is_some() {
        "job_tilte"
    } else {
        "job_title"
    };
    if text(node, key) == title && text(node, "job_contents") == contents {
        return Ok(source.into());
    }
    node[key] = json!(title);
    node["job_contents"] = json!(contents);
    Ok(serde_yaml_ng::to_string(&job)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn calendar_covers_whole_weeks_across_year_and_leap_boundaries() {
        let date = |s: &str| s.parse::<NaiveDate>().unwrap();
        for (day, start, end) in [
            ("2024-02-29", "2024-01-28", "2024-03-03"),
            ("2025-03-01", "2025-02-23", "2025-04-06"),
            ("2026-02-15", "2026-02-01", "2026-03-01"),
            ("2026-12-31", "2026-11-29", "2027-01-03"),
        ] {
            assert_eq!(month_grid(date(day)), (date(start), date(end)));
        }
    }

    #[test]
    fn calendar_keeps_every_date_when_paging_unassigned_tasks() {
        let root = std::env::temp_dir().join(format!("todo-month-{}", uuid::Uuid::new_v4()));
        let store = Store::open(root.clone()).unwrap();
        let day = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
        for i in 0..201 {
            let due = if i == 200 { "2024-03-01" } else { "2024-02-29" };
            store
                .command(json!({
                    "op":"create_task","key":uuid::Uuid::new_v4(),
                    "fields":{"title":format!("일정 {i}"),"scheduled_at":day,"due_at":due}
                }))
                .unwrap();
        }
        let data = Page::Calendar(day).load(&store, PAGE).unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(data.days[&day].len(), 201);
        assert_eq!(data.days[&(day + Days::new(1))].len(), 1);
    }

    #[test]
    fn stale_document_navigation_never_opens_the_next_occupant() -> Result<()> {
        let root = std::env::temp_dir().join(format!("todo-linked-{}", uuid::Uuid::new_v4()));
        let store = Store::open(root.clone())?;
        let path = "linked.md";
        store.save_document(path, None, "original")?;
        let metadata = store.query("note_links", json!({"path":path}))?;
        let page = Page::LinkedNote {
            path: path.into(),
            document_id: text(&metadata, "document_id").into(),
        };
        assert_eq!(page.load(&store, 0)?.data["text"], "original");
        std::fs::remove_file(root.join("Notes").join(path))?;
        store.save_document(path, None, "replacement")?;
        assert!(page.load(&store, 0).is_err());
        drop(store);
        std::fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn child_edit_preserves_root_and_legacy_title_and_rejects_aliases() {
        let source =
            "job_title: root\nsub_jobs:\n  - job_tilte: child\n    lifecycle: persistent\n";
        let result = parse_job(&value_edit(source, &[0], "하위", "수정").unwrap()).unwrap();
        assert_eq!(result["job_title"], "root");
        assert_eq!(
            result["sub_jobs"][0],
            json!({"job_tilte":"하위","job_contents":"수정","lifecycle":"persistent"})
        );
        assert!(parse_job("job_title: &a demo\njob_contents: *a").is_err());
        assert!(parse_job("job_title: a\njob_title: b").is_err());
    }
}
