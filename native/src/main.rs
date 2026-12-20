#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assistant;
mod capture;
#[cfg(windows)]
mod clipboard;
mod detail;
mod forest;
#[cfg(windows)]
mod native;
mod note_links;
mod notes;
mod oc;
mod omp_settings;
mod planning;
#[cfg(windows)]
mod region;
#[cfg(windows)]
mod shell;
mod shortcuts;
mod terminal;
#[cfg(feature = "ux-probe")]
mod ux_probe;
mod vault;
mod views;
mod whiteboard;
mod workspace;

use anyhow::{Result, ensure};
use forest::{display, local_time, muted, panel, section};
use gpui_kit::{
    component::{
        ActiveTheme, IconName, Sizable, Theme, ThemeMode,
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
    choose_on_start: bool,
    focus: FocusHandle,
    ui: forest::Workbench,
    button_index: std::cell::Cell<usize>,
    store: Store,
    #[cfg(feature = "ux-probe")]
    study: Option<ux_probe::Study>,
    page: Page,
    offset: usize,
    generation: u64,
    data: Snapshot,
    app_icon: Arc<Image>,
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
    drafts: HashMap<(Option<String>, Option<chrono::NaiveDate>), String>,
    form: Option<Form>,
    pending_forms: HashMap<Page, Form>,
    retry: Option<(Value, String)>,
    runner: Arc<Runner>,
    search_id: Option<String>,
    search_context: Option<(String, String)>,
    suggestions: Value,
    duplicates: Value,
    oc: oc::Search,
    terminal: terminal::Dock,
    assistant: assistant::Assistant,
    notes: notes::Notebook,
    whiteboard: whiteboard::Board,
    note_pending: bool,
    link_query: Entity<InputState>,
    keys: shortcuts::Bindings,
    detected_oc: Option<String>,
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
        let settings = store.settings().unwrap_or_default();
        let terminal = terminal::Dock::new(&store);
        let mut view = Self {
            choose_on_start: false,
            focus: cx.focus_handle(),
            ui: Default::default(),
            button_index: Default::default(),
            #[cfg(feature = "ux-probe")]
            study: ux_probe::Study::open(&store),
            store,
            page: Page::Board("INBOX".into()),
            offset: 0,
            generation: 0,
            data: Snapshot::default(),
            app_icon: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../icons/icon.png").to_vec(),
            )),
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
            oc: oc::Search::new(&settings),
            terminal,
            assistant: assistant::Assistant::new(window, cx),
            notes: notes::Notebook::new(window, cx),
            whiteboard: whiteboard::Board::new(window, cx),
            note_pending: false,
            link_query: cx
                .new(|c| InputState::new(window, c).placeholder("검색어 · 비워 두면 전체 목록")),
            keys: shortcuts::Bindings::new(settings.shortcuts),
            detected_oc: None,
            #[cfg(windows)]
            shell: None,
        };
        cx.subscribe(
            &view.link_query,
            |s, _, e: &gpui_kit::component::input::InputEvent, c| {
                use gpui_kit::component::input::InputEvent;
                match e {
                    InputEvent::Change if s.ui.picks.is_object() => {
                        s.ui.picks = Value::Null;
                        c.notify();
                    }
                    InputEvent::PressEnter { .. } if !s.saving => s.find_targets(0, c),
                    _ => {}
                }
            },
        )
        .detach();
        cx.observe(&view.title, |s, _, c| s.invalidate_search(c))
            .detach();
        cx.observe(&view.contents, |s, _, c| s.invalidate_search(c))
            .detach();
        cx.observe(&view.yaml, |s, _, c| s.invalidate_search(c))
            .detach();
        view.focus.focus(window, cx);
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
            .tab_stop(true)
            .small()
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
        if let Page::Board(project) = &self.page {
            self.ui.board = Some((project.clone(), self.offset));
        }
        if matches!(page, Page::Compose(_)) && !matches!(self.page, Page::Compose(_)) {
            self.ui.return_page = Some(self.page.clone());
        }
        if let Page::Compose(parent) = &self.page {
            self.drafts
                .insert((parent.clone(), self.ui.compose_day), self.source(cx)?);
        }
        self.ui.compose_day = match (&self.page, &page) {
            (Page::Calendar(_), Page::Compose(None)) => self.ui.calendar_day,
            (Page::Compose(None), Page::Compose(None)) => self.ui.compose_day,
            _ => None,
        };
        self.cancel_search();
        self.keys.recording = None;
        self.oc.editor = None;
        if let Some(form) = self.form.take() {
            self.pending_forms.insert(self.page.clone(), form);
        }
        self.form = self.pending_forms.remove(&page);
        self.path.clear();
        self.notice.clear();
        self.ui.more = false;
        self.ui.properties_open = false;
        self.ui.notice_open = false;
        self.focus.focus(w, cx);
        self.ui.advanced = false;
        self.ui.picks = Value::Null;
        self.offset = 0;
        if let Page::Board(project) = &page {
            if let Some((last, offset)) = &self.ui.board
                && last == project
            {
                self.offset = *offset;
            } else {
                self.ui.selected = None;
                self.ui.board_scroll = ScrollHandle::new();
                self.ui.column_scroll = ScrollHandle::new();
            }
        }
        if let Page::Compose(parent) = &page {
            let source = self
                .drafts
                .get(&(parent.clone(), self.ui.compose_day))
                .cloned()
                .unwrap_or_else(|| {
                    if let Some(day) = self.ui.compose_day {
                        return format!("{EMPTY_JOB}scheduled_at: '{day}'\n");
                    }
                    if parent.is_none()
                        && let Some((project, _)) = &self.ui.board
                        && project != "INBOX"
                    {
                        return format!("{EMPTY_JOB}project_id: {}\n", json!(project));
                    }
                    EMPTY_JOB.into()
                });
            self.yaml_mode = false;
            if self.set_source(source.clone(), w, cx).is_err() {
                self.yaml_mode = true;
                self.yaml.update(cx, |s, c| s.set_value(source, w, c));
            }
            if self.yaml_mode {
                self.yaml.read(cx).focus_handle(cx).focus(w, cx);
            } else {
                self.title.read(cx).focus_handle(cx).focus(w, cx);
            }
        }
        #[cfg(feature = "ux-probe")]
        if let Some(study) = &mut self.study {
            study.navigate(&page);
        }
        self.page = page;
        if matches!(self.page, Page::Palette) {
            self.search.read(cx).focus_handle(cx).focus(w, cx);
        }
        self.reload(cx);
        Ok(())
    }

    fn reload(&mut self, cx: &mut Cx) {
        self.assistant.page_changed();
        self.note_pending = false;
        self.generation += 1;
        let ticket = self.generation;
        let (page, store, offset) = (self.page.clone(), self.store.clone(), self.offset);
        self.loading = true;
        self.ui.failed = false;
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
                        if let Page::LinkedNote { path, .. } = &s.page {
                            s.page = Page::Note(path.clone());
                        }
                        s.data = data;
                        s.note_pending = matches!(s.page, Page::Note(_));
                    }
                    Err(e) => {
                        s.ui.failed = true;
                        s.notice = e.to_string()
                    }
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
                #[cfg(feature = "ux-probe")]
                if let Some(study) = &mut s.study {
                    study.submitted(&s.page, &result);
                }
                match result {
                    Ok(result) => {
                        s.form = None;
                        s.ui.more = false;
                        s.note_submitted(&result, w, c);
                        s.board_submitted(&result);
                        if let Some(id) = result["return_to_task"].as_str() {
                            s.page = Page::Task(id.into());
                            s.offset = 0;
                        }
                        if let Page::Compose(parent) = &s.page
                            && let Some(id) = result["id"].as_str()
                        {
                            s.drafts.remove(&(parent.clone(), s.ui.compose_day));
                            s.cancel_search();
                            s.page = if let Some(day) = s.ui.compose_day.take() {
                                s.focus.focus(w, c);
                                Page::Calendar(day)
                            } else {
                                Page::Task(id.into())
                            };
                            s.offset = 0;
                            s.retry = None;
                        }
                        if matches!(s.page, Page::Settings)
                            && let Ok(settings) = s.store.settings()
                        {
                            s.oc.sync(&settings);
                            s.check_terminals(w, c);
                            if result["oc_saved"] == true {
                                s.oc.editor = None;
                                if !s.terminal.focused(w, c) {
                                    s.focus.focus(w, c);
                                }
                            }
                            s.keys.saved = settings.shortcuts.clone();
                            if let Some(path) = result["oc_path"].as_str() {
                                s.detected_oc = Some(path.into());
                            }
                            if result["shortcuts_saved"] == true {
                                s.keys.draft = None;
                            }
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
                        if !matches!(s.page, Page::Mail(_) | Page::Search { scope: "rag", .. }) {
                            s.reload(c);
                        }
                    }
                    Err(e) => {
                        s.notice = e.to_string();
                        #[cfg(windows)]
                        if matches!(s.page, Page::Settings)
                            && let Some(shell) = s.shell.as_mut()
                        {
                            shell.release_unused(&s.keys.saved);
                        }
                        if matches!(s.page, Page::Board(_)) {
                            s.reload(c);
                        }
                    }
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
        self.keys.recording = None;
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
            mode: self.oc.current().map(str::to_owned),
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
        let mut pane = stack().w_full().max_w(px(760.)).mx_auto().gap_3().child(
            toolbar()
                .child(self.button(
                    if self.yaml_mode {
                        "값 입력"
                    } else {
                        "YAML 편집"
                    },
                    cx,
                    |s, w, c| {
                        if s.yaml_mode {
                            s.path.clear();
                        }
                        s.set_source(s.source(c)?, w, c)?;
                        s.yaml_mode = !s.yaml_mode;
                        s.cancel_search();
                        Ok(())
                    },
                ))
                .child(div().flex_1())
                .child(
                    self.button("취소 · 초안 유지", cx, |s, w, c| {
                        s.go(
                            s.ui.return_page.clone().unwrap_or_else(|| s.board_page()),
                            w,
                            c,
                        )
                    })
                    .ghost(),
                )
                .child(
                    self.button("업무 저장", cx, |s, w, c| {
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
                    })
                    .primary()
                    .icon(IconName::Check),
                ),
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
                let project = self.project(text(node, "project_id"));
                let mut project_bar = toolbar()
                    .child(muted("초기 상태   ·   미분류", cx))
                    .children(node["scheduled_at"].as_str().map(|date| {
                        muted(format!("예정일  ·  {}", local_time(date)), cx)
                            .text_color(cx.theme().ring)
                    }))
                    .child(self.toggle("프로젝트", false, cx))
                    .child(if project.is_empty() {
                        "기본값".into()
                    } else {
                        project
                    });
                if self.ui.more {
                    for option in
                        std::iter::once(&Value::Null).chain(workspace::rows(&self.data.projects))
                    {
                        let id = option["id"].clone();
                        project_bar = project_bar.child(self.button(
                            if id.is_null() {
                                "기본값"
                            } else {
                                text(option, "title")
                            },
                            cx,
                            move |s, w, c| {
                                let mut job = parse_job(&s.source(c)?)?;
                                workspace::job_node(&mut job, &s.path)?["project_id"] = id.clone();
                                s.set_source(serde_yaml_ng::to_string(&job)?, w, c)?;
                                s.ui.more = false;
                                s.cancel_search();
                                Ok(())
                            },
                        ));
                    }
                }
                pane = pane.child(project_bar);
                for related in workspace::rows(&node["related_subjects"]) {
                    pane = pane.child(muted(
                        format!("연결 자료  ·  {}", text(related, "title")),
                        cx,
                    ));
                }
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
                .child(
                    self.button(
                        self.keys.hint("관련 자료 검색", "suggest"),
                        cx,
                        |s, _, c| s.suggest(c),
                    )
                    .icon(IconName::Search),
                )
                .child(self.model_button(cx))
                .child(muted(
                    if self.search_id.is_some() {
                        "검색 중…"
                    } else if !self.oc.router.is_empty() {
                        &self.oc.router
                    } else {
                        "메일·메신저 검색"
                    },
                    cx,
                )),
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
        #[cfg(feature = "ux-probe")]
        let pane = ux_probe::watch(pane, "editor");
        pane
    }
}

impl Console {
    fn form_view(&self, form: &Form, cx: &Cx) -> Div {
        #[cfg(windows)]
        if let Some(preview) = &form.preview {
            return self.capture_view(form, preview, cx);
        }
        panel(cx)
            .child(form.label.clone())
            .child(Textarea::new(&form.editor))
            .child(
                toolbar()
                    .child(
                        self.button("적용", cx, |s, w, c| {
                            let form = s.form.as_ref().unwrap();
                            let value = form.editor.read(c).value().to_string();
                            let apply = form.apply.clone();
                            s.submit(move |store| apply(store, &value), w, c);
                            Ok(())
                        })
                        .primary(),
                    )
                    .child(self.button("취소", cx, |s, _, _| {
                        s.form = None;
                        Ok(())
                    })),
            )
    }
}
impl Render for Console {
    fn render(&mut self, w: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.button_index.set(0);
        if std::mem::take(&mut self.note_pending)
            && let Page::Note(path) = &self.page
        {
            if path.ends_with(".excalidraw") {
                self.board_loaded(w, cx);
            } else {
                self.note_loaded(w, cx);
            }
        }
        let width = w.viewport_size().width;
        self.ui.overlay_ai = width < px(1040.);
        let available = width
            - self.terminal.reserve(width)
            - if self.assistant.visible && !self.ui.overlay_ai {
                px(350.)
            } else {
                px(0.)
            };
        self.ui.compact = available < px(1100.);
        self.ui.narrow_board = available < px(1260.);
        let label = div()
            .text_size(px(23.))
            .font_weight(FontWeight::BOLD)
            .child(self.page.title());
        #[cfg(feature = "ux-probe")]
        let label = ux_probe::label(label, self.page.title());
        self.layout(label, cx)
            .children(self.terminal_panel(width, cx))
            .id("workbench")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(|s, e: &KeyDownEvent, w, c| {
                let mods = &e.keystroke.modifiers;
                if mods.control && !mods.shift && !mods.alt && e.keystroke.key == "`" {
                    s.toggle_terminal(w, c);
                    c.stop_propagation();
                    w.prevent_default();
                    return;
                }
                if s.terminal.focused(w, c) {
                    if s.terminal_shortcut(&e.keystroke, w, c) {
                        c.stop_propagation();
                        w.prevent_default();
                    }
                    return;
                }
                if s.saving {
                    return;
                }
                if mods.control
                    && !mods.shift
                    && !mods.alt
                    && e.keystroke.key == "s"
                    && let Page::Note(path) = &s.page
                    && !s.loading
                    && !s.ui.failed
                    && s.form.is_none()
                {
                    let result = if path.ends_with(".excalidraw") {
                        s.save_whiteboard(w, c)
                    } else {
                        s.save_note_editor(w, c)
                    };
                    if let Err(error) = result {
                        s.notice = error.to_string();
                        c.notify();
                    }
                    c.stop_propagation();
                    w.prevent_default();
                    return;
                }
                if s.keys.recording.is_some() {
                    s.record_shortcut(&e.keystroke);
                    c.stop_propagation();
                    c.notify();
                    return;
                }
                if matches!(s.page, Page::Palette | Page::Search { .. })
                    && e.keystroke.key == "enter"
                    && s.search.read(c).focus_handle(c).is_focused(w)
                    && !s.search.read(c).is_composing()
                {
                    let scope = if matches!(s.page, Page::Search { scope: "vault", .. }) {
                        "vault"
                    } else {
                        "search"
                    };
                    let text = s.search.read(c).value().to_string();
                    if let Err(e) = s.go(Page::Search { scope, text }, w, c) {
                        s.notice = e.to_string();
                    }
                    c.stop_propagation();
                    return;
                }
                if s.form.is_none()
                    && matches!(s.page, Page::Board(_))
                    && e.keystroke.key == "escape"
                {
                    s.ui.selected = None;
                    c.notify();
                    return;
                }
                if s.keys.matches("quick", &e.keystroke) {
                    if let Err(error) = s.go(Page::Palette, w, c) {
                        s.notice = error.to_string();
                    }
                    c.stop_propagation();
                    return;
                }
                if matches!(s.page, Page::Compose(_)) && s.keys.matches("suggest", &e.keystroke) {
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
    }
}

fn main() -> Result<()> {
    #[cfg(not(feature = "ux-probe"))]
    if std::env::args().any(|a| a == "--ux-probe") {
        anyhow::bail!("Build with --features ux-probe to run the UX driver");
    }
    #[cfg(feature = "ux-probe")]
    let probe = ux_probe::Request::read()?;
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
    let startup = vault::Startup::read()?;
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx| {
            gpui_kit::init(cx);
            terminal::load_fonts(cx);
            forest::theme(ThemeMode::Dark, None, cx);
            let bounds = Bounds::centered(None, size(px(1180.), px(780.)), cx);
            #[cfg(feature = "ux-probe")]
            let bounds = probe
                .as_ref()
                .map_or(bounds, |p| Bounds::centered(None, p.size, cx));
            let opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            gpui_kit::open_window(opts, cx, move |w, c| {
                w.set_window_title("Smoke Todo");
                c.new(|cx| {
                    vault::Launcher::new(startup, w, cx, move |store, events, w, c| {
                        #[cfg(feature = "ux-probe")]
                        if let Some(request) = &probe {
                            request.seed(&store)?;
                        }
                        if std::fs::read_to_string(store.root().join("theme"))
                            .is_ok_and(|s| s == "light")
                        {
                            forest::theme(ThemeMode::Light, Some(w), c);
                        }
                        let console = c.new(|c| Console::new(store, w, c));
                        #[cfg(feature = "ux-probe")]
                        if let Some(request) = probe {
                            request.start(console.clone(), w);
                            return Ok(console);
                        }
                        observe_jobs(&console, events, c);
                        #[cfg(windows)]
                        shell::connect(&console, w, c);
                        Ok(console)
                    })
                })
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}

fn observe_jobs(console: &Entity<Console>, events: async_channel::Receiver<()>, c: &mut App) {
    console.update(c, |_, ctx| {
        ctx.spawn(async move |weak, c| {
            while events.recv().await.is_ok() {
                if weak
                    .update(c, |s, c| {
                        if !s.saving {
                            if s.form.is_none()
                                && matches!(
                                    s.page,
                                    Page::Contract(_) | Page::Run { .. } | Page::Queue
                                )
                            {
                                s.reload(c);
                            } else {
                                let store = s.store.clone();
                                let ticket = s.generation;
                                let count = c
                                    .background_executor()
                                    .spawn(async move { store.query("status", json!({})) });
                                c.spawn(async move |weak, c| {
                                    if let Ok(status) = count.await {
                                        let _ = weak.update(c, |s, c| {
                                            if s.generation == ticket {
                                                s.data.queued =
                                                    status["queued"].as_u64().unwrap_or_default();
                                                c.notify();
                                            }
                                        });
                                    }
                                })
                                .detach();
                            }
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
}
