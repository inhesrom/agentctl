//! `agentctl tui`: a full-screen terminal UI over the same operations as the CLI.
//!
//! - `app`: state machine (keys → state changes + [`app::Op`]s), no I/O.
//! - `view`: rendering of `App`.
//! - `term`: terminal setup/teardown and panic safety.

pub mod app;
pub mod term;
pub mod view;

use anyhow::{Result, bail};
use app::{App, Header};
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::io::IsTerminal;

/// `~/x` for paths inside the home directory.
fn tilde(p: &std::path::Path) -> String {
    if let Some(h) = dirs::home_dir()
        && let Ok(rest) = p.strip_prefix(&h)
    {
        return format!("~/{}", rest.display());
    }
    p.display().to_string()
}

pub fn header() -> Header {
    Header {
        version: env!("CARGO_PKG_VERSION").into(),
        store: crate::paths::store_root()
            .map(|p| tilde(&p))
            .unwrap_or_else(|e| format!("({e})")),
        offline: crate::paths::offline(),
    }
}

pub fn run() -> Result<i32> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("agentctl tui needs an interactive terminal");
    }
    let mut app = App::new(header());
    let mut term = term::enter()?;
    loop {
        term.tty.draw(|f| view::draw(f, &app))?;
        if app.quit {
            break;
        }
        match event::read()? {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if let Some(op) = app.on_key(k) {
                    match op {}
                }
            }
            _ => {}
        }
    }
    drop(term);
    Ok(0)
}
