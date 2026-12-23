//! `agentctl tui`: a full-screen terminal UI over the same operations as the CLI.
//!
//! - `app`: state machine (keys → state changes + [`app::Op`]s), no I/O.
//! - `backend`: the only path to the store and native logins (the CLI's own functions).
//! - `view`: rendering of `App`.
//! - `term`: terminal setup/teardown and panic safety.

pub mod app;
pub mod backend;
pub mod form;
pub mod input;
pub mod term;
pub mod view;

use anyhow::{Result, bail};
use app::{App, Header, Op};
use ratatui::crossterm::event::{self, Event, KeyEventKind};
use std::io::{IsTerminal, Write};

pub fn header() -> Header {
    Header {
        version: env!("CARGO_PKG_VERSION").into(),
        store_root: crate::paths::store_root().unwrap_or_default(),
        offline: crate::paths::offline(),
        no_color: std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()),
    }
}

/// Run `op`, showing its busy label while it blocks. Ops that need the terminal (running a tool,
/// signing in) get it: the TUI steps aside until they finish and the user presses Enter.
fn perform(
    term: &mut term::Term,
    app: &mut App,
    op: Op,
    backend: &mut backend::Real,
) -> Result<()> {
    let Some(banner) = op.suspends() else {
        app.busy = Some(op.busy_label());
        term.tty.draw(|f| view::draw(f, app))?;
        app.perform(op, backend);
        app.busy = None;
        return Ok(());
    };
    term.suspend();
    println!("{banner}\n");
    let from = app.log.len();
    app.perform(op, backend);
    println!();
    for m in &app.log[from..] {
        if m.kind != app::MsgKind::Command {
            println!("{}", m.text);
        }
    }
    print!("Press Enter to return to agentctl… ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    term.resume()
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
