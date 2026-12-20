use super::*;
use std::fs;

fn folder(store: &Store, path: &str) -> Result<PathBuf> {
    if path.is_empty() {
        return Ok(vault::root(store).join("Captures"));
    }
    let path = PathBuf::from(path);
    ensure!(path.is_absolute(), "폴더의 전체 경로를 입력하세요.");
    Ok(path)
}

fn prepare_folder(store: &Store, path: &str) -> Result<PathBuf> {
    let dir = folder(store, path)?;
    fs::create_dir_all(&dir)
        .map_err(|e| anyhow::anyhow!("저장 폴더를 열 수 없습니다: {} · {e}", dir.display()))?;
    Ok(dir)
}

fn change_folder(store: &Store, path: &str) -> Result<Value> {
    let mut settings = store.settings()?;
    let path = path.trim().trim_matches('"');
    prepare_folder(store, path)?;
    settings.capture_folder = path.to_owned();
    command(store, "save_settings", json!({"settings":settings}))?;
    Ok(json!({"message":"캡처 저장 폴더를 변경했습니다."}))
}

impl Console {
    pub(super) fn capture_options(&self, settings: &Value, cx: &Cx) -> Div {
        let enabled = settings["capture_auto_save"] == true;
        let custom = text(settings, "capture_folder").to_owned();
        let path = folder(&self.store, &custom)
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
                            prepare_folder(store, &settings.capture_folder)?;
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
            let dir = prepare_folder(&s.store, &s.store.settings()?.capture_folder)?;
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

#[cfg(any(windows, test))]
mod files {
    use super::{PathBuf, Result, Store, Value, ensure, fs, json, key, prepare_folder, text};
    use serde::{Deserialize, Serialize};
    use std::io::Write;
    use std::path::Path;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
    pub struct Area {
        pub left: i32,
        pub top: i32,
        pub width: i32,
        pub height: i32,
    }

    impl Area {
        pub fn crop(self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
            ensure!(
                width > 0
                    && height > 0
                    && self.width > 0
                    && self.height > 0
                    && x.checked_add(width).is_some_and(|n| n <= self.width as u32)
                    && y.checked_add(height)
                        .is_some_and(|n| n <= self.height as u32),
                "캡처 영역이 잘못됐습니다."
            );
            Ok(Self {
                left: self.left + x as i32,
                top: self.top + y as i32,
                width: width as i32,
                height: height as i32,
            })
        }
    }

    pub fn last_area(root: &Path, desktop: Area) -> Result<Area> {
        let saved = fs::read(root.join("cache/last-region.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<(Area, Area)>(&b).ok());
        let Some((previous, area)) = saved else {
            anyhow::bail!("먼저 영역을 지정해 캡처하세요.");
        };
        ensure!(
            previous == desktop
                && area.width > 0
                && area.height > 0
                && area.left >= desktop.left
                && area.top >= desktop.top
                && area
                    .left
                    .checked_add(area.width)
                    .is_some_and(|v| v <= desktop.left + desktop.width)
                && area
                    .top
                    .checked_add(area.height)
                    .is_some_and(|v| v <= desktop.top + desktop.height),
            "화면 구성이 변경됐습니다. 영역을 다시 지정하세요."
        );
        Ok(area)
    }

    fn export(store: &Store, resource: &Value, directory: &str) -> Result<PathBuf> {
        let dir = prepare_folder(store, directory)?;
        let bytes = store.asset(text(resource, "id"), false)?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S%.3f");
        let path = dir.join(format!("SmokeTodo_{stamp}_{}.png", &key()[..8]));
        let mut output = fs::File::create_new(&path)?;
        if let Err(e) = output.write_all(&bytes).and_then(|_| output.sync_all()) {
            drop(output);
            let _ = fs::remove_file(&path);
            return Err(e.into());
        }
        Ok(path)
    }

    pub struct Shot {
        pub image: smoke_todo_core::image::DynamicImage,
        pub desktop: Area,
        pub area: Area,
        pub region: bool,
    }

    impl Shot {
        pub fn save(&self, store: &Store, v: &Value, auto_folder: Option<&str>) -> Result<Value> {
            let number = |k: &str| -> Result<u32> {
                Ok(u32::try_from(
                    v[k].as_u64()
                        .ok_or_else(|| anyhow::anyhow!("좌표 오류: {k}"))?,
                )?)
            };
            let (x, y, width, height) = (
                number("x")?,
                number("y")?,
                number("width")?,
                number("height")?,
            );
            let area = self.area.crop(x, y, width, height)?;
            let cropped;
            let image = if area == self.area {
                &self.image
            } else {
                cropped = self.image.crop_imm(x, y, width, height);
                &cropped
            };
            let resource = store.save_image(
                &key(),
                image,
                text(v, "title"),
                v["task"].as_str(),
                v["index"].as_bool().unwrap_or(true),
            )?;
            // A full monitor capture should not replace the user's last region.
            let mut message = "캡처함에 저장했습니다.".to_string();
            if self.region || area != self.area {
                let path = store.root().join("cache/last-region.json");
                let tmp = path.with_extension("tmp");
                if let Err(e) = fs::write(&tmp, serde_json::to_vec(&(self.desktop, area))?)
                    .and_then(|_| fs::rename(&tmp, &path))
                {
                    message.push_str(&format!(" 마지막 영역 기록 실패: {e}"));
                }
            }
            let mut failed = false;
            if let Some(dir) = auto_folder {
                match export(store, &resource, dir) {
                    Ok(path) => message.push_str(&format!("  PNG · {}", path.display())),
                    Err(e) => {
                        failed = true;
                        message.push_str(&format!("  폴더 저장 실패: {e}"));
                    }
                }
            }
            Ok(json!({"message":message,"export_failed":failed}))
        }
    }

    #[test]
    fn crop_repeats_absolute_pixels_and_exports_without_overwriting() {
        let base = std::env::temp_dir().join(format!("smoke-capture-{}", key()));
        let store = Store::open(base.join("data")).unwrap();
        let desktop = Area {
            left: -800,
            top: 0,
            width: 1600,
            height: 600,
        };
        let shot = Shot {
            image: smoke_todo_core::image::DynamicImage::new_rgb8(100, 80),
            desktop,
            area: desktop.crop(30, 40, 100, 80).unwrap(),
            region: true,
        };
        let input = json!({"title":"테스트","x":10,"y":20,"width":40,"height":30});
        let dir = base.join("한글 폴더");
        assert!(last_area(store.root(), desktop).is_err());
        shot.save(&store, &input, None).unwrap();
        assert!(!dir.exists());
        assert_eq!(
            last_area(store.root(), desktop).unwrap(),
            Area {
                left: -760,
                top: 60,
                width: 40,
                height: 30
            }
        );
        assert!(
            last_area(
                store.root(),
                Area {
                    width: 1200,
                    ..desktop
                }
            )
            .is_err()
        );
        assert!(shot.area.crop(u32::MAX, 0, 2, 2).is_err());
        for _ in 0..2 {
            assert_eq!(
                shot.save(&store, &input, dir.to_str()).unwrap()["export_failed"],
                false
            );
        }
        let files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 2);
        let png = fs::read(&files[0]).unwrap();
        let image = smoke_todo_core::image::load_from_memory(&png).unwrap();
        assert_eq!((image.width(), image.height()), (40, 30));
        let changed = json!({"title":"오류","x":0,"y":0,"width":50,"height":30});
        assert_eq!(
            shot.save(&store, &changed, files[0].to_str()).unwrap()["export_failed"],
            true
        );
        assert_eq!(
            store
                .query("captures", json!({}))
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert_eq!(fs::read(&files[0]).unwrap(), png);
        drop(store);
        fs::remove_dir_all(base).unwrap();
    }
}

#[cfg(windows)]
pub use files::{Area, Shot, last_area};

#[cfg(windows)]
pub enum Outcome {
    Cancelled,
    Saved(Value),
    Preview(Shot, Value, Vec<u8>, Size<Pixels>),
}

#[cfg(windows)]
pub fn take(store: &Store, mode: native::Capture, preview_width: u32) -> Result<Outcome> {
    let settings = store.settings()?;
    // Keep the selector's Win32 message queue separate from GPUI's executors.
    let root = store.root().to_owned();
    let shot = std::thread::Builder::new()
        .spawn(move || native::capture(mode, &root))?
        .join()
        .map_err(|_| anyhow::anyhow!("화면 캡처 실패"))??;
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
            .save(store, &initial, Some(&settings.capture_folder))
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
