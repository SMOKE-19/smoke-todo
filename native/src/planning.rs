use super::*;
use workspace::{PAGE, STATUSES, rows};

#[derive(Clone)]
struct Card(Value);

impl Render for Card {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .bg(cx.theme().background)
            .p_2()
            .child(text(&self.0, "title").to_owned())
    }
}

impl Console {
    pub(super) fn relationship_map(&self, data: &Value, cx: &Cx) -> Div {
        let nodes = rows(&data["nodes"]).take(PAGE).collect::<Vec<_>>();
        let mut positions = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            positions.insert(
                text(node, "id"),
                point(
                    px(85. + 185. * (i % 4) as f32),
                    px(28. + 70. * (i / 4) as f32),
                ),
            );
        }
        let lines = rows(&data["edges"])
            .filter_map(|edge| {
                Some((
                    *positions.get(text(edge, "from"))?,
                    *positions.get(text(edge, "to"))?,
                ))
            })
            .collect::<Vec<_>>();
        let mut map = div()
            .relative()
            .w(px(745.))
            .h(px(70. * nodes.len().div_ceil(4) as f32))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, w, _| {
                        for (from, to) in &lines {
                            let mut line = PathBuilder::stroke(px(2.));
                            line.move_to(bounds.origin + *from);
                            line.line_to(bounds.origin + *to);
                            if let Ok(path) = line.build() {
                                w.paint_path(path, rgb(0x589bb8));
                            }
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        for node in nodes {
            let pos = positions[text(node, "id")];
            map = map.child(
                div()
                    .absolute()
                    .left(pos.x - px(80.))
                    .top(pos.y - px(16.))
                    .w(px(160.))
                    .overflow_hidden()
                    .child(self.link(text(node, "title"), Page::Task(text(node, "id").into()), cx)),
            );
        }
        div().child(div().id("graph-scroll").overflow_x_scroll().child(map))
    }
    fn card(&self, row: &Value, cx: &Cx) -> Stateful<Div> {
        let t = cx.theme();
        let task = text(row, "id").to_owned();
        let board = matches!(self.page, Page::Board(_));
        let selected = board && self.ui.selected.as_ref() == Some(&task);
        let mut header = toolbar().gap_1().child(
            muted(self.project(text(row, "project_id")), cx)
                .flex_1()
                .truncate(),
        );
        if selected {
            header = header.child(IconName::Check);
        }
        if let p @ ("HIGH" | "URGENT" | "LOW") = text(row, "priority") {
            header = header.child(muted(display(p), cx).text_color(if p == "URGENT" {
                t.danger
            } else {
                t.warning
            }));
        }
        let mut meta = toolbar().gap_1();
        for (field, label) in [("scheduled_at", "예정"), ("due_at", "마감")] {
            if let Some(date) = row[field].as_str() {
                let date = local_time(date);
                meta = meta.child(muted(
                    format!("{label} {}", date.get(5..10).unwrap_or(&date)),
                    cx,
                ));
            }
        }
        if row["children"].as_u64().unwrap_or(0) > 0 {
            meta = meta.child(muted(
                format!("하위 {}/{}", row["completed"], row["children"]),
                cx,
            ));
        }
        let hover = t.list_hover;
        let ring = t.ring;
        let activate = move |s: &mut Console, w: &mut Window, c: &mut Cx| {
            if s.saving {
                return;
            }
            if board {
                s.ui.selected = Some(task.clone());
                c.notify();
            } else if let Err(e) = s.go(Page::Task(task.clone()), w, c) {
                s.notice = e.to_string();
            }
        };
        let key_activate = activate.clone();
        let mut card = stack()
            .gap_1()
            .min_w_0()
            .rounded(px(6.))
            .p_3()
            .border_1()
            .border_color(if selected { ring } else { t.border })
            .bg(if selected { t.accent } else { t.secondary });
        if board {
            card = card.min_h(px(100.)).child(header);
        }
        card.child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text(row, "title").to_owned()),
        )
        .child(meta)
        .child(self.verdicts(&row["summary"], true, cx))
        .id(SharedString::from(text(row, "id").to_owned()))
        .focusable()
        .tab_index(0)
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
        .focus(move |d| d.border_color(ring))
        .drag_over::<Card>(move |d, _, _, _| d.border_t_2().border_color(ring))
        .on_click(cx.listener(move |s, _, w, c| activate(s, w, c)))
        .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, c| {
            if e.keystroke.key == "enter" {
                key_activate(s, w, c);
                c.stop_propagation();
            }
        }))
        .on_drag(Card(row.clone()), |card, _, _, c| c.new(|_| card.clone()))
    }

    pub(super) fn board(&self, cx: &Cx) -> Div {
        let Page::Board(project) = &self.page else {
            unreachable!()
        };
        let t = cx.theme();
        let visible = if self.ui.show_closed { 7 } else { 4 };
        // Give the scroll container a measurable child even when the flex
        // columns cannot shrink to the available width.
        let mut columns = div()
            .flex()
            .gap_3()
            .items_start()
            .w_full()
            .min_w(px((visible * 166 + (visible - 1) * 12) as f32));
        let mut count = 0;
        let mut shown = 0;
        for &status in STATUSES.iter().take(visible) {
            let cards = &self.data.data[status];
            let n = rows(cards).count();
            count = count.max(n);
            shown += n.min(PAGE);
            let dot = match status {
                "TODO" => t.info,
                "IN_PROGRESS" => t.warning,
                "DONE" => t.success,
                _ => t.muted_foreground,
            };
            let mut col = stack()
                .flex_1()
                .min_w(px(166.))
                .min_h(px(360.))
                .p_2()
                .rounded(px(7.))
                .bg(t.sidebar)
                .border_1()
                .border_color(t.border)
                .child(
                    toolbar()
                        .px_1()
                        .h(px(26.))
                        .child(div().rounded_full().size(px(8.)).bg(dot))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(display(status)),
                        )
                        .child(muted(
                            format!("{}{}", n.min(PAGE), if n > PAGE { "+" } else { "" }),
                            cx,
                        )),
                );
            for row in rows(cards).take(PAGE) {
                let before = row["id"].clone();
                col = col.child(self.card(row, cx).on_drop(cx.listener(
                    move |s, drag: &Card, w, c| {
                        c.stop_propagation();
                        if drag.0["id"] != before {
                            s.drop_card(&drag.0, status, Some(before.clone()), w, c);
                        }
                    },
                )));
            }
            if n == 0 {
                col = col.child(muted("업무 없음", cx).px_2().py_3());
            }
            if status == "INBOX" {
                col = col.child(
                    self.link("업무 추가", Page::Compose(None), cx)
                        .ghost()
                        .icon(IconName::Plus),
                );
            }
            let ring = t.ring;
            columns = columns.child(
                col.drag_over::<Card>(move |d, _, _, _| d.border_color(ring))
                    .on_drop(cx.listener(move |s, drag: &Card, w, c| {
                        s.drop_card(&drag.0, status, None, w, c)
                    })),
            );
        }
        let mut tools = toolbar().child(
            self.button("모든 프로젝트", cx, |s, w, c| {
                if matches!(&s.page,Page::Board(id) if id=="INBOX") {
                    return s.go(Page::Projects, w, c);
                }
                s.go(Page::Board("INBOX".into()), w, c)
            })
            .icon(IconName::LayoutDashboard),
        );
        if project != "INBOX" {
            tools = tools.child(self.link(self.project(project), Page::Projects, cx));
        }
        tools = tools
            .child(
                self.button(
                    if self.ui.show_closed {
                        "활성 업무만"
                    } else {
                        "완료 · 취소 · 보관 표시"
                    },
                    cx,
                    |s, _, c| {
                        s.ui.show_closed = !s.ui.show_closed;
                        s.offset = 0;
                        s.reload(c);
                        Ok(())
                    },
                )
                .ghost()
                .icon(IconName::ChevronDown),
            )
            .child(div().flex_1())
            .child(muted(
                format!("현재 {}쪽 · {shown}건 표시", self.offset / PAGE + 1),
                cx,
            ));
        if self.ui.show_closed || self.ui.compact {
            for (label, sign) in [("←", -1.), ("→", 1.)] {
                tools = tools.child(self.button(label, cx, move |s, _, _| {
                    let scroll = &s.ui.column_scroll;
                    let x =
                        (scroll.offset().x - px(350. * sign)).clamp(-scroll.max_offset().x, px(0.));
                    scroll.set_offset(point(x, px(0.)));
                    Ok(())
                }));
            }
        }
        stack().gap_3().min_w_0().child(tools)
            .child(div().id("board-scroll").w_full().overflow_x_scroll().track_scroll(&self.ui.column_scroll).child(columns))
            .child(muted("카드를 끌어 상태와 순서를 바꾸거나 선택해 상세 패널에서 이동하세요.  Esc  패널 닫기",cx))
            .child(self.pager(count,cx))
    }

    pub(super) fn inspector(&self, cx: &Cx) -> Option<Div> {
        let selected = self.ui.selected.as_deref()?;
        let card = STATUSES
            .iter()
            .take(if self.ui.show_closed { 7 } else { 4 })
            .flat_map(|k| rows(&self.data.data[*k]).take(PAGE))
            .find(|r| r["id"] == selected)?;
        let list = &self.data.data[text(card, "status")];
        let i = rows(list).position(|r| r["id"] == selected)?;
        let mut order = toolbar();
        for (label, before) in [
            ("위로", i.checked_sub(1)),
            (
                "아래로",
                (i + 1 < rows(list).count().min(PAGE)).then_some(i + 2),
            ),
        ] {
            if let Some(idx) = before {
                let args = json!({"id":selected,"revision":card["revision"],"status":card["status"],"before_id":list[idx]["id"]});
                order = order.child(self.operation(label, "move_task", args, cx));
            }
        }
        Some(
            stack()
                .gap_3()
                .p_4()
                .child(
                    toolbar()
                        .child(section("업무 미리보기"))
                        .child(div().flex_1())
                        .child(
                            self.button("닫기", cx, |s, _, _| {
                                s.ui.selected = None;
                                Ok(())
                            })
                            .ghost()
                            .icon(IconName::Close),
                        ),
                )
                .child(section(text(card, "title")))
                .child(text(card, "objective").to_owned())
                .child(self.properties(card, &card["summary"], cx))
                .child(self.moves(card, cx))
                .child(order)
                .child(
                    self.link("업무 상세 열기", Page::Task(selected.into()), cx)
                        .primary()
                        .icon(IconName::ArrowRight),
                ),
        )
    }

    fn drop_card(
        &mut self,
        card: &Value,
        status: &str,
        before: Option<Value>,
        w: &Window,
        c: &mut Cx,
    ) {
        let args =
            json!({"id":card["id"],"revision":card["revision"],"status":status,"before_id":before});
        self.submit(move |store| command(store, "move_task", args), w, c);
    }

    pub(super) fn calendar(&self, week: i64, cx: &Cx) -> Div {
        let start = chrono::Local::now().date_naive() + chrono::Duration::weeks(week);
        let mut pane = stack()
            .child(
                toolbar()
                    .child(self.link("이전 주", Page::Calendar(week - 1), cx))
                    .child(self.link("이번 주", Page::Calendar(0), cx))
                    .child(self.link("다음 주", Page::Calendar(week + 1), cx)),
            )
            .child("업무를 날짜에 놓으면 수행 예정일이 변경됩니다.");
        for i in 0..7 {
            let day = (start + chrono::Days::new(i)).to_string();
            let mut line = toolbar()
                .min_h(px(52.))
                .border_b_1()
                .border_color(cx.theme().border)
                .child(day.clone());
            for card in rows(&self.data.data).take(PAGE) {
                let local_day = |v: &Value| {
                    v.as_str().map(|s| {
                        chrono::DateTime::parse_from_rfc3339(s)
                            .map(|d| d.with_timezone(&chrono::Local).date_naive().to_string())
                            .unwrap_or_else(|_| s.into())
                    })
                };
                if ["scheduled_at", "due_at"]
                    .iter()
                    .any(|field| local_day(&card[field]).as_ref() == Some(&day))
                {
                    line = line.child(self.card(card, cx));
                }
            }
            pane=pane.child(line.on_drop(cx.listener(move|s,drag:&Card,w,c|{
                let args=json!({"id":drag.0["id"],"revision":drag.0["revision"],"fields":{"scheduled_at":day}});
                s.submit(move|store|command(store,"edit_task",args),w,c);
            })));
        }
        pane = pane.child("미배정 업무");
        for card in rows(&self.data.resources).take(PAGE) {
            pane = pane.child(self.card(card, cx));
        }
        pane.child(
            self.pager(
                rows(&self.data.data)
                    .count()
                    .max(rows(&self.data.resources).count()),
                cx,
            ),
        )
    }
}
