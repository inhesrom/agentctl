//! TUI state machine. `App::on_key` turns a key press into state changes and, when the key asks
//! for real work, an [`Op`]; `App::perform` runs an `Op` against a [`Backend`]. No terminal
//! access happens here, so everything is unit-testable with a fake backend.

use super::backend::Backend;
use crate::render::{Group, Row, Snapshot, State};
use crate::store::Account;
use crate::tools::{Meta, Slot, Tool};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;

/// Static facts shown in the header.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub version: String,
    pub store_root: PathBuf,
    pub offline: bool,
}

/// Work the event loop must perform (possibly slow, touching the store).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Refresh,
}

impl Op {
    /// Shown while the op runs.
    pub fn busy_label(&self) -> &'static str {
        match self {
            Op::Refresh => "Loading accounts…",
        }
    }
}

/// One key binding, for the footer and the help overlay.
pub struct Binding {
    pub keys: &'static str,
    pub action: &'static str,
}

pub const BINDINGS: &[Binding] = &[
    Binding {
        keys: "↑↓",
        action: "move",
    },
    Binding {
        keys: "tab",
        action: "tool",
    },
    Binding {
        keys: "f",
        action: "pi provider",
    },
    Binding {
        keys: "r",
        action: "refresh",
    },
    Binding {
        keys: "?",
        action: "help",
    },
    Binding {
        keys: "q",
        action: "quit",
    },
];

/// Which tools the account list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    All,
    Tool(Tool),
}

pub const TABS: [Tab; 4] = [
    Tab::All,
    Tab::Tool(Tool::Claude),
    Tab::Tool(Tool::Codex),
    Tab::Tool(Tool::Pi),
];

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Tool(t) => t.name(),
        }
    }
    fn shows(self, tool: Tool) -> bool {
        self == Tab::All || self == Tab::Tool(tool)
    }
}

/// What a row of the account list stands for.
#[derive(Clone, Debug)]
pub enum RowKind {
    Account(Account, State),
    /// A live login agentctl has not saved.
    Unsaved(Meta),
    /// No live login and no saved accounts.
    NotLoggedIn,
}

#[derive(Clone, Debug)]
pub struct RowView {
    /// `claude`, `pi/anthropic`, … on the first row of a slot; empty on the others.
    pub label: String,
    pub slot: Slot,
    pub kind: RowKind,
}

/// Identity of a row, to keep the selection across refreshes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RowKey {
    Account(u32),
    Unsaved(String),
    NotLoggedIn(String),
}

impl RowView {
    fn key(&self) -> RowKey {
        match &self.kind {
            RowKind::Account(a, _) => RowKey::Account(a.id),
            RowKind::Unsaved(_) => RowKey::Unsaved(self.slot.key()),
            RowKind::NotLoggedIn => RowKey::NotLoggedIn(self.slot.key()),
        }
    }
}

pub fn slot_label(slot: &Slot) -> String {
    match &slot.provider {
        Some(p) => format!("{}/{p}", slot.tool),
        None => slot.tool.name().to_string(),
    }
}

pub struct App {
    pub header: Header,
    pub help: bool,
    pub quit: bool,
    pub snap: Snapshot,
    /// Why the last refresh failed.
    pub load_error: Option<String>,
    pub tab: Tab,
    /// pi provider filter (`agentctl pi list --provider`).
    pub provider: Option<String>,
    /// Index into `rows()`.
    pub selected: usize,
    /// Label of the op being run, shown while the UI waits for it.
    pub busy: Option<&'static str>,
}

impl App {
    pub fn new(header: Header) -> App {
        App {
            header,
            help: false,
            quit: false,
            snap: Snapshot::default(),
            load_error: None,
            tab: Tab::All,
            provider: None,
            selected: 0,
            busy: None,
        }
    }

    /// Rows of the account list for the current tab and provider filter.
    pub fn rows(&self) -> Vec<RowView> {
        let mut out = vec![];
        for ts in &self.snap.tools {
            if !self.tab.shows(ts.tool) {
                continue;
            }
            let filter = self.provider.as_deref().filter(|_| ts.tool == Tool::Pi);
            let groups: Vec<Group> = ts
                .groups()
                .into_iter()
                .filter(|g| filter.is_none_or(|p| g.slot.provider.as_deref() == Some(p)))
                .collect();
            if groups.is_empty() {
                out.push(RowView {
                    label: ts.tool.name().into(),
                    slot: Slot::new(ts.tool, filter.map(String::from)),
                    kind: RowKind::NotLoggedIn,
                });
            }
            for g in groups {
                for (k, row) in g.rows.into_iter().enumerate() {
                    out.push(RowView {
                        label: if k == 0 {
                            slot_label(&g.slot)
                        } else {
                            String::new()
                        },
                        slot: g.slot.clone(),
                        kind: match row {
                            Row::Account(a, st) => RowKind::Account(a, st),
                            Row::Unsaved(m) => RowKind::Unsaved(m),
                        },
                    });
                }
            }
        }
        out
    }

