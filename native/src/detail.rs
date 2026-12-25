use super::*;
use serde::{Deserialize, de::IntoDeserializer};
use smoke_todo_core::Status;
use smoke_todo_core::application::STATUSES;
use smoke_ui::components::toolbar;
use task_surface::{TaskCard, Verification};
use workspace::rows;

pub fn verdict_color(value: &str, cx: &App) -> Hsla {
    let t = cx.theme();
    match value {
        "PASS" => t.success,
        "FAIL" => t.danger,
        "UNKNOWN" | "recheck" | "evidence_mismatch" => t.warning,
        _ => t.muted_foreground,
    }
}

pub fn current_label(current: &str) -> &str {
    match current {
        "not_run" => "미실행",
        "unconfigured" => "검증기 미설정",
        "evidence_mismatch" => "증거 불일치 · 재확인 필요",
        "recheck" => "재확인 필요",
        "UNKNOWN" => "UNKNOWN (판단 불가)",
        _ => display(current),
    }
}

pub fn run_state(run: &Value) -> &str {
    match text(run, "state") {
        "errored" => match text(run, "error") {
            "TIMEOUT" => "시간 초과",
            "EVIDENCE_CHANGED" | "INPUT_CHANGED" => "증거 불일치",
            error if error.starts_with("INTERRUPTED") => "실행 중단",
            _ => "실행 오류",
        },
        "" => "미실행",
        state => display(state),
    }
}

pub fn verification_time(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|_| value.into())
}

