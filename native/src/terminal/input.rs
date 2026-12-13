use super::*;
use std::ops::Range;

fn sequence(key: &Keystroke, application: bool) -> Option<String> {
    let m = key.modifiers;
    let name = key.key.as_str();
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let arrow = match name {
        "up" => "A",
        "down" => "B",
        "right" => "C",
        "left" => "D",
        "home" => "H",
        "end" => "F",
        _ => "",
    };
    if !arrow.is_empty() {
        return Some(if modifier > 1 {
            format!("\x1b[1;{modifier}{arrow}")
        } else if application {
            format!("\x1bO{arrow}")
        } else {
            format!("\x1b[{arrow}")
        });
    }
    let text = match name {
        "enter" => "\r",
        "escape" => "\x1b",
        "tab" if m.shift => "\x1b[Z",
        "tab" => "\t",
        "backspace" if m.control => "\x17",
        "backspace" => "\x7f",
        "insert" => "\x1b[2~",
        "delete" => "\x1b[3~",
        "pageup" => "\x1b[5~",
        "pagedown" => "\x1b[6~",
        "f1" => "\x1bOP",
        "f2" => "\x1bOQ",
        "f3" => "\x1bOR",
        "f4" => "\x1bOS",
        "f5" => "\x1b[15~",
        "f6" => "\x1b[17~",
        "f7" => "\x1b[18~",
        "f8" => "\x1b[19~",
        "f9" => "\x1b[20~",
        "f10" => "\x1b[21~",
        "f11" => "\x1b[23~",
        "f12" => "\x1b[24~",
        "space" if m.control => "\0",
        _ if m.control && !m.alt && name.len() == 1 => {
            let b = name.as_bytes()[0].to_ascii_uppercase();
            return (b'@'..=b'_')
                .contains(&b)
                .then(|| char::from(b & 31).to_string());
        }
        _ if m.alt && !m.control && name.len() == 1 => return Some(format!("\x1b{name}")),
        // Printable text is committed by the platform input handler, including Korean IME.
        _ => return None,
    };
    Some(text.into())
}

impl Session {
    pub(super) fn position(&self, point: Point<Pixels>) -> Position {
        let delta = point - self.bounds.origin;
        let (rows, cols) = self.parser.screen().size();
        (
            (f32::from(delta.y) / self.line).clamp(0., f32::from(rows.get() - 1)) as u16,
            (f32::from(delta.x) / self.cell).clamp(0., f32::from(cols.get())) as u16,
        )
    }

    pub(super) fn selected(&self) -> Option<Range<Position>> {
        let (a, b) = self.selection?;
        (a != b).then_some(a.min(b)..a.max(b))
    }

    fn send(&mut self, text: String) {
        self.selection = None;
        self.parser.screen_mut().set_scrollback(0);
        let _ = self.input.send(PtyInput::Bytes(text));
    }

    pub(super) fn scroll(&mut self, lines: i32) {
        let screen = self.parser.screen_mut();
        if screen.alternate_screen() {
            let key = match (lines > 0, screen.application_cursor()) {
                (true, true) => "\x1bOA",
                (true, false) => "\x1b[A",
                (false, true) => "\x1bOB",
                (false, false) => "\x1b[B",
            };
            self.send(key.repeat(lines.unsigned_abs().min(10) as usize));
        } else {
            self.selection = None;
            screen.set_scrollback(screen.scrollback().saturating_add_signed(lines as isize));
        }
    }

    fn paste_text(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\x1b', "");
        self.send(if self.parser.screen().bracketed_paste() {
            format!("\x1b[200~{text}\x1b[201~")
        } else {
            text.replace('\n', "\r")
        });
    }

    pub(super) fn zoom(&mut self, delta: f32) {
        self.font_size = if delta == 0. {
            DEFAULT_SIZE
        } else {
            (self.font_size + delta).clamp(10., 32.)
        };
    }

    pub(super) fn on_key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        if !self.marked.is_empty() {
            return;
        }
        if m.control && !m.alt && matches!(k.key.as_str(), "=" | "+" | "-" | "0") {
            self.zoom(match k.key.as_str() {
                "-" => -1.,
                "0" => 0.,
                _ => 1.,
            });
        } else if m.control
            && k.key == "c"
            && let Some(range) = self.selected()
        {
            let text = self.parser.screen().contents_between(
                range.start.0,
                range.start.1,
                range.end.0,
                range.end.1,
            );
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.selection = None;
        } else if m.control && m.shift && k.key == "c" {
            // Copy without a selection must not send an interrupt to the running program.
        } else if (m.control && k.key == "v") || (m.shift && k.key == "insert") {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.paste_text(&text);
            }
        } else if m.shift && matches!(k.key.as_str(), "pageup" | "pagedown") {
            let rows = i32::from(self.parser.screen().size().0.get());
            self.scroll(if k.key == "pageup" { rows } else { -rows });
        } else if let Some(text) = sequence(k, self.parser.screen().application_cursor()) {
            self.send(text);
        } else {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }
}

// The terminal owns committed text. Only the current IME preedit is editable here.
impl EntityInputHandler for Session {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let units: Vec<_> = self.marked.encode_utf16().collect();
        String::from_utf16(units.get(range)?).ok()
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let end = self.marked.encode_utf16().count();
        Some(UTF16Selection {
            range: end..end,
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, c: &mut Context<Self>) {
        self.marked.clear();
        c.notify();
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.marked.clear();
        self.send(text.to_owned());
        c.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        c: &mut Context<Self>,
    ) {
        self.marked = text.to_owned();
        c.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(Bounds::new(
            self.origin(self.parser.screen().cursor_position()),
            size(px(self.cell), px(self.line)),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Keystroke, sequence};

    #[test]
    fn keys_distinguish_terminal_modes_and_text_input() {
        let key = |name, app| sequence(&Keystroke::parse(name).unwrap(), app);
        assert_eq!(key("ctrl-c", false).as_deref(), Some("\x03"));
        assert_eq!(key("up", true).as_deref(), Some("\x1bOA"));
        assert_eq!(key("ctrl-left", false).as_deref(), Some("\x1b[1;5D"));
        assert_eq!(key("a", false), None);
    }
}
