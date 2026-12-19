//! `agentctl <tool> exec <account>`: run the native harness under a saved account without changing
//! the default login. Each account gets a persistent profile home (`<store>/profiles/<id>`) that
//! holds its credential; the user's settings/skills/agents/sessions are linked in from the
//! default home. Credentials refreshed during the session are written back afterwards.

use crate::fsutil::{self, LinkKind, exists_no_follow, link_entry};
use crate::ops::inspect_live;
use crate::store::Store;
use crate::tools::{Homes, Tool};
use crate::ui::Sink;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

const CLAUDE_SHARED: &[&str] = &[
    "settings.json",
    "settings.local.json",
    "CLAUDE.md",
    "keybindings.json",
    "skills",
    "agents",
    "commands",
    "hooks",
    "plugins",
    "output-styles",
    "themes",
    "statusline-command.sh",
    "projects",
    "history.jsonl",
    "todos",
    "plans",
    "file-history",
];

const CODEX_SHARED: &[&str] = &[
    "config.toml",
    "AGENTS.md",
    "AGENTS.override.md",
    "skills",
    "rules",
    "plugins",
    "prompts",
    "memories",
    "sessions",
    "archived_sessions",
    "history.jsonl",
    "session_index.jsonl",
];

/// pi's agent dir is configuration/packages; share all of it except credentials.
fn pi_shared(name: &str) -> bool {
    !(name == "auth.json" || name.ends_with(".lock") || name.starts_with(".agentctl"))
}

const COPIES_FILE: &str = ".agentctl-copies";

fn shared_names(tool: Tool, native: &Path) -> Vec<OsString> {
    match tool {
        Tool::Claude => CLAUDE_SHARED.iter().map(OsString::from).collect(),
        Tool::Codex => CODEX_SHARED.iter().map(OsString::from).collect(),
        Tool::Pi => std::fs::read_dir(native)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name())
                    .filter(|n| pi_shared(&n.to_string_lossy()))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// Link shared configuration from the default home into a profile home. Existing entries in the
/// profile are left alone (so a profile can override something), except files that had to be
/// copied (Windows without symlink rights), which are refreshed.
pub fn link_shared(tool: Tool, native: &Path, profile: &Path, sink: &mut dyn Sink) -> Result<()> {
    if native == profile {
        bail!("profile home equals the default home");
    }
    let copies_path = profile.join(COPIES_FILE);
    let mut copies: Vec<String> = std::fs::read_to_string(&copies_path)
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default();
    let before = copies.len();
    for name in shared_names(tool, native) {
        let src = native.join(&name);
        if !src.exists() {
            continue;
        }
        let dst = profile.join(&name);
        let key = name.to_string_lossy().to_string();
        if exists_no_follow(&dst) {
            if copies.contains(&key) && src.is_file() {
                let _ = std::fs::copy(&src, &dst);
            }
            continue;
        }
        match link_entry(&src, &dst) {
            Ok(LinkKind::Copy) => copies.push(key),
            Ok(_) => {}
            Err(e) => sink.warn(format!("warning: could not share {}: {e:#}", src.display())),
        }
    }
    if copies.len() != before {
        fsutil::write_atomic(&copies_path, copies.join("\n").as_bytes(), true)?;
    }
    Ok(())
}

/// Locate the harness executable (`AGENTCTL_<TOOL>_BIN` overrides PATH lookup).
pub fn command_for(tool: Tool) -> Result<Command> {
    if let Some(bin) = crate::paths::env_os(tool.bin_env()) {
        return Ok(wrap(PathBuf::from(bin)));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let candidate = dir.join(format!("{}{ext}", tool.name()));
            if is_executable(&candidate) {
                return Ok(wrap(candidate));
            }
        }
    }
    bail!(
        "`{}` was not found on PATH (set {} to its path)",
        tool.name(),
        tool.bin_env()
    )
}

fn is_executable(p: &Path) -> bool {
    let Ok(m) = std::fs::metadata(p) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

fn wrap(bin: PathBuf) -> Command {
    let ext = bin
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if cfg!(windows) && (ext == "cmd" || ext == "bat") {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(bin);
        c
    } else {
        Command::new(bin)
    }
}

pub fn run(mut cmd: Command, args: &[OsString]) -> Result<i32> {
    // The child shares our terminal; Ctrl-C goes to it. Ignore it here so we can write back.
    let _ = ctrlc::set_handler(|| {});
    let status = cmd
        .args(args)
        .status()
        .context("failed to start the harness")?;
    if let Some(code) = status.code() {
        return Ok(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return Ok(128 + sig);
        }
    }
    Ok(1)
}

pub fn exec(
    tool: Tool,
    target: &str,
    provider: Option<String>,
    args: Vec<OsString>,
    sink: &mut dyn Sink,
) -> Result<i32> {
    if tool != Tool::Pi && provider.is_some() {
        bail!("--provider only applies to pi");
    }
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    let acct = store.resolve(tool, target, provider.as_deref())?;
    let slot = acct.slot();
    let cmd = command_for(tool)?;

    // Keep the saved copy current and detect "this account is already the live login".
    let live = inspect_live(&mut store, &homes, &slot, true, Some(&mut *sink))?;
    if live.as_ref().is_some_and(|i| i.account == Some(acct.id)) {
        store.save()?;
        drop(store);
        sink.warn(format!(
            "agentctl: '{}' is already the active {slot} login; running {tool} normally",
            acct.name
        ));
        return run(cmd, &args);
    }

    let profile = store.profile_dir(acct.id);
    crate::profile::prepare(&mut store, &homes, &acct, sink)?;
    store.save()?;
    drop(store);

    let mut cmd = cmd;
    cmd.env(tool.home_env(), &profile);
    let code = run(cmd, &args)?;

    // Write back anything the session refreshed.
    let mut store = Store::open()?;
    if store.get(acct.id).is_none() {
        sink.warn(format!(
            "warning: account '{}' was removed during the session",
            acct.name
        ));
        return Ok(code);
    }
    crate::profile::reconcile_existing(&mut store, &homes, acct.id, sink)?;
    store.save()?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_only_existing_shared_entries() {
        let d = tempfile::tempdir().unwrap();
        let native = d.path().join("native");
        let profile = d.path().join("profile");
        std::fs::create_dir_all(native.join("skills")).unwrap();
        std::fs::write(native.join("settings.json"), "{}").unwrap();
        std::fs::write(native.join(".credentials.json"), "{}").unwrap();
        std::fs::create_dir_all(&profile).unwrap();
        link_shared(Tool::Claude, &native, &profile, &mut crate::ui::Cli).unwrap();
        assert!(profile.join("skills").exists());
        assert!(profile.join("settings.json").exists());
        assert!(!profile.join("agents").exists());
        assert!(!exists_no_follow(&profile.join(".credentials.json")));
        // idempotent
        link_shared(Tool::Claude, &native, &profile, &mut crate::ui::Cli).unwrap();
    }

    #[test]
    fn pi_shares_everything_but_auth() {
        assert!(pi_shared("settings.json"));
        assert!(pi_shared("extensions"));
        assert!(!pi_shared("auth.json"));
        assert!(!pi_shared("auth.json.lock"));
    }
}
