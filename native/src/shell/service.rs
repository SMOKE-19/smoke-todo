//! One desktop owner on the Win32 message-loop thread. No window toolkit or Store.
use crate::shortcuts::keymap::{GLOBAL, Map, binding};
use anyhow::{Result, ensure};
use async_channel::{Receiver, Sender};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, Once},
};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetForegroundWindow, SW_RESTORE, SetForegroundWindow, ShowWindow,
};

pub(super) enum Event {
    Action(String),
    Hotkey(u32),
}

// tray-icon and global-hotkey install process-wide handlers only once. Route them
// to the live owner instead of permanently capturing its first event channel.
static ACTIVE: Mutex<Option<Sender<Event>>> = Mutex::new(None);

struct EventRoute(Sender<Event>);

impl EventRoute {
    fn open() -> Result<(Self, Receiver<Event>)> {
        let mut active = ACTIVE.lock().unwrap();
        ensure!(active.is_none(), "트레이와 전역 단축키가 이미 연결되어 있습니다.");
        static HANDLERS: Once = Once::new();
        HANDLERS.call_once(|| {
            TrayIconEvent::set_event_handler(Some(|event| {
                if matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                ) {
                    Self::send(Event::Action("board".into()));
                }
            }));
            MenuEvent::set_event_handler(Some(Arc::new(|event: MenuEvent| {
                Self::send(Event::Action(event.id.0));
            })));
            GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    Self::send(Event::Hotkey(event.id));
                }
            }));
        });
        let (tx, rx) = async_channel::unbounded();
        *active = Some(tx.clone());
        Ok((Self(tx), rx))
    }

    fn send(event: Event) {
        if let Some(tx) = &*ACTIVE.lock().unwrap() {
            let _ = tx.try_send(event);
        }
    }
}

impl Drop for EventRoute {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap() = None;
    }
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
    print_screen: Option<print_screen::Registration>,
    manager: GlobalHotKeyManager,
    // Reserved or pending removal does not mean dispatchable.
    bindings: HashMap<u32, (HotKey, Option<&'static str>)>,
    unavailable: HashMap<&'static str, String>,
    previous: isize,
    // Release ownership after the tray, hook and manager have been dropped.
    route: EventRoute,
}

pub(super) fn foreground() -> isize {
    unsafe { GetForegroundWindow() as isize }
}

pub(super) fn restore_focus(window: isize) {
    if window != 0 {
        unsafe { SetForegroundWindow(window as _) };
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
    pub(super) fn new() -> Result<(Self, Receiver<Event>)> {
        let (route, rx) = EventRoute::open()?;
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
        Ok((
            Self {
                _tray: tray,
                print_screen: None,
                manager,
                bindings: HashMap::new(),
                unavailable: HashMap::new(),
                previous: 0,
                route,
            },
            rx,
        ))
    }

    pub(super) fn remember_foreground(&mut self, handle: isize) {
        let window = foreground();
        if window != handle {
            self.previous = window;
        }
    }

    pub(super) fn restore_previous(&mut self) {
        restore_focus(std::mem::take(&mut self.previous));
    }

    pub(super) fn action(&self, id: u32) -> Option<&'static str> {
        self.bindings.get(&id)?.1
    }

    pub(super) fn warning(&self, name: &str) -> Option<&str> {
        self.unavailable.get(name).map(String::as_str)
    }

    pub(super) fn retry(&mut self, map: &Map) -> Option<HashMap<&'static str, String>> {
        if self.unavailable.is_empty() {
            return None;
        }
        let previous = std::mem::take(&mut self.unavailable);
        self.register_shortcuts(map);
        (previous != self.unavailable).then_some(previous)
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
        let mut added: Vec<HotKey> = Vec::new();
        for (id, (key, name)) in pending {
            if self.bindings.contains_key(&id) {
                continue;
            }
            if let Err(e) = self.manager.register(key) {
                for key in added {
                    if self.manager.unregister(key).is_err() {
                        self.bindings.insert(key.id(), (key, None));
                    }
                }
                anyhow::bail!(
                    "{} 등록 실패 · 다른 앱에서 사용 중인지 확인하세요. {e}",
                    binding(next, name)
                );
            }
            added.push(key);
        }
        for key in added {
            self.bindings.insert(key.id(), (key, None));
        }
        Ok(())
    }

    pub fn release_unused(&mut self, map: &Map) {
        self.bindings.retain(|id, (key, action)| {
            if GLOBAL.iter().any(|(name, _, _)| {
                binding(map, name)
                    .parse::<HotKey>()
                    .is_ok_and(|k| k.id() == *id)
            }) {
                return true;
            }
            *action = None;
            self.manager.unregister(*key).is_err()
        });
    }

    fn register_shortcuts(&mut self, map: &Map) {
        self.unavailable.clear();
        for (_, action) in self.bindings.values_mut() {
            *action = None;
        }
        for (name, label, _) in GLOBAL {
            let binding = binding(map, name);
            if binding.is_empty() {
                continue;
            }
            let result = (|| -> Result<()> {
                let key = binding.parse::<HotKey>()?;
                match self.bindings.entry(key.id()) {
                    Entry::Vacant(slot) => {
                        self.manager.register(key)?;
                        slot.insert((key, Some(name)));
                    }
                    Entry::Occupied(mut slot) => {
                        let action = &mut slot.get_mut().1;
                        ensure!(action.is_none(), "중복된 단축키입니다.");
                        *action = Some(name);
                    }
                }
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
        if let Some(name) = self.action(print.id()) {
            if self.print_screen.is_none() {
                match print_screen::Registration::install(self.route.0.clone(), print.id()) {
                    Ok(registration) => self.print_screen = Some(registration),
                    Err(e) => {
                        self.unavailable
                            .insert(name, format!("PrtSc 백그라운드 등록 실패: {e}"));
                    }
                }
            }
        } else {
            self.print_screen = None;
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

impl Drop for Shell {
    fn drop(&mut self) {
        self.print_screen = None;
        for (key, _) in self.bindings.values() {
            let _ = self.manager.unregister(*key);
        }
    }
}

#[test]
fn single_desktop_owner_reconnects_without_leaking_events() {
    let (first, old) = EventRoute::open().unwrap();
    assert!(EventRoute::open().is_err());
    EventRoute::send(Event::Hotkey(41));
    assert!(matches!(old.try_recv(), Ok(Event::Hotkey(41))));
    drop(first);
    assert!(old.is_closed());
    let (_second, current) = EventRoute::open().unwrap();
    EventRoute::send(Event::Action("board".into()));
    assert!(matches!(current.try_recv(), Ok(Event::Action(id)) if id == "board"));
    assert!(old.is_empty());
}
