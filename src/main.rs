mod anthropic;
mod exec;
mod fsutil;
mod jwt;
mod keychain;
mod login;
mod ops;
mod paseo;
mod paths;
mod profile;
mod render;
mod store;
mod tools;
#[cfg(feature = "tui")]
mod tui;
mod ui;
mod update;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::ffi::OsString;
use tools::Tool;

/// Store several logins for Claude Code, Codex and pi, and switch between them.
#[derive(Parser)]
#[command(name = "agentctl", version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Manage Claude Code logins
    Claude {
        #[command(subcommand)]
        cmd: ToolCmd,
    },
    /// Manage Codex CLI logins
    Codex {
        #[command(subcommand)]
        cmd: ToolCmd,
    },
    /// Manage pi logins (one account = one provider entry, e.g. anthropic or openai-codex)
    Pi {
        #[command(subcommand)]
        cmd: ToolCmd,
    },
    /// Show the active login of every tool
    Status {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// List saved accounts of every tool
    #[command(visible_alias = "ls")]
    List {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Show saved accounts as providers in Paseo's agent launcher
    Paseo {
        #[command(subcommand)]
        cmd: PaseoCmd,
    },
    /// Open the full-screen terminal UI
    #[cfg(feature = "tui")]
    Tui,
    /// Update agentctl to the latest GitHub release
    Update {
        /// Only report whether an update is available
        #[arg(long)]
        check: bool,
        /// Reinstall even if already up to date
        #[arg(long)]
        force: bool,
    },
    /// Test harness used by the integration tests
    #[command(name = "__probe", hide = true)]
    Probe {
        tool: String,
        #[arg(long)]
        provider: Option<String>,
        /// Append this suffix to the refresh token (simulates a token refresh)
        #[arg(long, allow_hyphen_values = true)]
        rotate: Option<String>,
        /// Also rotate this other pi provider entry
        #[arg(long)]
        rotate_other: Option<String>,
        #[arg(long, default_value_t = 0)]
        exit: i32,
    },
}

#[derive(Subcommand)]
enum PaseoCmd {
    /// Add/refresh one Paseo provider per saved account (also re-enables automatic sync)
    Sync,
    /// Show the agentctl providers in Paseo and whether automatic sync is on
    Status,
    /// Remove all agentctl providers from Paseo and stop syncing automatically
    Off,
}

#[derive(Subcommand)]
enum ToolCmd {
    /// Sign in to another account with the tool's own login and save it (current login unchanged)
    Login {
        /// Name to save the new account under
        name: String,
        /// pi provider to sign in to, e.g. anthropic or openai-codex (required for pi)
        #[arg(long, short)]
        provider: Option<String>,
        /// No browser on this machine: use a device code / copy-paste sign-in
        #[arg(long, visible_alias = "no-browser")]
        headless: bool,
        /// Make the new account the active login afterwards
        #[arg(long, short)]
        switch: bool,
        /// Replace an existing account with the same name even if it is a different account
        #[arg(long)]
        force: bool,
        /// Extra arguments for the tool's login command (after --), e.g. -- --sso
        #[arg(last = true)]
        args: Vec<OsString>,
    },
    /// Save the currently logged-in account under a name
    Save {
        name: String,
        /// pi provider entry to save (needed when pi is logged in to several)
        #[arg(long, short)]
        provider: Option<String>,
        /// Overwrite an existing account with the same name
        #[arg(long)]
        force: bool,
    },
    /// List saved accounts (● marks the active one)
    #[command(visible_alias = "ls")]
    List {
        /// pi only: show one provider
        #[arg(long, short)]
        provider: Option<String>,
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Make a saved account the active login
    #[command(visible_alias = "use")]
    Switch {
        /// Account id or name
        target: String,
        #[arg(long, short)]
        provider: Option<String>,
    },
    /// Show the active login
    Status {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Delete a saved account (the live login is not changed)
    #[command(visible_alias = "rm")]
    Remove {
        target: String,
        /// Do not ask for confirmation
        #[arg(long, short)]
        yes: bool,
    },
    /// Rename a saved account
    #[command(visible_alias = "mv")]
    Rename { from: String, to: String },
    /// Run the tool once under a saved account without changing the active login
    Exec {
        /// Account id or name
        target: String,
        #[arg(long, short)]
        provider: Option<String>,
        /// Arguments passed to the tool (use -- before flags)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<OsString>,
    },
}

fn run_tool(tool: Tool, cmd: ToolCmd) -> Result<i32> {
    match cmd {
        ToolCmd::Login {
            name,
            provider,
            headless,
            switch,
            force,
            args,
        } => {
            return login::login(
                tool,
                &name,
                login::LoginOpts {
                    provider,
                    force,
                    headless,
                    switch,
                    args,
                },
                &mut ui::Cli,
            );
        }
        ToolCmd::Save {
            name,
            provider,
            force,
        } => ops::save(tool, &name, provider, force, &mut ui::Cli)?,
        ToolCmd::List { provider, json } => ops::list(Some(tool), provider, json)?,
        ToolCmd::Switch { target, provider } => ops::switch(tool, &target, provider, &mut ui::Cli)?,
        ToolCmd::Status { json } => ops::status(Some(tool), json)?,
        ToolCmd::Remove { target, yes } => ops::remove(tool, &target, yes, &mut ui::Cli)?,
        ToolCmd::Rename { from, to } => ops::rename(tool, &from, &to, &mut ui::Cli)?,
        ToolCmd::Exec {
            target,
            provider,
            args,
        } => return exec::exec(tool, &target, provider, args, &mut ui::Cli),
    }
    Ok(0)
}

fn run_paseo(cmd: PaseoCmd) -> Result<()> {
    match cmd {
        PaseoCmd::Sync => paseo::sync_cmd(&mut ui::Cli),
        PaseoCmd::Status => paseo::status(&store::Store::open()?),
        PaseoCmd::Off => paseo::off_cmd(&mut ui::Cli),
    }
}

fn probe(
    tool: &str,
    provider: Option<String>,
    rotate: Option<String>,
    other: Option<String>,
) -> Result<()> {
    let tool = match tool {
        "claude" => Tool::Claude,
        "codex" => Tool::Codex,
        "pi" => Tool::Pi,
        t => anyhow::bail!("unknown tool {t}"),
    };
    let homes = tools::Homes::native()?;
    println!("home={}", homes.home_of(tool).display());
    let slot = tools::Slot::new(tool, provider);
    let live = tools::read_live(&homes, &slot)?;
    println!(
        "credential={}",
        live.as_ref()
            .map(tools::fingerprint)
            .unwrap_or_else(|| "none".into())
    );
    if let (Some(suffix), Some(v)) = (rotate, live) {
        let rotated = tools::rotate_refresh(tool, &v, &suffix);
        tools::write_live(&homes, &slot, &rotated, &mut tools::no_backup)?;
        if let Some(p) = other {
            let os = tools::Slot::new(tool, Some(p));
            if let Some(ov) = tools::read_live(&homes, &os)? {
                tools::write_live(
                    &homes,
                    &os,
                    &tools::rotate_refresh(tool, &ov, &suffix),
                    &mut tools::no_backup,
                )?;
            }
        }
    }
    Ok(())
}

fn main() {
    let argv: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    if let (Some("daemon"), Some(out)) = (
        argv.first().map(String::as_str),
        std::env::var_os("AGENTCTL_FAKE_PASEO_OUT"),
    ) {
        // Stand-in for `paseo daemon reload` in tests.
        let _ = std::fs::write(out, argv.join(" "));
        std::process::exit(0);
    }
    if let Some(code) = login::fake_harness(&argv) {
        std::process::exit(code);
    }
    let cli = Cli::parse();
    let result = match cli.cmd {
        Cmd::Claude { cmd } => run_tool(Tool::Claude, cmd),
        Cmd::Codex { cmd } => run_tool(Tool::Codex, cmd),
        Cmd::Pi { cmd } => run_tool(Tool::Pi, cmd),
        Cmd::Status { json } => ops::status(None, json).map(|_| 0),
        Cmd::List { json } => ops::list(None, None, json).map(|_| 0),
        Cmd::Paseo { cmd } => run_paseo(cmd).map(|_| 0),
        #[cfg(feature = "tui")]
        Cmd::Tui => tui::run(),
        Cmd::Update { check, force } => update::update(check, force, &mut ui::Cli).map(|_| 0),
        Cmd::Probe {
            tool,
            provider,
            rotate,
            rotate_other,
            exit,
        } => probe(&tool, provider, rotate, rotate_other).map(|_| exit),
    };
    match result {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("agentctl: error: {e:#}");
            std::process::exit(1);
        }
    }
}

/// Every command and option of the CLI has a way to do it in the TUI. A new subcommand or flag
/// fails this test until the TUI covers it (or it is listed here as deliberately left out).
#[cfg(all(test, feature = "tui"))]
mod tui_parity {
    use super::Cli;
    use crate::tui::app::BINDINGS;
    use clap::CommandFactory;

    /// Commands the TUI does not need to offer, and why.
    const NOT_IN_TUI: &[(&str, &str)] = &[("tui", "it is the TUI")];

    /// How the TUI covers each option of each command (`<tool>` = claude, codex and pi).
    const OPTIONS: &[(&str, &str, &str)] = &[
        ("status", "json", "machine output for scripts; out of scope"),
        ("list", "json", "machine output for scripts; out of scope"),
        ("update", "check", "u checks first and only installs on i"),
        (
            "update",
            "force",
            "u then i on an up-to-date release reinstalls",
        ),
        ("<tool> login", "name", "n: Name field"),
        ("<tool> login", "provider", "n: Provider field"),
        ("<tool> login", "headless", "n: no-browser toggle"),
        ("<tool> login", "switch", "n: make-active toggle"),
        ("<tool> login", "force", "n: Replace toggle"),
        ("<tool> login", "args", "n: Extra args field"),
        ("<tool> save", "name", "a: name prompt"),
        (
            "<tool> save",
            "provider",
            "a: the selected row's pi provider",
        ),
        (
            "<tool> save",
            "force",
            "a: confirm replacing an existing name",
        ),
        ("<tool> list", "provider", "f: pi provider filter"),
        (
            "<tool> list",
            "json",
            "machine output for scripts; out of scope",
        ),
        ("<tool> switch", "target", "⏎ on the selected account"),
        (
            "<tool> switch",
            "provider",
            "the selected account's provider",
        ),
        (
            "<tool> status",
            "json",
            "machine output for scripts; out of scope",
        ),
        ("<tool> remove", "target", "d on the selected account"),
        ("<tool> remove", "yes", "d asks in the TUI first"),
        ("<tool> rename", "from", "e on the selected account"),
        ("<tool> rename", "to", "e: name prompt"),
        ("<tool> exec", "target", "x on the selected account"),
        ("<tool> exec", "provider", "the selected account's provider"),
        ("<tool> exec", "args", "x: arguments prompt"),
    ];

    /// Visible leaf commands as `path` + option ids; claude/codex/pi folded into `<tool>`.
    fn leaves(cmd: &clap::Command, prefix: &str, out: &mut Vec<(String, Vec<String>)>) {
        for sub in cmd.get_subcommands().filter(|s| !s.is_hide_set()) {
            let name = match sub.get_name() {
                "claude" | "codex" | "pi" => "<tool>",
                "help" => continue,
                n => n,
            };
            let path = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix} {name}")
            };
            if sub.has_subcommands() {
                leaves(sub, &path, out);
            } else if !out.iter().any(|(p, _)| *p == path) {
                let args = sub
                    .get_arguments()
                    .filter(|a| !a.is_hide_set())
                    .map(|a| a.get_id().to_string())
                    .filter(|id| id != "help" && id != "version")
                    .collect();
                out.push((path, args));
            }
        }
    }

    fn cli() -> Vec<(String, Vec<String>)> {
        let mut out = vec![];
        leaves(&Cli::command(), "", &mut out);
        out
    }

    #[test]
    fn every_command_has_a_tui_key() {
        let commands = cli();
        assert!(commands.len() >= 14, "{commands:?}");
        for (path, _) in &commands {
            if NOT_IN_TUI.iter().any(|(p, _)| p == path) {
                continue;
            }
            assert!(
                BINDINGS.iter().any(|b| b.covers.contains(&path.as_str())),
                "`agentctl {path}` has no key in the TUI (tui::app::BINDINGS)"
            );
        }
        // and the keymap only claims commands that exist
        for b in BINDINGS {
            for c in b.covers {
                assert!(
                    commands.iter().any(|(p, _)| p == c),
                    "key {} covers unknown command {c}",
                    b.keys
                );
            }
        }
    }

    #[test]
    fn every_option_is_covered_or_excused() {
        let commands = cli();
        for (path, args) in &commands {
            if NOT_IN_TUI.iter().any(|(p, _)| p == path) {
                continue;
            }
            for a in args {
                assert!(
                    OPTIONS.iter().any(|(p, id, _)| p == path && id == a),
                    "`agentctl {path}` option `{a}` is not covered by the TUI (add it to OPTIONS)"
                );
            }
        }
        for (p, id, _) in OPTIONS {
            assert!(
                commands
                    .iter()
                    .any(|(path, args)| path == p && args.iter().any(|a| a == id)),
                "OPTIONS lists `{p}` `{id}`, which the CLI does not have"
            );
        }
    }
}
