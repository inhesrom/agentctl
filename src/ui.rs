//! Where user-facing messages and yes/no questions go.
//!
//! Core operations (`ops`, `login`, `exec`, `paseo`, …) never print or read the terminal
//! themselves; they talk to a [`Sink`]. The CLI passes [`Cli`], which prints exactly what agentctl
//! always printed (results on stdout, warnings and notes on stderr) and asks on the terminal. The
//! TUI passes [`Collect`], which keeps the lines for its message area and answers questions with
//! a decision the user already made in the TUI.

use anyhow::Result;
use std::io::{BufRead, IsTerminal, Write};

pub trait Sink {
    /// A result line. The CLI prints it on stdout.
    fn info(&mut self, msg: String);
    /// A warning or note. The CLI prints it on stderr.
    fn warn(&mut self, msg: String);
    /// A yes/no question; "no" when nobody can answer.
    fn confirm(&mut self, question: &str) -> Result<bool>;
}

/// The command line: stdout, stderr and a `[y/N]` prompt on the terminal.
pub struct Cli;

impl Sink for Cli {
    fn info(&mut self, msg: String) {
        println!("{msg}");
    }
    fn warn(&mut self, msg: String) {
        eprintln!("{msg}");
    }
    fn confirm(&mut self, question: &str) -> Result<bool> {
        if !std::io::stdin().is_terminal() {
            return Ok(false);
        }
        eprint!("{question} [y/N] ");
        std::io::stderr().flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        Ok(matches!(line.trim(), "y" | "Y" | "yes" | "Yes"))
    }
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
}

/// Collects lines instead of printing them; answers every question with `answer`.
#[cfg_attr(not(feature = "tui"), allow(dead_code))]
#[derive(Debug, Default)]
pub struct Collect {
    pub lines: Vec<(Level, String)>,
    pub answer: bool,
    /// Questions that were asked (and answered with `answer`).
    pub asked: Vec<String>,
}

#[cfg_attr(not(feature = "tui"), allow(dead_code))]
impl Collect {
    pub fn answering(answer: bool) -> Collect {
        Collect {
            answer,
            ..Collect::default()
        }
    }
}

impl Sink for Collect {
    fn info(&mut self, msg: String) {
        self.lines.push((Level::Info, msg));
    }
    fn warn(&mut self, msg: String) {
        self.lines.push((Level::Warn, msg));
    }
    fn confirm(&mut self, question: &str) -> Result<bool> {
        self.asked.push(question.to_string());
        Ok(self.answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_keeps_order_and_answers() {
        let mut c = Collect::answering(true);
        c.info("a".into());
        c.warn("warning: b".into());
        assert!(c.confirm("sure?").unwrap());
        c.info("c".into());
        assert_eq!(
            c.lines,
            [
                (Level::Info, "a".to_string()),
                (Level::Warn, "warning: b".to_string()),
                (Level::Info, "c".to_string())
            ]
        );
        assert_eq!(c.asked, ["sure?"]);
        assert!(!Collect::default().confirm("x").unwrap(), "defaults to no");
    }
}
