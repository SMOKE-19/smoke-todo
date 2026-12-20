use super::*;
use capture::Outcome;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use native::Capture;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA,
    SetForegroundWindow, ShowWindow,
};

use shortcuts::{GLOBAL, Map, binding};

enum Event {
    Action(String),
    Hotkey(u32),
}

// Windows can accept RegisterHotKey for PrtSc but still send it to Snipping
// Tool when our window is in the background. Only handle bare PrtSc while
// that exact shortcut is registered. The callback runs on the UI thread.
mod print_screen {
    use super::Event;
    use async_channel::Sender;
    use std::{cell::RefCell, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    };

    struct Shortcut {
        tx: Sender<Event>,
        id: u32,
        down: bool,
    }
    thread_local! {
        static KEY: RefCell<Option<Shortcut>> = const { RefCell::new(None) };
    }
    pub(super) struct Registration(HHOOK);

    impl Registration {
        pub(super) fn install(tx: Sender<Event>, id: u32) -> std::io::Result<Self> {
            let hook = unsafe {
                SetWindowsHookExW(
                    WH_KEYBOARD_LL,
                    Some(on_key),
                    GetModuleHandleW(null_mut()),
                    0,
                )
            };
            if hook.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            KEY.set(Some(Shortcut {
                tx,
                id,
                down: false,
            }));
            Ok(Self(hook))
        }
    }
    impl Drop for Registration {
        fn drop(&mut self) {
            unsafe {
                UnhookWindowsHookEx(self.0);
            }
            KEY.set(None);
        }
    }
    unsafe extern "system" fn on_key(code: i32, msg: WPARAM, data: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32
            && unsafe { (*(data as *const KBDLLHOOKSTRUCT)).vkCode } == u32::from(VK_SNAPSHOT)
            && KEY.with_borrow_mut(|slot| {
                let Some(key) = slot else { return false };
                if matches!(msg as u32, WM_KEYUP | WM_SYSKEYUP) {
                    return std::mem::take(&mut key.down);
                }
                if key.down {
                    return true;
                }
                if msg as u32 != WM_KEYDOWN
                    || [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
                        .iter()
                        .any(|&vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
                {
                    return false;
                }
                key.down = key.tx.try_send(Event::Hotkey(key.id)).is_ok();
                key.down
            })
        {
            return 1;
        }
        unsafe { CallNextHookEx(null_mut(), code, msg, data) }
    }
}

pub struct Shell {
    _tray: TrayIcon,
    tx: async_channel::Sender<Event>,
    print_screen: Option<print_screen::Registration>,
    manager: GlobalHotKeyManager,
    bindings: HashMap<u32, (HotKey, String)>,
    unavailable: HashMap<&'static str, String>,
    previous: isize,
}

fn hwnd(w: &Window) -> isize {
    match HasWindowHandle::window_handle(w).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

pub fn activate_existing() {
    let name = "Smoke Todo\0".encode_utf16().collect::<Vec<_>>();
    unsafe {
        let window = FindWindowW(std::ptr::null(), name.as_ptr());
        if !window.is_null() {
            ShowWindow(window, SW_RESTORE);
            SetForegroundWindow(window);
        }
    }
}

// Tauri takes this same session-local mutex before opening the user's database.
pub fn instance_guard() -> Result<Option<std::os::windows::io::OwnedHandle>> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::Threading::CreateMutexW,
    };
    let name: Vec<_> = "dev.smoke.todo-sim\0".encode_utf16().collect();
    unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if handle.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let already_running = GetLastError() == ERROR_ALREADY_EXISTS;
        let guard = OwnedHandle::from_raw_handle(handle);
        Ok((!already_running).then_some(guard))
    }
}

