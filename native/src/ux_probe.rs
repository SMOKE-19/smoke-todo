//! Opt-in test driver. Only observations cross the boundary; policy lives in auto-verif.
use super::*;
use std::{cell::RefCell, fs, time::Instant};

mod study;
pub(super) use study::Study;

thread_local! {
    static GEOMETRY: RefCell<Value> = RefCell::new(json!({}));
}

fn rect(b: Bounds<Pixels>) -> Value {
    json!([
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height)
    ])
}

pub fn watch(element: Div, key: &'static str) -> Div {
    element.on_children_prepainted(move |children, _, _| {
        GEOMETRY.with_borrow_mut(|g| g[key] = children.into_iter().map(rect).collect());
    })
}

pub fn label(element: Div, text: &'static str) -> Div {
    element.on_children_prepainted(move |children, w, _| {
        if let Some(bounds) = children.first() {
            let style = w.text_style();
            let font_size = style.font_size.to_pixels(w.rem_size());
            let line = w.text_system().shape_line(
                text.into(),
                font_size,
                &[style.to_run(text.len())],
                None,
            );
            GEOMETRY.with_borrow_mut(|g| {
                g["heading"] = json!({
                    "box":rect(*bounds),
                    "ink":[f32::from(line.width), f32::from(line.ascent + line.descent)]
                });
            });
        }
    })
}

pub struct Request {
    pub size: Size<Pixels>,
    dir: PathBuf,
    tasks: usize,
    theme: String,
}

impl Request {
    pub fn read() -> Result<Option<Self>> {
        if !std::env::args().any(|a| a == "--ux-probe") {
            return Ok(None);
        }
        let data = PathBuf::from(
            std::env::var_os("SMOKE_TODO_DATA")
                .ok_or_else(|| anyhow::anyhow!("probe requires a fresh SMOKE_TODO_DATA"))?,
        );
        ensure!(
            data.is_absolute() && data.ends_with("data"),
            "invalid probe root"
        );
        let dir = data.parent().unwrap().to_owned();
        let config: Value = serde_json::from_slice(&fs::read(dir.join("request.json"))?)?;
        let tasks = config["tasks"].as_u64().unwrap_or(u64::MAX);
        let theme = config["theme"].as_str().unwrap_or("");
        let dpi = config["dpi"].as_f64().unwrap_or_default() as f32;
        let width = config["width"].as_f64().unwrap_or_default() as f32;
        let height = config["height"].as_f64().unwrap_or_default() as f32;
        ensure!(tasks <= 2000 && matches!(theme, "dark" | "light"));
        ensure!(
            (80.0..=300.0).contains(&dpi)
                && (640.0..=4096.0).contains(&width)
                && (360.0..=2160.0).contains(&height)
        );
        fs::create_dir(&data)?; // refuse even an empty pre-existing database directory
        fs::write(dir.join("probe.ready"), "SMOKE_TODO_UX_V1")?;
        Ok(Some(Self {
            dir,
            tasks: tasks as usize,
            theme: theme.into(),
            size: size(px(width * 100. / dpi), px(height * 100. / dpi)),
        }))
    }

    pub fn seed(&self, store: &Store) -> Result<()> {
        fs::write(store.root().join("theme"), &self.theme)?;
        for i in 0..self.tasks {
            command(
                store,
                "create_task",
                json!({
                    "fields":{"title":format!("UX {i:04} · 주간 보고서 검토 및 자료 정리")}
                }),
            )?;
        }
        Ok(())
    }

    pub fn start(self, view: Entity<Console>, w: &mut Window) {
        w.resize(self.size);
        let probe = Probe {
            dir: self.dir,
            view,
            step: 0,
            started: Instant::now(),
            ready: false,
            first: None,
            previous: None,
        };
        probe.schedule(w);
    }
}

const FRAMES: [&str; 8] = [
    "list",
    "selection",
    "search",
    "edit",
    "tab",
    "away",
    "restore",
    "error",
];

struct Probe {
    dir: PathBuf,
    view: Entity<Console>,
    step: usize,
    started: Instant,
    ready: bool,
    first: Option<String>,
    previous: Option<String>,
}

