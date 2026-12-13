#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(windows)]
mod native;
mod planning;
#[cfg(windows)]
mod shell;
mod views;
mod workspace;

use anyhow::{Result, ensure};
use gpui_kit::{
    component::{
        ActiveTheme, Theme, ThemeMode,
        button::{Button, ButtonVariants},
        input::{Editor, EditorState, Input, InputState, Textarea, TextareaState},
    },
    *,
};
use serde_json::{Value, json};
use smoke_todo_core::{
    Store,
    opencode::{Runner, SuggestRequest},
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};
use uuid::Uuid;
use workspace::{EMPTY_JOB, Page, Snapshot, parse_job, text, value_edit};

type Cx<'a> = Context<'a, Console>;
type FieldAction = Box<dyn Fn(&Store, &str) -> Result<Value> + Send + Sync>;

struct Form {
    label: String,
    editor: Entity<TextareaState>,
    apply: Arc<FieldAction>,
    #[cfg(windows)]
    preview: Option<Entity<shell::CropPreview>>,
}

struct Console {
    button_index: std::cell::Cell<usize>,
    store: Store,
    page: Page,
    offset: usize,
    generation: u64,
    data: Snapshot,
    image: Option<Arc<Image>>,
    loading: bool,
    saving: bool,
    notice: String,
    search: Entity<InputState>,
    title: Entity<InputState>,
    contents: Entity<TextareaState>,
    yaml: Entity<EditorState>,
    path: Vec<usize>,
    yaml_mode: bool,
    drafts: HashMap<Option<String>, String>,
    form: Option<Form>,
    pending_forms: HashMap<Page, Form>,
    retry: Option<(Value, String)>,
    runner: Arc<Runner>,
    search_id: Option<String>,
    search_context: Option<(String, String)>,
    suggestions: Value,
    duplicates: Value,
    mode: String,
    #[cfg(windows)]
    shell: Option<shell::Shell>,
}

fn key() -> String {
    Uuid::new_v4().to_string()
}
fn stack() -> Div {
    div().flex().flex_col().gap_2()
}
fn toolbar() -> Div {
    div().flex().flex_wrap().gap_2().items_center()
}
fn command(store: &Store, op: &str, mut args: Value) -> Result<Value> {
    args["op"] = json!(op);
    if args.get("key").is_none() {
        args["key"] = json!(key());
    }
    store.command(args)
}

