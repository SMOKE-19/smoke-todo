//! A tab owns a PTY, even while the dock is hidden. Dropping the tab closes it.
mod input;
mod paint;
mod pty;

use super::*;
use portable_pty::PtySize;
use pty::{Input as PtyInput, Output, Profile, Replies};
use std::sync::mpsc::Sender;

const CELL: f32 = 8.;
const LINE: f32 = 19.;
const BACKGROUND: u32 = 0x101617;
type Position = (u16, u16);

#[derive(Default)]
pub(super) struct Dock {
    tabs: Vec<(Profile, Entity<Session>)>,
    active: Option<Profile>,
    visible: bool,
    expanded: bool,
}

impl Dock {
    fn current(&self) -> Option<&Entity<Session>> {
        self.tabs
            .iter()
            .find(|(p, _)| Some(*p) == self.active)
            .map(|(_, tab)| tab)
    }

    pub fn focused(&self, w: &Window, cx: &App) -> bool {
        self.visible
            && self
                .current()
                .is_some_and(|tab| tab.read(cx).focus.is_focused(w))
    }

    pub fn reserve(&self, width: Pixels) -> Pixels {
        if self.visible && !self.expanded && width >= px(1120.) {
            (width * 0.43).clamp(px(480.), px(860.))
        } else {
            px(0.)
        }
    }
}

impl Console {
    fn activate_tab(&mut self, profile: Profile, w: &mut Window, cx: &mut Cx) {
        self.keys.recording = None;
        self.terminal.visible = true;
        self.terminal.active = Some(profile);
        if self.terminal.current().is_none() {
            let tab = cx.new(|c| Session::new(profile, self.store.clone(), c));
            self.terminal.tabs.push((profile, tab));
        }
        self.terminal
            .current()
            .unwrap()
            .read(cx)
            .focus
            .clone()
            .focus(w, cx);
        cx.notify();
    }

    pub(super) fn toggle_terminal(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.terminal.visible {
            self.terminal.visible = false;
            self.focus.focus(w, cx);
            cx.notify();
        } else {
            self.activate_tab(self.terminal.active.unwrap_or(Profile::ALL[0]), w, cx);
        }
    }

    fn close_tab(&mut self, w: &mut Window, cx: &mut Cx) {
        let dock = &mut self.terminal;
        dock.tabs.retain(|(p, _)| Some(*p) != dock.active);
        dock.active = dock.tabs.last().map(|(p, _)| *p);
        if let Some(tab) = dock.current() {
            tab.read(cx).focus.clone().focus(w, cx);
        } else {
            self.toggle_terminal(w, cx);
        }
    }

    pub(super) fn terminal_panel(&self, width: Pixels, cx: &Cx) -> Option<Div> {
        let dock = &self.terminal;
        if !dock.visible {
            return None;
        }
        let tab = dock.current()?;
        let mut tabs = toolbar()
            .gap_1()
            .px_2()
            .py_1()
            .flex_shrink_0()
            .bg(cx.theme().sidebar);
        for &profile in Profile::ALL {
            let active = Some(profile) == dock.active;
            let opened = dock.tabs.iter().any(|(p, _)| *p == profile);
            let label = if opened {
                profile.name().to_owned()
            } else {
                format!("＋ {}", profile.name())
            };
            let button = self.button(label, cx, move |s, w, c| {
                s.activate_tab(profile, w, c);
                Ok(())
            });
            tabs = tabs.child(if active {
                button.primary()
            } else {
                button.ghost()
            });
        }
        tabs = tabs
            .child(div().flex_1())
            .child(
                self.button(
                    if dock.expanded { "복원" } else { "확대" },
                    cx,
                    |s, w, c| {
                        s.terminal.expanded = !s.terminal.expanded;
                        if let Some(tab) = s.terminal.current() {
                            tab.read(c).focus.clone().focus(w, c);
                        }
                        Ok(())
                    },
                )
                .ghost(),
            )
            .child(
                self.button("숨기기", cx, |s, w, c| {
                    s.toggle_terminal(w, c);
                    Ok(())
                })
                .ghost(),
            );
        let footer = toolbar()
            .px_2()
            .gap_1()
            .py_1()
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(muted("시작 위치 · Smoke Todo 데이터", cx)),
            )
            .child(
                self.button("경로 복사", cx, |s, _, c| {
                    c.write_to_clipboard(ClipboardItem::new_string(
                        s.store.root().to_string_lossy().into_owned(),
                    ));
                    Ok(())
                })
                .ghost(),
            )
            .child(
                self.button("새로고침", cx, |s, _, c| {
                    let settings = s.store.settings()?;
                    s.oc.sync(&settings);
                    s.detected_oc = None;
                    if s.keys.saved != settings.shortcuts {
                        s.keys.saved = settings.shortcuts.clone();
                        #[cfg(windows)]
                        if let Some(shell) = s.shell.as_mut() {
                            s.notice = shell.apply(&settings).join("\n");
                        }
                    }
                    if !matches!(s.page, Page::Mail(_) | Page::Search { scope: "rag", .. }) {
                        s.reload(c);
                    }
                    Ok(())
                })
                .ghost(),
            )
            .child(
                self.button("탭 종료", cx, |s, w, c| {
                    s.close_tab(w, c);
                    Ok(())
                })
                .ghost(),
            );
        let reserved = dock.reserve(width);
        let mut panel = stack()
            .gap_0()
            .flex_shrink_0()
            .h_full()
            .bg(rgb(BACKGROUND))
            .border_l_1()
            .border_color(cx.theme().border)
            .child(tabs)
            .child(tab.clone())
            .child(footer);
        if reserved > px(0.) {
            panel = panel.w(reserved);
        } else {
            panel = panel
                .absolute()
                .right_0()
                .top_0()
                .occlude()
                .w(if dock.expanded {
                    width
                } else {
                    width.min(px(570.))
                });
        }
        Some(panel)
    }
}

