mod diff;

use super::*;
use gpui_kit::component::{
    input::InputEvent,
    text::{MarkdownExtensions, TextView},
};
use smoke_todo_core::notes::wiki_link_spans;
use std::{cell::OnceCell, collections::BTreeSet, fmt::Write as _, ops::Range};
use workspace::rows;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Edit,
    Split,
    Read,
}

struct Draft {
    document_id: String,
    base: SharedString,
    body: SharedString,
}

impl Draft {
    fn dirty(&self) -> bool {
        self.body != self.base
    }

    // A navigation, resource-link operation or filesystem refresh can all cause a load.
    // Never rebase a modified document onto a newer file behind the user's back.
    fn refresh(&mut self, disk: &str) {
        if self.body.as_ref() == disk {
            self.base = self.body.clone();
        } else if !self.dirty() {
            self.base = disk.into();
            self.body = self.base.clone();
        }
    }
}

enum History {
    Disk,
    Loading(String),
    Version(String, SharedString, SharedString),
    Failed(String),
}

pub(super) struct Notebook {
    search: Entity<InputState>,
    name: Entity<InputState>,
    folder: String,
    editor: Entity<EditorState>,
    active: String,
    drafts: HashMap<String, Draft>,
    submitted: Option<SharedString>,
    mode: Mode,
    history: Option<History>,
    preview: OnceCell<Arc<Preview>>,
}

impl Notebook {
    pub(super) fn new(window: &mut Window, cx: &mut Cx) -> Self {
        let search = cx.new(|c| InputState::new(window, c).placeholder("파일 이름 또는 본문 검색"));
        let name = cx
            .new(|c| InputState::new(window, c).placeholder("파일 이름 또는 하위 폴더/파일 이름"));
        let editor = cx.new(|c| {
            EditorState::new(window, c)
                .line_number(false)
                .soft_wrap(true)
                .placeholder("Markdown으로 작성하세요. [[폴더/문서]]로 다른 노트를 연결합니다.")
        });
        cx.subscribe_in(&search, window, |s, input, event: &InputEvent, w, c| {
            if matches!(event, InputEvent::PressEnter { .. })
                && !s.saving
                && matches!(s.page, Page::Notes(_))
            {
                let q = input.read(c).value().trim().to_owned();
                if let Err(e) = s.go(Page::Notes(q), w, c) {
                    s.notice = e.to_string();
                    c.notify();
                }
            }
        })
        .detach();
        cx.subscribe(&editor, |s, input, event: &InputEvent, c| {
            if matches!(event, InputEvent::Change)
                && let Some(draft) = s.notes.drafts.get_mut(&s.notes.active)
            {
                draft.body = input.read(c).value();
                s.notes.preview.take();
                c.notify();
            }
        })
        .detach();
        Self {
            search,
            name,
            folder: String::new(),
            editor,
            active: String::new(),
            drafts: HashMap::new(),
            submitted: None,
            mode: Mode::Edit,
            history: None,
            preview: OnceCell::new(),
        }
    }
}

fn new_path(folder: &str, name: &str, board: bool) -> Result<String> {
    let name = name.trim();
    let suffix = if board { ".excalidraw" } else { ".md" };
    let stem = name.strip_suffix(suffix).unwrap_or(name);
    ensure!(
        !stem.is_empty() && !stem.ends_with('/'),
        "파일 이름을 입력하세요."
    );
    ensure!(
        !name.ends_with(if board { ".md" } else { ".excalidraw" }),
        "파일 종류와 확장자가 다릅니다. 확장자 없이 입력해도 됩니다."
    );
    Ok(format!("{folder}{stem}{suffix}"))
}

impl Console {
    fn create_document(&mut self, board: bool, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let name = self.notes.name.read(cx).value();
        let path = new_path(&self.notes.folder, &name, board)?;
        self.submit(
            move |store| {
                let body = if board {
                    crate::whiteboard::empty()
                } else {
                    String::new()
                };
                store.save_document(&path, None, &body)?;
                Ok(json!({"created_document": path, "message": "새 파일을 만들었습니다."}))
            },
            w,
            cx,
        );
        Ok(())
    }

