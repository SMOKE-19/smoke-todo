use super::*;
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

const PREFERENCE: &str = "workspace.json";

pub(super) fn local() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("AppData 폴더를 찾지 못했습니다.")?
        .join("dev.smoke.todo"))
}

// SMOKE_TODO_DATA names the store itself, not its parent. Never write a
// development session's preferences or exports outside that directory.
pub fn root(store: &Store) -> &Path {
    if std::env::var_os("SMOKE_TODO_DATA").is_none() && store.root().ends_with("data") {
        store.root().parent().unwrap_or(store.root())
    } else {
        store.root()
    }
}

#[derive(Serialize, Deserialize)]
struct Preference {
    path: PathBuf,
    #[serde(default)]
    choose_on_start: bool,
}

impl Preference {
    fn save(&self, local: &Path) -> Result<()> {
        fs::create_dir_all(local)?;
        let tmp = local.join(format!(".workspace-{}.tmp", key()));
        let result = (|| {
            let mut file = fs::File::create_new(&tmp)?;
            file.write_all(&serde_json::to_vec(&self)?)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, local.join(PREFERENCE))?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
}

pub struct Startup {
    local: Option<PathBuf>,
    previous: Option<PathBuf>,
    automatic: bool,
    error: String,
}

impl Startup {
    pub fn read() -> Result<Self> {
        if let Some(data) = std::env::var_os("SMOKE_TODO_DATA") {
            ensure!(!data.is_empty(), "SMOKE_TODO_DATA 경로가 비어 있습니다.");
            return Ok(Self {
                local: None,
                previous: Some(PathBuf::from(data)),
                automatic: true,
                error: String::new(),
            });
        }
        Ok(Self::load(local()?))
    }

    fn load(local: PathBuf) -> Self {
        let mut state = Self {
            previous: None,
            local: Some(local.clone()),
            automatic: false,
            error: String::new(),
        };
        match fs::read(local.join(PREFERENCE))
            .and_then(|bytes| Ok(serde_json::from_slice::<Preference>(&bytes)?))
        {
            Ok(pref) if pref.path.is_absolute() => {
                state.previous = Some(pref.path);
                state.automatic = !pref.choose_on_start;
                return state;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => {
                state.error =
                    "저장한 경로를 읽지 못했습니다. 워크스페이스를 다시 선택하세요.".into()
            }
        }
        if local.join("data/database/work.sqlite").is_file()
            || local.join("data.restore-pending").is_dir()
            || local.join("data.restore-previous").is_dir()
        {
            state.previous = Some(local);
        }
        state
    }
}

struct Opened {
    store: Store,
    events: async_channel::Receiver<()>,
}

#[derive(Clone, Copy)]
enum Mode {
    Resume,
    Select,
    Copy,
}

fn open(
    path: PathBuf,
    local: Option<&Path>,
    previous: Option<&Path>,
    mode: Mode,
) -> Result<Opened> {
    let (data, existing) = if local.is_some() {
        ensure!(
            path.is_absolute()
                && !path
                    .components()
                    .any(|p| matches!(p, std::path::Component::ParentDir)),
            "워크스페이스의 전체 경로를 입력하세요."
        );
        let data = path.join("data");
        let existing = data.try_exists()?
            || path.join("data.restore-pending").try_exists()?
            || path.join("data.restore-previous").try_exists()?;
        if existing {
            ensure!(
                !matches!(mode, Mode::Copy),
                "데이터가 있는 폴더에는 복사할 수 없습니다. 빈 폴더를 선택하세요."
            );
        } else {
            ensure!(
                !matches!(mode, Mode::Resume) && previous != Some(path.as_path()),
                "이전 워크스페이스를 찾을 수 없습니다. 드라이브를 연결하거나 다른 폴더를 선택하세요."
            );
            if let Some(previous) = previous {
                let source = previous.join("data");
                if let Ok(source) = source.canonicalize() {
                    let ancestor = path
                        .ancestors()
                        .find(|p| p.exists())
                        .context("폴더를 찾을 수 없습니다.")?;
                    ensure!(
                        !ancestor.canonicalize()?.starts_with(&source),
                        "기존 데이터 폴더 밖을 선택하세요."
                    );
                }
            }
            fs::create_dir_all(&path)?;
            for entry in fs::read_dir(&path)? {
                let entry = entry?;
                let name = entry.file_name();
                // Retry an interrupted import without consuming or deleting its private staging tree.
                let interrupted = matches!(mode, Mode::Copy)
                    && entry.file_type()?.is_dir()
                    && name
                        .to_str()
                        .and_then(|s| s.strip_prefix(".import-"))
                        .is_some_and(|s| uuid::Uuid::parse_str(s).is_ok());
                ensure!(
                    name == "data.desktop.lock" || interrupted,
                    "빈 폴더 또는 기존 Smoke Todo 워크스페이스를 선택하세요."
                );
            }
        }
        (data, existing)
    } else {
        // In particular, don't fabricate an empty root between the two restore renames.
        (path.clone(), false)
    };
    if matches!(mode, Mode::Copy) {
        let source = previous
            .context("이전 워크스페이스가 없습니다.")?
            .join("data");
        ensure!(
            !path.canonicalize()?.starts_with(source.canonicalize()?),
            "기존 데이터 폴더 밖을 선택하세요."
        );
        Store::copy_closed_data(&source, &data)?;
    }
    let (updates, events) = async_channel::bounded(1);
    let observer = move |_, _| {
        let _ = updates.try_send(());
    };
    let store = if existing || matches!(mode, Mode::Copy) {
        Store::resume_with_job_observer(data, observer)?
    } else {
        Store::open_with_job_observer(data, observer)?
    };
    if let Some(local) = local
        && !matches!(mode, Mode::Resume)
    {
        Preference {
            path,
            choose_on_start: false,
        }
        .save(local)
        .context("워크스페이스 경로를 저장하지 못했습니다.")?;
    }
    Ok(Opened { store, events })
}

type Start = Box<
    dyn FnOnce(
        Store,
        async_channel::Receiver<()>,
        &mut Window,
        &mut App,
    ) -> Result<Entity<Console>>,
>;

pub struct Launcher {
    startup: Startup,
    path: Entity<InputState>,
    busy: bool,
    start: Option<Start>,
    running: Option<Entity<Console>>,
}

impl Launcher {
    pub fn new(
        startup: Startup,
        w: &mut Window,
        cx: &mut Context<Self>,
        start: impl FnOnce(
            Store,
            async_channel::Receiver<()>,
            &mut Window,
            &mut App,
        ) -> Result<Entity<Console>>
        + 'static,
    ) -> Self {
        let path = startup
            .previous
            .clone()
            .or_else(|| {
                dirs::document_dir()
                    .or_else(dirs::home_dir)
                    .map(|p| p.join("Smoke Todo"))
            })
            .unwrap_or_default();
        let input = cx.new(|c| {
            InputState::new(w, c)
                .placeholder("워크스페이스 폴더 경로")
                .default_value(path.display().to_string())
        });
        let mut view = Self {
            startup,
            path: input,
            busy: false,
            start: Some(Box::new(start)),
            running: None,
        };
        if view.startup.automatic {
            view.launch(path, Mode::Resume, w, cx);
        }
        view
    }

    fn launch(&mut self, path: PathBuf, mode: Mode, w: &Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let local = self.startup.local.clone();
        let previous = self.startup.previous.clone();
        self.startup.error.clear();
        let job = cx
            .background_executor()
            .spawn(async move { open(path, local.as_deref(), previous.as_deref(), mode) });
        cx.spawn_in(w, async move |weak, c| {
            let result = job.await;
            let _ = weak.update_in(c, |s, w, c| {
                s.busy = false;
                match result {
                    Ok(opened) => {
                        let start = s.start.take().unwrap();
                        match start(opened.store, opened.events, w, c) {
                            Ok(console) => s.running = Some(console),
                            Err(error) => s.startup.error = format!("{error:#}"),
                        }
                    }
                    Err(error) => s.startup.error = format!("{error:#}"),
                }
                c.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn browse(&mut self, w: &Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("워크스페이스 선택".into()),
        });
        cx.spawn_in(w, async move |weak, c| {
            let result = picker.await;
            let _ = weak.update_in(c, |s, w, c| {
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            s.path.update(c, |input, c| {
                                input.set_value(path.display().to_string(), w, c)
                            });
                            s.startup.error.clear();
                        }
                    }
                    Ok(Err(e)) => s.startup.error = e.to_string(),
                    _ => {}
                }
                c.notify();
            });
        })
        .detach();
    }
}

impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(console) = &self.running {
            return console.clone().into_any_element();
        }
        let mut card = panel(cx)
            .gap_4()
            .p_6()
            .w_full()
            .max_w(px(620.))
            .child(div().text_color(cx.theme().ring).child("Smoke Todo"))
            .child(section("워크스페이스 선택").text_size(px(23.)));
        if self.busy {
            card = card.child(muted("워크스페이스를 준비하고 있습니다…", cx));
        } else if self.startup.local.is_some() && self.start.is_some() {
            let browse = Button::new("browse")
                .label("폴더 선택")
                .on_click(cx.listener(|s, _, w, c| s.browse(w, c)));
            card = card
                .child(muted("빈 폴더나 기존 워크스페이스를 선택하세요.\n업무와 첨부는 data에, 문서는 data/Notes에, 자동 저장 PNG는 Captures에 모입니다.\n기존 DB를 열면 이전 버전 앱에서 열 수 없습니다. 원본을 남기려면 복사하세요.", cx))
                .child(div().flex().gap_2().items_center()
                    .child(div().flex_1().min_w_0().child(Input::new(&self.path)))
                    .child(browse));
            let action = |label: &'static str, mode| {
                Button::new(label)
                    .label(label)
                    .on_click(cx.listener(move |s, _, w, c| {
                        let path = PathBuf::from(s.path.read(c).value().trim().trim_matches('"'));
                        s.launch(path, mode, w, c);
                    }))
            };
            let mut actions = toolbar().child(action("열기 / 새로 만들기", Mode::Select).primary());
            if let Some(previous) = &self.startup.previous {
                let hint = format!(
                    "이전 위치 · {}\n이전 업무를 옮기려면 위에 빈 폴더를 지정하고 복사하세요. 기존 데이터는 그대로 남습니다.",
                    previous.display()
                );
                card = card.child(muted(hint, cx));
                actions = actions.child(action("이전 데이터 복사 후 열기", Mode::Copy));
            }
            card = card.child(actions);
        }
        if !self.startup.error.is_empty() {
            card = card.child(muted(self.startup.error.clone(), cx).text_color(cx.theme().danger));
        }
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(card)
            .into_any_element()
    }
}

