//! TUI state machine. `App::on_key` turns a key press into state changes and, when the key asks
//! for real work, an [`Op`] for the event loop to run. No terminal or store access happens here,
//! so everything is unit-testable.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Static facts shown in the header.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub version: String,
    pub store: String,
    pub offline: bool,
}

/// Work the event loop must perform (possibly slow, possibly touching the store).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {}

/// One key binding, for the footer and the help overlay.
pub struct Binding {
    pub keys: &'static str,
    pub action: &'static str,
}

pub const BINDINGS: &[Binding] = &[
    Binding {
        keys: "?",
        action: "help",
    },
    Binding {
        keys: "q",
        action: "quit",
    },
];

pub struct App {
    pub header: Header,
    pub help: bool,
    pub quit: bool,
}

impl App {
    pub fn new(header: Header) -> App {
        App {
            header,
            help: false,
            quit: false,
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Option<Op> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return None;
        }
        if self.help {
            // Any key closes help; q still quits.
            self.help = false;
            if key.code == KeyCode::Char('q') {
                self.quit = true;
            }
            return None;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('?') => self.help = true,
            _ => {}
        }
        None
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    pub fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn q_esc_and_ctrl_c_quit() {
        for k in [
            key('q'),
            code(KeyCode::Esc),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            let mut app = App::new(Header::default());
            assert_eq!(app.on_key(k), None);
            assert!(app.quit, "{k:?} quits");
        }
    }

    #[test]
    fn help_toggles() {
        let mut app = App::new(Header::default());
        app.on_key(key('?'));
        assert!(app.help);
        app.on_key(code(KeyCode::Esc));
        assert!(!app.help, "any key closes help");
        assert!(!app.quit, "closing help with Esc does not quit");
        app.on_key(key('?'));
        app.on_key(key('q'));
        assert!(app.quit);
    }
}