    pub(super) fn notes_view(&self, cx: &Cx) -> Div {
        let Page::Notes(query) = &self.page else {
            unreachable!()
        };
        let folder = &self.notes.folder;
        let mut crumbs = toolbar().gap_1().child(
            self.button("Notes", cx, |s, _, _| {
                s.notes.folder.clear();
                Ok(())
            })
            .ghost(),
        );
        for (i, _) in folder.match_indices('/') {
            let prefix = folder[..=i].to_owned();
            let label = folder[..i].rsplit('/').next().unwrap();
            crumbs = crumbs.child(muted("/", cx)).child(
                self.button(label, cx, move |s, _, _| {
                    s.notes.folder.clone_from(&prefix);
                    Ok(())
                })
                .ghost(),
            );
        }
        let search = toolbar()
            .child(
                div()
                    .flex_1()
                    .min_w(px(180.))
                    .child(Input::new(&self.notes.search)),
            )
            .child(
                self.button("검색", cx, |s, w, c| {
                    let q = s.notes.search.read(c).value().trim().to_owned();
                    s.go(Page::Notes(q), w, c)
                })
                .icon(IconName::Search),
            )
            .child(
                self.button("전체 목록", cx, |s, w, c| {
                    s.notes.search.update(c, |v, c| v.set_value("", w, c));
                    s.notes.folder.clear();
                    s.go(Page::Notes(String::new()), w, c)
                })
                .ghost(),
            );
        let status = self.store.note_index_status();
        let message = if status["error"] == true {
            "색인 오류 · 원본 검색 중 · 자동 재시도".to_owned()
        } else if status["scanning"] == true {
            "문서 대조 중 · 원본 검색 사용".to_owned()
        } else if status["ready"] == true {
            "문서 색인 최신".to_owned()
        } else {
            format!(
                "색인 갱신 대기 {}건 · 변경된 원본도 검색",
                status["pending"]
            )
        };
        let index = toolbar().child(muted(message, cx)).child(
            self.button("색인 다시 만들기", cx, |s, _, c| {
                s.store.refresh_note_index();
                s.reload(c);
                Ok(())
            })
            .ghost(),
        );
        let create = toolbar()
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .child(Input::new(&self.notes.name)),
            )
            .child(
                self.button("새 노트", cx, |s, w, c| s.create_document(false, w, c))
                    .primary()
                    .icon(IconName::Plus),
            )
            .child(self.button("새 화이트보드", cx, |s, w, c| {
                s.create_document(true, w, c)
            }));
        let mut library = stack()
            .gap_3()
            .w_full()
            .max_w(px(920.))
            .mx_auto()
            .child(search)
            .child(index)
            .child(panel(cx).child(crumbs).child(create));
        // Also expose drafts whose files have since been moved or deleted externally.
        let mut drafts = self
            .notes
            .drafts
            .iter()
            .filter(|(_, draft)| draft.dirty())
            .peekable();
        if drafts.peek().is_some() {
            let mut recovery = toolbar().child(muted("미저장 초안 · 눌러서 복사", cx));
            for (path, draft) in drafts {
                let body = draft.body.clone();
                recovery = recovery.child(
                    self.button(path, cx, move |s, _, c| {
                        c.write_to_clipboard(ClipboardItem::new_string(body.to_string()));
                        s.notice = "초안을 복사했습니다.".into();
                        Ok(())
                    })
                    .ghost()
                    .icon(IconName::Copy),
                );
            }
            library = library.child(recovery);
        }
        let mut folders = BTreeSet::new();
        let mut files = Vec::new();
        for path in rows(&self.data.data).filter_map(Value::as_str) {
            if !query.is_empty() {
                files.push((path, path));
            } else if let Some(name) = path.strip_prefix(folder) {
                if let Some((subdir, _)) = name.split_once('/') {
                    folders.insert(subdir);
                } else {
                    files.push((path, name));
                }
            }
        }
        if !query.is_empty() {
            library = library.child(section(format!(
                "전체 폴더에서 ‘{query}’ 검색  ·  {}건",
                files.len()
            )));
        }
        if !folders.is_empty() {
            let mut links = toolbar();
            for name in folders {
                let path = format!("{folder}{name}/");
                links = links.child(self.button(format!("{name}  /"), cx, move |s, _, _| {
                    s.notes.folder.clone_from(&path);
                    Ok(())
                }));
            }
            library = library.child(section("하위 폴더")).child(links);
        }
        if files.is_empty() {
            return library.child(muted(
                if query.is_empty() {
                    "이 폴더에는 파일이 없습니다. 위에서 첫 노트나 화이트보드를 만드세요."
                } else {
                    "일치하는 문서가 없습니다."
                },
                cx,
            ));
        }
        for (path, name) in files {
            let kind = if path.ends_with(".excalidraw") {
                "화이트보드"
            } else {
                "Markdown"
            };
            let dirty = self.notes.drafts.get(path).is_some_and(Draft::dirty);
            library = library.child(
                toolbar()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .pb_1()
                    .child(muted(kind, cx).w(px(76.)))
                    .child(self.link(name, Page::Note(path.into()), cx).ghost())
                    .children(dirty.then(|| muted("초안 있음", cx).text_color(cx.theme().warning))),
            );
        }
        library
    }

    pub(super) fn note_loaded(&mut self, w: &mut Window, cx: &mut Cx) {
        let Page::Note(path) = &self.page else { return };
        let disk = text(&self.data.data, "text");
        let document_id = text(&self.data.data, "document_id");
        let notes = &mut self.notes;
        let changed = &notes.active != path;
        if changed {
            if notes
                .drafts
                .get(&notes.active)
                .is_some_and(|draft| !draft.dirty())
            {
                notes.drafts.remove(&notes.active);
            }
            notes.active.clone_from(path);
            notes.folder = path
                .rfind('/')
                .map(|i| path[..=i].to_owned())
                .unwrap_or_default();
        }
        let draft = notes.drafts.entry(path.clone()).or_insert_with(|| {
            let base: SharedString = disk.into();
            Draft {
                document_id: document_id.to_owned(),
                body: base.clone(),
                base,
            }
        });
        let previous = draft.body.clone();
        draft.refresh(disk);
        if !draft.dirty() && draft.document_id != document_id {
            draft.document_id = document_id.to_owned();
        }
        if changed || previous != draft.body {
            notes.preview.take();
            notes
                .editor
                .update(cx, |v, c| v.set_value(draft.body.clone(), w, c));
        }
        notes.history = None;
    }

    pub(super) fn note_submitted(&mut self, result: &Value, w: &mut Window, cx: &mut Cx) {
        if let Some(path) = result.get("created_document").and_then(Value::as_str) {
            self.notes.name.update(cx, |v, c| v.set_value("", w, c));
            self.page = Page::Note(path.to_owned());
            self.offset = 0;
            self.focus.focus(w, cx);
        } else if let Some(path) = result.get("saved_markdown").and_then(Value::as_str)
            && let Some(body) = self.notes.submitted.take()
            && let Some(draft) = self.notes.drafts.get_mut(path)
        {
            // The editor may have changed again while the filesystem write ran.
            draft.base = body;
        }
    }

    fn current_note(&self) -> Option<&Draft> {
        let Page::Note(path) = &self.page else {
            return None;
        };
        if self.loading || self.ui.failed || path != &self.notes.active {
            return None;
        }
        self.notes.drafts.get(path)
    }

    pub(super) fn note_draft(&self, _: &App) -> String {
        self.current_note()
            .map(|draft| draft.body.to_string())
            .unwrap_or_default()
    }

    pub(super) fn note_selection(&self, cx: &App) -> String {
        if self.current_note().is_none() || self.notes.mode == Mode::Read {
            return String::new();
        }
        self.notes.editor.read(cx).selected_text().to_string()
    }

    pub(super) fn insert_note_text(&mut self, text: &str, w: &mut Window, cx: &mut Cx) {
        if self.current_note().is_none() {
            self.notice = "편집할 노트를 먼저 열어 주세요.".into();
            return;
        }
        self.notes.editor.update(cx, |v, c| v.insert(text, w, c));
        self.focus_note(w, cx);
    }

    fn focus_note(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.notes.mode == Mode::Read {
            self.notes.mode = Mode::Edit;
        }
        self.notes.editor.read(cx).focus_handle(cx).focus(w, cx);
        cx.notify();
    }

    pub(super) fn save_note_editor(&mut self, w: &mut Window, cx: &mut Cx) -> Result<()> {
        let Some(draft) = self.current_note() else {
            anyhow::bail!("노트를 먼저 불러오세요.")
        };
        ensure!(!self.saving, "저장 중입니다.");
        ensure!(
            draft.base.as_ref() == text(&self.data.data, "text")
                && draft.document_id == text(&self.data.data, "document_id"),
            "저장본이 변경됐습니다. 초안을 복사한 뒤 저장본을 확인하세요."
        );
        if !draft.dirty() {
            self.notice = "저장할 변경 사항이 없습니다.".into();
            cx.notify();
            return Ok(());
        }
        let (path, base, body) = (
            self.notes.active.clone(),
            draft.base.clone(),
            draft.body.clone(),
        );
        let revision = text(&self.data.data, "revision_id").to_owned();
        self.notes.submitted = Some(body.clone());
        self.submit(
            move |store| {
                store
                    .save_document_revision(&path, &base, &revision, &body)
                    .map_err(|e| {
                        anyhow::anyhow!(
                            "저장 실패 · {e} · 초안은 유지됩니다. 다시 읽기로 저장본을 확인하세요."
                        )
                    })?;
                Ok(json!({"saved_markdown": path, "message": "노트를 저장했습니다."}))
            },
            w,
            cx,
        );
        Ok(())
    }
}