struct Session {
    focus: FocusHandle,
    input: Sender<PtyInput>,
    parser: vt100::Parser<Replies>,
    status: Option<String>,
    bounds: Bounds<Pixels>,
    marked: String,
    selection: Option<(Position, Position)>,
}

impl Session {
    fn new(profile: Profile, store: Store, cx: &mut Context<Self>) -> Self {
        let size = PtySize {
            rows: 30,
            cols: 80,
            ..Default::default()
        };
        let (input, output) = pty::start(profile, store, size);
        cx.spawn(async move |weak, c| {
            while let Ok(event) = output.recv().await {
                let result = weak.update(c, |tab, c| {
                    tab.receive(event);
                    // Coalesce bursts while keeping a bound on UI-thread work per frame.
                    for _ in 0..15 {
                        let Ok(event) = output.try_recv() else { break };
                        tab.receive(event);
                    }
                    c.notify();
                });
                if result.is_err() {
                    break;
                }
                c.background_executor()
                    .timer(std::time::Duration::from_millis(12))
                    .await;
            }
        })
        .detach();
        Self {
            focus: cx.focus_handle(),
            input,
            parser: vt100::Parser::new_with_callbacks(
                size.rows.try_into().unwrap(),
                size.cols.try_into().unwrap(),
                2000,
                Replies::default(),
            ),
            status: Some(format!("{} 연결 중…", profile.name())),
            bounds: Bounds::default(),
            marked: String::new(),
            selection: None,
        }
    }

    fn receive(&mut self, event: Output) {
        match event {
            Output::Ready => self.status = None,
            Output::Data(bytes) => {
                self.parser.process(&bytes);
                let reply = std::mem::take(&mut self.parser.callbacks_mut().0);
                if !reply.is_empty() {
                    let _ = self.input.send(PtyInput::Bytes(reply));
                }
            }
            Output::End(message) => {
                self.status = Some(format!("{message} · 탭 종료 후 다시 열 수 있습니다."))
            }
        }
    }

    fn resize(&mut self, bounds: Bounds<Pixels>) {
        self.bounds = bounds;
        let rows = (f32::from(bounds.size.height) / LINE).clamp(2., 300.) as u16;
        let cols = (f32::from(bounds.size.width) / CELL).clamp(8., 500.) as u16;
        let size = (rows.try_into().unwrap(), cols.try_into().unwrap());
        if self.parser.screen().size() != size {
            self.selection = None;
            self.parser.set_size(size.0, size.1);
            let _ = self.input.send(PtyInput::Resize(PtySize {
                rows,
                cols,
                ..Default::default()
            }));
        }
    }
}

impl Render for Session {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let paint = view.clone();
        div()
            .id("terminal-screen")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .p_2()
            .text_color(rgb(0xdde8e2))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, e: &MouseDownEvent, w, c| {
                    s.focus.focus(w, c);
                    let pos = s.position(e.position);
                    s.selection = Some((pos, pos));
                    c.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, _, c| {
                if e.pressed_button == Some(MouseButton::Left)
                    && let Some((a, _)) = s.selection
                {
                    s.selection = Some((a, s.position(e.position)));
                    c.notify();
                }
            }))
            .on_scroll(cx.listener(|s, e: &ScrollEvent, _, c| {
                let dy = f32::from(e.delta.pixel_delta(px(LINE)).y);
                s.scroll((dy / LINE).round() as i32);
                c.stop_propagation();
                c.notify();
            }))
            .capture_key_down(cx.listener(Self::on_key))
            .child(
                canvas(
                    move |b, _, c| view.update(c, |s, _| s.resize(b)),
                    move |bounds, _, w, c| {
                        paint.update(c, |tab, c| {
                            w.handle_input(
                                &tab.focus,
                                ElementInputHandler::new(bounds, paint.clone()),
                                c,
                            );
                            tab.paint(w, c);
                        });
                    },
                )
                .w_full()
                .flex_1()
                .min_h_0(),
            )
            .children(self.status.as_ref().map(|message| {
                div()
                    .text_sm()
                    .text_color(rgb(0x90e4bc))
                    .child(message.clone())
            }))
    }
}