impl Shell {
    fn new() -> Result<(Self, async_channel::Receiver<Event>)> {
        let menu = Menu::new();
        for (id, text) in [
            ("board", "업무 보드"),
            ("todo", "업무 추가"),
            ("search", "검색"),
            ("capture", "전체 화면 캡처"),
            ("region", "영역 지정 캡처"),
            ("repeat", "마지막 영역 다시 캡처"),
            ("settings", "설정"),
            ("quit", "종료"),
        ] {
            menu.append(&MenuItem::with_id(id, text, true, None))?;
        }
        let tray = TrayIconBuilder::new()
            .with_tooltip("Smoke Todo")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(tray_icon::Icon::from_resource(1, None)?)
            .build()?;
        let manager = GlobalHotKeyManager::new()?;
        let (tx, rx) = async_channel::unbounded();
        let tray_tx = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                let _ = tray_tx.try_send(Event::Action("board".into()));
            }
        }));
        let menu_tx = tx.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let _ = menu_tx.try_send(Event::Action(event.id.0));
        })));
        let hotkey_tx = tx.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = hotkey_tx.try_send(Event::Hotkey(event.id));
            }
        }));
        Ok((
            Self {
                _tray: tray,
                tx,
                print_screen: None,
                manager,
                bindings: HashMap::new(),
                unavailable: HashMap::new(),
                previous: 0,
            },
            rx,
        ))
    }

    // Claim new keys before saving. Keep old registrations alive until SQLite commits.
    pub fn reserve(&mut self, next: &Map) -> Result<()> {
        let mut pending = HashMap::new();
        for (name, label, _) in GLOBAL {
            let value = binding(next, name);
            if !value.is_empty() {
                let key = value.parse::<HotKey>()?;
                ensure!(
                    pending.insert(key.id(), (key, name)).is_none(),
                    "{label}: 중복된 단축키입니다."
                );
            }
        }
        let mut added = Vec::new();
        for (id, (key, name)) in pending {
            if self.bindings.contains_key(&id) {
                continue;
            }
            if let Err(e) = self.manager.register(key) {
                for (key, _) in added {
                    let _ = self.manager.unregister(key);
                }
                anyhow::bail!(
                    "{} 등록 실패 · 다른 앱에서 사용 중인지 확인하세요. {e}",
                    binding(next, name)
                );
            }
            added.push((key, name));
        }
        for (key, name) in added {
            self.bindings.insert(key.id(), (key, name.into()));
        }
        Ok(())
    }

    pub fn release_unused(&mut self, map: &Map) {
        self.bindings.retain(|id, (key, _)| {
            let keep = GLOBAL.iter().any(|(name, _, _)| {
                binding(map, name)
                    .parse::<HotKey>()
                    .is_ok_and(|k| k.id() == *id)
            });
            keep || self.manager.unregister(*key).is_err()
        });
    }

    fn register_shortcuts(&mut self, map: &Map) {
        self.unavailable.clear();
        for (name, label, _) in GLOBAL {
            let binding = binding(map, name);
            if binding.is_empty() {
                continue;
            }
            let result = (|| -> Result<()> {
                let key = binding.parse::<HotKey>()?;
                if !self.bindings.contains_key(&key.id()) {
                    self.manager.register(key)?;
                }
                self.bindings.insert(key.id(), (key, name.into()));
                Ok(())
            })();
            if let Err(e) = result {
                let reason = match e.downcast_ref::<global_hotkey::Error>() {
                    Some(global_hotkey::Error::AlreadyRegistered(_)) => {
                        "다른 앱에서 사용 중입니다.".to_owned()
                    }
                    _ => e.to_string(),
                };
                self.unavailable
                    .insert(name, format!("{label} · {binding} 등록 실패: {reason}"));
            }
        }
        let print = HotKey::new(None, global_hotkey::hotkey::Code::PrintScreen);
        if !self.bindings.contains_key(&print.id()) {
            self.print_screen = None;
        } else if self.print_screen.is_none() {
            match print_screen::Registration::install(self.tx.clone(), print.id()) {
                Ok(registration) => self.print_screen = Some(registration),
                Err(e) => {
                    if let Some((name, _, _)) = GLOBAL.iter().find(|(name, _, _)| {
                        binding(map, name)
                            .parse::<HotKey>()
                            .is_ok_and(|k| k.id() == print.id())
                    }) {
                        self.unavailable
                            .insert(name, format!("PrtSc 백그라운드 등록 실패: {e}"));
                    }
                }
            }
        }
    }

    pub fn apply(&mut self, settings: &smoke_todo_core::Settings) -> Vec<String> {
        self.release_unused(&settings.shortcuts);
        self.register_shortcuts(&settings.shortcuts);
        let mut errors: Vec<_> = self.unavailable.values().cloned().collect();
        let autostart = (|| -> Result<()> {
            let path = std::env::current_exe()?;
            let launch = auto_launch::AutoLaunchBuilder::new()
                .set_app_name("Smoke Todo")
                .set_app_path(
                    path.to_str()
                        .ok_or_else(|| anyhow::anyhow!("앱 경로 오류"))?,
                )
                .set_args(&["--tray"])
                .build()?;
            if settings.autostart {
                launch.enable()?;
            } else if launch.is_enabled()? {
                launch.disable()?;
            }
            Ok(())
        })();
        if let Err(e) = autostart {
            errors.push(e.to_string());
        }
        errors
    }
}

