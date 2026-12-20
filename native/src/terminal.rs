//! A tab owns a PTY, even while the dock is hidden. Dropping the tab closes it.
mod input;
mod paint;
mod pty;

use super::*;
use gpui_kit::component::{Disableable, button::ButtonCustomVariant};
use portable_pty::PtySize;
use pty::{Input as PtyInput, Launch, Output, Profile, Replies};
use std::sync::mpsc::Sender;

const BACKGROUND: u32 = 0x0c0c0c;
const DEFAULT_SIZE: f32 = 14.;
type Position = (u16, u16);

pub(super) fn load_fonts(cx: &App) {
    use std::borrow::Cow;
    let fonts: &[&'static [u8]] = &[
        include_bytes!("../fonts/CascadiaMono-Regular.ttf"),
        include_bytes!("../fonts/CascadiaMono-Bold.ttf"),
        include_bytes!("../fonts/CascadiaMono-Italic.ttf"),
        include_bytes!("../fonts/CascadiaMono-BoldItalic.ttf"),
        include_bytes!("../fonts/JetBrainsMono-Regular.ttf"),
        include_bytes!("../fonts/JetBrainsMono-Bold.ttf"),
        include_bytes!("../fonts/JetBrainsMono-Italic.ttf"),
        include_bytes!("../fonts/JetBrainsMono-BoldItalic.ttf"),
    ];
    if let Err(error) = cx
        .text_system()
        .add_fonts(fonts.iter().copied().map(Cow::Borrowed).collect())
    {
        eprintln!("터미널 글꼴을 불러오지 못했습니다: {error}");
    }
}

#[derive(Clone, Copy, Default)]
enum Typeface {
    #[default]
    Cascadia,
    JetBrains,
}

impl Typeface {
    fn name(self) -> &'static str {
        match self {
            Self::Cascadia => "Cascadia Mono",
            Self::JetBrains => "JetBrains Mono",
        }
    }
    fn next(self) -> Self {
        match self {
            Self::Cascadia => Self::JetBrains,
            Self::JetBrains => Self::Cascadia,
        }
    }
}

#[derive(Default)]
pub(super) struct Dock {
    pub(super) omp: Option<omp_settings::Editor>,
    pub(super) prefer_omp: bool,
    face: Typeface,
    tabs: Vec<(Profile, Entity<Session>)>,
    active: Option<Profile>,
    launchers: HashMap<Profile, Result<Launch>>,
    generation: u64,
    visible: bool,
    expanded: bool,
}

impl Dock {
    pub fn new(store: &Store) -> Self {
        let saved = std::fs::read_to_string(store.root().join("terminal-font")).unwrap_or_default();
        let face = if saved.trim() == Typeface::JetBrains.name() {
            Typeface::JetBrains
        } else {
            Typeface::Cascadia
        };
        Self {
            face,
            prefer_omp: omp_settings::root()
                .and_then(|dir| smoke_todo_core::omp::Settings::load(&dir))
                .is_ok_and(|cfg| cfg.prefer_omp),
            ..Self::default()
        }
    }

    fn preferred(&self) -> Option<Profile> {
        if self.prefer_omp && self.launchers.get(&Profile::Omp)?.is_ok() {
            return Some(Profile::Omp);
        }
        for &profile in Profile::ALL {
            // Interactive omp can load project tools. Only open it by explicit choice.
            if profile == Profile::Omp {
                continue;
            }
            // A pending higher-priority probe must not lose to a faster shell.
            if self.launchers.get(&profile)?.is_ok() {
                return Some(profile);
            }
        }
        None
    }

    fn current(&self) -> Option<&Entity<Session>> {
        self.tabs
            .iter()
            .find(|(p, _)| Some(*p) == self.active)
            .map(|(_, tab)| tab)
    }

