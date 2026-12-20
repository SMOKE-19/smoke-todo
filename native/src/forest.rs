use super::*;
use workspace::rows;

#[derive(Default)]
pub(super) struct Workbench {
    pub calendar_day: Option<chrono::NaiveDate>,
    pub compose_day: Option<chrono::NaiveDate>,
    pub selected: Option<String>,
    pub board: Option<(String, usize)>,
    pub board_scroll: ScrollHandle,
    pub column_scroll: ScrollHandle,
    pub show_closed: bool,
    pub compact: bool,
    pub overlay_ai: bool,
    pub narrow_board: bool,
    pub more: bool,
    pub properties_open: bool,
    pub advanced: bool,
    pub failed: bool,
    pub notice_open: bool,
    pub picks: Value,
    pub return_page: Option<Page>,
}

pub fn theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    Theme::change(mode, window, cx);
    let tokens: Value = serde_json::from_str(include_str!("../design-tokens.json")).unwrap();
    let colors = &tokens[if mode == ThemeMode::Dark {
        "dark"
    } else {
        "light"
    }];
    let color = |k: &str| Hsla::from(rgb(u32::from_str_radix(&text(colors, k)[1..], 16).unwrap()));
    Theme::update(cx, |t| {
        let c = &mut t.colors;
        c.background = color("bg");
        c.foreground = color("text");
        c.sidebar = color("side");
        c.sidebar_foreground = color("muted");
        c.secondary = color("surface");
        c.secondary_foreground = c.foreground;
        c.muted = c.sidebar;
        c.muted_foreground = color("muted");
        c.border = color("line");
        c.input = color("strong");
        c.skeleton = c.input;
        c.sidebar_border = c.border;
        c.accent = color("accent-bg");
        c.accent_foreground = color("accent");
        c.sidebar_accent = c.accent;
        c.sidebar_accent_foreground = c.accent_foreground;
        c.ring = c.accent_foreground;
        c.caret = c.ring;
        c.link = c.ring;
        c.selection = c.ring.opacity(0.32);
        c.primary = color("primary");
        c.primary_foreground = color("onprimary");
        c.primary_hover = c.primary.opacity(0.9);
        c.primary_active = c.primary.opacity(0.82);
        c.button_primary = c.primary;
        c.button_primary_foreground = c.primary_foreground;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button = c.secondary;
        c.button_foreground = c.foreground;
        c.button_hover = color("hover");
        c.button_active = c.accent;
        c.list_hover = c.button_hover;
        c.success = color("green");
        c.danger = color("red");
        c.warning = color("yellow");
        c.info = color("blue");
        c.drag_border = c.ring;
        c.drop_target = c.accent;
        c.scrollbar_thumb = c.input;
        c.scrollbar_thumb_hover = color("dim");
    });
}

pub fn local_time(value: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| value.into())
}

pub fn display(value: &str) -> &str {
    match value {
        "INBOX" => "미분류",
        "TODO" => "실행 예정",
        "IN_PROGRESS" => "진행 중",
        "WAITING" => "대기",
        "DONE" => "완료",
        "ARCHIVED" => "보관",
        "CANCELLED" => "취소",
        "HIGH" => "↑ 높음",
        "URGENT" => "! 긴급",
        "LOW" => "↓ 낮음",
        "NORMAL" => "보통",
        "persistent" => "상시 업무",
        "finite" => "일반 업무",
        "running" => "실행 중",
        "queued" => "실행 대기",
        "finished" => "종료",
        "errored" => "실행 오류",
        "cancelled" => "실행 취소",
        "TASK_CREATED" => "업무 생성",
        "TASK_UPDATED" => "업무 수정",
        "VERIFICATION_FINISHED" => "검증 종료",
        "VERIFICATION_QUEUED" => "검증 요청",
        "TASK_STATUS_CHANGED" => "상태 변경",
        "TASK_RESCHEDULED" => "날짜 변경",
        "TASK_REORDERED" => "순서 변경",
        "TASK_ARCHIVED" => "업무 보관",
        "TASK_RESTORED" => "보관 해제",
        "TASK_REOPENED" => "업무 재개",
        "MERGED_INTO" => "병합 대상",
        "PARENT" => "상위 업무",
        "RELATED_TO" => "관련 업무",
        "DEPENDS_ON" => "선행 업무",
        "DERIVED_FROM" => "파생 업무",
        "SUPERSEDES" => "대체 대상",
        "DUPLICATE_OF" => "중복 업무",
        _ => value,
    }
}