// Rewriting wiki syntax for the Markdown renderer shifts byte offsets. Keep the
// boundaries so a preview checkbox still edits exactly its original marker.
struct Preview {
    source: SharedString,
    links: Vec<String>,
    ends: Vec<(usize, usize)>,
}

impl Preview {
    fn new(body: &SharedString) -> Self {
        let mut source = String::new();
        let mut links = Vec::new();
        let mut ends = Vec::new();
        let mut cursor = 0;
        for (range, target) in wiki_link_spans(body) {
            source.push_str(&body[cursor..range.start]);
            let raw = &body[range.start + 2..range.end - 2];
            let label = raw.split_once('|').map_or(raw, |(_, alias)| alias).trim();
            source.push('[');
            for ch in label.chars() {
                if ch.is_ascii_punctuation() {
                    source.push('\\');
                }
                source.push(ch);
            }
            write!(source, "](smoke://wiki/{})", links.len()).unwrap();
            links.push(target);
            ends.push((source.len(), range.end));
            cursor = range.end;
        }
        let source = if links.is_empty() {
            body.clone()
        } else {
            source.push_str(&body[cursor..]);
            source.into()
        };
        Self {
            source,
            links,
            ends,
        }
    }

    fn link(&self, url: &str) -> Option<&String> {
        self.links
            .get(url.strip_prefix("smoke://wiki/")?.parse::<usize>().ok()?)
    }

