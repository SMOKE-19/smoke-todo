use super::*;
use gpui_kit::component::{WindowExt, input::AnyInputState};
use smoke_ui::commands::{Command, Commands};
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    Create,
    Board,
    Captures,
    Today,
    Calendar,
    Tree,
    Projects,
    Notes,
    Vault,
    Graph,
    Queue,
    Settings,
    Quick,
    Suggest,
}

use Destination::*;

static ENTRIES: LazyLock<Commands<Destination>> = LazyLock::new(|| {
    let entries = [
        ("todo", "업무 추가", Create),
        ("board", "업무 보드", Board),
        ("captures", "캡처함", Captures),
        ("today", "오늘의 업무", Today),
        ("calendar", "캘린더", Calendar),
        ("tree", "업무 트리", Tree),
        ("projects", "프로젝트", Projects),
        ("notes", "문서 · 보드", Notes),
        ("vault", "외부 Vault", Vault),
        ("graph", "관계 그래프", Graph),
        ("queue", "작업 상태", Queue),
        ("settings", "설정", Settings),
        ("quick", "빠른 실행", Quick),
        ("suggest", "관련 자료 검색", Suggest),
    ];
    Commands::new(entries.map(|(id, label, action)| {
        Command {
            id,
            label,
            action,
            enabled: true,
            key: shortcuts::keymap::LOCAL
                .iter()
                .find(|row| row.0 == id)
                .map(|row| row.2),
        }
    }))
    .expect("unique local navigation commands")
});

impl Destination {
    pub(super) fn command(self) -> &'static Command<Self> {
        ENTRIES
            .iter()
            .find(|entry| entry.action == self)
            .expect("registered page")
    }

    pub(super) fn page(self, app: &Console) -> Page {
        match self {
            Create => Page::Compose(None),
            Board => app.board_page(),
            Captures => Page::Captures,
            Today => Page::Today,
            Calendar => Page::Calendar(
                app.ui
                    .calendar_day
                    .unwrap_or_else(|| chrono::Local::now().date_naive()),
            ),
            Tree => Page::Tree(None),
            Projects => Page::Projects,
            Notes => Page::Notes(String::new()),
            Vault => Page::Search {
                scope: "vault",
                text: String::new(),
            },
            Graph => Page::Graph,
            Queue => Page::Queue,
            Settings => Page::Settings,
            Quick => Page::Palette,
            Suggest => unreachable!("suggest is a contextual command"),
        }
    }
}

fn local_action(
    keys: &shortcuts::Bindings,
    chord: &str,
    editing: bool,
    composing: bool,
    compose_page: bool,
) -> Option<Destination> {
    if composing {
        return None;
    }
    let action = if keys.saved.is_empty() {
        ENTRIES.shortcut(chord, false, false)
    } else {
        ENTRIES
            .iter()
            .find(|entry| {
                entry.enabled
                    && entry.key.is_some()
                    && smoke_ui::commands::same_chord(
                        shortcuts::keymap::binding(&keys.saved, entry.id),
                        chord,
                    )
            })
            .map(|entry| entry.action)
    }?;
    match action {
        Suggest if compose_page => Some(Suggest),
        Quick if !editing => Some(Quick),
        _ => None,
    }
}

impl Console {
    pub(super) fn quick_actions(&self, cx: &Cx) -> Div {
        let mut pane = stack().child(Input::new(&self.search)).child(
            self.action_button("palette.search", "통합 검색", cx, |s, w, c| {
                s.go(
                    Page::Search {
                        scope: "search",
                        text: s.search.read(c).value().into(),
                    },
                    w,
                    c,
                )
            })
            .primary(),
        );
        for entry in ENTRIES
            .iter()
            .filter(|entry| entry.enabled && !matches!(entry.action, Quick | Suggest))
        {
            let id = entry.id;
            let label = if entry.action == Create {
                self.keys.hint(entry.label, id)
            } else {
                entry.label.to_owned()
            };
            pane = pane.child(self.action_button(
                format!("palette.{id}"),
                label,
                cx,
                move |s, w, c| {
                    if let Some(action) = ENTRIES.action(id) {
                        s.go(action.page(s), w, c)?;
                    }
                    Ok(())
                },
            ));
        }
        pane
    }

    pub(super) fn select_card(&mut self, id: String, w: &Window, cx: &mut Cx) {
        self.ui.selection_origin = w.focused(cx);
        self.ui.selected = Some(id);
        cx.notify();
    }

    pub(super) fn dismiss_inspector(&mut self, w: &mut Window, cx: &mut Cx) {
        self.ui.selected = None;
        let origin = self.ui.selection_origin.take();
        smoke_ui::shell::restore_focus(origin.as_ref().unwrap_or(&self.focus), w, cx);
        cx.notify();
    }

    pub(super) fn handle_navigation(
        &mut self,
        key: &Keystroke,
        w: &mut Window,
        cx: &mut Cx,
    ) -> bool {
        if key.key == "escape"
            && matches!(self.page, Page::Palette)
            && !self.search.read(cx).is_composing()
        {
            let origin = self
                .ui
                .palette_origin
                .take()
                .unwrap_or_else(|| self.board_page());
            if let Err(e) = self.go(origin, w, cx) {
                self.notice = e.to_string();
            }
            cx.notify();
            return true;
        }
        if key.key == "escape"
            && self.form.is_none()
            && matches!(self.page, Page::Board(_))
            && self.ui.selected.is_some()
            && w.focused_input(cx).is_none()
        {
            self.dismiss_inspector(w, cx);
            return true;
        }
        let Some(chord) = shortcuts::combination(key) else {
            return false;
        };
        let input = w.focused_input(cx);
        let composing = match &input {
            Some(AnyInputState::Input(e)) => e.read(cx).is_composing(),
            Some(AnyInputState::Textarea(e)) => e.read(cx).is_composing(),
            Some(AnyInputState::Editor(e)) => e.read(cx).is_composing(),
            _ => false,
        };
        let action = local_action(
            &self.keys,
            &chord,
            input.is_some(),
            composing,
            self.form.is_none() && matches!(self.page, Page::Compose(_)),
        );
        let result = match action {
            Some(Suggest) => self.suggest(cx),
            Some(target) => self.go(target.page(self), w, cx),
            None => return false,
        };
        if let Err(e) = result {
            self.notice = e.to_string();
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Quick, Suggest, local_action, shortcuts};

    #[test]
    fn edited_bindings_do_not_preempt_ime_or_unrelated_editors() {
        let mut keys = shortcuts::Bindings::new(Default::default());
        assert!(local_action(&keys, "Ctrl+K", false, false, false) == Some(Quick));
        assert!(local_action(&keys, "Ctrl+K", true, false, true).is_none());
        assert!(local_action(&keys, "Ctrl+1", true, true, true).is_none());
        assert!(local_action(&keys, "Ctrl+1", true, false, true) == Some(Suggest));
        assert!(local_action(&keys, "Ctrl+1", true, false, false).is_none());
        keys.saved.insert("quick".into(), "Ctrl+Alt+P".into());
        assert!(local_action(&keys, "Ctrl+K", false, false, false).is_none());
        assert!(local_action(&keys, "alt+ctrl+p", false, false, false) == Some(Quick));
        keys.saved.insert("quick".into(), String::new());
        assert!(local_action(&keys, "Ctrl+K", false, false, false).is_none());
    }
}
