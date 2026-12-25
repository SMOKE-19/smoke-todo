use crate::{
    detail::{current_label, verdict_color},
    forest::{display, local_time},
    workspace::{rows, text},
};
use chrono::NaiveDate;
use serde_json::{Map, Value, json};
use smoke_ui::{
    components::{badge, muted, property, section, stack, toolbar},
    kit::{
        component::{ActiveTheme, IconName},
        *,
    },
    layout::{Density, Layout},
};

// Title, child requirements and current verification are not layout fields.
const FIELDS: &[&str] = &[
    "project",
    "priority",
    "scheduled_at",
    "due_at",
    "children",
    "estimated_minutes",
    "status",
    "lifecycle",
    "revision",
];

pub(super) fn parse_layout(source: &str) -> Result<Layout, String> {
    Layout::parse(source, FIELDS, FIELDS)
}

pub(super) fn default_layout() -> Layout {
    parse_layout(include_str!("../layouts/r02.json")).expect("built-in R02 layout")
}

pub(super) fn compact_layout() -> Layout {
    parse_layout(include_str!("../layouts/compact.json")).expect("built-in compact layout")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Placement {
    Board,
    Agenda,
    Unscheduled,
}

impl Placement {
    pub(super) fn action_id(self, id: &str) -> String {
        match self {
            Self::Board => format!("board:{id}:select"),
            Self::Agenda => format!("calendar-agenda:{id}:open"),
            Self::Unscheduled => format!("calendar-unscheduled:{id}:open"),
        }
    }
}

// Capture the revision seen by the user, not whatever revision is loaded by drop time.
#[derive(Clone)]
pub(super) struct TaskKey {
    pub id: SharedString,
    revision: Option<i64>,
}

impl TaskKey {
    pub(super) fn from_row(row: &Value) -> Self {
        Self {
            id: text(row, "id").to_owned().into(),
            revision: row["revision"].as_i64(),
        }
    }

    pub(super) fn move_args(&self, status: &str, before: Option<&str>) -> Value {
        json!({"id":&*self.id,"revision":self.revision,"status":status,"before_id":before})
    }

    pub(super) fn schedule_args(&self, day: NaiveDate) -> Value {
        json!({"id":&*self.id,"revision":self.revision,"fields":{"scheduled_at":day}})
    }
}

pub(super) struct Verification<'a> {
    number: Option<i64>,
    counts: Option<&'a Map<String, Value>>,
    has_checks: bool,
}

impl<'a> Verification<'a> {
    pub(super) fn new(summary: &'a Value) -> Self {
        let counts = summary["counts"].as_object();
        Self {
            number: summary["number"].as_i64(),
            counts,
            has_checks: counts.is_some_and(|counts| !counts.is_empty())
                || rows(&summary["checks"]).next().is_some(),
        }
    }

    // Only the core's current counts are authoritative. A previous PASS can still
    // be present in last_verdict after a timeout or a pinned-input mismatch.
    fn labels(&self) -> impl Iterator<Item = (&str, String)> {
        self.counts
            .into_iter()
            .flatten()
            .map(|(state, count)| (state.as_str(), format!("{} {count}", current_label(state))))
    }

    pub(super) fn badges(&self, compact: bool, cx: &App) -> Div {
        toolbar().gap_2().children(
            self.labels()
                .map(|(state, label)| badge(label, verdict_color(state, cx), compact, cx)),
        )
    }
}

/// Borrow the snapshot for one render. Only the event target and visible text
/// outlive it; the same projection is used for the board and detail.
pub(super) struct TaskCard<'a> {
    pub key: TaskKey,
    pub title: SharedString,
    pub status: &'a str,
    pub archived_from: &'a str,
    objective: &'a str,
    project_id: &'a str,
    project_title: &'a str,
    projects: &'a Value,
    priority: &'a str,
    scheduled_at: &'a str,
    due_at: &'a str,
    children: Option<u64>,
    completed: u64,
    estimated_minutes: Option<u64>,
    lifecycle: &'a str,
    required_child: Option<bool>,
    verification: Verification<'a>,
}

impl<'a> TaskCard<'a> {
    pub(super) fn new(task: &'a Value, summary: &'a Value, projects: &'a Value) -> Self {
        Self {
            key: TaskKey::from_row(task),
            title: task["title"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("제목 없음")
                .to_owned()
                .into(),
            status: text(task, "status"),
            archived_from: text(task, "archived_from"),
            objective: text(task, "objective"),
            project_id: text(task, "project_id"),
            project_title: text(task, "project_title"),
            projects,
            priority: text(task, "priority"),
            scheduled_at: text(task, "scheduled_at"),
            due_at: text(task, "due_at"),
            children: task["children"].as_u64(),
            completed: task["completed"].as_u64().unwrap_or(0),
            estimated_minutes: task["estimated_minutes"].as_u64(),
            lifecycle: text(task, "lifecycle"),
            required_child: task["parent_id"]
                .is_string()
                .then(|| task["required_child"] != false),
            verification: Verification::new(summary),
        }
    }

    fn project(&self) -> &str {
        if self.project_id.is_empty() || !self.project_title.is_empty() {
            return self.project_title;
        }
        rows(self.projects)
            .find(|p| p["id"] == self.project_id)
            .map(|p| text(p, "title"))
            .unwrap_or_default()
    }

    fn fields<'b>(
        &'b self,
        group: &'b [String],
        card: bool,
    ) -> impl Iterator<Item = (&'b str, &'static str, String)> {
        group.iter().filter_map(move |id| {
            let (label, mut value) = match id.as_str() {
                "status" => ("수행 상태", display(self.status).to_owned()),
                "priority" if card && self.priority == "NORMAL" => return None,
                "priority" => ("우선순위", display(self.priority).to_owned()),
                "project" => ("프로젝트", self.project().to_owned()),
                "scheduled_at" => ("예정일", date_label(self.scheduled_at, "예정", card)),
                "due_at" => ("마감일", date_label(self.due_at, "마감", card)),
                "children" => {
                    let count = self.children?;
                    if card && count == 0 {
                        return None;
                    }
                    let prefix = if card { "하위 " } else { "" };
                    ("하위 업무", format!("{prefix}{}/{count}", self.completed))
                }
                "estimated_minutes" => {
                    let prefix = if card { "예상 " } else { "" };
                    let minutes = self.estimated_minutes.map(|n| format!("{prefix}{n}분"));
                    ("예상 시간", minutes.unwrap_or_default())
                }
                "lifecycle" => ("업무 유형", display(self.lifecycle).to_owned()),
                "revision" => (
                    "리비전",
                    self.key
                        .revision
                        .map(|n| format!("r{n}"))
                        .unwrap_or_default(),
                ),
                _ => unreachable!("validated layout field"),
            };
            if value.is_empty() {
                if card && id != "project" {
                    return None;
                }
                if !card {
                    value = "미지정".into();
                }
            }
            Some((id.as_str(), label, value))
        })
    }

