//! Scoped local commands. Global keys, effects and execution authority stay with the app.
#[derive(Debug, Clone, Copy)]
pub struct Command<A: Copy> {
    pub id: &'static str,
    pub label: &'static str,
    pub key: Option<&'static str>,
    pub action: A,
    pub enabled: bool,
}

#[derive(Debug)]
pub struct Commands<A: Copy>(Vec<Command<A>>);

impl<A: Copy> Commands<A> {
    pub fn new(entries: impl IntoIterator<Item = Command<A>>) -> Result<Self, String> {
        let mut commands = Vec::<Command<A>>::new();
        for command in entries {
            if command.id.is_empty()
                || command.id.trim() != command.id
                || commands.iter().any(|c| c.id == command.id)
            {
                return Err(format!("Invalid or duplicate command id: {}", command.id));
            }
            if let Some(chord) = command.key
                && (chord.trim().is_empty()
                    || chord.trim() != chord
                    || commands
                        .iter()
                        .any(|c| c.key.is_some_and(|key| same_chord(key, chord))))
            {
                return Err(format!("Invalid or duplicate shortcut: {chord}"));
            }
            commands.push(command);
        }
        Ok(Self(commands))
    }

    pub fn iter(&self) -> impl Iterator<Item = &Command<A>> {
        self.0.iter()
    }

    pub fn action(&self, id: &str) -> Option<A> {
        self.0
            .iter()
            .find(|c| c.enabled && c.id == id)
            .map(|c| c.action)
    }

    pub fn shortcut(&self, chord: &str, editing: bool, composing: bool) -> Option<A> {
        if editing || composing {
            return None;
        }
        self.0
            .iter()
            .find(|c| c.enabled && c.key.is_some_and(|key| same_chord(chord, key)))
            .map(|c| c.action)
    }
}

/// Match ASCII chords independent of case and modifier ordering, keeping the key last.
pub fn same_chord(a: &str, b: &str) -> bool {
    fn split(s: &str) -> (u8, &str) {
        let mut mask = 0;
        let mut parts = s.split('+');
        let key = parts.next_back().unwrap_or_default();
        for modifier in parts {
            let Some(i) = ["ctrl", "shift", "alt", "meta"]
                .iter()
                .position(|m| modifier.eq_ignore_ascii_case(m))
            else {
                return (0, s);
            };
            mask |= 1 << i;
        }
        (mask, key)
    }
    let (am, ak) = split(a);
    let (bm, bk) = split(b);
    am == bm && ak.eq_ignore_ascii_case(bk)
}

/// A per-view ticket. Cancellation invalidates callbacks without mutating an editor or list.
#[derive(Default, Debug)]
pub struct Generation(u64);
impl Generation {
    pub fn next_request(&mut self) -> u64 {
        self.0 += 1;
        self.0
    }
    pub fn is_current(&self, ticket: u64) -> bool {
        ticket != 0 && self.0 == ticket
    }
    pub fn cancel(&mut self) {
        self.next_request();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_keys_do_not_steal_input_or_activate_disabled_entries() {
        let first = Command {
            id: "open",
            label: "Show",
            key: Some("Ctrl+Shift+K"),
            action: 1,
            enabled: true,
        };
        let second = Command {
            id: "other",
            key: Some("Ctrl+K"),
            action: 2,
            enabled: false,
            ..first
        };
        assert!(
            Commands::new([
                first,
                Command {
                    id: "open",
                    ..second
                }
            ])
            .is_err()
        );
        assert!(
            Commands::new([
                first,
                Command {
                    key: Some("Shift+CTRL+k"),
                    ..second
                }
            ])
            .is_err()
        );
        let registry = Commands::new([first, second]).unwrap();
        assert_eq!(registry.action("other"), None);
        assert_eq!(registry.shortcut("Ctrl+K", false, false), None);
        assert_eq!(registry.shortcut("ctrl+shift+k", false, false), Some(1));
        for (editing, composing) in [(true, false), (false, true)] {
            assert_eq!(registry.shortcut("Ctrl+Shift+K", editing, composing), None);
        }
    }
    #[test]
    fn callbacks_cannot_replace_newer_results() {
        let mut generation = Generation::default();
        let old = generation.next_request();
        let new = generation.next_request();
        assert!(!generation.is_current(old));
        assert!(generation.is_current(new));
        generation.cancel();
        assert!(!generation.is_current(new));
    }
}