    fn marker(&self, range: Range<usize>, body: &str) -> Option<Range<usize>> {
        let marker = self.source.get(range.clone())?;
        if !matches!(marker, "[ ]" | "[x]" | "[X]") {
            return None;
        }
        let (rendered, original) = self
            .ends
            .iter()
            .rev()
            .find(|(end, _)| *end <= range.start)
            .copied()
            .unwrap_or_default();
        let start = original + (range.start - rendered);
        let mapped = start..start + marker.len();
        (body.get(mapped.clone()) == Some(marker)).then_some(mapped)
    }
}

impl Console {
    fn markdown_preview(&self, preview: &Arc<Preview>, cx: &Cx) -> Div {
        let captures: HashMap<_, _> = self
            .data
            .inline_tables
            .iter()
            .filter_map(|(id, image, _)| image.as_ref().map(|img| (id.clone(), img.clone())))
            .collect();
        let allowed = preview.clone();
        let links = preview.clone();
        let tasks = preview.clone();
        let navigation = cx.weak_entity();
        let toggle = cx.weak_entity();
        let view = TextView::markdown("markdown-note", preview.source.clone())
            .markdown_extensions(MarkdownExtensions::default().raw_html(false))
            .selectable(true)
            .scrollable(true)
            .image_source(move |uri| {
                if let Some(image) = uri
                    .strip_prefix("smoke://resource/")
                    .and_then(|id| captures.get(id))
                {
                    return ImageSource::Image(image.clone());
                }
                ImageSource::Custom(Arc::new(|_, _| {
                    Some(Err(ImageCacheError::Asset(
                        "연결된 캡처가 아닙니다.".into(),
                    )))
                }))
            })
            .link(move |link, _| allowed.link(&link.url).map(|_| link.clone()))
            .on_link_click(move |url, _, w, app| {
                let Some(path) = links.link(url) else { return };
                let _ = navigation.update(app, |s, c| {
                    if !s.saving
                        && let Err(e) = s.go(Page::Note(path.clone()), w, c)
                    {
                        s.notice = e.to_string();
                        c.notify();
                    }
                });
            })
            .on_task_toggle(move |event, w, app| {
                let _ = toggle.update(app, |s, c| {
                    if let Some(draft) = s.current_note()
                        && s.notes
                            .preview
                            .get()
                            .is_some_and(|p| Arc::ptr_eq(p, &tasks))
                        && let Some(range) = tasks.marker(event.marker_range(), &draft.body)
                    {
                        s.notes.editor.update(c, |v, c| {
                            let selection = v.selected_range();
                            v.set_selected_range(range, c);
                            v.replace(if event.checked() { "[x]" } else { "[ ]" }, w, c);
                            v.set_selected_range(selection, c);
                        });
                    }
                });
            });
        let sheet = panel(cx).h(px(360.)).min_w_0().child(view);
        if self.ui.compact {
            sheet.w_full()
        } else {
            sheet.flex_1()
        }
    }
}