    fn hidden_urgent(&self, groups: &[Vec<String>]) -> bool {
        self.priority == "URGENT" && !groups.iter().flatten().any(|id| id == "priority")
    }

    fn card_group(&self, group: &[String], selected: bool, cx: &App) -> Option<Div> {
        let mut row = toolbar().gap_1();
        let mut populated = false;
        let mut mark = selected;
        for (id, _, value) in self.fields(group, true) {
            populated = true;
            let item = match id {
                "project" => muted(value, cx).min_w_0().flex_1().truncate(),
                "priority" => muted(value, cx).text_color(if self.priority == "URGENT" {
                    cx.theme().danger
                } else {
                    cx.theme().warning
                }),
                _ => muted(value, cx),
            };
            row = row.child(item);
            if mark && id == "project" {
                row = row.child(IconName::Check);
                mark = false;
            }
        }
        if mark {
            row = row.child(IconName::Check);
        }
        (populated || selected).then_some(row)
    }

    pub(super) fn card(&self, layout: &Layout, place: Placement, selected: bool, cx: &App) -> Div {
        let t = cx.theme();
        let mut card = stack()
            .min_w_0()
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { t.ring } else { t.border })
            .bg(if selected { t.accent } else { t.secondary });
        card = match layout.density {
            Density::Regular => card.gap_1().p_3(),
            Density::Compact => card.gap(px(2.)).p_2(),
        };
        // The first group is the board header. Calendar cards only share the
        // title and metadata groups, preserving the uncluttered R02 agenda.
        if place == Placement::Board {
            if layout.density == Density::Regular {
                card = card.min_h(px(100.));
            }
            let header = layout.card.first().map(Vec::as_slice).unwrap_or_default();
            card = card.children(self.card_group(header, selected, cx));
            if self.hidden_urgent(&layout.card) {
                card = card.child(badge(display("URGENT"), t.danger, true, cx));
            }
        }
        card.child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(self.title.clone()),
        )
        .children(
            layout
                .card
                .iter()
                .skip(1)
                .filter_map(|group| self.card_group(group, false, cx)),
        )
        .child(self.verification.badges(true, cx))
    }

    pub(super) fn properties(&self, layout: &Layout, cx: &App) -> Div {
        let compact = layout.density == Density::Compact;
        let mut pane = stack().gap_3().child(section("업무 속성"));
        if compact {
            pane = pane.gap_1();
        }
        let mut first = true;
        for group in &layout.inspector {
            let mut fields = self.fields(group, false).peekable();
            if fields.peek().is_none() {
                continue;
            }
            let mut block = if compact {
                stack().gap_1()
            } else {
                stack().gap_3()
            };
            if !first {
                block = block.pt_1().border_t_1().border_color(cx.theme().border);
            }
            first = false;
            pane = pane
                .child(block.children(fields.map(|(_, label, value)| property(label, value, cx))));
        }
        if self.hidden_urgent(&layout.inspector) {
            pane = pane.child(badge(display("URGENT"), cx.theme().danger, true, cx));
        }
        if let Some(required) = self.required_child {
            pane = pane.child(muted(
                if required {
                    "필수 하위 업무"
                } else {
                    "선택 하위 업무"
                },
                cx,
            ));
        }
        let heading = match self.verification.number {
            Some(number) => format!("현재 검증 상태   ·   채택 명세 v{number}"),
            None => "현재 검증 상태".into(),
        };
        pane.child(
            div()
                .pt_3()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(muted(heading, cx)),
        )
        .child(self.verification.badges(true, cx))
        .child(muted(
            if self.verification.has_checks {
                "검증 결과는 수행 상태를 변경하지 않습니다."
            } else {
                "등록한 검증 조건 없음"
            },
            cx,
        ))
    }

    pub(super) fn inspector(&self, layout: &Layout, cx: &App) -> Div {
        let body = match layout.density {
            Density::Regular => stack().gap_3(),
            Density::Compact => stack().gap_1(),
        };
        body.min_w_0()
            .child(section(self.title.to_string()))
            .child(self.objective.to_owned())
            .child(self.properties(layout, cx))
    }
}

fn date_label(value: &str, prefix: &str, card: bool) -> String {
    if value.is_empty() {
        return String::new();
    }
    if card && value.len() == 10 {
        return format!("{prefix} {}", value.get(5..).unwrap_or(value));
    }
    let local = local_time(value);
    if card {
        format!("{prefix} {}", local.get(5..10).unwrap_or(&local))
    } else {
        local
    }
}
