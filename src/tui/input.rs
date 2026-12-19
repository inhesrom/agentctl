//! A one-line text input for prompts and forms.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    chars: Vec<char>,
    /// Cursor position in characters (0..=len).
    pub cursor: usize,
}

impl Input {
    pub fn new(text: &str) -> Input {
        let chars: Vec<char> = text.chars().collect();
        Input {
            cursor: chars.len(),
            chars,
        }
    }

    pub fn text(&self) -> String {
        self.chars.iter().collect()
    }

    /// Apply an editing key. Returns false for keys an input does not handle (Enter, Esc, Tab…).
    pub fn edit(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => {
                self.chars.drain(..self.cursor);
                self.cursor = 0;
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.chars.len(),
            KeyCode::Char(_) if ctrl => return false,
            KeyCode::Char(c) => {
                self.chars.insert(self.cursor, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.chars.remove(self.cursor);
            }
            KeyCode::Delete if self.cursor < self.chars.len() => {
                self.chars.remove(self.cursor);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.chars.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.chars.len(),
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }

    /// Text before the cursor, the character under it (a space at the end) and the rest.
    pub fn split(&self) -> (String, String, String) {
        let before = self.chars[..self.cursor].iter().collect();
        let at = self
            .chars
            .get(self.cursor)
            .map(|c| c.to_string())
            .unwrap_or_else(|| " ".into());
        let after = self
            .chars
            .get(self.cursor + 1..)
            .map(|r| r.iter().collect())
            .unwrap_or_default();
        (before, at, after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn editing() {
        let mut i = Input::new("wrk");
        assert_eq!(i.cursor, 3);
        i.edit(k(KeyCode::Left));
        i.edit(k(KeyCode::Left));
        i.edit(k(KeyCode::Char('o')));
        assert_eq!(i.text(), "work");
        assert_eq!(i.split(), ("wo".into(), "r".into(), "k".into()));
        i.edit(k(KeyCode::End));
        i.edit(k(KeyCode::Backspace));
        assert_eq!(i.text(), "wor");
        i.edit(k(KeyCode::Home));
        i.edit(k(KeyCode::Delete));
        assert_eq!(i.text(), "or");
        i.edit(k(KeyCode::Backspace));
        assert_eq!(i.text(), "or", "backspace at start is a no-op");
        i.edit(k(KeyCode::End));
        assert_eq!(i.split(), ("or".into(), " ".into(), "".into()));
        assert!(i.edit(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL)));
        assert_eq!(i.text(), "");
        assert!(!i.edit(k(KeyCode::Enter)));
        assert!(!i.edit(k(KeyCode::Esc)));
    }
}