impl Console {
    pub(super) fn vault_options(&self, cx: &Cx) -> Div {
        let mut row = toolbar()
            .child(section("워크스페이스"))
            .child(div().flex_1())
            .child(self.button("폴더 열기", cx, |s, _, c| {
                c.open_with_system(root(&s.store));
                Ok(())
            }));
        if std::env::var_os("SMOKE_TODO_DATA").is_none() {
            let choose = !self.choose_on_start;
            row = row.child(self.button(
                if choose {
                    "다음 실행 시 변경"
                } else {
                    "변경 예약 취소"
                },
                cx,
                move |s, _, _| {
                    Preference {
                        path: root(&s.store).to_owned(),
                        choose_on_start: choose,
                    }
                    .save(&local()?)?;
                    s.choose_on_start = choose;
                    Ok(())
                },
            ));
        }
        let mut card = panel(cx)
            .child(row)
            .child(muted(root(&self.store).display().to_string(), cx));
        if self.choose_on_start {
            card = card.child(muted(
                "트레이에서 종료한 뒤 다시 열면 워크스페이스를 선택합니다.",
                cx,
            ));
        }
        card
    }
}

#[cfg(test)]
mod tests {
    use super::{Mode, PREFERENCE, Result, Startup, Store, fs, key, open, text};

