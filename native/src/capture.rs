use anyhow::{Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn folder(workspace: &Path, path: &str) -> Result<PathBuf> {
    if path.is_empty() {
        return Ok(workspace.join("Captures"));
    }
    let path = PathBuf::from(path);
    ensure!(path.is_absolute(), "폴더의 전체 경로를 입력하세요.");
    Ok(path)
}

pub fn prepare_folder(workspace: &Path, path: &str) -> Result<PathBuf> {
    let dir = folder(workspace, path)?;
    fs::create_dir_all(&dir)
        .map_err(|e| anyhow::anyhow!("저장 폴더를 열 수 없습니다: {} · {e}", dir.display()))?;
    Ok(dir)
}

#[cfg(any(windows, test))]
#[path = "capture/topology.rs"]
mod topology;

#[cfg(any(windows, test))]
mod files {
    use super::topology::{Area, Topology};
    use super::{Path, PathBuf, Result, fs, prepare_folder};
    use serde_json::{Value, json};
    use smoke_todo_core::{
        Store,
        image::{DynamicImage, RgbaImage},
    };
    use std::io::Write;
    use uuid::Uuid;

    impl Area {
        // The DIB is top-down BGRA, the capture store expects opaque RGBA.
        pub fn read_bgra(self, source: &[u8], area: Area) -> Result<DynamicImage, String> {
            let stride = self.width as usize * 4;
            let offset = (area.left - self.left) as usize * 4;
            let row_size = area.width as usize * 4;
            let mut rgba = Vec::with_capacity(row_size * area.height as usize);
            for row in source
                .chunks_exact(stride)
                .skip((area.top - self.top) as usize)
                .take(area.height as usize)
            {
                rgba.extend_from_slice(&row[offset..offset + row_size]);
            }
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
                pixel[3] = 255;
            }
            let image = RgbaImage::from_raw(area.width as u32, area.height as u32, rgba)
                .ok_or("Windows 화면 캡처에 실패했습니다")?;
            Ok(DynamicImage::ImageRgba8(image))
        }
    }

    fn export(store: &Store, id: &str, workspace: &Path, directory: &str) -> Result<PathBuf> {
        let dir = prepare_folder(workspace, directory)?;
        let bytes = store.asset(id, false)?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S%.3f");
        let suffix = Uuid::new_v4().as_fields().0;
        let path = dir.join(format!("SmokeTodo_{stamp}_{suffix:08x}.png"));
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
        pub topology: Topology,
        pub area: Area,
        pub region: bool,
    }

    impl Shot {
        pub fn save(
            &self,
            store: &Store,
            key: &str,
            v: &Value,
            auto_folder: Option<(&Path, &str)>,
        ) -> Result<Value> {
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
                key,
                image,
                v["title"].as_str().unwrap_or_default(),
                v["task"].as_str(),
                v["index"].as_bool().unwrap_or(true),
            )?;
            let id = resource["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("캡처 자료 ID가 없습니다."))?;
            // A full monitor capture should not replace the user's last region.
            let mut message = "캡처함에 저장했습니다.".to_string();
            if (self.region || area != self.area)
                && let Err(e) = self.topology.remember(store.root(), area)
            {
                message.push_str(&format!(" 마지막 영역 기록 실패: {e}"));
            }
            let mut failed = false;
            if let Some((workspace, dir)) = auto_folder {
                match export(store, id, workspace, dir) {
                    Ok(path) => message.push_str(&format!("  PNG · {}", path.display())),
                    Err(e) => {
                        failed = true;
                        message.push_str(&format!("  폴더 저장 실패: {e}"));
                    }
                }
            }
            Ok(json!({"id":id,"message":message,"export_failed":failed}))
        }
    }

    #[test]
    fn crop_repeats_absolute_pixels_and_exports_without_overwriting() {
        let key = || Uuid::new_v4().to_string();
        let base = std::env::temp_dir().join(format!("smoke-capture-{}", key()));
        let store = Store::open(base.join("data")).unwrap();
        use super::topology::Display;
        use smoke_todo_core::image::{ImageFormat, Rgba};
        let desktop = Area {
            left: -60,
            top: 0,
            width: 160,
            height: 120,
        };
        let layout = |reverse: bool| {
            let mut displays = vec![
                Display {
                    device_path: "left".into(),
                    bounds: desktop.crop(0, 0, 60, 120).unwrap(),
                    dpi: 120,
                    primary: false,
                    rotation: 0,
                },
                Display {
                    device_path: "right".into(),
                    bounds: desktop.crop(60, 0, 100, 120).unwrap(),
                    dpi: 144,
                    primary: true,
                    rotation: 0,
                },
            ];
            if reverse {
                displays.reverse();
                displays[0].device_path.make_ascii_uppercase();
            }
            Topology::new(desktop, displays)
        };
        // A physical-pixel grid crosses the two monitors at x=0. Both crops
        // must match the reference PNG, including B/R order and alpha.
        let mut bgra = Vec::new();
        for y in 0..120u8 {
            for x in 0..160u8 {
                bgra.extend_from_slice(&[x ^ y, y, x, 0]);
            }
        }
        let reference = RgbaImage::from_fn(40, 30, |x, y| {
            let (x, y) = (x as u8 + 40, y as u8 + 60);
            Rgba([x, y, x ^ y, 255])
        });
        let baseline = base.join("reference.png");
        reference
            .save_with_format(&baseline, ImageFormat::Png)
            .unwrap();
        let area = desktop.crop(30, 40, 100, 80).unwrap();
        let shot = Shot {
            image: desktop.read_bgra(&bgra, area).unwrap(),
            topology: layout(false),
            area,
            region: true,
        };
        let input = json!({"title":"테스트","x":10,"y":20,"width":40,"height":30});
        let dir = base.join("한글 폴더");
        assert!(
            shot.topology
                .repeat(store.root(), Ok, || layout(false))
                .is_err()
        );
        let request = key();
        let saved = shot.save(&store, &request, &input, None).unwrap();
        let bytes = store.asset(saved["id"].as_str().unwrap(), false).unwrap();
        assert_eq!(
            smoke_todo_core::image::load_from_memory_with_format(&bytes, ImageFormat::Png)
                .unwrap()
                .into_rgba8(),
            reference
        );
        assert_eq!(shot.save(&store, &request, &input, None).unwrap(), saved);
        let export = Some((base.as_path(), dir.to_str().unwrap()));
        assert!(!dir.exists());
        assert!(shot.area.crop(u32::MAX, 0, 2, 2).is_err());
        assert_eq!(
            shot.save(&store, &key(), &input, export).unwrap()["export_failed"],
            false
        );
        let topology = layout(true);
        let (image, area) = topology
            .repeat(
                store.root(),
                |area| {
                    assert_eq!(
                        area,
                        Area {
                            left: -20,
                            top: 60,
                            width: 40,
                            height: 30
                        }
                    );
                    Ok((desktop.read_bgra(&bgra, area).unwrap(), area))
                },
                || layout(false),
            )
            .unwrap();
        let repeated = Shot {
            image,
            topology,
            area,
            region: true,
        };
        let initial = json!({"title":"다시 캡처","x":0,"y":0,"width":40,"height":30});
        assert_eq!(
            repeated.save(&store, &key(), &initial, export).unwrap()["export_failed"],
            false
        );
        let files: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(files.len(), 2);
        let png = fs::read(&files[0]).unwrap();
        let expected = smoke_todo_core::image::open(baseline).unwrap().into_rgba8();
        for file in &files {
            assert_eq!(
                smoke_todo_core::image::open(file).unwrap().into_rgba8(),
                expected
            );
        }
        let changed = json!({"title":"오류","x":0,"y":0,"width":50,"height":30});
        assert_eq!(
            shot.save(&store, &key(), &changed, Some((&base, files[0].to_str().unwrap())))
                .unwrap()["export_failed"],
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
pub use files::Shot;
#[cfg(windows)]
pub use topology::{Area, Display, RESELECT, Topology};

#[cfg(windows)]
pub fn acquire(
    store: &smoke_todo_core::Store,
    mode: crate::native::Capture,
) -> Result<Option<Shot>> {
    // The selector's Win32 message queue and DPI context belong to one shot.
    let root = store.root();
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .spawn_scoped(scope, move || crate::native::capture(mode, root))?
            .join()
            .map_err(|_| anyhow::anyhow!("화면 캡처 실패"))?
    })
}
