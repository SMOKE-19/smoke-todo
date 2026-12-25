use super::*;
use navigation::Destination;
use workspace::rows;

#[derive(Default)]
pub(super) struct Workbench {
    pub calendar_day: Option<chrono::NaiveDate>,
    pub compose_day: Option<chrono::NaiveDate>,
    pub selected: Option<String>,
    pub selection_origin: Option<FocusHandle>,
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
    pub palette_origin: Option<Page>,
}

pub fn theme(mode: ThemeMode, window: Option<&mut Window>, cx: &mut App) {
    let tokens: Value = serde_json::from_str(include_str!("../design-tokens.json")).unwrap();
    let colors = &tokens[if mode == ThemeMode::Dark {
        "dark"
    } else {
        "light"
    }];
    let color = |k: &str| Hsla::from(rgb(u32::from_str_radix(&text(colors, k)[1..], 16).unwrap()));
    let palette = smoke_ui::theme::Palette {
        background: color("bg"),
        foreground: color("text"),
        sidebar: color("side"),
        secondary: color("surface"),
        muted: color("muted"),
        border: color("line"),
        input: color("strong"),
        highlight: color("accent-bg"),
        focus: color("accent"),
        primary: color("primary"),
        on_primary: color("onprimary"),
        hover: color("hover"),
        success: color("green"),
        danger: color("red"),
        warning: color("yellow"),
        info: color("blue"),
        dim: color("dim"),
    };
    smoke_ui::theme::apply(mode, window, cx, &palette);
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
        id: String,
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
            .id(SharedString::from(id))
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
        let row = |target: Destination, icon| {
            let p = target.page(self);
            let active = p.title() == self.page.title()
                || (matches!(p, Page::Board(_))
                    && (self.page.task_id().is_some() || matches!(self.page, Page::Excel { .. })));
            let cmd = target.command();
            self.nav_row(
                format!("nav.{}", cmd.id),
                p,
                icon,
                cmd.label.into(),
                active,
                cx,
            )
        };
        let mut list = stack()
            .gap_0()
            .child(
                self.action_button(
                    "nav.create",
                    self.keys.hint("새 업무", Destination::Create.command().id),
                    cx,
                    |s, w, c| s.go(Destination::Create.page(s), w, c),
                )
                .primary()
                .icon(IconName::Plus)
                .h(px(32.)),
            )
            .child(self.nav_row(
                "nav.quick".into(),
                Destination::Quick.page(self),
                IconName::Search,
                self.keys.hint("통합 검색", Destination::Quick.command().id),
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
            .child(row(Destination::Today, IconName::Inbox))
            .child(row(Destination::Board, IconName::LayoutDashboard))
            .child(row(Destination::Calendar, IconName::Calendar))
            .child(row(Destination::Tree, IconName::GalleryVerticalEnd))
            .child(row(Destination::Projects, IconName::Folder))
            .child(group("PROJECTS"));
        for p in rows(&self.data.projects).take(8) {
            list = list.child(self.nav_row(
                format!("nav.project.{}", text(p, "id")),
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
                "nav.notes".into(),
                Destination::Notes.page(self),
                IconName::FileText,
                Destination::Notes.command().label.into(),
                matches!(self.page, Page::Notes(_) | Page::Note(_)),
                cx,
            ))
            .child(row(Destination::Vault, IconName::BookOpen))
            .child(row(Destination::Captures, IconName::Frame))
            .child(row(Destination::Graph, IconName::Network));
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
                    .child(row(Destination::Queue, IconName::Cpu))
                    .child(row(Destination::Settings, IconName::Settings)),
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
        let mut heading = toolbar().child(label);
        if matches!(self.page, Page::Board(_)) && self.form.is_none() {
            // Keep reload reachable when the inspector overlays the right edge.
            heading = heading.child(self.layout_reload_button(cx));
        }
        heading = heading.child(div().flex_1());
        if matches!(self.page, Page::Today | Page::Board(_) | Page::Tree(_)) {
            heading = heading.child(
                self.action_button("heading.create", "업무 추가", cx, |s, w, c| {
                    s.go(Destination::Create.page(s), w, c)
                })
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
                smoke_ui::components::feedback("불러오지 못했습니다", cx)
                    .child(self.notice.clone())
                    .child(self.pager(0, cx)),
            );
        } else if self.loading {
            pane = pane.child(smoke_ui::components::feedback("읽는 중…", cx));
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
        let inspector =
            if matches!(self.page, Page::Board(_)) && self.form.is_none() && !self.loading {
                self.inspector(cx)
            } else {
                None
            };
        let mut body =
            smoke_ui::shell::split(content.child(pane), inspector, self.ui.narrow_board, cx);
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
        smoke_ui::shell::frame(div(), self.nav(cx), bar, body, status, cx)
    }
}