    pub fn is_visible(&self) -> bool {
        self.visible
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
    pub(super) fn check_terminals(&mut self, w: &Window, cx: &mut Cx) {
        if !self.terminal.visible {
            return;
        }
        self.terminal.generation += 1;
        let generation = self.terminal.generation;
        self.terminal.launchers.clear();
        for &profile in Profile::ALL {
            let store = self.store.clone();
            let job = cx
                .background_executor()
                .spawn(async move { profile.prepare(&store) });
            cx.spawn_in(w, async move |weak, cx| {
                let result = job.await;
                let _ = weak.update_in(cx, |s, w, c| {
                    let dock = &mut s.terminal;
                    if !dock.visible || dock.generation != generation {
                        return;
                    }
                    dock.launchers.insert(profile, result);
                    if dock.active.is_none()
                        && let Some(first) = dock.preferred()
                    {
                        s.activate_tab(first, w, c);
                    }
                    c.notify();
                });
            })
            .detach();
        }
    }

    fn activate_tab(&mut self, profile: Profile, w: &mut Window, cx: &mut Cx) {
        let dock = &mut self.terminal;
        if !dock.tabs.iter().any(|(p, _)| *p == profile) {
            let Some(Ok(launch)) = dock.launchers.get(&profile) else {
                return;
            };
            let tab = cx.new(|c| Session::new(profile, launch.clone(), dock.face, c));
            dock.tabs.push((profile, tab));
        }
        self.keys.recording = None;
        dock.active = Some(profile);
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
        } else {
            if self.assistant.visible {
                self.toggle_assistant(w, cx);
            }
            self.keys.recording = None;
            self.terminal.visible = true;
            if let Some(tab) = self.terminal.current() {
                tab.read(cx).focus.clone().focus(w, cx);
            }
            self.check_terminals(w, cx);
        }
        cx.notify();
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

    pub(super) fn terminal_shortcut(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        let m = key.modifiers;
        if !m.control || m.alt || m.platform {
            return false;
        }
        match key.key.as_str() {
            "w" if m.shift => self.close_tab(w, cx),
            "tab" => {
                let mut open = Profile::ALL
                    .iter()
                    .copied()
                    .filter(|p| self.terminal.tabs.iter().any(|(q, _)| q == p))
                    .collect::<Vec<_>>();
                if m.shift {
                    open.reverse();
                }
                if let Some(i) = open.iter().position(|p| Some(*p) == self.terminal.active) {
                    self.activate_tab(open[(i + 1) % open.len()], w, cx);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    pub(super) fn terminal_panel(&self, width: Pixels, cx: &Cx) -> Option<Div> {
        let dock = &self.terminal;
        if !dock.visible {
            return None;
        }
        let tab = dock.current();
        let tab_style = ButtonCustomVariant::new(cx)
            .foreground(rgb(0xf3f3f3).into())
            .hover(rgb(0x393939).into())
            .active(rgb(0x474747).into());
        let mut tabs = toolbar()
            .gap_0()
            .px_1()
            .pt_1()
            .flex_shrink_0()
            .bg(rgb(0x242424));
        for &profile in Profile::ALL {
            let active = Some(profile) == dock.active;
            let opened = dock.tabs.iter().any(|(p, _)| *p == profile);
            let launcher = dock.launchers.get(&profile);
            let enabled = opened || matches!(launcher, Some(Ok(_)));
            let label = if opened || !enabled {
                profile.name().to_owned()
            } else {
                format!("＋ {}", profile.name())
            };
            let button = self.button(label, cx, move |s, w, c| {
                s.activate_tab(profile, w, c);
                Ok(())
            });
            let button = if !enabled {
                let hint = if launcher.is_none() {
                    "실행 환경 확인 중…"
                } else if profile == Profile::OpenCode {
                    "설정에서 OpenCode 실행 파일 경로를 확인하세요."
                } else if profile == Profile::Omp {
                    "설정에서 omp 실행 환경과 설치 경로를 확인하세요."
                } else {
                    "셸을 시작할 수 없습니다. 설치 및 실행 환경을 확인하세요."
                };
                button
                    .custom(tab_style)
                    .disabled(true)
                    .tab_stop(false)
                    .tooltip(hint)
            } else {
                button.custom(tab_style)
            };
            let mut item = div()
                .flex()
                .items_center()
                .h(px(32.))
                .px_1()
                .rounded_t_md()
                .child(button);
            if active {
                item = item.bg(rgb(BACKGROUND)).child(
                    self.button("×", cx, |s, w, c| {
                        s.close_tab(w, c);
                        Ok(())
                    })
                    .custom(tab_style)
                    .tooltip("탭 종료 · Ctrl+Shift+W"),
                );
            }
            tabs = tabs.child(item);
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
                .custom(tab_style),
            )
            .child(
                self.button("숨기기", cx, |s, w, c| {
                    s.toggle_terminal(w, c);
                    Ok(())
                })
                .custom(tab_style),
            );
        let footer = toolbar()
            .px_2()
            .gap_1()
            .py_1()
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .child(div().flex_1().min_w_0().truncate().child(muted(
                tab.map_or_else(
                    || "연결 준비".to_owned(),
                    |tab| tab.read(cx).runtime.to_owned(),
                ),
                cx,
            )))
            .child(
                self.button("경로 복사", cx, |s, _, c| {
                    c.write_to_clipboard(ClipboardItem::new_string(
                        vault::root(&s.store).to_string_lossy().into_owned(),
                    ));
                    Ok(())
                })
                .ghost(),
            )
            .child(
                self.button("새로고침", cx, |s, w, c| {
                    let settings = s.store.settings()?;
                    s.oc.sync(&settings);
                    s.detected_oc = None;
                    s.check_terminals(w, c);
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
                self.button(dock.face.name(), cx, |s, w, c| {
                    let face = s.terminal.face.next();
                    std::fs::write(s.store.root().join("terminal-font"), face.name())?;
                    s.terminal.face = face;
                    for (_, tab) in &s.terminal.tabs {
                        tab.update(c, |tab, c| {
                            tab.face = face;
                            c.notify();
                        });
                    }
                    if let Some(tab) = s.terminal.current() {
                        tab.read(c).focus.clone().focus(w, c);
                    }
                    Ok(())
                })
                .tooltip(format!(
                    "{}로 전환 · Ctrl + / − / 0으로 크기 조절",
                    dock.face.next().name()
                ))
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
            .children(tab.cloned())
            .children(tab.is_none().then(|| {
                let message = if dock.launchers.len() < Profile::ALL.len() {
                    "터미널 실행 환경 확인 중…"
                } else {
                    "실행할 수 있는 터미널이 없습니다. 설치 후 새로고침하세요."
                };
                div()
                    .flex_1()
                    .p_3()
                    .text_color(rgb(0xdde8e2))
                    .child(message)
            }))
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
    face: Typeface,
    font_size: f32,
    cell: f32,
    line: f32,
    runtime: &'static str,
    focus: FocusHandle,
    input: Sender<PtyInput>,
    parser: vt100::Parser<Replies>,
    status: Option<String>,
    bounds: Bounds<Pixels>,
    marked: String,
    selection: Option<(Position, Position)>,
}

impl Session {
    fn new(profile: Profile, launch: Launch, face: Typeface, cx: &mut Context<Self>) -> Self {
        let size = PtySize {
            rows: 30,
            cols: 80,
            ..Default::default()
        };
        let runtime = launch.runtime;
        let (input, output) = pty::start(profile, launch, size);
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
            face,
            font_size: DEFAULT_SIZE,
            cell: 8.,
            line: 18.,
            runtime,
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
        let rows = (f32::from(bounds.size.height) / self.line).clamp(2., 300.) as u16;
        let cols = (f32::from(bounds.size.width) / self.cell).clamp(8., 500.) as u16;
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
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = w.scale_factor();
        let text = cx.text_system();
        let font_id = text.resolve_font(&font(self.face.name()));
        let advance = text
            .em_advance(font_id, px(self.font_size))
            .unwrap_or(px(self.font_size * 0.6));
        self.cell = (f32::from(advance) * scale).round() / scale;
        self.line = (self.font_size * 1.3 * scale).round() / scale;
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
                let dy = f32::from(e.delta.pixel_delta(px(s.line)).y);
                if e.modifiers.control {
                    s.zoom(dy.signum());
                } else {
                    s.scroll((dy / s.line).round() as i32);
                }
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

#[cfg(test)]
mod tests {
    use super::{Dock, Profile, Store, key};
    #[cfg(windows)]
    use super::{command, json};

    #[test]
    fn faster_shell_cannot_preempt_opencode_or_a_pending_wsl_probe() {
        let root = std::env::temp_dir().join(format!("terminal-order-{}", key()));
        let store = Store::open(root.clone()).unwrap();
        let local = Profile::LOCAL.prepare(&store).unwrap();
        let mut dock = Dock::default();
        dock.launchers.insert(Profile::Omp, Ok(local.clone()));
        dock.launchers.insert(Profile::LOCAL, Ok(local.clone()));
        assert_eq!(dock.preferred(), None);
        dock.launchers.insert(Profile::OpenCode, Ok(local.clone()));
        assert_eq!(dock.preferred(), Some(Profile::OpenCode));
        dock.prefer_omp = true;
        dock.launchers.remove(&Profile::Omp);
        assert_eq!(dock.preferred(), None);
        dock.launchers.insert(Profile::Omp, Ok(local.clone()));
        assert_eq!(dock.preferred(), Some(Profile::Omp));
        dock.launchers
            .insert(Profile::Omp, Err(anyhow::anyhow!("missing omp")));
        assert_eq!(dock.preferred(), Some(Profile::OpenCode));
        dock.launchers
            .insert(Profile::OpenCode, Err(anyhow::anyhow!("missing CLI")));
        #[cfg(windows)]
        {
            assert_eq!(dock.preferred(), None);
            dock.launchers.insert(Profile::Wsl, Ok(local));
            assert_eq!(dock.preferred(), Some(Profile::Wsl));
            dock.launchers
                .insert(Profile::Wsl, Err(anyhow::anyhow!("missing distribution")));
        }
        assert_eq!(dock.preferred(), Some(Profile::LOCAL));
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_distribution_and_explicit_cli_do_not_prepare_launchers() {
        let root = std::env::temp_dir().join(format!("terminal-missing-{}", key()));
        let store = Store::open(root.clone()).unwrap();
        let mut settings = store.settings().unwrap();
        settings.opencode.executable = root.join("missing.exe").to_string_lossy().into_owned();
        settings.opencode.wsl_distribution = format!("missing-{}", key());
        command(&store, "save_settings", json!({"settings":settings})).unwrap();
        assert!(Profile::OpenCode.prepare(&store).is_err());
        assert!(Profile::Wsl.prepare(&store).is_err());
        assert_eq!(
            Profile::PowerShell.prepare(&store).unwrap().runtime,
            "PowerShell"
        );
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
