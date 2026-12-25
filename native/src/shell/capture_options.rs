use super::*;
#[cfg(windows)]
use crate::capture::Shot;
use crate::capture::{folder, prepare_folder};

fn change_folder(store: &Store, path: &str) -> Result<Value> {
    let mut settings = store.settings()?;
    let path = path.trim().trim_matches('"');
    prepare_folder(vault::root(store), path)?;
    settings.capture_folder = path.to_owned();
    command(store, "save_settings", json!({"settings":settings}))?;
    Ok(json!({"message":"캡처 저장 폴더를 변경했습니다."}))
}

impl Console {
    pub(super) fn capture_options(&self, settings: &Value, cx: &Cx) -> Div {
        let enabled = settings["capture_auto_save"] == true;
        let custom = text(settings, "capture_folder").to_owned();
        let path = folder(vault::root(&self.store), &custom)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let toggle = self.button(
            if enabled {
                "자동 저장 끄기"
            } else {
                "자동 저장 켜기"
            },
            cx,
            move |s, w, c| {
                s.keys.recording = None;
                s.submit(
                    move |store| {
                        let mut settings = store.settings()?;
                        if !enabled {
                            prepare_folder(vault::root(store), &settings.capture_folder)?;
                        }
                        settings.capture_auto_save = !enabled;
                        command(store, "save_settings", json!({"settings":settings}))
                    },
                    w,
                    c,
                );
                Ok(())
            },
        );
        let browse = self.button("폴더 선택", cx, |s, w, c| {
            s.choose_path("캡처 저장 폴더 선택", true, change_folder, w, c);
            Ok(())
        });
        let path_label = muted(path, cx).text_color(cx.theme().ring);
        let open = self.button("PNG 폴더 열기", cx, |s, _, c| {
            let dir = prepare_folder(vault::root(&s.store), &s.store.settings()?.capture_folder)?;
            c.open_with_system(&dir);
            Ok(())
        });
        let originals = self.button("캡처 원본 폴더", cx, |s, _, c| {
            c.open_with_system(&s.store.root().join("assets/captures"));
            Ok(())
        });
        let reset = (!custom.is_empty()).then(|| {
            self.button("워크스페이스 기본값", cx, |s, w, c| {
                s.submit(|store| change_folder(store, ""), w, c);
                Ok(())
            })
        });
        let manual = self.button("경로 입력", cx, move |s, w, c| {
            s.form(
                "캡처 저장 폴더 · 비워 두면 기본 경로 사용",
                custom.clone(),
                change_folder,
                w,
                c,
            );
            Ok(())
        });
        let (title, hint) = if enabled {
            (
                "캡처 자동 저장 · 켜짐",
                "미리보기 없이 캡처함과 아래 폴더에 PNG로 저장합니다.",
            )
        } else {
            (
                "캡처 자동 저장 · 꺼짐",
                "캡처 후 미리보기에서 확인합니다. 자동 저장을 켜면 아래 폴더에도 PNG가 저장됩니다.",
            )
        };
        panel(cx)
            .child(
                toolbar()
                    .child(section(title))
                    .child(div().flex_1())
                    .child(toggle)
                    .child(browse)
                    .child(manual),
            )
            .child(muted(hint, cx))
            .child(
                toolbar()
                    .child(path_label)
                    .child(open.ghost())
                    .child(originals.ghost())
                    .children(reset),
            )
    }
}

#[cfg(windows)]
pub enum Outcome {
    Cancelled,
    Saved(Value),
    Preview(Shot, Value, Vec<u8>, Size<Pixels>),
}

#[cfg(windows)]
pub fn take(store: &Store, mode: native::Capture, preview_width: u32) -> Result<Outcome> {
    let settings = store.settings()?;
    let shot = capture::acquire(store, mode)?;
    let Some(shot) = shot else {
        return Ok(Outcome::Cancelled);
    };
    let title = if mode == native::Capture::Monitor {
        "화면 캡처"
    } else {
        "영역 캡처"
    };
    let mut initial = json!({"title":title,"x":0,"y":0,"width":shot.image.width(),"height":shot.image.height(),"task":null,"index":true});
    if settings.capture_auto_save {
        initial["title"] = json!(format!(
            "{title} {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
        ));
        return shot
            .save(
                store,
                &key(),
                &initial,
                Some((vault::root(store), &settings.capture_folder)),
            )
            .map(Outcome::Saved);
    }
    let thumbnail = shot.image.thumbnail(
        preview_width.min(shot.image.width()),
        480.min(shot.image.height()),
    );
    let preview_size = size(px(thumbnail.width() as f32), px(thumbnail.height() as f32));
    let mut png = std::io::Cursor::new(Vec::new());
    thumbnail.write_to(&mut png, smoke_todo_core::image::ImageFormat::Png)?;
    Ok(Outcome::Preview(
        shot,
        initial,
        png.into_inner(),
        preview_size,
    ))
}