    pub fn selected_row(&self) -> Option<RowView> {
        self.rows().into_iter().nth(self.selected)
    }

    /// pi providers known from live logins or saved accounts.
    pub fn pi_providers(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for ts in self.snap.tools.iter().filter(|t| t.tool == Tool::Pi) {
            let live = ts.slots.iter().filter_map(|s| s.slot.provider.clone());
            let saved = ts.accounts.iter().filter_map(|(a, _)| a.provider.clone());
            for p in live.chain(saved) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out.sort();
        out
    }

    pub fn any_unverified(&self) -> bool {
        self.snap
            .tools
            .iter()
            .flat_map(|t| &t.accounts)
            .any(|(_, st)| *st == State::Unverified)
    }

    /// Replace the data, keeping the selected row if it still exists.
    pub fn set_snapshot(&mut self, snap: Snapshot) {
        let key = self.selected_row().map(|r| r.key());
        self.snap = snap;
        self.load_error = None;
        self.reselect(key);
    }

    fn reselect(&mut self, key: Option<RowKey>) {
        let rows = self.rows();
        self.selected = key
            .and_then(|k| rows.iter().position(|r| r.key() == k))
            .unwrap_or(self.selected)
            .min(rows.len().saturating_sub(1));
    }

    fn set_tab(&mut self, tab: Tab) {
        let key = self.selected_row().map(|r| r.key());
        self.tab = tab;
        if tab != Tab::Tool(Tool::Pi) {
            self.provider = None;
        }
        self.selected = 0;
        self.reselect(key);
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    /// `f`: show pi, then cycle through its providers and back to all of them.
    fn cycle_provider(&mut self) {
        let providers = self.pi_providers();
        self.provider = if self.tab != Tab::Tool(Tool::Pi) {
            None
        } else {
            match &self.provider {
                None => providers.first().cloned(),
                Some(p) => {
                    let i = providers.iter().position(|x| x == p);
                    i.and_then(|i| providers.get(i + 1)).cloned()
                }
            }
        };
        self.tab = Tab::Tool(Tool::Pi);
        self.selected = 0;
    }

    fn move_by(&mut self, delta: isize) {
        let n = self.rows().len();
        if n == 0 {
            return;
        }
        self.selected = self.selected.saturating_add_signed(delta).min(n - 1);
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
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-10),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.move_by(isize::MAX),
            KeyCode::Tab | KeyCode::BackTab => {
                let i = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
                let n = TABS.len();
                let next = if key.code == KeyCode::Tab {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                self.set_tab(TABS[next]);
            }
            KeyCode::Char(c @ '1'..='4') => self.set_tab(TABS[c as usize - '1' as usize]),
            KeyCode::Char('f') => self.cycle_provider(),
            KeyCode::Char('r') => return Some(Op::Refresh),
            _ => {}
        }
        None
    }

    /// Run `op`. Errors end up in the app state, never as a crash.
    pub fn perform(&mut self, op: Op, backend: &mut dyn Backend) {
        match op {
            Op::Refresh => self.reload(backend),
        }
    }

    fn reload(&mut self, backend: &mut dyn Backend) {
        match backend.snapshot() {
            Ok(s) => self.set_snapshot(s),
            Err(e) => self.load_error = Some(format!("{e:#}")),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tui::backend::fake::{Fake, sample};

    pub fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    pub fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    /// An app loaded with the fake backend's sample data.
    pub fn loaded() -> (App, Fake) {
        let mut b = Fake {
            snap: sample(),
            ..Fake::default()
        };
        let mut app = App::new(Header::default());
        app.perform(Op::Refresh, &mut b);
        (app, b)
    }

    fn names(app: &App) -> Vec<String> {
        app.rows()
            .iter()
            .map(|r| match &r.kind {
                RowKind::Account(a, _) => a.name.clone(),
                RowKind::Unsaved(_) => format!("unsaved:{}", r.slot.key()),
                RowKind::NotLoggedIn => format!("none:{}", r.slot.key()),
            })
            .collect()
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

    #[test]
    fn rows_follow_list_grouping() {
        let (app, _) = loaded();
        assert_eq!(
            names(&app),
            [
                "work",
                "personal",
                "none:codex",
                // pi: providers with saved accounts first, in native order; then unsaved ones
                "gpt",
                "claude-a",
                "unsaved:pi:zai",
            ]
        );
        let labels: Vec<String> = app.rows().into_iter().map(|r| r.label).collect();
        assert_eq!(
            labels,
            [
                "claude",
                "",
                "codex",
                "pi/openai-codex",
                "pi/anthropic",
                "pi/zai"
            ]
        );
        assert!(app.any_unverified());
    }

    #[test]
    fn tabs_narrow_rows() {
        let (mut app, _) = loaded();
        app.on_key(key('2'));
        assert_eq!(app.tab, Tab::Tool(Tool::Claude));
        assert_eq!(names(&app), ["work", "personal"]);
        app.on_key(code(KeyCode::Tab));
        assert_eq!(names(&app), ["none:codex"]);
        app.on_key(code(KeyCode::Tab));
        assert_eq!(app.tab, Tab::Tool(Tool::Pi));
        app.on_key(code(KeyCode::Tab));
        assert_eq!(app.tab, Tab::All);
        app.on_key(code(KeyCode::BackTab));
        assert_eq!(app.tab, Tab::Tool(Tool::Pi));
    }

    #[test]
    fn provider_filter_cycles_pi_providers() {
        let (mut app, _) = loaded();
        assert_eq!(app.pi_providers(), ["anthropic", "openai-codex", "zai"]);
        app.on_key(key('f'));
        assert_eq!(app.tab, Tab::Tool(Tool::Pi));
        assert_eq!(app.provider, None, "first f just shows pi");
        app.on_key(key('f'));
        assert_eq!(app.provider.as_deref(), Some("anthropic"));
        assert_eq!(names(&app), ["claude-a"]);
        app.on_key(key('f'));
        assert_eq!(names(&app), ["gpt"]);
        app.on_key(key('f'));
        assert_eq!(names(&app), ["unsaved:pi:zai"]);
        app.on_key(key('f'));
        assert_eq!(app.provider, None);
        assert_eq!(names(&app).len(), 3);
        // leaving the pi tab drops the filter
        app.on_key(key('f'));
        app.on_key(key('1'));
        assert_eq!(app.provider, None);
    }

    #[test]
    fn selection_moves_and_survives_refresh() {
        let (mut app, mut b) = loaded();
        app.on_key(key('j'));
        app.on_key(code(KeyCode::Down));
        app.on_key(key('j'));
        assert_eq!(names(&app)[app.selected], "gpt");
        app.on_key(code(KeyCode::End));
        assert_eq!(app.selected, 5);
        app.on_key(key('j'));
        assert_eq!(app.selected, 5, "stops at the end");
        app.on_key(key('g'));
        assert_eq!(app.selected, 0);
        app.on_key(key('k'));
        assert_eq!(app.selected, 0, "stops at the top");

        // select gpt, then a refresh where a new claude account appears above it
        app.selected = 3;
        b.snap.tools[0].accounts.push((
            crate::tui::backend::fake::account(9, Tool::Claude, None, "new"),
            State::Inactive,
        ));
        assert_eq!(app.on_key(key('r')), Some(Op::Refresh));
        app.perform(Op::Refresh, &mut b);
        assert_eq!(
            names(&app)[app.selected],
            "gpt",
            "selection follows the row"
        );

        // the selected row disappears: selection is clamped
        app.on_key(code(KeyCode::End));
        b.snap.tools[2]
            .slots
            .retain(|s| s.slot.provider.as_deref() != Some("zai"));
        app.perform(Op::Refresh, &mut b);
        assert_eq!(app.selected, app.rows().len() - 1);
    }

    #[test]
    fn load_error_is_kept_not_fatal() {
        let (mut app, mut b) = loaded();
        b.fail = Some("agentctl store is locked".into());
        app.perform(Op::Refresh, &mut b);
        assert_eq!(app.load_error.as_deref(), Some("agentctl store is locked"));
        assert_eq!(app.rows().len(), 6, "last good data stays visible");
        assert!(!app.quit);
        b.fail = None;
        app.perform(Op::Refresh, &mut b);
        assert_eq!(app.load_error, None);
    }
}
