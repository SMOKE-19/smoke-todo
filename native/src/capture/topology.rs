use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

const CACHE: &str = "cache/last-region.json";
const VERSION: u8 = 2;
pub const RESELECT: &str = "화면 구성이 변경됐거나 확인할 수 없습니다. 영역을 다시 지정하세요.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Area {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Area {
    fn valid(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.left.checked_add(self.width).is_some()
            && self.top.checked_add(self.height).is_some()
    }

    pub fn crop(self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        ensure!(
            self.valid()
                && width > 0
                && height > 0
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

    fn pixels(self) -> i64 {
        i64::from(self.width) * i64::from(self.height)
    }

    // Only called on rectangles with representable endpoints.
    fn overlap(self, other: Area) -> i64 {
        let right = (self.left + self.width).min(other.left + other.width);
        let bottom = (self.top + self.height).min(other.top + other.height);
        let width = right.saturating_sub(self.left.max(other.left)).max(0);
        let height = bottom.saturating_sub(self.top.max(other.top)).max(0);
        i64::from(width) * i64::from(height)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub device_path: String,
    pub bounds: Area,
    pub dpi: u32,
    pub rotation: u16,
    pub primary: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topology {
    pub desktop: Area,
    displays: Vec<Display>,
}

#[derive(Serialize, Deserialize)]
struct Region<T> {
    version: u8,
    topology: T,
    area: Area,
}

impl Topology {
    // An unidentified or ambiguous layout still allows an explicit capture, never a repeat.
    pub fn new(desktop: Area, mut displays: Vec<Display>) -> Self {
        for display in &mut displays {
            display.device_path.make_ascii_lowercase();
        }
        displays.sort_unstable_by(|a, b| a.device_path.cmp(&b.device_path));
        if !desktop.valid()
            || displays.iter().filter(|d| d.primary).count() != 1
            || displays.iter().enumerate().any(|(i, d)| {
                d.device_path.trim().is_empty()
                    || d.dpi == 0
                    || !matches!(d.rotation, 0 | 90 | 180 | 270)
                    || !d.bounds.valid()
                    || desktop.overlap(d.bounds) != d.bounds.pixels()
                    || displays[..i].iter().any(|prev| {
                        prev.device_path == d.device_path || prev.bounds.overlap(d.bounds) != 0
                    })
            })
        {
            displays.clear();
        }
        Self { desktop, displays }
    }

    // A drag may span monitors, but not an unpainted gap in the virtual desktop.
    fn covers(&self, area: Area) -> bool {
        area.valid()
            && self
                .displays
                .iter()
                .map(|d| d.bounds.overlap(area))
                .sum::<i64>()
                == area.pixels()
    }

    fn forget(root: &Path) -> Result<()> {
        match fs::remove_file(root.join(CACHE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    pub fn remember(&self, root: &Path, area: Area) -> Result<()> {
        let path = root.join(CACHE);
        // Never leave an older, unrelated selection usable if writing this one fails.
        Self::forget(root)?;
        ensure!(self.covers(area), "{RESELECT}");
        let bytes = serde_json::to_vec(&Region {
            version: VERSION,
            topology: self,
            area,
        })?;
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn repeat<T>(
        &self,
        root: &Path,
        grab: impl FnOnce(Area) -> Result<T>,
        current: impl FnOnce() -> Self,
    ) -> Result<T> {
        let bytes = match fs::read(root.join(CACHE)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                anyhow::bail!("먼저 영역을 지정해 캡처하세요.");
            }
            Err(e) => anyhow::bail!("{RESELECT} ({e})"),
        };
        let saved = serde_json::from_slice::<Region<Self>>(&bytes)
            .ok()
            .filter(|r| r.version == VERSION && r.topology == *self && self.covers(r.area));
        let Some(saved) = saved else {
            Self::forget(root)?;
            anyhow::bail!("{RESELECT}");
        };
        let image = grab(saved.area);
        // A hot-plug or scale change during BitBlt must not reach preview or auto-save.
        if current() != *self {
            Self::forget(root)?;
            anyhow::bail!("{RESELECT}");
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(change: impl FnOnce(&mut Vec<Display>)) -> Topology {
        let desktop = Area {
            left: -1280,
            top: -1080,
            width: 3840,
            height: 2520,
        };
        let mut displays = vec![
            Display {
                device_path: "top".into(),
                bounds: desktop.crop(1280, 0, 1920, 1080).unwrap(),
                dpi: 120,
                rotation: 0,
                primary: false,
            },
            Display {
                device_path: "main".into(),
                bounds: desktop.crop(1280, 1080, 2560, 1440).unwrap(),
                dpi: 144,
                rotation: 0,
                primary: true,
            },
            Display {
                device_path: "left".into(),
                bounds: desktop.crop(0, 1080, 1280, 1024).unwrap(),
                dpi: 96,
                rotation: 0,
                primary: false,
            },
        ];
        change(&mut displays);
        Topology::new(desktop, displays)
    }

    fn unchanged() -> Topology {
        layout(|_| {})
    }

    #[test]
    fn same_outer_bounds_do_not_authorize_capture_and_hotplug_discards_frame() {
        let root = std::env::temp_dir().join(format!("smoke-region-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("cache")).unwrap();
        let original = unchanged();
        // Still wholly covered after the top display moves 640 physical pixels.
        let area = original.desktop.crop(2000, 1040, 100, 80).unwrap();
        for changed in [
            layout(|d| d[0].bounds.left += 640),
            layout(|d| d[0].bounds.width -= 10),
            layout(|d| d[0].dpi = 144),
            layout(|d| d[2].rotation = 180),
            layout(|d| {
                d[0].primary = true;
                d[1].primary = false;
            }),
            layout(|d| {
                d.remove(0);
            }),
            layout(|d| d[0].device_path = "replacement".into()),
            layout(|d| d[0].device_path.clear()),
            layout(|d| d[0].device_path = "MAIN".into()),
            layout(|d| d[1].dpi = 0),
            layout(|d| d.clear()),
        ] {
            original.remember(&root, area).unwrap();
            assert!(
                changed
                    .repeat::<()>(&root, |_| panic!("unsafe capture"), unchanged)
                    .is_err()
            );
            // Reconnecting after a detected change must not resurrect the old region.
            assert!(
                original
                    .repeat::<()>(&root, |_| panic!("stale capture"), unchanged)
                    .is_err()
            );
            original.remember(&root, area).unwrap();
            assert!(original.repeat(&root, Ok, || changed).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_legacy_corrupt_unknown_and_uncovered_cache_entries() {
        let root = std::env::temp_dir().join(format!("smoke-region-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("cache")).unwrap();
        let topology = unchanged();
        let area = topology.desktop.crop(1270, 1100, 20, 20).unwrap();
        let entry = |version, area| {
            serde_json::to_vec(&Region {
                version,
                topology: &topology,
                area,
            })
            .unwrap()
        };
        for bytes in [
            serde_json::to_vec(&(topology.desktop, area)).unwrap(),
            b"{".to_vec(),
            entry(VERSION + 1, area),
            entry(VERSION, Area { top: -10, ..area }),
            entry(
                VERSION,
                Area {
                    left: i32::MAX,
                    ..area
                },
            ),
            entry(VERSION, Area { width: 0, ..area }),
        ] {
            fs::write(root.join(CACHE), bytes).unwrap();
            assert!(
                topology
                    .repeat::<()>(&root, |_| panic!("unsafe capture"), unchanged)
                    .is_err()
            );
        }
        fs::remove_dir_all(root).unwrap();
    }
}
