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
        let id = text(row, "id").to_owned();
        let task = id.clone();
        div()
            .id(SharedString::from(id))
            .p_2()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .rounded_md()
            .cursor_pointer()
            .child(text(row, "title").to_owned())
            .on_click(cx.listener(move |s, _, w, c| {
                if !s.saving
                    && let Err(e) = s.go(Page::Task(task.clone()), w, c)
                {
                    s.notice = e.to_string();
                }
            }))
            .on_drag(Card(row.clone()), |card, _, _, c| c.new(|_| card.clone()))
    }

    pub(super) fn board(&self, cx: &Cx) -> Div {
        let mut columns = div().flex().gap_2().items_start();
        let mut count = 0;
        for (status, label) in STATUSES.iter().copied().zip([
            "미분류",
            "실행 예정",
            "진행 중",
            "대기",
            "완료",
            "취소",
            "보관",
        ]) {
            let cards = &self.data.data[status];
            count = count.max(rows(cards).count());
            let mut column = stack()
                .w(px(185.))
                .min_h(px(150.))
                .flex_shrink_0()
                .p_2()
                .rounded_md()
                .bg(cx.theme().secondary)
                .child(format!("{label} · {}", rows(cards).count().min(PAGE)));
            for card in rows(cards).take(PAGE) {
                let before = card["id"].clone();
                column = column.child(self.card(card, cx).on_drop(cx.listener(
                    move |s, drag: &Card, w, c| {
                        c.stop_propagation();
                        if before != drag.0["id"] {
                            s.drop_card(&drag.0, status, Some(before.clone()), w, c);
                        }
                    },
                )));
            }
            columns =
                columns.child(column.on_drop(cx.listener(move |s, drag: &Card, w, c| {
                    s.drop_card(&drag.0, status, None, w, c)
                })));
        }
        stack()
            .child("카드를 끌어 상태와 순서를 바꾸세요.")
            .child(div().id("board-scroll").overflow_x_scroll().child(columns))
            .child(self.pager(count, cx))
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