    #[test]
    fn missing_locked_or_unrelated_directory_never_replaces_selection() -> Result<()> {
        let base = std::env::temp_dir().join(key());
        let local = base.join("AppData");
        let vault = base.join("내 업무");
        assert!(!Startup::load(local.clone()).automatic);
        let session = open(vault.clone(), Some(&local), None, Mode::Select)?;
        let pref = fs::read(local.join(PREFERENCE))?;
        assert!(open(vault.clone(), Some(&local), None, Mode::Resume).is_err());
        drop(session);
        let next = Startup::load(local.clone());
        assert!(next.automatic);
        assert_eq!(next.previous.as_ref(), Some(&vault));
        let moved = base.join("moved");
        fs::rename(&vault, &moved)?;
        assert!(open(vault.clone(), Some(&local), None, Mode::Resume).is_err());
        assert!(!vault.exists());
        let other = base.join("unrelated");
        fs::create_dir_all(other.join("data"))?;
        fs::write(other.join("data/file"), "keep")?;
        assert!(open(other.clone(), Some(&local), None, Mode::Select).is_err());
        assert!(!other.join("data/database").exists());
        assert_eq!(fs::read(local.join(PREFERENCE))?, pref);
        drop(open(moved, Some(&local), None, Mode::Select)?);
        fs::remove_dir_all(base)?;
        Ok(())
    }