#[derive(Clone, Copy)]
enum Format {
    Inline(&'static str, &'static str, &'static str),
    Line(&'static str),
}

impl Format {
    fn edit(self, body: &str, selection: Range<usize>) -> (Range<usize>, String, Range<usize>) {
        match self {
            Self::Inline(left, right, hint) => {
                let selected = if selection.is_empty() {
                    hint
                } else {
                    &body[selection.clone()]
                };
                let start = selection.start + left.len();
                let replacement = format!("{left}{selected}{right}");
                (selection, replacement, start..start + selected.len())
            }
            Self::Line(prefix) => {
                let start = body[..selection.start].rfind('\n').map_or(0, |i| i + 1);
                let end = if !selection.is_empty() && body[..selection.end].ends_with('\n') {
                    selection.end - 1
                } else {
                    body[selection.end..]
                        .find('\n')
                        .map_or(body.len(), |i| selection.end + i)
                };
                let mut replacement = String::new();
                for (i, line) in body[start..end].split('\n').enumerate() {
                    if i != 0 {
                        replacement.push('\n');
                    }
                    replacement.push_str(prefix);
                    replacement.push_str(line);
                }
                let caret = start + replacement.strip_suffix('\r').unwrap_or(&replacement).len();
                (start..end, replacement, caret..caret)
            }
        }
    }
}

fn version_label(id: &str) -> String {
    if let Some(stamp) = id.get(..24)
        && let Ok(time) = chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H-%M-%S%.3fZ")
    {
        return time
            .and_utc()
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S%.3f")
            .to_string();
    }
    id.to_owned()
}

impl Console {
    fn note_formatting(&self, cx: &Cx) -> Div {
        let mut bar = toolbar().gap_1();
        for (label, format) in [
            ("제목", Format::Line("## ")),
            ("굵게", Format::Inline("**", "**", "강조")),
            ("기울임", Format::Inline("*", "*", "기울임")),
            ("코드", Format::Inline("`", "`", "코드")),
            ("인용", Format::Line("> ")),
            ("목록", Format::Line("- ")),
            ("체크박스", Format::Line("- [ ] ")),
            ("[[노트 링크]]", Format::Inline("[[", "]]", "폴더/노트")),
        ] {
            bar = bar.child(
                self.button(label, cx, move |s, w, c| {
                    if let Some(draft) = s.current_note() {
                        let selection = s.notes.editor.read(c).selected_range();
                        let (range, replacement, after) = format.edit(&draft.body, selection);
                        s.notes.editor.update(c, |v, c| {
                            v.set_selected_range(range, c);
                            v.replace(replacement, w, c);
                            v.set_selected_range(after, c);
                        });
                        s.focus_note(w, c);
                    }
                    Ok(())
                })
                .ghost(),
            );
        }
        bar
    }

    fn load_note_version(&mut self, version: String, cx: &mut Cx) {
        let store = self.store.clone();
        let path = self.notes.active.clone();
        let generation = self.generation;
        let saved = text(&self.data.data, "text");
        let current = self
            .current_note()
            .filter(|d| d.base.as_ref() == saved)
            .map_or_else(|| SharedString::from(saved), |d| d.base.clone());
        self.notes.history = Some(History::Loading(version.clone()));
        let job = cx.background_executor().spawn(async move {
            let result = store.note_version(&path, &version).map(|body| {
                let changes = diff::changes(&body, &current);
                (body, changes)
            });
            (version, result)
        });
        cx.spawn(async move |weak, cx| {
            let (version, result) = job.await;
            let _ = weak.update(cx, |s, c| {
                if s.generation == generation
                    && matches!(&s.notes.history, Some(History::Loading(id)) if id == &version)
                {
                    s.notes.history = Some(match result {
                        Ok((body, changes)) => {
                            History::Version(version, body.into(), changes.into())
                        }
                        Err(error) => History::Failed(error.to_string()),
                    });
                    c.notify();
                }
            });
        })
        .detach();
    }

    fn note_history(&self, history: &History, cx: &Cx) -> Div {
        let mut choices = toolbar().child(self.button("현재 저장본", cx, |s, _, _| {
            s.notes.history = Some(History::Disk);
            Ok(())
        }));
        for version in rows(&self.data.data["versions"]).filter_map(Value::as_str) {
            let id = version.to_owned();
            choices = choices.child(
                self.button(version_label(version), cx, move |s, _, c| {
                    s.load_note_version(id.clone(), c);
                    Ok(())
                })
                .ghost(),
            );
        }
        let pane = panel(cx).child(section("저장 이력")).child(
            div()
                .id("note-history-list")
                .max_h(px(100.))
                .overflow_y_scroll()
                .child(choices),
        );
        let (label, body) = match history {
            History::Loading(_) => return pane.child(muted("버전을 읽는 중…", cx)),
            History::Failed(e) => {
                return pane.child(
                    muted(format!("버전 읽기 실패 · {e}"), cx).text_color(cx.theme().danger),
                );
            }
            History::Disk => (
                "현재 저장본".to_owned(),
                SharedString::from(text(&self.data.data, "text")),
            ),
            History::Version(id, body, _) => (version_label(id), body.clone()),
        };
        let pane = if let History::Version(_, _, changes) = history {
            pane.child(
                div()
                    .id("version-diff")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .text_color(cx.theme().muted_foreground)
                    .child(changes.clone()),
            )
        } else {
            pane
        };
        pane.child(section(label))
            .child(
                div()
                    .id("note-version-body")
                    .max_h(px(220.))
                    .p_3()
                    .rounded_md()
                    .bg(cx.theme().background)
                    .overflow_y_scroll()
                    .child(if body.is_empty() {
                        SharedString::from("빈 문서")
                    } else {
                        body.clone()
                    }),
            )
            .child(
                toolbar()
                    .child(self.button("이 내용으로 초안 교체", cx, move |s, w, c| {
                        if matches!(s.notes.history, Some(History::Disk))
                            && let Some(draft) = s.notes.drafts.get_mut(&s.notes.active)
                        {
                            draft.base = body.clone();
                        }
                        s.notes
                            .editor
                            .update(c, |v, c| v.replace_all(body.clone(), w, c));
                        s.notes.history = None;
                        s.focus_note(w, c);
                        Ok(())
                    }))
                    .child(muted(
                        "편집 중인 내용을 교체합니다. 파일에 반영하려면 저장하세요.",
                        cx,
                    )),
            )
    }

    pub(super) fn note_view(&self, cx: &Cx) -> Div {
        let Some(draft) = self.current_note() else {
            return panel(cx)
                .child("노트를 불러오지 못했습니다.")
                .child(self.button("다시 읽기", cx, |s, _, c| {
                    s.reload(c);
                    Ok(())
                }));
        };
        let notes = &self.notes;
        let conflict = draft.base.as_ref() != text(&self.data.data, "text");
        let mut controls = toolbar().child(
            self.link("노트 목록", Page::Notes(String::new()), cx)
                .ghost(),
        );
        for (mode, label) in [
            (Mode::Edit, "편집"),
            (Mode::Split, "분할"),
            (Mode::Read, "미리보기"),
        ] {
            let button = self.button(label, cx, move |s, w, c| {
                s.notes.mode = mode;
                if mode != Mode::Read {
                    s.focus_note(w, c);
                } else {
                    s.focus.focus(w, c);
                }
                Ok(())
            });
            controls = controls.child(if mode == notes.mode {
                button.primary()
            } else {
                button.ghost()
            });
        }
        controls = controls
            .child(div().flex_1())
            .child(self.button(
                if notes.history.is_some() {
                    "이력 닫기"
                } else {
                    "버전 이력"
                },
                cx,
                |s, _, _| {
                    s.notes.history = s.notes.history.is_none().then_some(History::Disk);
                    Ok(())
                },
            ))
            .child(self.button("다시 읽기", cx, |s, _, c| {
                s.notice.clear();
                s.reload(c);
                Ok(())
            }))
            .child(
                self.button("저장  Ctrl+S", cx, Self::save_note_editor)
                    .primary(),
            );
        let mut pane = stack()
            .min_w_0()
            .w_full()
            .child(
                toolbar().child(section(notes.active.clone())).child(
                    muted(
                        if draft.dirty() {
                            "저장하지 않은 초안"
                        } else {
                            "저장됨"
                        },
                        cx,
                    )
                    .text_color(if draft.dirty() {
                        cx.theme().warning
                    } else {
                        cx.theme().success
                    }),
                ),
            )
            .child(controls);
        if conflict {
            pane = pane.child(panel(cx)
                .child(muted("다른 곳에서 파일을 수정했습니다. 초안을 복사하고 현재 저장본과 비교한 뒤 다시 편집하세요.", cx).text_color(cx.theme().warning))
                .child(toolbar()
                    .child(self.button("초안 복사", cx, |s, _, c| {
                        let body = s.note_draft(c);
                        c.write_to_clipboard(ClipboardItem::new_string(body));
                        s.notice = "초안을 복사했습니다.".into();
                        Ok(())
                    }))
                    .child(self.button("저장본 보기", cx, |s, _, _| {
                        s.notes.history = Some(History::Disk);
                        Ok(())
                    }))));
        }
        if let Some(history) = &notes.history {
            pane = pane.child(self.note_history(history, cx));
        }
        let preview = notes
            .preview
            .get_or_init(|| Arc::new(Preview::new(&draft.body)));
        let mut sheets = div().flex().gap_3().min_w_0().w_full();
        if self.ui.compact {
            sheets = sheets.flex_col();
        }
        if notes.mode != Mode::Read {
            pane = pane.child(self.note_formatting(cx));
            let sheet = div().min_w_0().h(px(360.)).child(
                Editor::new(&notes.editor)
                    .aria_label("Markdown 편집기")
                    .h(px(360.))
                    .text_size(px(15.)),
            );
            sheets = sheets.child(if self.ui.compact {
                sheet.w_full()
            } else {
                sheet.flex_1()
            });
        }
        if notes.mode != Mode::Edit {
            sheets = sheets.child(self.markdown_preview(preview, cx));
        }
        pane = pane.child(sheets);
        let mut seen = BTreeSet::new();
        let mut links = toolbar().child(muted("문서 링크", cx));
        for target in &preview.links {
            if seen.insert(target) {
                links = links.child(self.link(target, Page::Note(target.clone()), cx).ghost());
            }
        }
        if !seen.is_empty() {
            pane = pane.child(links);
        }
        pane
    }
}

#[cfg(test)]
mod tests {
    use super::{Draft, Format, Preview, SharedString, new_path};

    #[test]
    fn external_edit_and_save_completion_do_not_discard_newer_text() {
        let mut draft = Draft {
            document_id: "original".into(),
            base: "저장본".into(),
            body: "초안".into(),
        };
        draft.refresh("외부 편집");
        assert_eq!(draft.body.as_ref(), "초안");
        assert_eq!(draft.base.as_ref(), "저장본");
        draft.base = "먼저 제출한 내용".into();
        draft.refresh("먼저 제출한 내용");
        assert!(draft.dirty());
        assert_eq!(draft.body.as_ref(), "초안");
        draft.refresh("초안");
        assert!(!draft.dirty());
        draft.refresh("새 저장본");
        assert_eq!(draft.body.as_ref(), "새 저장본");
    }

    #[test]
    fn wiki_aliases_and_korean_offsets_keep_checkbox_edits_on_target() {
        let body: SharedString =
            "[[회의/자료|첫 링크]]\n- [ ] 하나\n- [x] [[그림.excalidraw]]\n- [ ] 둘".into();
        let preview = Preview::new(&body);
        assert_eq!(preview.link("smoke://wiki/0").unwrap(), "회의/자료.md");
        assert_eq!(preview.link("smoke://wiki/1").unwrap(), "그림.excalidraw");
        assert!(preview.link("https://example.com").is_none());
        let last = preview.source.rfind("[ ]").unwrap();
        let target = preview.marker(last..last + 3, &body).unwrap();
        let mut result = body.to_string();
        result.replace_range(target, "[x]");
        assert!(result.contains("[ ] 하나"));
        assert!(result.ends_with("[x] 둘"));
    }

    #[test]
    fn selected_lines_exclude_the_unselected_next_line_and_keep_crlf() {
        let body = "첫째\r\n둘째\r\n셋째";
        let end = body.find("셋").unwrap();
        let (range, replacement, _) = Format::Line("- [ ] ").edit(body, 0..end);
        let mut result = body.to_string();
        result.replace_range(range, &replacement);
        assert_eq!(result, "- [ ] 첫째\r\n- [ ] 둘째\r\n셋째");
    }

    #[test]
    fn creation_under_folder_honors_explicit_extension_and_kind() {
        assert_eq!(
            new_path("기록/", "오늘/도면.excalidraw", true).unwrap(),
            "기록/오늘/도면.excalidraw"
        );
        assert_eq!(
            new_path("기록/", "오늘/메모", false).unwrap(),
            "기록/오늘/메모.md"
        );
        assert!(new_path("", "잘못된.md", true).is_err());
        assert!(new_path("기록/", "하위/", false).is_err());
    }
}
