//! Location of agentctl's own store and of each harness's native files.
//! Every location honors an environment override so tests (and unusual setups) can relocate it.

use anyhow::{Context, Result};
use std::ffi::OsString;
use std::path::PathBuf;

pub fn home() -> Result<PathBuf> {
    dirs::home_dir().context("cannot determine the home directory")
}

fn expand_tilde(p: PathBuf) -> PathBuf {
    if let Ok(rest) = p.strip_prefix("~")
        && let Some(h) = dirs::home_dir()
    {
        return h.join(rest);
    }
    p
}

pub fn env_os(var: &str) -> Option<OsString> {
    std::env::var_os(var).filter(|v| !v.is_empty())
}

fn env_path(var: &str) -> Option<PathBuf> {
    env_os(var).map(|v| expand_tilde(PathBuf::from(v)))
}

/// `$AGENTCTL_HOME`, else `~/.config/agentctl` (Unix, incl. macOS) or `%APPDATA%\agentctl`.
pub fn store_root() -> Result<PathBuf> {
    if let Some(p) = env_path("AGENTCTL_HOME") {
        return Ok(p);
    }
    #[cfg(windows)]
    {
        Ok(dirs::config_dir()
            .context("cannot determine the config directory")?
            .join("agentctl"))
    }
    #[cfg(not(windows))]
    {
        let base = match env_path("XDG_CONFIG_HOME") {
            Some(p) => p,
            None => home()?.join(".config"),
        };
        Ok(base.join("agentctl"))
    }
}

/// Raw `CLAUDE_CONFIG_DIR` as Claude Code sees it (its macOS Keychain service name hashes this
/// exact string).
pub fn claude_config_dir_override() -> Option<OsString> {
    env_os("CLAUDE_CONFIG_DIR")
}

pub fn claude_config_dir() -> Result<PathBuf> {
    match env_path("CLAUDE_CONFIG_DIR") {
        Some(p) => Ok(p),
        None => Ok(home()?.join(".claude")),
    }
}

/// Claude Code's global config (`oauthAccount` lives here). With `CLAUDE_CONFIG_DIR` set it is
/// `$CLAUDE_CONFIG_DIR/.claude.json`, otherwise `~/.claude.json`.
pub fn claude_global_json() -> Result<PathBuf> {
    match env_path("CLAUDE_CONFIG_DIR") {
        Some(p) => Ok(p.join(".claude.json")),
        None => Ok(home()?.join(".claude.json")),
    }
}

pub fn codex_home() -> Result<PathBuf> {
    match env_path("CODEX_HOME") {
        Some(p) => Ok(p),
        None => Ok(home()?.join(".codex")),
    }
}

pub fn pi_agent_dir() -> Result<PathBuf> {
    match env_path("PI_CODING_AGENT_DIR") {
        Some(p) => Ok(p),
        None => Ok(home()?.join(".pi").join("agent")),
    }
}

pub fn offline() -> bool {
    env_os("AGENTCTL_OFFLINE").is_some_and(|v| v != "0")
}
