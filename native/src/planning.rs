use super::*;
use chrono::{Datelike, Days, Local, Months, NaiveDate};
use smoke_todo_core::application::STATUSES;
use smoke_ui::components::{feedback, toolbar};
use task_surface::{Placement, TaskCard, TaskKey};
use workspace::{PAGE, rows};

#[derive(Clone)]
struct TaskDrag {
    key: TaskKey,
    title: SharedString,
}

impl Render for TaskDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .rounded_md()
            .bg(cx.theme().background)
            .p_2()
            .child(self.title.clone())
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

    fn task_card<'a>(&'a self, row: &'a Value) -> TaskCard<'a> {
        TaskCard::new(row, &row["summary"], &self.data.projects)
    }

    fn card(&self, card: TaskCard, place: Placement, cx: &Cx) -> Stateful<Div> {
        let task = card.key.id.clone();
        let board = place == Placement::Board;
        let selected = board && self.ui.selected.as_deref() == Some(&*task);
        let id = SharedString::from(place.action_id(&task));
        let hover = cx.theme().list_hover;
        let ring = cx.theme().ring;
        let activate = move |s: &mut Console, w: &mut Window, c: &mut Cx| {
            if s.saving {
                return;
            }
            if board {
                s.select_card(task.to_string(), w, c);
            } else if let Err(e) = s.go(Page::Task(task.to_string()), w, c) {
                s.notice = e.to_string();
                c.notify();
            }
        };
        let key_activate = activate.clone();
        let view = card
            .card(&self.layout_config.active, place, selected, cx)
            .id(id)
            .focusable()
            .tab_index(0)
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .focus(move |d| d.border_color(ring))
            .on_click(cx.listener(move |s, _, w, c| activate(s, w, c)))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, c| {
                if e.keystroke.key == "enter" {
                    key_activate(s, w, c);
                    c.stop_propagation();
                }
            }));
        let drag = TaskDrag {
            key: card.key,
            title: card.title,
        };
        view.on_drag(drag, |card, _, _, c| c.new(|_| card.clone()))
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
                let card = self.task_card(row);
                let before = card.key.id.clone();
                let ring = t.ring;
                col = col.child(
                    self.card(card, Placement::Board, cx)
                        .drag_over::<TaskDrag>(move |d, _, _, _| d.border_t_2().border_color(ring))
                        .on_drop(cx.listener(move |s, drag: &TaskDrag, w, c| {
                            c.stop_propagation();
                            if drag.key.id != before {
                                s.drop_card(&drag.key, status, Some(&before), w, c);
                            }
                        })),
                );
            }
            if n == 0 {
                col = col.child(feedback("업무 없음", cx).px_2().py_3());
            }
            if status == "INBOX" {
                col = col.child(
                    self.action_button("board:inbox:add", "업무 추가", cx, |s, w, c| {
                        s.go(Page::Compose(None), w, c)
                    })
                    .ghost()
                    .icon(IconName::Plus),
                );
            }
            let ring = t.ring;
            columns = columns.child(
                col.drag_over::<TaskDrag>(move |d, _, _, _| d.border_color(ring))
                    .on_drop(cx.listener(move |s, drag: &TaskDrag, w, c| {
                        s.drop_card(&drag.key, status, None, w, c)
                    })),
            );
        }
        let mut tools = toolbar().child(
            self.action_button("board:projects", "모든 프로젝트", cx, |s, w, c| {
                if matches!(&s.page,Page::Board(id) if id=="INBOX") {
                    return s.go(Page::Projects, w, c);
                }
                s.go(Page::Board("INBOX".into()), w, c)
            })
            .icon(IconName::LayoutDashboard),
        );
        if project != "INBOX" {
            tools = tools.child(self.action_button(
                format!("board:{project}:projects"),
                self.project(project),
                cx,
                |s, w, c| s.go(Page::Projects, w, c),
            ));
        }
        tools = tools
            .child(
                self.action_button(
                    "board:toggle-closed",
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
            for (id, label, sign) in [("board:left", "←", -1.), ("board:right", "→", 1.)] {
                tools = tools.child(self.action_button(id, label, cx, move |s, _, _| {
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
        let card = self.task_card(card);
        let list = &self.data.data[card.status];
        let i = rows(list).position(|r| r["id"] == selected)?;
        let mut order = toolbar();
        if i > 0 {
            order = order.child(self.move_button(
                "inspector",
                &card,
                detail::Movement::Up(text(&list[i - 1], "id")),
                cx,
            ));
        }
        if i + 1 < rows(list).count().min(PAGE) {
            // The extra row beyond PAGE is the anchor when moving to the last visible slot.
            let next = list[i + 2]["id"].as_str();
            order =
                order.child(self.move_button("inspector", &card, detail::Movement::Down(next), cx));
        }
        let target = selected.to_owned();
        let layout = &self.layout_config.active;
        Some(
            stack()
                .gap(px(layout.density.spacing()))
                .p(px(layout.density.spacing() + 4.))
                .child(
                    toolbar()
                        .child(section("업무 미리보기"))
                        .child(div().flex_1())
                        .child(
                            self.action_button(
                                format!("inspector:{selected}:close"),
                                "닫기",
                                cx,
                                |s, w, c| {
                                    s.dismiss_inspector(w, c);
                                    Ok(())
                                },
                            )
                            .ghost()
                            .icon(IconName::Close),
                        ),
                )
                .child(card.inspector(layout, cx))
                .child(self.moves("inspector", &card, cx))
                .child(order)
                .child(
                    self.action_button(
                        format!("inspector:{selected}:open"),
                        "업무 상세 열기",
                        cx,
                        move |s, w, c| s.go(Page::Task(target.clone()), w, c),
                    )
                    .primary()
                    .icon(IconName::ArrowRight),
                ),
        )
    }

    pub(super) fn drop_card(
        &mut self,
        card: &TaskKey,
        status: &str,
        before: Option<&str>,
        w: &Window,
        c: &mut Cx,
    ) {
        if !self.saving {
            let args = card.move_args(status, before);
            self.submit(move |store| command(store, "move_task", args), w, c);
        }
    }

    fn date_cell(
        &self,
        day: NaiveDate,
        month: NaiveDate,
        today: NaiveDate,
        cx: &Cx,
    ) -> Stateful<Div> {
        let t = cx.theme();
        let selected = self.ui.calendar_day == Some(day);
        let indices = self
            .data
            .days
            .get(&day)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let ring = t.ring;
        let hover = t.list_hover;
        let color = if day == today || selected {
            ring
        } else if day.month() != month.month() {
            t.muted_foreground.opacity(0.6)
        } else {
            t.foreground
        };
        let mut top = toolbar()
            .gap_1()
            .flex_nowrap()
            .child(
                div()
                    .text_color(color)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(day.day().to_string()),
            )
            .children((day == today).then(|| muted("오늘", cx).text_color(ring).flex_shrink_0()))
            .child(div().flex_1());
        if !indices.is_empty() {
            top = top.child(
                muted(format!("{}건", indices.len()), cx)
                    .min_w_0()
                    .truncate(),
            );
        }
        if selected {
            top = top.child(
                div()
                    .size(px(12.))
                    .flex_shrink_0()
                    .rounded_full()
                    .border_2()
                    .border_color(ring)
                    .p(px(2.))
                    .child(div().size_full().rounded_full().bg(ring)),
            );
        }
        let mut cell = stack()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .h(px(84.))
            .p(px(6.))
            .rounded(px(7.))
            .border_2()
            .border_color(if selected { ring } else { t.border })
            .bg(if selected {
                t.accent
            } else if day.month() == month.month() {
                t.secondary
            } else {
                t.sidebar
            })
            .child(top);
        if let Some(&idx) = indices.first() {
            let task = &self.data.data[idx];
            let due = workspace::local_day(&task["due_at"]) == Some(day);
            cell = cell.child(
                muted(text(task, "title"), cx)
                    .min_w_0()
                    .truncate()
                    .pl_1()
                    .border_l_2()
                    .border_color(if due { t.warning } else { t.info })
                    .id(SharedString::from(format!(
                        "calendar:{day}:preview:{}",
                        text(task, "id")
                    )))
                    .on_drag(
                        TaskDrag {
                            key: TaskKey::from_row(task),
                            title: text(task, "title").to_owned().into(),
                        },
                        |card, _, _, c| c.new(|_| card.clone()),
                    ),
            );
        }
        if selected {
            let add = self
                .action_button(
                    format!("calendar:{day}:add"),
                    "＋ 업무 추가",
                    cx,
                    move |s, w, c| {
                        c.stop_propagation();
                        s.ui.calendar_day = Some(day);
                        s.go(Page::Compose(None), w, c)
                    },
                )
                .primary()
                .w_full()
                .h(px(23.))
                .px_0();
            cell = cell.child(div().flex_1()).child(
                div().relative().w_full().child(add).with_animation(
                    "date-add",
                    Animation::new(std::time::Duration::from_millis(140)),
                    |d, delta| d.top(px(3. * (1. - delta))).opacity(delta),
                ),
            );
        }
        let focus = if selected { ring } else { t.info };
        cell.id(("date", day.num_days_from_ce() as usize))
            .focusable()
            .tab_index(0)
            .cursor_pointer()
            .hover(move |d| if selected { d } else { d.bg(hover) })
            .focus(move |d| d.border_color(focus))
            .drag_over::<TaskDrag>(move |d, _, _, _| d.border_color(ring).bg(hover))
            .on_click(cx.listener(move |s, _, _, c| {
                if !s.saving {
                    s.ui.calendar_day = Some(day);
                    c.notify();
                }
            }))
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, c| {
                if !s.saving && matches!(e.keystroke.key.as_str(), "enter" | "space") {
                    s.ui.calendar_day = Some(day);
                    c.stop_propagation();
                    c.notify();
                }
            }))
            .on_drop(cx.listener(move |s, drag: &TaskDrag, w, c| {
                if s.saving {
                    return;
                }
                s.focus.focus(w, c);
                s.ui.calendar_day = Some(day);
                let args = drag.key.schedule_args(day);
                s.submit(move |store| command(store, "edit_task", args), w, c);
            }))
    }

    pub(super) fn calendar(&self, month: NaiveDate, cx: &Cx) -> Div {
        let today = Local::now().date_naive();
        let first = month.with_day(1).unwrap();
        let (start, end) = workspace::month_grid(first);
        let change = |id: &'static str, label, target: Option<NaiveDate>| {
            self.action_button(id, label, cx, move |s, w, c| {
                s.ui.calendar_day = target.is_none().then_some(today);
                s.go(Page::Calendar(target.unwrap_or(today)), w, c)
            })
        };
        let controls = toolbar()
            .child(section(format!("{}년 {}월", first.year(), first.month())))
            .child(change(
                "calendar:prev",
                "이전 달",
                Some(first - Months::new(1)),
            ))
            .child(change("calendar:today", "오늘", None))
            .child(change(
                "calendar:next",
                "다음 달",
                Some(first + Months::new(1)),
            ))
            .child(div().flex_1())
            .child(muted("▏예정", cx).text_color(cx.theme().info))
            .child(muted("▏마감", cx).text_color(cx.theme().warning));
        let mut headers = div().flex().gap_1();
        for name in ["일", "월", "화", "수", "목", "금", "토"] {
            let color = match name {
                "일" => cx.theme().danger,
                "토" => cx.theme().info,
                _ => cx.theme().muted_foreground,
            };
            headers = headers.child(muted(name, cx).flex_1().text_center().text_color(color));
        }
        let mut grid = stack().gap_1().w_full().min_w(px(700.)).child(headers);
        for week in 0..(end - start).num_weeks() as u64 {
            let mut line = div().flex().w_full().gap_1();
            for column in 0..7 {
                line = line.child(self.date_cell(
                    start + Days::new(7 * week + column),
                    first,
                    today,
                    cx,
                ));
            }
            grid = grid.child(line);
        }
        let calendar = div()
            .id("month-grid")
            .min_w_0()
            .overflow_x_scroll()
            .child(grid);
        let mut side = stack().gap_3();
        if let Some(day) = self.ui.calendar_day {
            let tasks = self
                .data
                .days
                .get(&day)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let mut agenda = panel(cx).child(section(format!(
                "{}월 {}일  ·  {}건",
                day.month(),
                day.day(),
                tasks.len()
            )));
            if tasks.is_empty() {
                agenda = agenda.child(feedback("등록된 업무가 없습니다.", cx));
            } else {
                let mut list = stack()
                    .id(("agenda", day.num_days_from_ce() as usize))
                    .max_h(px(180.))
                    .overflow_y_scroll();
                for &idx in tasks {
                    let card = self.task_card(&self.data.data[idx]);
                    list = list.child(self.card(card, Placement::Agenda, cx));
                }
                agenda = agenda.child(list);
            }
            side = side.child(agenda);
        } else {
            side = side.child(panel(cx).child(section("날짜 선택")).child(muted(
                "날짜를 선택하면 그날의 업무를 보거나 추가할 수 있습니다.",
                cx,
            )));
        }
        let mut unassigned = panel(cx)
            .child(section("미배정 업무"))
            .child(muted("카드를 날짜로 끌어 예정일을 정하세요.", cx));
        let count = rows(&self.data.resources).count();
        let mut list = stack()
            .id("unscheduled")
            .max_h(px(210.))
            .overflow_y_scroll();
        for card in rows(&self.data.resources).take(PAGE) {
            list = list.child(self.card(self.task_card(card), Placement::Unscheduled, cx));
        }
        if count == 0 {
            list = list.child(feedback("미배정 업무가 없습니다.", cx));
        }
        unassigned = unassigned.child(list).child(self.pager(count, cx));
        side = side.child(unassigned);
        let body = if self.ui.narrow_board {
            stack().child(calendar).child(side)
        } else {
            div()
                .flex()
                .items_start()
                .gap_3()
                .child(calendar.flex_1())
                .child(side.w(px(254.)).flex_shrink_0())
        };
        stack().gap_3().child(controls).child(body)
    }
}
