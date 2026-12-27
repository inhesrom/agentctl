//! Terminal setup and teardown. The terminal is always restored (raw mode off, main screen,
//! cursor visible): on normal exit via `Drop`, and on panic via a panic hook.

use anyhow::Result;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::cursor::{Hide, Show};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{
    Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use std::io::{Stdout, Write, stdout};
use std::sync::Once;

pub type Tty = Terminal<CrosstermBackend<Stdout>>;

/// The TUI's terminal. Restores the user's terminal when dropped.
pub struct Term {
    pub tty: Tty,
}

/// Escape sequences that put the terminal back: main screen and a visible cursor.
pub fn write_restore(w: &mut impl Write) -> std::io::Result<()> {
    execute!(w, LeaveAlternateScreen, Show)
}

fn write_enter(w: &mut impl Write) -> std::io::Result<()> {
    execute!(w, EnterAlternateScreen, Hide)
}

/// Put the user's terminal back. Safe to call more than once.
pub fn restore() {
    let _ = disable_raw_mode();
    let _ = write_restore(&mut stdout());
}

/// Chain a panic hook that runs `restore` before the previous hook prints the panic, so the
/// message lands on a usable terminal.
pub fn install_panic_hook_with(restore: fn()) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore();
        prev(info);
    }));
}

pub fn enter() -> Result<Term> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| install_panic_hook_with(restore));
    enable_raw_mode()?;
    if let Err(e) = write_enter(&mut stdout()) {
        restore();
        return Err(e.into());
    }
    let tty = match Terminal::new(CrosstermBackend::new(stdout())) {
        Ok(t) => t,
        Err(e) => {
            restore();
            return Err(e.into());
        }
    };
    Ok(Term { tty })
}

impl Term {
    /// Give the terminal back to the user (cooked mode, main screen) so a child process such as
    /// `claude` or a sign-in flow can use it.
    pub fn suspend(&mut self) {
        restore();
    }

    /// Take the terminal back after `suspend`; the next draw repaints everything. (A fresh
    /// `Terminal` rather than `Terminal::clear`, which asks the terminal for the cursor position
    /// and waits for the answer.)
    pub fn resume(&mut self) -> Result<()> {
        enable_raw_mode()?;
        write_enter(&mut stdout())?;
        execute!(stdout(), Clear(ClearType::All))?;
        self.tty = Terminal::new(CrosstermBackend::new(stdout()))?;
        Ok(())
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn restore_leaves_alternate_screen_and_shows_cursor() {
        let mut out = vec![];
        write_restore(&mut out).unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.contains("\x1b[?1049l"), "leave alternate screen: {s:?}");
        assert!(s.contains("\x1b[?25h"), "show cursor: {s:?}");
    }

    static RESTORED: AtomicBool = AtomicBool::new(false);

    fn mark_restored() {
        RESTORED.store(true, Ordering::SeqCst);
    }

    #[test]
    fn panic_hook_restores_terminal() {
        install_panic_hook_with(mark_restored);
        let r = std::panic::catch_unwind(|| panic!("boom"));
        // Drop our hook again so later panics in this test binary behave normally.
        let _ = std::panic::take_hook();
        assert!(r.is_err());
        assert!(RESTORED.load(Ordering::SeqCst));
    }
}