pub fn connect(entity: &Entity<Console>, w: &mut Window, cx: &mut App) {
    let (mut shell, events) = match Shell::new() {
        Ok(pair) => pair,
        Err(e) => {
            entity.update(cx, |s, c| {
                s.notice = e.to_string();
                c.notify()
            });
            return;
        }
    };
    let handle = hwnd(w);
    entity.update(cx, |s, c| {
        if let Ok(settings) = s.store.settings() {
            s.notice = shell.apply(&settings).join("\n");
        }
        s.shell = Some(shell);
        // Another application may own a shortcut at startup and release it later.
        // Retry in the tray as well, without reapplying autostart or stealing keys.
        c.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(4))
                    .await;
                if weak
                    .update(cx, |s, c| {
                        if !s.saving {
                            s.retry_shortcuts(c);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        c.observe_window_activation(w, |s, w, c| {
            if w.is_window_active() && !s.saving {
                s.retry_shortcuts(c);
            }
        })
        .detach();
        c.spawn_in(w, async move |weak, cx| {
            while let Ok(event) = events.recv().await {
                if weak
                    .update_in(cx, |s, w, c| {
                        let Some(shell) = s.shell.as_mut() else {
                            return;
                        };
                        let action = match event {
                            Event::Action(action) => action,
                            Event::Hotkey(id) => {
                                let Some((_, action)) = shell.bindings.get(&id) else {
                                    return;
                                };
                                if s.keys.recording.is_some() && native::foreground() == handle {
                                    let value = binding(&s.keys.saved, action).to_owned();
                                    s.finish_recording(value);
                                    c.notify();
                                    return;
                                }
                                action.clone()
                            }
                        };
                        if s.saving {
                            return;
                        }
                        if action == "quit" {
                            s.cancel_search();
                            c.quit();
                            return;
                        }
                        let foreground = native::foreground();
                        if foreground != handle {
                            shell.previous = foreground;
                        }
                        let capture = match action.as_str() {
                            "capture" => Some(Capture::Monitor),
                            "region" => Some(Capture::Select),
                            "repeat" => Some(Capture::Repeat),
                            _ => None,
                        };
                        if let Some(mode) = capture {
                            s.capture(mode, w, c);
                            return;
                        }
                        unsafe {
                            ShowWindow(handle as _, SW_RESTORE);
                        }
                        w.activate_window();
                        let page = match action.as_str() {
                            "todo" => Page::Compose(None),
                            "palette" => Page::Palette,
                            "search" => Page::Search {
                                scope: "search",
                                text: String::new(),
                            },
                            "settings" => Page::Settings,
                            "note" => Page::Captures,
                            _ => Page::Board("INBOX".into()),
                        };
                        if let Err(e) = s.go(page, w, c) {
                            s.notice = e.to_string();
                        }
                        if action == "note" {
                            s.form(
                                "빠른 메모",
                                String::new(),
                                |store, value| {
                                    command(
                                        store,
                                        "save_note",
                                        json!({"title":"빠른 메모","text":value}),
                                    )
                                },
                                w,
                                c,
                            );
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    });
    let weak = entity.downgrade();
    w.on_window_should_close(cx, move |_, cx| {
        let _ = weak.update(cx, |s, c| {
            s.cancel_search();
            unsafe {
                ShowWindow(handle as _, SW_HIDE);
            }
            if let Some(shell) = s.shell.as_mut() {
                native::restore_focus(std::mem::take(&mut shell.previous));
            }
            c.notify();
        });
        false
    });
    if std::env::args().any(|arg| arg == "--tray") {
        unsafe {
            ShowWindow(handle as _, SW_HIDE);
        }
    }
}

impl Console {
    fn retry_shortcuts(&mut self, cx: &mut Cx) {
        let Some(shell) = self.shell.as_mut() else {
            return;
        };
        if shell.unavailable.is_empty() {
            return;
        }
        let previous = std::mem::take(&mut shell.unavailable);
        shell.register_shortcuts(&self.keys.saved);
        if previous != shell.unavailable {
            self.notice = self
                .notice
                .lines()
                .filter(|line| !previous.values().any(|error| error == line))
                .collect::<Vec<_>>()
                .join("\n");
            cx.notify();
        }
    }

    pub(super) fn shortcut_warning(&self, captures_only: bool, cx: &Cx) -> Option<Div> {
        let Some(shell) = &self.shell else {
            return Some(
                div()
                    .text_color(cx.theme().danger)
                    .child("Windows 전역 단축키를 시작하지 못했습니다. 앱을 다시 실행하세요."),
            );
        };
        let errors: Vec<_> = GLOBAL
            .iter()
            .filter(|(id, _, _)| !captures_only || matches!(*id, "region" | "capture" | "repeat"))
            .filter_map(|(id, _, _)| shell.unavailable.get(id).map(String::as_str))
            .collect();
        (!errors.is_empty()).then(|| stack()
            .child(div().text_color(cx.theme().danger).child(errors.join("\n")))
            .child(muted("자동으로 다시 등록합니다. 다른 앱에서 같은 키를 해제하거나 설정 → 단축키에서 변경하세요.", cx)))
    }

    pub fn paste_button(&self, task: &str, previous: Option<&Value>, cx: &Cx) -> Div {
        let mut buttons = toolbar();
        for archive in [true, false] {
            if !archive && (previous.is_none() || !self.ui.more) {
                continue;
            }
            let request = json!({"task":task,"replace":previous.map(|v|&v["id"]),"revision":previous.map(|v|&v["revision"]),
                "title":previous.map(|v|text(v,"title")).unwrap_or("Excel 표"),"archive":archive});
            let label = match (previous, archive) {
                (None, _) => "Excel 표 붙여넣기",
                (_, true) => "이력 남기고 교체",
                (_, false) => "완전 교체",
            };
            let button = self.button(label, cx, move |s, w, c| {
                let mut args = request.clone();
                args["key"] = json!(key());
                let apply = move |store: &Store| {
                    clipboard::paste_excel(store, serde_json::from_value(args.clone())?)
                        .map_err(anyhow::Error::msg)
                };
                if archive {
                    s.submit(apply, w, c);
                } else {
                    s.form(
                        "현재 표 이력을 삭제합니다. 교체하려면 ‘교체’를 입력하세요.",
                        String::new(),
                        move |store, input| {
                            ensure!(input.trim() == "교체", "확인 문구가 다릅니다");
                            apply(store)
                        },
                        w,
                        c,
                    );
                }
                Ok(())
            });
            buttons = buttons.child(if archive {
                button.primary()
            } else {
                button.danger()
            });
        }
        buttons
    }

    fn capture(&mut self, mode: Capture, w: &mut Window, cx: &mut Cx) {
        let store = self.store.clone();
        let available =
            f32::from(w.viewport_size().width) - if self.ui.compact { 216. } else { 566. };
        let preview_width = available.clamp(240., 800.) as u32;
        let handle = hwnd(w);
        let visible = unsafe { IsWindowVisible(handle as _) != 0 && IsIconic(handle as _) == 0 };
        let previous = native::foreground();
        if visible {
            unsafe {
                ShowWindow(handle as _, SW_HIDE);
            }
        }
        self.saving = true;
        let job = cx.background_executor().spawn(async move {
            if visible {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            capture::take(&store, mode, preview_width)
        });
        cx.spawn_in(w, async move |weak, cx| {
            let outcome = job.await;
            let _ = weak.update_in(cx, |s, w, c| {
                s.saving = false;
                let show = match &outcome {
                    Ok(Outcome::Cancelled) => false,
                    Ok(Outcome::Saved(v)) => v["export_failed"] == true,
                    _ => true,
                };
                if show || visible {
                    unsafe {
                        ShowWindow(
                            handle as _,
                            if !visible {
                                SW_RESTORE
                            } else if show || previous == handle {
                                SW_SHOW
                            } else {
                                SW_SHOWNA
                            },
                        );
                    }
                }
                if show || previous == handle {
                    w.activate_window();
                } else {
                    native::restore_focus(previous);
                }
                match outcome {
                    Ok(Outcome::Cancelled) => s.notice = "캡처를 취소했습니다.".into(),
                    Ok(Outcome::Saved(v)) => {
                        s.notice = text(&v, "message").to_owned();
                        if matches!(s.page, Page::Captures) {
                            s.reload(c);
                        }
                    }
                    Ok(Outcome::Preview(shot, initial, png, preview_size)) => {
                        if (s.form.is_some() && matches!(s.page, Page::Captures))
                            || s.pending_forms.contains_key(&Page::Captures)
                        {
                            s.notice =
                                "열려 있는 캡처함 입력을 저장하거나 취소한 뒤 다시 시도하세요."
                                    .into();
                            c.notify();
                            return;
                        }
                        if let Err(e) = s.go(Page::Captures, w, c) {
                            s.notice = e.to_string();
                            c.notify();
                            return;
                        }
                        let original = (shot.image.width(), shot.image.height());
                        let title_text = text(&initial, "title").to_owned();
                        s.form(
                            "미리보기에서 저장할 영역을 드래그하거나 픽셀 좌표를 입력하세요.",
                            serde_yaml_ng::to_string(&initial).unwrap_or_default(),
                            move |store, input| {
                                shot.save(store, &serde_yaml_ng::from_str(input)?, None)
                            },
                            w,
                            c,
                        );
                        let form = s.form.as_mut().unwrap();
                        let editor = form.editor.clone();
                        let title = c.new(|c| InputState::new(w, c).default_value(title_text));
                        c.observe(&editor, |_, _, c| c.notify()).detach();
                        form.preview = Some(c.new(|_| CropPreview {
                            title,
                            task_name: String::new(),
                            picture: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
                            size: preview_size,
                            original,
                            editor,
                            origin: Default::default(),
                            start: None,
                            end: None,
                            dragging: false,
                        }));
                    }
                    Err(e) => s.notice = e.to_string(),
                }
                c.notify();
            });
        })
        .detach();
    }

    pub fn capture_view(&self, form: &Form, preview: &Entity<CropPreview>, cx: &Cx) -> Div {
        let crop = preview.read(cx);
        let v: Value = serde_yaml_ng::from_str(&form.editor.read(cx).value()).unwrap_or_default();
        let mut side = panel(cx).child(section("저장 옵션"));
        if !self.ui.advanced {
            side = side
                .child("제목")
                .child(Input::new(&crop.title))
                .child(format!(
                    "연결 업무  ·  {}",
                    if v["task"].is_null() {
                        "없음"
                    } else if crop.task_name.is_empty() {
                        "ID 지정"
                    } else {
                        &crop.task_name
                    }
                ))
                .child(self.picker(cx));
            for task in std::iter::once(&Value::Null).chain(workspace::rows(&self.ui.picks)) {
                let title = text(task, "title").to_owned();
                let id = task["id"].clone();
                side = side.child(self.button(
                    if id.is_null() {
                        "연결 안 함".into()
                    } else {
                        title.clone()
                    },
                    cx,
                    move |s, w, c| {
                        let form = s.form.as_ref().unwrap();
                        let mut data: Value =
                            serde_yaml_ng::from_str(&form.editor.read(c).value())?;
                        ensure!(data.is_object(), "캡처 설정은 YAML 맵이어야 합니다");
                        data["task"] = id.clone();
                        let yaml = serde_yaml_ng::to_string(&data)?;
                        form.editor.update(c, |e, c| e.set_value(yaml, w, c));
                        form.preview
                            .as_ref()
                            .unwrap()
                            .update(c, |p, _| p.task_name = title.clone());
                        s.ui.picks = Value::Null;
                        Ok(())
                    },
                ));
            }
        }
        side = side.child(
            self.button(
                if self.ui.advanced {
                    "일반 입력"
                } else {
                    "고급 좌표 · YAML"
                },
                cx,
                |s, w, c| {
                    let form = s.form.as_ref().unwrap();
                    let crop = form.preview.as_ref().unwrap();
                    let data = form.capture_values(s.ui.advanced, c)?;
                    if s.ui.advanced {
                        crop.update(c, |p, c| {
                            p.task_name.clear();
                            p.title.update(c, |e, c| {
                                e.set_value(text(&data, "title").to_owned(), w, c)
                            });
                        });
                    } else {
                        let yaml = serde_yaml_ng::to_string(&data)?;
                        form.editor.update(c, |e, c| e.set_value(yaml, w, c));
                    }
                    s.ui.advanced = !s.ui.advanced;
                    Ok(())
                },
            )
            .ghost(),
        );
        if self.ui.advanced {
            side = side.child(Textarea::new(&form.editor));
        }
        side = side.child(
            toolbar()
                .child(
                    self.button("캡처 저장", cx, |s, w, c| {
                        let f = s.form.as_ref().unwrap();
                        let input = serde_yaml_ng::to_string(&f.capture_values(s.ui.advanced, c)?)?;
                        let apply = f.apply.clone();
                        s.submit(move |store| apply(store, &input), w, c);
                        Ok(())
                    })
                    .primary(),
                )
                .child(
                    self.button("취소", cx, |s, _, _| {
                        s.form = None;
                        Ok(())
                    })
                    .ghost(),
                ),
        );
        let main = stack()
            .min_w_0()
            .child(section("영역 캡처"))
            .child(muted("저장할 부분을 드래그하세요.", cx))
            .child(preview.clone())
            .child(muted(
                format!(
                    "원본 {} × {}    ·    x {}   y {}    ·    선택 {} × {} px",
                    crop.original.0, crop.original.1, v["x"], v["y"], v["width"], v["height"]
                ),
                cx,
            ));
        if self.ui.compact {
            stack().child(main).child(side)
        } else {
            div()
                .flex()
                .items_start()
                .gap_4()
                .child(main.flex_1())
                .child(side.w(px(300.)).flex_shrink_0())
        }
    }
    pub fn capture_actions(&self, cx: &Cx) -> Div {
        let mut actions = toolbar();
        for (label, id, mode) in [
            ("영역 지정 캡처", "region", Capture::Select),
            ("마지막 영역 다시 캡처", "repeat", Capture::Repeat),
            ("전체 화면 캡처", "capture", Capture::Monitor),
        ] {
            let button = self.button(self.keys.hint(label, id), cx, move |s, w, c| {
                s.capture(mode, w, c);
                Ok(())
            });
            actions = actions.child(if mode == Capture::Select {
                button.primary()
            } else {
                button
            });
        }
        let mut bar = toolbar();
        for (label, kind) in [("클립보드 텍스트", "text"), ("클립보드 이미지", "image")]
        {
            bar = bar.child(self.button(label, cx, move |s, w, c| {
                s.submit(
                    move |store| match clipboard::read(kind).map_err(anyhow::Error::msg)? {
                        clipboard::Clipboard::Text(value) => command(
                            store,
                            "save_note",
                            json!({"title":"클립보드 메모","text":value}),
                        ),
                        clipboard::Clipboard::Image(image) => {
                            store.save_image(&key(), &image, "클립보드 이미지", None, true)
                        }
                    },
                    w,
                    c,
                );
                Ok(())
            }));
        }
        bar = bar.child(self.button("이미지 파일 가져오기", cx, |s, w, c| {
            s.form(
                "이미지 파일 경로",
                String::new(),
                |store, path| {
                    store.import_image(&key(), std::path::Path::new(path.trim()), None, true)
                },
                w,
                c,
            );
            Ok(())
        }));
        stack()
            .child(actions)
            .children(self.shortcut_warning(true, cx))
            .child(bar)
    }
}

impl Form {
    fn capture_values(&self, advanced: bool, c: &Cx) -> Result<Value> {
        let mut data: Value = serde_yaml_ng::from_str(&self.editor.read(c).value())?;
        ensure!(data.is_object(), "캡처 설정은 YAML 맵이어야 합니다");
        if !advanced {
            data["title"] = json!(
                self.preview
                    .as_ref()
                    .unwrap()
                    .read(c)
                    .title
                    .read(c)
                    .value()
                    .to_string()
            );
        }
        ensure!(
            !text(&data, "title").trim().is_empty(),
            "캡처 제목을 입력하세요"
        );
        Ok(data)
    }
}

pub struct CropPreview {
    title: Entity<InputState>,
    task_name: String,
    picture: Arc<Image>,
    size: Size<Pixels>,
    original: (u32, u32),
    editor: Entity<TextareaState>,
    origin: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
    start: Option<Point<Pixels>>,
    end: Option<Point<Pixels>>,
    dragging: bool,
}

impl CropPreview {
    fn local(&self, position: Point<Pixels>) -> Point<Pixels> {
        let p = position - self.origin.get();
        point(
            p.x.clamp(px(0.), self.size.width),
            p.y.clamp(px(0.), self.size.height),
        )
    }
    fn finish(&mut self, position: Point<Pixels>, w: &mut Window, c: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        let Some(start) = self.start else {
            return;
        };
        let end = self.local(position);
        self.end = Some(end);
        let x = |value: Pixels| (value / self.size.width * self.original.0 as f32).round() as u32;
        let y = |value: Pixels| (value / self.size.height * self.original.1 as f32).round() as u32;
        let (left, top) = (x(start.x.min(end.x)), y(start.y.min(end.y)));
        let (width, height) = (x(start.x.max(end.x)) - left, y(start.y.max(end.y)) - top);
        if width > 0
            && height > 0
            && let Ok(mut v @ Value::Object(_)) =
                serde_yaml_ng::from_str::<Value>(&self.editor.read(c).value())
        {
            v["x"] = json!(left);
            v["y"] = json!(top);
            v["width"] = json!(width);
            v["height"] = json!(height);
            if let Ok(source) = serde_yaml_ng::to_string(&v) {
                self.editor
                    .update(c, |editor, c| editor.set_value(source, w, c));
            }
        }
        c.notify();
    }
}

impl Render for CropPreview {
    fn render(&mut self, _: &mut Window, c: &mut Context<Self>) -> impl IntoElement {
        let origin = self.origin.clone();
        let mut frame = div()
            .relative()
            .w(self.size.width)
            .h(self.size.height)
            .flex_shrink_0()
            .child(img(self.picture.clone()).size_full())
            .child(
                canvas(
                    move |bounds, _, _| origin.set(bounds.origin),
                    |_, _, _, _| {},
                )
                .absolute()
                .left_0()
                .top_0()
                .size_full(),
            )
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                c.listener(|s, e: &MouseDownEvent, _, c| {
                    let p = s.local(e.position);
                    s.start = Some(p);
                    s.end = Some(p);
                    s.dragging = true;
                    c.notify();
                }),
            )
            .on_mouse_move(c.listener(|s, e: &MouseMoveEvent, _, c| {
                if s.dragging {
                    s.end = Some(s.local(e.position));
                    c.notify();
                }
            }))
            .on_mouse_up(
                gpui_kit::MouseButton::Left,
                c.listener(|s, e: &MouseUpEvent, w, c| s.finish(e.position, w, c)),
            )
            .on_mouse_up_out(
                gpui_kit::MouseButton::Left,
                c.listener(|s, e: &MouseUpEvent, w, c| s.finish(e.position, w, c)),
            );
        let chosen = if self.dragging {
            self.start.zip(self.end)
        } else {
            serde_yaml_ng::from_str::<Value>(&self.editor.read(c).value())
                .ok()
                .and_then(|v| {
                    let x = v["x"].as_u64()? as f32;
                    let y = v["y"].as_u64()? as f32;
                    let width = v["width"].as_u64()? as f32;
                    let height = v["height"].as_u64()? as f32;
                    let scale = |a: f32, b: f32| {
                        point(
                            self.size.width * (a / self.original.0 as f32),
                            self.size.height * (b / self.original.1 as f32),
                        )
                    };
                    if x + width > self.original.0 as f32
                        || y + height > self.original.1 as f32
                        || (width == self.original.0 as f32 && height == self.original.1 as f32)
                    {
                        return None;
                    }
                    Some((scale(x, y), scale(x + width, y + height)))
                })
        };
        if let Some((a, b)) = chosen {
            frame = frame.child(
                div()
                    .absolute()
                    .left(a.x.min(b.x))
                    .top(a.y.min(b.y))
                    .w(a.x.max(b.x) - a.x.min(b.x))
                    .h(a.y.max(b.y) - a.y.min(b.y))
                    .border_2()
                    .border_color(c.theme().ring),
            );
        }
        div().id("capture-preview").overflow_x_scroll().child(frame)
    }
}
