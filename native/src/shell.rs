use super::*;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tray_icon::{
    MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SW_HIDE, SW_RESTORE, SetForegroundWindow, ShowWindow,
};

const SHORTCUTS: [(&str, &str); 6] = [
    ("todo", "Ctrl+Alt+T"),
    ("board", "Ctrl+Alt+B"),
    ("search", "Ctrl+Alt+F"),
    ("capture", "Ctrl+Alt+S"),
    ("note", "Ctrl+Alt+N"),
    ("palette", "Ctrl+Alt+K"),
];

enum Event {
    Action(String),
    Hotkey(u32),
}
pub struct Shell {
    _tray: TrayIcon,
    manager: GlobalHotKeyManager,
    bindings: HashMap<u32, (HotKey, String)>,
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
            ("capture", "화면 캡처"),
            ("settings", "설정"),
            ("quit", "종료"),
        ] {
            menu.append(&MenuItem::with_id(id, text, true, None))?;
        }
        let icon = smoke_todo_core::image::load_from_memory(include_bytes!("../icons/icon.png"))?
            .into_rgba8();
        let (width, height) = icon.dimensions();
        let tray = TrayIconBuilder::new()
            .with_tooltip("Smoke Todo")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(tray_icon::Icon::from_rgba(icon.into_raw(), width, height)?)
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
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = tx.try_send(Event::Hotkey(event.id));
            }
        }));
        Ok((
            Self {
                _tray: tray,
                manager,
                bindings: HashMap::new(),
                previous: 0,
            },
            rx,
        ))
    }

    pub fn apply(&mut self, settings: &smoke_todo_core::Settings) -> Vec<String> {
        let mut errors = Vec::new();
        for (_, (key, _)) in self.bindings.drain() {
            if let Err(e) = self.manager.unregister(key) {
                errors.push(e.to_string());
            }
        }
        for (name, default) in SHORTCUTS {
            let binding = settings
                .shortcuts
                .get(name)
                .map(String::as_str)
                .unwrap_or(default);
            if binding.is_empty() {
                continue;
            }
            let result = (|| -> Result<()> {
                let key = binding.parse::<HotKey>()?;
                self.manager.register(key)?;
                self.bindings.insert(key.id(), (key, name.into()));
                Ok(())
            })();
            if let Err(e) = result {
                errors.push(format!("{binding}: {e}"));
            }
        }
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
                            "note" | "capture" => Page::Captures,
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
                        if action == "capture" {
                            s.capture(w, c);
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
                    native::paste_excel(store, serde_json::from_value(args.clone())?)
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

    fn capture(&mut self, w: &mut Window, cx: &mut Cx) {
        self.ui.advanced = false;
        self.ui.picks = Value::Null;
        let available =
            f32::from(w.viewport_size().width) - if self.ui.compact { 216. } else { 566. };
        let preview_width = available.clamp(240., 800.) as u32;
        let handle = hwnd(w);
        unsafe {
            ShowWindow(handle as _, SW_HIDE);
        }
        self.saving = true;
        let capture = cx.background_executor().spawn(async move {
            std::thread::sleep(std::time::Duration::from_millis(250));
            let image = native::capture()?;
            let thumbnail = image.thumbnail(preview_width, 480);
            let preview_size = size(px(thumbnail.width() as f32), px(thumbnail.height() as f32));
            let mut png = std::io::Cursor::new(Vec::new());
            thumbnail
                .write_to(&mut png, smoke_todo_core::image::ImageFormat::Png)
                .map_err(|e| e.to_string())?;
            Ok::<_, String>((image, preview_size, png.into_inner()))
        });
        cx.spawn_in(w,async move |weak,cx|{
            let image=capture.await;
            let _=weak.update_in(cx,|s,w,c|{
                unsafe{ShowWindow(handle as _,SW_RESTORE);}w.activate_window();s.saving=false;
                match image{
                    Ok((image, preview_size, png))=>{
                        let original = (image.width(),image.height());
                        let initial=serde_yaml_ng::to_string(&json!({"title":"화면 캡처","x":0,"y":0,"width":image.width(),"height":image.height(),"task":null,"index":true})).unwrap_or_default();
                        s.form("미리보기에서 저장할 영역을 드래그하거나 픽셀 좌표를 입력하세요.",initial,move |store,input|{
                            let v:Value=serde_yaml_ng::from_str(input)?;
                            let coord=|key:&str|->Result<u32>{Ok(u32::try_from(v[key].as_u64().ok_or_else(||anyhow::anyhow!("좌표 오류: {key}"))?)?)};
                            let (x,y,width,height)=(coord("x")?,coord("y")?,coord("width")?,coord("height")?);
                            ensure!(width>0 && height>0 && x.checked_add(width).is_some_and(|n|n<=image.width()) && y.checked_add(height).is_some_and(|n|n<=image.height()),"캡처 영역이 잘못됐습니다");
                            store.save_image(&key(),&image.crop_imm(x,y,width,height),text(&v,"title"),v["task"].as_str(),v["index"].as_bool().unwrap_or(true))
                         },w,c);
                        let form = s.form.as_mut().unwrap();
                        let editor = form.editor.clone();
                        let title=c.new(|c|InputState::new(w,c).default_value("화면 캡처"));
                        c.observe(&editor,|_,_,c|c.notify()).detach();
                        form.preview = Some(c.new(|_| CropPreview {
                            title,task_name:String::new(),
                            picture: Arc::new(Image::from_bytes(ImageFormat::Png,png)),
                            size: preview_size, original, editor,
                            origin: Default::default(), start: None, end: None, dragging:false,
                        }));
                    }
                    Err(e)=>s.notice=e,
                }
                c.notify();
            });
        }).detach();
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
        let mut bar = toolbar().child(self.button("화면 캡처", cx, |s, w, c| {
            s.capture(w, c);
            Ok(())
        }));
        for (label, kind) in [("클립보드 텍스트", "text"), ("클립보드 이미지", "image")]
        {
            bar = bar.child(self.button(label, cx, move |s, w, c| {
                s.submit(
                    move |store| match native::clipboard(kind).map_err(anyhow::Error::msg)? {
                        native::Clipboard::Text(value) => command(
                            store,
                            "save_note",
                            json!({"title":"클립보드 메모","text":value}),
                        ),
                        native::Clipboard::Image(image) => {
                            store.save_image(&key(), &image, "클립보드 이미지", None, true)
                        }
                    },
                    w,
                    c,
                );
                Ok(())
            }));
        }
        bar.child(self.button("이미지 파일 가져오기", cx, |s, w, c| {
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
        }))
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