impl Console {
    fn new(store: Store, window: &mut Window, cx: &mut Cx) -> Self {
        let mode = store
            .settings()
            .map(|s| s.opencode.provider)
            .unwrap_or_else(|_| "opencode".into());
        let mut view = Self {
            button_index: Default::default(),
            store,
            page: Page::Today,
            offset: 0,
            generation: 0,
            data: Snapshot::default(),
            image: None,
            loading: false,
            saving: false,
            notice: String::new(),
            search: cx.new(|cx| InputState::new(window, cx).placeholder("검색어")),
            title: cx.new(|cx| InputState::new(window, cx).placeholder("업무 제목")),
            contents: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(5)
                    .placeholder("업무 내용")
            }),
            yaml: cx.new(|cx| {
                EditorState::new(window, cx)
                    .language("yaml")
                    .default_value(EMPTY_JOB)
            }),
            path: vec![],
            drafts: HashMap::new(),
            yaml_mode: false,
            form: None,
            pending_forms: HashMap::new(),
            retry: None,
            runner: Arc::new(Runner::default()),
            search_id: None,
            search_context: None,
            suggestions: Value::Null,
            duplicates: Value::Null,
            mode,
            #[cfg(windows)]
            shell: None,
        };
        cx.observe(&view.title, |s, _, c| s.invalidate_search(c))
            .detach();
        cx.observe(&view.contents, |s, _, c| s.invalidate_search(c))
            .detach();
        cx.observe(&view.yaml, |s, _, c| s.invalidate_search(c))
            .detach();
        view.reload(cx);
        view
    }

    fn button(
        &self,
        label: impl Into<String>,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) -> Result<()> + 'static,
    ) -> Button {
        let label = label.into();
        let index = self.button_index.get();
        self.button_index.set(index + 1);
        Button::new((SharedString::from(label.clone()), index))
            .label(label)
            .on_click(cx.listener(move |this, _, w, cx| {
                if this.saving {
                    return;
                }
                if let Err(error) = action(this, w, cx) {
                    this.notice = error.to_string();
                }
                cx.notify();
            }))
    }

    fn link(&self, label: impl Into<String>, page: Page, cx: &Cx) -> Button {
        self.button(label, cx, move |s, w, c| s.go(page.clone(), w, c))
    }

    fn source(&self, cx: &App) -> Result<String> {
        let source = self.yaml.read(cx).value();
        if self.yaml_mode {
            Ok(source.to_string())
        } else {
            value_edit(
                &source,
                &self.path,
                &self.title.read(cx).value(),
                &self.contents.read(cx).value(),
            )
        }
    }

    fn set_source(&mut self, source: String, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let mut root = parse_job(&source)?;
        let job = workspace::job_node(&mut root, &self.path)?;
        self.title.update(cx, |s, c| {
            s.set_value(
                job["job_title"]
                    .as_str()
                    .or(job["job_tilte"].as_str())
                    .unwrap_or("")
                    .to_owned(),
                w,
                c,
            )
        });
        self.contents.update(cx, |s, c| {
            s.set_value(text(job, "job_contents").to_owned(), w, c)
        });
        self.yaml.update(cx, |s, c| s.set_value(source, w, c));
        Ok(())
    }

    fn cancel_search(&mut self) {
        if let Some(id) = self.search_id.take() {
            self.runner.cancel(&id);
        }
        self.suggestions = Value::Null;
        self.duplicates = Value::Null;
        self.search_context = None;
    }

    fn invalidate_search(&mut self, cx: &mut Cx) {
        if let Some((source, selection)) = &self.search_context
            && (self.source(cx).as_ref().ok() != Some(source)
                || self.selected_text(cx) != *selection)
        {
            self.cancel_search();
            cx.notify();
        }
    }

    fn go(&mut self, page: Page, w: &mut Window, cx: &mut Cx) -> Result<()> {
        if let Page::Compose(parent) = &self.page {
            self.drafts.insert(parent.clone(), self.source(cx)?);
        }
        self.cancel_search();
        if let Some(form) = self.form.take() {
            self.pending_forms.insert(self.page.clone(), form);
        }
        self.form = self.pending_forms.remove(&page);
        self.path.clear();
        self.notice.clear();
        self.offset = 0;
        if let Page::Compose(parent) = &page {
            let source = self
                .drafts
                .get(parent)
                .cloned()
                .unwrap_or_else(|| EMPTY_JOB.into());
            self.yaml_mode = false;
            if self.set_source(source.clone(), w, cx).is_err() {
                self.yaml_mode = true;
                self.yaml.update(cx, |s, c| s.set_value(source, w, c));
            }
            self.title.read(cx).focus_handle(cx).focus(w, cx);
        }
        self.page = page;
        self.reload(cx);
        Ok(())
    }

    fn reload(&mut self, cx: &mut Cx) {
        self.generation += 1;
        let ticket = self.generation;
        let (page, store, offset) = (self.page.clone(), self.store.clone(), self.offset);
        self.loading = true;
        self.data = Snapshot::default();
        self.image = None;
        let job = cx
            .background_executor()
            .spawn(async move { page.load(&store, offset) });
        cx.spawn(async move |weak, cx| {
            let result = job.await;
            let _ = weak.update(cx, |s, c| {
                if s.generation != ticket {
                    return;
                }
                s.loading = false;
                match result {
                    Ok(mut data) => {
                        s.image = data
                            .image
                            .take()
                            .map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
                        s.data = data;
                    }
                    Err(e) => s.notice = e.to_string(),
                }
                c.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn submit(
        &mut self,
        work: impl FnOnce(&Store) -> Result<Value> + Send + 'static,
        w: &Window,
        cx: &mut Cx,
    ) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.notice.clear();
        let store = self.store.clone();
        let job = cx.background_executor().spawn(async move { work(&store) });
        cx.spawn_in(w, async move |weak, cx| {
            let result = job.await;
            let _ = weak.update_in(cx, |s, w, c| {
                s.saving = false;
                match result {
                    Ok(result) => {
                        s.form = None;
                        if let Some(id) = result["return_to_task"].as_str() {
                            s.page = Page::Task(id.into());
                            s.offset = 0;
                        }
                        if let Page::Compose(parent) = &s.page
                            && let Some(id) = result["id"].as_str()
                        {
                            s.drafts.remove(parent);
                            s.cancel_search();
                            s.page = Page::Task(id.into());
                            s.offset = 0;
                            s.retry = None;
                        }
                        if matches!(s.page, Page::Settings)
                            && let Ok(settings) = s.store.settings()
                        {
                            s.mode = settings.opencode.provider.clone();
                            #[cfg(windows)]
                            if let Some(shell) = s.shell.as_mut() {
                                s.notice = shell.apply(&settings).join("\n");
                            }
                        }
                        if s.notice.is_empty() {
                            s.notice = result
                                .get("message")
                                .or(result.get("directory"))
                                .and_then(Value::as_str)
                                .unwrap_or("저장했습니다.")
                                .into();
                        }
                        let _ = w;
                        s.reload(c);
                    }
                    Err(e) => s.notice = e.to_string(),
                }
                c.notify();
            });
        })
        .detach();
    }

    fn form(
        &mut self,
        label: &str,
        initial: String,
        apply: impl Fn(&Store, &str) -> Result<Value> + Send + Sync + 'static,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let editor = cx.new(|c| TextareaState::new(w, c).rows(12).default_value(initial));
        editor.read(cx).focus_handle(cx).focus(w, cx);
        self.form = Some(Form {
            label: label.into(),
            editor,
            apply: Arc::new(Box::new(apply)),
            #[cfg(windows)]
            preview: None,
        });
    }

    fn selected_text(&self, cx: &App) -> String {
        if self.yaml_mode {
            return self.yaml.read(cx).selected_text().to_string();
        }
        let title = self.title.read(cx).selected_text().to_string();
        if title.is_empty() {
            self.contents.read(cx).selected_text().to_string()
        } else {
            title
        }
    }

    fn suggest(&mut self, cx: &mut Cx) -> Result<()> {
        let source = self.source(cx)?;
        let selection = self.selected_text(cx);
        let mut root = parse_job(&source)?;
        let job = workspace::job_node(&mut root, &self.path)?;
        self.cancel_search();
        let id = key();
        let runner = self.runner.clone();
        let cancelled = runner.prepare(&id)?;
        self.search_id = Some(id.clone());
        self.search_context = Some((source.clone(), selection.clone()));
        let store = self.store.clone();
        let mut title = job["job_title"]
            .as_str()
            .or(job["job_tilte"].as_str())
            .unwrap_or("")
            .to_owned();
        if title.trim().is_empty() && !selection.trim().is_empty() {
            title = "선택 영역 검색".into();
        }
        let request = SuggestRequest {
            title,
            contents: text(job, "job_contents").into(),
            selection: selection.clone(),
            mode: Some(self.mode.clone()),
        };
        let token = id.clone();
        let work = cx.background_executor().spawn(async move {
            let matches = store.query("duplicates", json!({"title":request.title,"limit":8}))?;
            runner
                .run(store.root(), &store.settings()?, &token, request, cancelled)
                .map(|found| (found, matches))
        });
        cx.spawn(async move |weak, cx| {
            let result = work.await;
            let _ = weak.update(cx, |s, c| {
                if s.search_id.as_ref() != Some(&id) {
                    return;
                }
                s.search_id = None;
                if s.source(c).ok().as_ref() == Some(&source) && s.selected_text(c) == selection {
                    match result {
                        Ok((found, matches)) => {
                            s.notice = format!("{} · {}", found.runtime, found.notes);
                            s.duplicates = matches;
                            s.suggestions = json!(found.related_subjects);
                        }
                        Err(e) => s.notice = e.to_string(),
                    }
                }
                c.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn composer(&self, cx: &Cx) -> Div {
        let mut pane = stack().child(
            toolbar()
                .child(self.button(
                    if self.yaml_mode {
                        "값 입력"
                    } else {
                        "YAML 편집"
                    },
                    cx,
                    |s, w, c| {
                        s.set_source(s.source(c)?, w, c)?;
                        s.yaml_mode = !s.yaml_mode;
                        s.cancel_search();
                        Ok(())
                    },
                ))
                .child(self.button("저장", cx, |s, w, c| {
                    let Page::Compose(parent) = &s.page else {
                        return Ok(());
                    };
                    let mut args = json!({"job":parse_job(&s.source(c)?)?,"parent_id":parent});
                    if s.retry.as_ref().is_none_or(|(last, _)| last != &args) {
                        s.retry = Some((args.clone(), key()));
                    }
                    args["key"] = json!(s.retry.as_ref().unwrap().1);
                    s.submit(move |store| command(store, "create_job_tree", args), w, c);
                    Ok(())
                })),
        );
        if self.yaml_mode {
            pane = pane.child(Editor::new(&self.yaml).h(px(320.)));
        } else {
            pane = pane
                .child("제목")
                .child(Input::new(&self.title))
                .child("내용")
                .child(Textarea::new(&self.contents));
        }
        if !self.yaml_mode {
            let mut branch = toolbar();
            if !self.path.is_empty() {
                branch = branch.child(self.button("상위 항목", cx, |s, w, c| {
                    let source = s.source(c)?;
                    s.path.pop();
                    s.cancel_search();
                    s.set_source(source, w, c)
                }));
            }
            if let Ok(mut root) = self.source(cx).and_then(|v| parse_job(&v))
                && let Ok(node) = workspace::job_node(&mut root, &self.path)
            {
                for (i, child) in workspace::rows(&node["sub_jobs"]).enumerate() {
                    branch = branch.child(self.button(
                        format!("{} · {}", i + 1, text(child, "job_title")),
                        cx,
                        move |s, w, c| {
                            let source = s.source(c)?;
                            s.path.push(i);
                            s.cancel_search();
                            s.set_source(source, w, c)
                        },
                    ));
                }
            }
            pane = pane.child(branch.child(self.button("하위 항목 추가", cx, |s, w, c| {
                ensure!(s.path.len() < 7, "업무 트리는 최대 8단계입니다");
                let mut root = parse_job(&s.source(c)?)?;
                let node = workspace::job_node(&mut root, &s.path)?;
                let children = node
                    .as_object_mut()
                    .unwrap()
                    .entry("sub_jobs")
                    .or_insert_with(|| json!([]))
                    .as_array_mut()
                    .ok_or_else(|| anyhow::anyhow!("sub_jobs 목록 오류"))?;
                s.path.push(children.len());
                children.push(parse_job(EMPTY_JOB)?);
                s.cancel_search();
                s.set_source(serde_yaml_ng::to_string(&root)?, w, c)?;
                s.title.read(c).focus_handle(c).focus(w, c);
                Ok(())
            })));
        }
        pane = pane.child(
            toolbar()
                .child(self.button(
                    if self.mode == "opencode" {
                        "OC 기본모델"
                    } else {
                        "OC + 로컬 서빙 Qwen3.5 4B"
                    },
                    cx,
                    |s, _, _| {
                        s.mode = if s.mode == "opencode" {
                            "opencode_local"
                        } else {
                            "opencode"
                        }
                        .into();
                        s.cancel_search();
                        Ok(())
                    },
                ))
                .child(self.button("관련 자료 검색 · Ctrl+1", cx, |s, _, c| s.suggest(c))),
        );
        for candidate in workspace::rows(&self.duplicates) {
            pane = pane.child(self.link(
                format!("비슷한 업무 · {}", text(candidate, "title")),
                Page::Task(text(candidate, "id").into()),
                cx,
            ));
        }
        for item in workspace::rows(&self.suggestions) {
            pane = pane.child(format!(
                "{} · {}\n{}\n{}",
                text(item, "kind"),
                text(item, "locator"),
                text(item, "excerpt"),
                text(item, "reason")
            ));
            let item = item.clone();
            pane = pane.child(self.button(
                format!("자료 추가 · {}", text(&item, "title")),
                cx,
                move |s, w, c| {
                    let mut job = parse_job(&s.source(c)?)?;
                    let list = workspace::job_node(&mut job, &s.path)?
                        .as_object_mut()
                        .unwrap()
                        .entry("related_subjects")
                        .or_insert_with(|| json!([]))
                        .as_array_mut()
                        .ok_or_else(|| anyhow::anyhow!("related_subjects 목록 오류"))?;
                    if !list
                        .iter()
                        .any(|r| ["kind", "id", "locator"].iter().all(|k| r[k] == item[k]))
                    {
                        ensure!(list.len() < 20, "관련 자료는 최대 20개입니다");
                        list.push(item.clone());
                    }
                    s.set_source(serde_yaml_ng::to_string(&job)?, w, c)?;
                    s.cancel_search();
                    Ok(())
                },
            ));
        }
        pane
    }
}

impl Render for Console {
    fn render(&mut self, _: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.button_index.set(0);
        let mut nav = stack()
            .w(px(178.))
            .flex_shrink_0()
            .p_3()
            .child("SMOKE / TODO");
        for page in [
            Page::Today,
            Page::Tree(None),
            Page::Board("INBOX".into()),
            Page::Calendar(0),
            Page::Projects,
            Page::Search {
                scope: "search",
                text: String::new(),
            },
            Page::Search {
                scope: "vault",
                text: String::new(),
            },
            Page::Graph,
            Page::Captures,
            Page::Queue,
            Page::Settings,
            Page::Compose(None),
        ] {
            let active = self.page.title() == page.title();
            let link = self.link(page.title(), page, cx);
            nav = nav.child(if active { link.primary() } else { link });
        }
        nav = nav.child(self.button("밝게 / 어둡게", cx, |s, w, c| {
            let mode = if c.theme().is_dark() {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            };
            std::fs::write(
                s.store.root().join("theme"),
                if mode == ThemeMode::Dark {
                    "dark"
                } else {
                    "light"
                },
            )?;
            Theme::change(mode, Some(w), c);
            Ok(())
        }));
        let palette = self.link("빠른 실행 · Ctrl+K", Page::Palette, cx);
        nav = nav.child(if matches!(self.page, Page::Palette) {
            palette.primary()
        } else {
            palette
        });
        let mut heading = toolbar().child(div().text_xl().child(self.page.title()));
        if !self.notice.is_empty() {
            heading = heading.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(self.notice.clone()),
            );
        }
        let mut pane = stack().flex_1().min_w_0().p_4().child(heading);
        if let Some(form) = &self.form {
            #[cfg(windows)]
            if let Some(preview) = &form.preview {
                pane = pane.child(preview.clone());
            }
            pane = pane
                .child(form.label.clone())
                .child(Textarea::new(&form.editor))
                .child(
                    toolbar()
                        .child(self.button("적용", cx, |s, w, c| {
                            let form = s.form.as_ref().unwrap();
                            let value = form.editor.read(c).value().to_string();
                            let apply = form.apply.clone();
                            s.submit(move |store| apply(store, &value), w, c);
                            Ok(())
                        }))
                        .child(self.button("취소", cx, |s, _, _| {
                            s.form = None;
                            Ok(())
                        })),
                );
        } else if matches!(self.page, Page::Compose(_)) {
            pane = pane.child(self.composer(cx));
        } else if self.loading {
            pane = pane.child("읽는 중…");
        } else {
            pane = pane.child(self.page_view(cx));
        }
        div()
            .size_full()
            .flex()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, c| {
                if s.saving {
                    return;
                }
                if e.keystroke.modifiers.control && e.keystroke.key == "k" {
                    if let Err(error) = s.go(Page::Palette, w, c) {
                        s.notice = error.to_string();
                    }
                    c.stop_propagation();
                    return;
                }
                if matches!(s.page, Page::Compose(_))
                    && e.keystroke.modifiers.control
                    && e.keystroke.key == "1"
                {
                    if let Err(error) = s.suggest(c) {
                        s.notice = error.to_string();
                    }
                    c.stop_propagation();
                    c.notify();
                } else if matches!(s.page, Page::Compose(_))
                    && !s.yaml_mode
                    && !e.keystroke.modifiers.shift
                    && e.keystroke.key == "tab"
                    && s.title.read(c).focus_handle(c).is_focused(w)
                    && !s.title.read(c).is_composing()
                {
                    s.contents.read(c).focus_handle(c).focus(w, c);
                    c.stop_propagation();
                }
            }))
            .child(div().id("nav").h_full().overflow_y_scroll().child(nav))
            .child(
                div()
                    .id("content")
                    .size_full()
                    .min_w_0()
                    .overflow_y_scroll()
                    .child(pane),
            )
    }
}

fn main() -> Result<()> {
    #[cfg(windows)]
    let _instance = if std::env::var_os("SMOKE_TODO_DATA").is_none() {
        let Some(guard) = shell::instance_guard()? else {
            shell::activate_existing();
            return Ok(());
        };
        Some(guard)
    } else {
        None
    };
    let data = std::env::var_os("SMOKE_TODO_DATA")
        .map(PathBuf::from)
        .or_else(|| dirs::data_local_dir().map(|p| p.join("dev.smoke.todo/data")))
        .ok_or_else(|| anyhow::anyhow!("로컬 데이터 폴더가 없습니다"))?;
    std::fs::create_dir_all(&data)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.with_extension("desktop.lock"))?;
    if lock.try_lock().is_err() {
        #[cfg(windows)]
        shell::activate_existing();
        return Ok(());
    }
    let (updates, events) = async_channel::bounded(1);
    let store = Store::open_with_job_observer(data, move |_, _| {
        let _ = updates.try_send(());
    })?;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            let light =
                std::fs::read_to_string(store.root().join("theme")).is_ok_and(|s| s == "light");
            Theme::change(
                if light {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                },
                None,
                cx,
            );
            let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            gpui_kit::open_window(opts, cx, move |w, c| {
                w.set_window_title("Smoke Todo");
                let console = c.new(|c| Console::new(store, w, c));
                console.update(c, |_, ctx| {
                    ctx.spawn(async move |weak, c| {
                        while events.recv().await.is_ok() {
                            if weak
                                .update(c, |s, c| {
                                    if s.form.is_none()
                                        && !s.saving
                                        && matches!(
                                            s.page,
                                            Page::Contract(_) | Page::Run { .. } | Page::Queue
                                        )
                                    {
                                        s.reload(c);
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
                #[cfg(windows)]
                shell::connect(&console, w, c);
                console
            })
            .detach_and_log_err(cx);
        });
    drop(lock);
    Ok(())
}
