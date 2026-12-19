//! `agentctl tui`: a full-screen terminal UI over the same operations as the CLI.
//!
//! - `app`: state machine (keys → state changes + [`app::Op`]s), no I/O.
//! - `backend`: the only path to the store and native logins (the CLI's own functions).
//! - `view`: rendering of `App`.
//! - `term`: terminal setup/teardown and panic safety.

pub mod app;
pub mod backend;
pub mod input;
pub mod term;
pub mod view;

use anyhow::{Result, bail};
use app::{App, Header, Op};
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::io::IsTerminal;

pub fn header() -> Header {
    Header {
        version: env!("CARGO_PKG_VERSION").into(),
        store_root: crate::paths::store_root().unwrap_or_default(),
        offline: crate::paths::offline(),
    }
}

/// Run `op`, showing its busy label while it blocks.
fn perform(
    term: &mut term::Term,
    app: &mut App,
    op: Op,
    backend: &mut backend::Real,
) -> Result<()> {
    app.busy = Some(op.busy_label());
    term.tty.draw(|f| view::draw(f, app))?;
    app.perform(op, backend);
    app.busy = None;
    Ok(())
}

pub fn run() -> Result<i32> {
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("agentctl tui needs an interactive terminal");
    }
    let mut app = App::new(header());
    let mut backend = backend::Real;
    let mut term = term::enter()?;
    perform(&mut term, &mut app, Op::Refresh, &mut backend)?;
    loop {
        term.tty.draw(|f| view::draw(f, &app))?;
        if app.quit {
            break;
        }
        match event::read()? {
            Event::Key(k) if k.kind == KeyEventKind::Press => {
                if let Some(op) = app.on_key(k) {
                    perform(&mut term, &mut app, op, &mut backend)?;
                }
            }
            _ => {}
        }
    }
    drop(term);
    Ok(0)
}
