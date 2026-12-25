use super::*;
use capture_options::Outcome;
use native::Capture;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use shortcuts::keymap::{GLOBAL, binding};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsIconic, IsWindowVisible, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA, ShowWindow,
};

mod service;
use service::{Event, foreground, restore_focus};
pub use service::{Shell, activate_existing, instance_guard};

fn hwnd(w: &Window) -> isize {
    match HasWindowHandle::window_handle(w).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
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
                        let action = match &event {
                            Event::Action(action) => action.as_str(),
                            Event::Hotkey(id) => {
                                let Some(action) = shell.action(*id) else {
                                    return;
                                };
                                if s.keys.recording.is_some() && foreground() == handle {
                                    let value = binding(&s.keys.saved, action).to_owned();
                                    s.finish_recording(value);
                                    c.notify();
                                    return;
                                }
                                action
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
                        shell.remember_foreground(handle);
                        let capture = match action {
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
                        let page = match action {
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
                shell.restore_previous();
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
        if let Some(previous) = shell.retry(&self.keys.saved) {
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
            .filter_map(|(id, _, _)| shell.warning(id))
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
                    let request = serde_json::from_value(args.clone())?;
                    clipboard::ExcelClipboard::read()?.save(store, request)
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
        let previous = foreground();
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
            capture_options::take(&store, mode, preview_width)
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
                    restore_focus(previous);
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
                                shot.save(store, &key(), &serde_yaml_ng::from_str(input)?, None)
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
        bar = bar.child(self.button("클립보드 텍스트", cx, |s, w, c| {
            s.submit(
                |store| {
                    let text = arboard::Clipboard::new()?.get_text()?;
                    command(
                        store,
                        "save_note",
                        json!({"title":"클립보드 메모","text":text}),
                    )
                },
                w,
                c,
            );
            Ok(())
        }));
        bar = bar.child(self.button("클립보드 이미지", cx, |s, w, c| {
            s.submit(
                |store| {
                    let image = clipboard::image(&mut arboard::Clipboard::new()?)?
                        .ok_or_else(|| anyhow::anyhow!("클립보드에 이미지가 없습니다."))?;
                    store.save_image(&key(), &image, "클립보드 이미지", None, true)
                },
                w,
                c,
            );
            Ok(())
        }));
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