impl Probe {
    fn schedule(mut self, w: &mut Window) {
        w.on_next_frame(move |w, cx| {
            if let Err(error) = self.tick(w, cx) {
                let _ = fs::write(self.dir.join("probe.error"), error.to_string());
                cx.quit();
            } else if self.step == FRAMES.len() && self.previous.is_none() {
                cx.quit();
            } else {
                self.schedule(w);
            }
        });
        w.refresh();
    }

    fn tick(&mut self, w: &mut Window, cx: &mut App) -> Result<()> {
        ensure!(
            self.started.elapsed().as_secs() < 120,
            "UX driver timed out"
        );
        if let Some(name) = &self.previous {
            if !self.dir.join(format!("{name}.ok")).exists() {
                return Ok(());
            }
            self.previous = None;
            if self.step == FRAMES.len() {
                return Ok(());
            }
        }
        let name = FRAMES[self.step];
        if !self.ready {
            self.started = Instant::now();
            if name == "tab" {
                w.dispatch_keystroke(Keystroke::parse("tab")?, cx);
            } else {
                self.view.update(cx, |s, c| -> Result<()> {
                    match name {
                        "list" | "away" => s.go(Page::Tree(None), w, c)?,
                        "selection" => s.go(
                            self.first.clone().map_or(Page::Tree(None), Page::Task),
                            w,
                            c,
                        )?,
                        "search" => {
                            s.search.update(c, |t, c| t.set_value("UX", w, c));
                            s.go(
                                Page::Search {
                                    scope: "search",
                                    text: s.search.read(c).value().to_string(),
                                },
                                w,
                                c,
                            )?;
                        }
                        "edit" | "restore" | "error" => {
                            s.go(Page::Compose(None), w, c)?;
                            if name == "edit" {
                                s.title.update(c, |t, c| t.set_value("UX 초안 123", w, c));
                            } else if name == "error" {
                                s.yaml_mode = true;
                                s.yaml.update(c, |t, c| t.set_value("job_title: [", w, c));
                                if let Err(error) =
                                    s.source(c).and_then(|source| parse_job(&source))
                                {
                                    s.notice = error.to_string();
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                    c.notify();
                    Ok(())
                })?;
            }
            self.ready = true;
            return Ok(());
        }
        let s = self.view.read(cx);
        if s.loading {
            return Ok(());
        }
        if name == "away" {
            self.step += 1;
            self.ready = false;
            return Ok(());
        }
        if name == "list" {
            self.first = workspace::rows(&s.data.data)
                .next()
                .and_then(|row| row["id"].as_str())
                .map(str::to_owned);
        }
        let focus = if s.title.read(cx).focus_handle(cx).is_focused(w) {
            "title"
        } else if s.contents.read(cx).focus_handle(cx).is_focused(w) {
            "contents"
        } else {
            "other"
        };
        let viewport = w.viewport_size();
        let mut frame = json!({
            "phase":name, "page":s.page.title(),
            "viewport":[f32::from(viewport.width),f32::from(viewport.height)],
            "scale":w.scale_factor(), "theme":if cx.theme().is_dark() {"dark"} else {"light"},
            "geometry":GEOMETRY.with_borrow(Clone::clone),
            "focus":focus, "draft":s.title.read(cx).value().to_string(),
            "rows":workspace::rows(&s.data.data).count(),
            "selected":self.first.is_some() && s.data.data["id"].as_str()==self.first.as_deref(),
            "query":s.search.read(cx).value().to_string(),
            "notice":!s.notice.is_empty(), "elapsed_ms":self.started.elapsed().as_secs_f64()*1000.0,
        });
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let handle = HasWindowHandle::window_handle(w)
                .map_err(|_| anyhow::anyhow!("Windows handle unavailable"))?;
            if let RawWindowHandle::Win32(h) = handle.as_raw() {
                frame["hwnd"] = json!(h.hwnd.get());
            }
        }
        if !matches!(name, "edit" | "tab" | "restore") {
            frame["geometry"].as_object_mut().unwrap().remove("editor");
        }
        fs::write(self.dir.join("frame.tmp"), serde_json::to_vec(&frame)?)?;
        fs::rename(
            self.dir.join("frame.tmp"),
            self.dir.join(format!("{name}.json")),
        )?;
        self.previous = Some(name.to_string());
        self.step += 1;
        self.ready = false;
        Ok(())
    }
}
