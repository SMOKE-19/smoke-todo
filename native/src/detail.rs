use super::*;
use smoke_todo_core::Status;
use workspace::{STATUSES, rows};

pub fn verdict_color(value: &str, cx: &Cx) -> Hsla {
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

impl Console {
    pub(super) fn verdicts(&self, summary: &Value, compact: bool, cx: &Cx) -> Div {
        let mut bar = toolbar().gap_2();
        if let Some(counts) = summary["counts"].as_object() {
            for (current, count) in counts {
                let label = muted(format!("{} {count}", current_label(current)), cx)
                    .text_color(verdict_color(current, cx));
                bar = bar.child(if compact {
                    label
                } else {
                    label.rounded_md().bg(cx.theme().secondary).p_2()
                });
            }
        }
        bar
    }

    pub(super) fn moves(&self, task: &Value, cx: &Cx) -> Div {
        let mut bar = toolbar().gap_1();
        let Ok(from) = serde_json::from_value::<Status>(task["status"].clone()) else {
            return bar;
        };
        for &status in STATUSES {
            let to = serde_json::from_value::<Status>(json!(status)).unwrap();
            if from.allows(to) || (from == Status::Archived && task["archived_from"] == status) {
                bar = bar.child(self.operation(
                    format!("→ {}", display(status)),
                    "move_task",
                    json!({"id":task["id"],"revision":task["revision"],"status":status}),
                    cx,
                ));
            }
        }
        bar
    }

    pub(super) fn properties(&self, task: &Value, summary: &Value, cx: &Cx) -> Div {
        let mut pane = stack().gap_3().child(section("업무 속성"));
        for (name, value) in [
            ("수행 상태", display(text(task, "status")).to_owned()),
            ("우선순위", display(text(task, "priority")).to_owned()),
            ("프로젝트", self.project(text(task, "project_id"))),
            ("예정일", local_time(text(task, "scheduled_at"))),
            ("마감일", local_time(text(task, "due_at"))),
            ("업무 유형", display(text(task, "lifecycle")).into()),
            ("리비전", format!("r{}", task["revision"])),
        ] {
            pane = pane.child(
                div()
                    .flex()
                    .child(muted(name, cx).w(px(78.)).flex_shrink_0())
                    .child(div().flex_1().min_w_0().child(if value.is_empty() {
                        "미지정".into()
                    } else {
                        value
                    })),
            );
        }
        if task["parent_id"].is_string() {
            pane = pane.child(muted(
                if task["required_child"] == false {
                    "선택 하위 업무"
                } else {
                    "필수 하위 업무"
                },
                cx,
            ));
        }
        pane.child(
            div()
                .pt_3()
                .border_t_1()
                .border_color(cx.theme().border)
                .child(muted(
                    format!("현재 검증 상태   ·   채택 명세 v{}", summary["number"]),
                    cx,
                )),
        )
        .child(self.verdicts(summary, true, cx))
        .child(muted(
            if rows(&summary["checks"]).next().is_none() {
                "등록한 검증 조건 없음"
            } else {
                "검증 결과는 수행 상태를 변경하지 않습니다."
            },
            cx,
        ))
    }

    pub(super) fn picker(&self, cx: &Cx) -> Div {
        stack()
            .child(Input::new(&self.search))
            .child(
                self.button("업무 검색 · 제목 또는 ID", cx, |s, _, c| {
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
                })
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
                self.button("업무 ID 복사", cx, move |_, _, c| {
                    c.write_to_clipboard(ClipboardItem::new_string(id.clone()));
                    Ok(())
                })
                .icon(IconName::Copy),
            )
            .child(section("다른 업무로 병합"))
            .child(self.picker(cx));
        for item in rows(&self.ui.picks).filter(|p| p["id"] != task["id"]) {
            let mut request = args.clone();
            request["into"] = item["id"].clone();
            let target = format!("{} · {}", text(item, "title"), text(item, "id"));
            pane = pane.child(self.button(text(item, "title"), cx, move |s, w, c| {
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
            }));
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
        for (i, (name, page)) in [
            ("개요", Page::Task(id.into())),
            (
                "하위 업무",
                Page::TaskTab {
                    id: id.into(),
                    tab: "하위 업무",
                },
            ),
            (
                "자료",
                Page::TaskTab {
                    id: id.into(),
                    tab: "자료",
                },
            ),
            ("명세 · 검증", Page::Contract(id.into())),
            ("이력", Page::History(id.into())),
        ]
        .into_iter()
        .enumerate()
        {
            let btn = self.link(name, page, cx).ghost();
            tabs = tabs.child(if active == i {
                div().border_b_2().border_color(cx.theme().ring).child(btn)
            } else {
                div().child(btn)
            });
        }
        let mut props = stack()
            .bg(cx.theme().sidebar)
            .rounded_md()
            .p_4()
            .gap_3()
            .child(self.properties(task, summary, cx))
            .child(self.moves(task, cx))
            .child(self.toggle("고급 정보", true, cx));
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
                            .child(text(task, "title").to_owned()),
                    )
                    .child(
                        muted(display(text(task, "status")), cx)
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
                self.button("업무 속성", cx, |s, _, _| {
                    s.ui.properties_open = !s.ui.properties_open;
                    Ok(())
                })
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