    #[test]
    fn legacy_import_keeps_originals_and_recovers_from_failed_verification() -> Result<()> {
        let base = std::env::temp_dir().join(key());
        let local = base.join("AppData");
        let target = base.join("새 워크스페이스");
        let store = Store::open(local.join("data"))?;
        let image = smoke_todo_core::image::DynamicImage::new_rgb8(20, 15);
        let resource = store.save_image(&key(), &image, "첨부", None, false)?;
        let asset = store.root().join(text(&resource, "local_path"));
        let png = fs::read(&asset)?;
        fs::write(store.root().join("theme"), "light")?;
        store.save_document("첫 폴더/기록.md", None, "본문")?;
        drop(store);
        let startup = Startup::load(local.clone());
        assert!(!startup.automatic);
        assert_eq!(startup.previous.as_ref(), Some(&local));
        let import = || open(target.clone(), Some(&local), Some(&local), Mode::Copy);
        let nested = local.join("data/Notes/잘못된 대상");
        assert!(open(nested.clone(), Some(&local), Some(&local), Mode::Copy).is_err());
        assert!(!nested.exists());
        fs::write(&asset, b"broken")?;
        assert!(import().is_err());
        assert!(!target.join("data").exists() && !local.join(PREFERENCE).exists());
        fs::write(&asset, &png)?;
        let orphan = target.join(format!(".import-{}", key()));
        fs::create_dir(&orphan)?;
        fs::write(orphan.join("partial"), "interrupted")?;
        assert!(open(target.clone(), Some(&local), Some(&local), Mode::Select).is_err());
        let session = import()?;
        assert_eq!(fs::read_to_string(orphan.join("partial"))?, "interrupted");
        assert_eq!(session.store.asset(text(&resource, "id"), false)?, png);
        assert_eq!(session.store.note("첫 폴더/기록.md")?, "본문");
        assert_eq!(fs::read(&asset)?, png);
        assert_eq!(fs::read_to_string(target.join("data/theme"))?, "light");
        assert_eq!(Startup::load(local.clone()).previous, Some(target.clone()));
        drop(session);
        assert!(import().is_err());
        fs::remove_dir_all(base)?;
        Ok(())
    }

    #[test]
    fn broken_preferences_and_requested_switch_do_not_force_a_new_store() -> Result<()> {
        let base = std::env::temp_dir().join(key());
        let local = base.join("AppData");
        let path = base.join("회의 자료");
        drop(open(path.clone(), Some(&local), None, Mode::Select)?);
        super::Preference {
            path: path.clone(),
            choose_on_start: true,
        }
        .save(&local)?;
        let switch = Startup::load(local.clone());
        assert!(!switch.automatic);
        assert_eq!(switch.previous, Some(path.clone()));
        fs::write(local.join(PREFERENCE), b"{")?;
        let broken = Startup::load(local.clone());
        assert!(!broken.automatic && !broken.error.is_empty());
        drop(open(path.clone(), Some(&local), None, Mode::Select)?);
        assert_eq!(Startup::load(local).previous, Some(path));
        fs::remove_dir_all(base)?;
        Ok(())
    }

    #[test]
    fn restore_only_replaces_managed_data() -> Result<()> {
        let base = std::env::temp_dir().join(key());
        let local = base.join("AppData");
        let vault = base.join("work");
        let session = open(vault.clone(), Some(&local), None, Mode::Select)?;
        let backup = session.store.create_backup(&base)?;
        fs::create_dir(vault.join("Captures"))?;
        fs::write(vault.join("Captures/keep.png"), b"export")?;
        fs::write(vault.join("data/after-backup"), b"previous")?;
        session.store.prepare_restore(&backup)?;
        drop(session);
        let next = Startup::load(local.clone());
        let session = open(next.previous.unwrap(), Some(&local), None, Mode::Resume)?;
        assert!(!session.store.root().join("after-backup").exists());
        assert_eq!(fs::read(vault.join("Captures/keep.png"))?, b"export");
        assert_eq!(Startup::load(local).previous, Some(vault));
        drop(session);
        fs::remove_dir_all(base)?;
        Ok(())
    }
}