pub fn panel(cx: &App) -> Div {
    stack()
        .bg(cx.theme().secondary)
        .border_1()
        .border_color(cx.theme().border)
        .rounded(px(7.))
        .p_3()
}
pub fn muted(label: impl Into<String>, cx: &App) -> Div {
    div()
        .text_size(px(12.))
        .text_color(cx.theme().muted_foreground)
        .child(label.into())
}
pub fn section(label: impl Into<String>) -> Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_size(px(15.))
        .child(label.into())
}

impl Console {
    pub(super) fn project(&self, id: &str) -> String {
        rows(&self.data.projects)
            .find(|p| p["id"] == id)
            .map(|p| text(p, "title").to_owned())
            .unwrap_or_default()
    }
    pub(super) fn board_page(&self) -> Page {
        Page::Board(
            self.ui
                .board
                .as_ref()
                .map_or_else(|| "INBOX".into(), |b| b.0.clone()),
        )
    }
    pub(super) fn toggle(&self, label: &'static str, advanced: bool, cx: &Cx) -> Button {
        self.button(label, cx, move |s, _, _| {
            let flag = if advanced {
                &mut s.ui.advanced
            } else {
                &mut s.ui.more
            };
            *flag = !*flag;
            Ok(())
        })
        .ghost()
        .icon(
            if if advanced {
                self.ui.advanced
            } else {
                self.ui.more
            } {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            },
        )
    }
    fn nav_row(
        &self,
        page: Page,
        icon: IconName,
        label: String,
        active: bool,
        cx: &Cx,
    ) -> Stateful<Div> {
        let t = cx.theme();
        let hover = t.list_hover;
        let ring = t.ring;
        div()
            .id(SharedString::from(format!(
                "nav-{}-{}",
                page.title(),
                if let Page::Board(id) = &page { id } else { "" }
            )))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(px(34.))
            .flex_shrink_0()
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(if active { ring } else { t.muted_foreground })
            .bg(if active { t.accent } else { t.sidebar })
            .font_weight(if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::NORMAL
            })
            .hover(move |d| d.bg(hover))
            .child(icon)
            .child(div().min_w_0().flex_1().truncate().child(label))
            .children(active.then_some(IconName::Check))
            .on_click(cx.listener(move |s, _, w, c| {
                if !s.saving
                    && let Err(e) = s.go(page.clone(), w, c)
                {
                    s.notice = e.to_string();
                    c.notify();
                }
            }))
    }
    fn nav(&self, cx: &Cx) -> Div {
        let t = cx.theme();
        let group = |name: &'static str| {
            muted(name, cx)
                .mt_3()
                .px_2()
                .mb_1()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
        };
        let row = |p: Page, icon| {
            let active = p.title() == self.page.title()
                || (matches!(p, Page::Board(_))
                    && (self.page.task_id().is_some() || matches!(self.page, Page::Excel { .. })));
            self.nav_row(p.clone(), icon, p.title().into(), active, cx)
        };
        let mut list = stack()
            .gap_0()
            .child(
                self.link(self.keys.hint("새 업무", "todo"), Page::Compose(None), cx)
                    .primary()
                    .icon(IconName::Plus)
                    .h(px(32.)),
            )
            .child(self.nav_row(
                Page::Palette,
                IconName::Search,
                self.keys.hint("통합 검색", "quick"),
                matches!(
                    self.page,
                    Page::Palette
                        | Page::Search {
                            scope: "search" | "rag",
                            ..
                        }
                ),
                cx,
            ))
            .child(group("WORKSPACE"))
            .child(row(Page::Today, IconName::Inbox))
            .child(row(self.board_page(), IconName::LayoutDashboard))
            .child(row(
                Page::Calendar(
                    self.ui
                        .calendar_day
                        .unwrap_or_else(|| chrono::Local::now().date_naive()),
                ),
                IconName::Calendar,
            ))
            .child(row(Page::Tree(None), IconName::GalleryVerticalEnd))
            .child(row(Page::Projects, IconName::Folder))
            .child(group("PROJECTS"));
        for p in rows(&self.data.projects).take(8) {
            list = list.child(self.nav_row(
                Page::Board(text(p, "id").into()),
                IconName::Square,
                text(p, "title").into(),
                matches!(&self.page,Page::Board(id) if p["id"]==*id),
                cx,
            ));
        }
        if rows(&self.data.projects).count() == 0 {
            list = list.child(self.link("프로젝트 만들기", Page::Projects, cx).ghost());
        }
        if rows(&self.data.projects).count() > 8 {
            list = list.child(self.link("전체 프로젝트", Page::Projects, cx).ghost());
        }
        list = list
            .child(group("KNOWLEDGE"))
            .child(self.nav_row(
                Page::Notes(String::new()),
                IconName::FileText,
                "문서 · 보드".into(),
                matches!(self.page, Page::Notes(_) | Page::Note(_)),
                cx,
            ))
            .child(row(
                Page::Search {
                    scope: "vault",
                    text: String::new(),
                },
                IconName::BookOpen,
            ))
            .child(row(Page::Captures, IconName::Frame))
            .child(row(Page::Graph, IconName::Network));
        stack()
            .gap_0()
            .w(px(if self.ui.compact { 176. } else { 210. }))
            .h_full()
            .flex_shrink_0()
            .bg(t.sidebar)
            .border_r_1()
            .border_color(t.border)
            .px_3()
            .py_2()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .h(px(38.))
                    .font_weight(FontWeight::BOLD)
                    .child(img(self.app_icon.clone()).size(px(26.)).flex_shrink_0())
                    .child("Smoke Todo"),
            )
            .child(
                div()
                    .id("nav")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .border_t_1()
                    .border_color(t.border)
                    .pt_2()
                    .child(row(Page::Queue, IconName::Cpu))
                    .child(row(Page::Settings, IconName::Settings)),
            )
    }
    pub(super) fn layout(&self, label: Div, cx: &Cx) -> Div {
        let t = cx.theme();
        let name = vault::root(&self.store)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| *s != "dev.smoke.todo")
            .unwrap_or("개인 작업 공간");
        let mut bar = toolbar()
            .flex_nowrap()
            .h(px(44.))
            .flex_shrink_0()
            .px_4()
            .border_b_1()
            .border_color(t.border)
            .child(muted(name, cx).max_w(px(200.)).truncate())
            .child(muted("/", cx));
        if self.page.task_id().is_some() || matches!(self.page, Page::Excel { .. }) {
            bar = bar
                .child(self.link("업무 보드", self.board_page(), cx).ghost())
                .child(muted("/", cx));
        }
        let crumb = div().child(self.page.title());
        #[cfg(feature = "ux-probe")]
        let crumb = if self.page.task_id().is_some() {
            ux_probe::label(crumb, self.page.title())
        } else {
            crumb
        };
        bar = bar
            .child(div().flex_1().min_w_0().flex().child(crumb.truncate()))
            .child(
                self.button("AI · omp", cx, |s, w, c| {
                    if s.terminal.is_visible() {
                        s.toggle_terminal(w, c);
                    }
                    s.toggle_assistant(w, c);
                    Ok(())
                })
                .ghost()
                .icon(IconName::PanelRight),
            )
            .child(
                self.button(">_  터미널", cx, |s, w, c| {
                    s.toggle_terminal(w, c);
                    Ok(())
                })
                .ghost(),
            );
        let detail = self.page.task_id().is_some();
        let mut heading = toolbar().child(label).child(div().flex_1());
        if matches!(self.page, Page::Today | Page::Board(_) | Page::Tree(_)) {
            heading = heading.child(
                self.link("업무 추가", Page::Compose(None), cx)
                    .primary()
                    .icon(IconName::Plus),
            );
        }
        let mut pane = stack().min_w_0().p_5().gap_4();
        if self.form.is_some() || !detail && !matches!(self.page, Page::Excel { .. }) {
            pane = pane.child(heading);
        }
        if let Some(f) = &self.form {
            pane = pane.child(self.form_view(f, cx));
        } else if matches!(self.page, Page::Compose(_)) {
            pane = pane.child(self.composer(cx));
        } else if self.ui.failed {
            pane = pane.child(
                panel(cx)
                    .child("불러오지 못했습니다")
                    .child(self.notice.clone())
                    .child(self.pager(0, cx)),
            );
        } else if self.loading {
            pane = pane.child(muted("읽는 중…", cx));
        } else if detail {
            pane = pane.child(self.detail(cx));
        } else {
            pane = pane.child(self.page_view(cx));
        }
        let mut content = div()
            .id("content")
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll();
        if matches!(self.page, Page::Board(_)) && self.form.is_none() && !self.loading {
            content = content.track_scroll(&self.ui.board_scroll);
        }
        let status = toolbar()
            .flex_nowrap()
            .h(px(30.))
            .px_3()
            .flex_shrink_0()
            .bg(t.sidebar)
            .border_t_1()
            .border_color(t.border)
            .child(muted(
                if self.saving {
                    "처리 중…"
                } else if self.loading {
                    "읽는 중…"
                } else {
                    "로컬 작업 공간"
                },
                cx,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.foreground)
                    .child(self.notice.lines().next().unwrap_or("").to_owned()),
            )
            .children((!self.notice.is_empty()).then(|| {
                self.button("알림", cx, |s, _, _| {
                    s.ui.notice_open = !s.ui.notice_open;
                    Ok(())
                })
                .ghost()
                .icon(IconName::Info)
            }))
            .child(muted(
                format!(
                    "백그라운드 {}건   ·   {}",
                    self.data.queued,
                    self.keys.hint("빠른 실행", "quick")
                ),
                cx,
            ));
        let mut body = div()
            .flex()
            .flex_1()
            .min_h_0()
            .relative()
            .child(content.child(pane));
        if matches!(self.page, Page::Board(_))
            && self.form.is_none()
            && let Some(info) = self.inspector(cx)
        {
            let mut side = div()
                .id("inspector")
                .bg(t.sidebar)
                .border_l_1()
                .border_color(t.border)
                .w(px(300.))
                .h_full()
                .overflow_y_scroll()
                .flex_shrink_0();
            if self.ui.compact || self.ui.narrow_board {
                side = side.absolute().right_0().top_0().occlude();
            }
            body = body.child(side.child(info));
        }
        if self.assistant.visible {
            let mut side = self
                .assistant_panel(cx)
                .flex_shrink_0()
                .h_full()
                .max_w_full()
                .occlude();
            if self.ui.overlay_ai {
                side = side.absolute().right_0().top_0();
            }
            body = body.child(side);
        }
        if self.ui.notice_open && !self.notice.is_empty() {
            body = body.child(
                div()
                    .id("notice")
                    .absolute()
                    .bottom_2()
                    .right_2()
                    .w(px(390.))
                    .max_w_full()
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .occlude()
                    .child(panel(cx).child(self.notice.clone()).child(self.button(
                        "닫기",
                        cx,
                        |s, _, _| {
                            s.ui.notice_open = false;
                            Ok(())
                        },
                    ))),
            );
        }
        let root = div();
        #[cfg(feature = "ux-probe")]
        let root = ux_probe::watch(root, "panels");
        root.size_full()
            .flex()
            .text_size(px(14.))
            .bg(t.background)
            .text_color(t.foreground)
            .child(self.nav(cx))
            .child(
                stack()
                    .gap_0()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(bar)
                    .child(body)
                    .child(status),
            )
    }
}