pub(super) enum Movement<'a> {
    To(&'static str),
    Up(&'a str),
    Down(Option<&'a str>),
}

fn parse_status(value: &str) -> Result<Status, serde::de::value::Error> {
    Status::deserialize(value.into_deserializer())
}

impl Console {
    pub(super) fn verdicts(&self, summary: &Value, compact: bool, cx: &Cx) -> Div {
        Verification::new(summary).badges(compact, cx)
    }

    pub(super) fn move_button(
        &self,
        surface: &str,
        task: &TaskCard,
        movement: Movement,
        cx: &Cx,
    ) -> Button {
        let (action, label, status, before) = match movement {
            Movement::To(to) => (to, format!("→ {}", display(to)), to, None),
            Movement::Up(id) => ("up", "위로".into(), task.status, Some(id)),
            Movement::Down(id) => ("down", "아래로".into(), task.status, id),
        };
        let key = task.key.clone();
        let status = status.to_owned();
        let before = before.map(str::to_owned);
        self.action_button(
            format!("{surface}:{}:move:{action}", key.id),
            label,
            cx,
            move |s, w, c| {
                s.drop_card(&key, &status, before.as_deref(), w, c);
                Ok(())
            },
        )
    }

    pub(super) fn moves(&self, surface: &str, task: &TaskCard, cx: &Cx) -> Div {
        let mut bar = toolbar().gap_1();
        let Ok(from) = parse_status(task.status) else {
            return bar;
        };
        for &status in STATUSES {
            let to = parse_status(status).expect("registered status");
            if from.allows(to) || (from == Status::Archived && task.archived_from == status) {
                bar = bar.child(self.move_button(surface, task, Movement::To(status), cx));
            }
        }
        bar
    }

    pub(super) fn picker(&self, cx: &Cx) -> Div {
        let search_id = match self.page.task_id() {
            Some(id) => format!("detail:{id}:picker:search"),
            None => "picker:search".into(),
        };
        stack()
            .child(Input::new(&self.search))
            .child(
                self.action_button(
                    search_id,
                    "업무 검색 · 제목 또는 ID",
                    cx,
                    |s, _, c| {
                        let q = s.search.read(c).value().to_string();
                        let store = s.store.clone();
                        let generation = s.generation;
                        let job = c.background_executor().spawn(async move {
                            store.query("task_picker", json!({"q":q,"limit":20}))
                        });
                        c.spawn(async move |weak, c| {
                            let result = job.await;
                            let _ = weak.update(c, |s, c| {
                                if generation != s.generation {
                                    return;
                                }
                                match result {
                                    Ok(v) => s.ui.picks = v,
                                    Err(e) => s.notice = e.to_string(),
                                }
                                c.notify();
                            });
                        })
                        .detach();
                        Ok(())
                    },
                )
                .icon(IconName::Search),
            )
            .children(
                self.ui
                    .picks
                    .as_array()
                    .is_some_and(Vec::is_empty)
                    .then(|| muted("검색 결과 없음", cx)),
            )
    }

    fn advanced_task(&self, task: &Value, cx: &Cx) -> Div {
        let id = text(task, "id").to_owned();
        let args = json!({"id":id,"revision":task["revision"]});
        let mut pane = stack()
            .child(id.clone())
            .child(
                self.action_button(
                    format!("detail:{id}:copy-id"),
                    "업무 ID 복사",
                    cx,
                    move |_, _, c| {
                        c.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                        Ok(())
                    },
                )
                .icon(IconName::Copy),
            )
            .child(section("다른 업무로 병합"))
            .child(self.picker(cx));
        for item in rows(&self.ui.picks).filter(|p| p["id"] != task["id"]) {
            let mut request = args.clone();
            request["into"] = item["id"].clone();
            let target = format!("{} · {}", text(item, "title"), text(item, "id"));
            let action_id = format!("detail:{}:merge:{}", text(task, "id"), text(item, "id"));
            pane = pane.child(self.action_button(
                action_id,
                text(item, "title"),
                cx,
                move |s, w, c| {
                    let args = request.clone();
                    s.form(
                        &format!("{target}에 병합하려면 ‘병합’을 입력하세요."),
                        String::new(),
                        move |store, input| {
                            ensure!(input.trim() == "병합", "확인 문구가 다릅니다");
                            command(store, "merge_task", args.clone())?;
                            Ok(json!({"return_to_task":args["into"]}))
                        },
                        w,
                        c,
                    );
                    Ok(())
                },
            ));
        }
        pane
    }

    pub(super) fn detail(&self, cx: &Cx) -> Div {
        let task = &self.data.task;
        let id = text(task, "id");
        let summary = if matches!(self.page, Page::Contract(_)) {
            &self.data.data
        } else {
            &self.data.summary
        };
        let active = match self.page {
            Page::Task(_) => 0,
            Page::TaskTab {
                tab: "하위 업무",
            ..
            } => 1,
            Page::TaskTab { .. } => 2,
            Page::History(_) => 4,
            _ => 3,
        };
        let mut tabs = toolbar()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .pb_2();
        for (i, (tab_id, name, page)) in [
            ("overview", "개요", Page::Task(id.into())),
            (
                "children",
                "하위 업무",
                Page::TaskTab {
                    id: id.into(),
                    tab: "하위 업무",
                },
            ),
            (
                "resources",
                "자료",
                Page::TaskTab {
                    id: id.into(),
                    tab: "자료",
                },
            ),
            ("contract", "명세 · 검증", Page::Contract(id.into())),
            ("history", "이력", Page::History(id.into())),
        ]
        .into_iter()
        .enumerate()
        {
            let btn = self
                .action_button(
                    format!("detail:{id}:tab:{tab_id}"),
                    name,
                    cx,
                    move |s, w, c| s.go(page.clone(), w, c),
                )
                .ghost();
            tabs = tabs.child(if active == i {
                div().border_b_2().border_color(cx.theme().ring).child(btn)
            } else {
                div().child(btn)
            });
        }
        let card = TaskCard::new(task, summary, &self.data.projects);
        let advanced = self
            .action_button(
                format!("detail:{id}:advanced"),
                "고급 정보",
                cx,
                |s, _, _| {
                    s.ui.advanced = !s.ui.advanced;
                    Ok(())
                },
            )
            .ghost()
            .icon(if self.ui.advanced {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            });
        let mut props = stack()
            .bg(cx.theme().sidebar)
            .rounded_md()
            .p_4()
            .gap_3()
            .child(card.properties(&self.layout_config.active, cx))
            .child(self.moves("detail", &card, cx))
            .child(advanced);
        if self.ui.advanced {
            props = props.child(self.advanced_task(task, cx));
        }
        let mut main = stack()
            .flex_1()
            .min_w_0()
            .gap_4()
            .child(
                toolbar()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(23.))
                            .child(card.title),
                    )
                    .child(
                        muted(display(card.status), cx)
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().ring)
                            .rounded_md()
                            .p_2(),
                    )
                    .child(self.edit_task(id, task, cx)),
            )
            .child(tabs);
        if self.ui.compact {
            main = main.child(
                self.action_button(
                    format!("detail:{id}:properties"),
                    "업무 속성",
                    cx,
                    |s, _, _| {
                        s.ui.properties_open = !s.ui.properties_open;
                        Ok(())
                    },
                )
                .icon(IconName::PanelRight),
            );
            if self.ui.properties_open {
                main = main.child(props);
            }
            return main.child(self.page_view(cx));
        }
        div()
            .flex()
            .gap_4()
            .items_start()
            .child(main.child(self.page_view(cx)))
            .child(props.w(px(300.)).flex_shrink_0())
    }
}
