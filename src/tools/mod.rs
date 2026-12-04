//! Harness adapters. Each adapter reads/writes the "live" credential of one slot (the login the
//! native tool uses right now) and derives display metadata + a stable identity from it.

pub mod claude;
pub mod codex;
pub mod pi;

use crate::paths;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Claude,
    Codex,
    Pi,
}

pub const ALL_TOOLS: [Tool; 3] = [Tool::Claude, Tool::Codex, Tool::Pi];

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::Claude => "claude",
            Tool::Codex => "codex",
            Tool::Pi => "pi",
        }
    }
    /// Environment variable that relocates the tool's home (used by `exec`).
    pub fn home_env(self) -> &'static str {
        match self {
            Tool::Claude => "CLAUDE_CONFIG_DIR",
            Tool::Codex => "CODEX_HOME",
            Tool::Pi => "PI_CODING_AGENT_DIR",
        }
    }
    pub fn bin_env(self) -> &'static str {
        match self {
            Tool::Claude => "AGENTCTL_CLAUDE_BIN",
            Tool::Codex => "AGENTCTL_CODEX_BIN",
            Tool::Pi => "AGENTCTL_PI_BIN",
        }
    }
}

impl fmt::Display for Tool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One switchable credential slot. Claude and Codex have one; pi has one per provider entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub tool: Tool,
    pub provider: Option<String>,
}

impl Slot {
    pub fn new(tool: Tool, provider: Option<String>) -> Self {
        Slot { tool, provider }
    }
    pub fn key(&self) -> String {
        match &self.provider {
            Some(p) => format!("{}:{p}", self.tool),
            None => self.tool.name().to_string(),
        }
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.provider {
            Some(p) => write!(f, "{} ({p})", self.tool),
            None => write!(f, "{}", self.tool),
        }
    }
}

/// Display metadata plus the identity used to recognise the same account across token refreshes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
}

/// Where a tool's native files live. `native()` is what the bare CLI uses; `exec` builds one
/// pointing at a per-account profile home.
#[derive(Clone, Debug)]
pub struct Homes {
    pub claude_dir_override: Option<OsString>,
    pub claude_dir: PathBuf,
    pub claude_json: PathBuf,
    pub codex_home: PathBuf,
    pub pi_dir: PathBuf,
    /// Claude credentials live in the macOS Keychain (true on macOS unless
    /// `AGENTCTL_CLAUDE_STORE=file`).
    pub keychain: bool,
}

pub fn use_keychain() -> bool {
    cfg!(target_os = "macos") && std::env::var("AGENTCTL_CLAUDE_STORE").as_deref() != Ok("file")
}

impl Homes {
    pub fn native() -> Result<Homes> {
        Ok(Homes {
            claude_dir_override: paths::claude_config_dir_override(),
            claude_dir: paths::claude_config_dir()?,
            claude_json: paths::claude_global_json()?,
            codex_home: paths::codex_home()?,
            pi_dir: paths::pi_agent_dir()?,
            keychain: use_keychain(),
        })
    }

    /// Same as `self`, but with `tool`'s home moved to `dir`.
    pub fn with_home(&self, tool: Tool, dir: &Path) -> Homes {
        let mut h = self.clone();
        match tool {
            Tool::Claude => {
                h.claude_dir_override = Some(dir.as_os_str().to_owned());
                h.claude_dir = dir.to_path_buf();
                h.claude_json = dir.join(".claude.json");
            }
            Tool::Codex => h.codex_home = dir.to_path_buf(),
            Tool::Pi => h.pi_dir = dir.to_path_buf(),
        }
        h
    }

    pub fn home_of(&self, tool: Tool) -> &Path {
        match tool {
            Tool::Claude => &self.claude_dir,
            Tool::Codex => &self.codex_home,
            Tool::Pi => &self.pi_dir,
        }
    }

    /// Human description of where a slot's live credential is stored.
    pub fn describe(&self, tool: Tool) -> String {
        match tool {
            Tool::Claude if self.keychain => format!(
                "macOS Keychain '{}'",
                crate::keychain::service_name(self.claude_dir_override.as_deref())
            ),
            Tool::Claude => claude::creds_path(self).display().to_string(),
            Tool::Codex => codex::auth_path(self).display().to_string(),
            Tool::Pi => pi::auth_path(self).display().to_string(),
        }
    }
}

/// Called with (native location, previous contents) before a native credential is overwritten.
pub type BackupFn<'a> = &'a mut dyn FnMut(&str, &[u8]) -> Result<()>;

pub fn no_backup(_: &str, _: &[u8]) -> Result<()> {
    Ok(())
}

pub fn live_slots(h: &Homes, tool: Tool) -> Result<Vec<Slot>> {
    match tool {
        Tool::Pi => Ok(pi::providers(h)?
            .into_iter()
            .map(|p| Slot::new(Tool::Pi, Some(p)))
            .collect()),
        t => Ok(vec![Slot::new(t, None)]),
    }
}

pub fn read_live(h: &Homes, slot: &Slot) -> Result<Option<Value>> {
    match slot.tool {
        Tool::Claude => claude::read_live(h),
        Tool::Codex => codex::read_live(h),
        Tool::Pi => pi::read_live(h, provider(slot)),
    }
}

pub fn write_live(h: &Homes, slot: &Slot, v: &Value, backup: BackupFn) -> Result<()> {
    match slot.tool {
        Tool::Claude => claude::write_live(h, v, backup),
        Tool::Codex => codex::write_live(h, v, backup),
        Tool::Pi => pi::write_live(h, provider(slot), v, backup),
    }
}

/// Derive metadata. `net` allows a profile lookup for tokens without offline identity.
pub fn identify(slot: &Slot, v: &Value, net: bool) -> Meta {
    match slot.tool {
        Tool::Claude => claude::identify(v, net),
        Tool::Codex => codex::identify(v),
        Tool::Pi => pi::identify(provider(slot), v, net),
    }
}

fn provider(slot: &Slot) -> &str {
    slot.provider.as_deref().unwrap_or("")
}

pub fn fingerprint(v: &Value) -> String {
    let bytes = serde_json::to_vec(v).expect("JSON values always serialize");
    let d = Sha256::digest(&bytes);
    d.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

pub fn short_hash(s: &str) -> String {
    let d = Sha256::digest(s.as_bytes());
    d.iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// When a credential expires (ms since epoch); later means more recently refreshed.
pub fn freshness(tool: Tool, v: &Value) -> Option<i64> {
    let num = |p: &str| v.pointer(p).and_then(Value::as_i64);
    match tool {
        Tool::Claude => num("/claudeAiOauth/expiresAt"),
        Tool::Pi => num("/expires"),
        Tool::Codex => ["/tokens/access_token", "/tokens/id_token"]
            .iter()
            .find_map(|p| {
                let c = crate::jwt::claims(v.pointer(p)?.as_str()?)?;
                c.get("exp")?.as_i64().map(|s| s * 1000)
            }),
    }
}

/// Return a copy of `v` whose refresh token (wherever the tool keeps it) has `suffix` appended.
/// Used by the hidden test harness to simulate a tool rotating its token.
pub fn rotate_refresh(tool: Tool, v: &Value, suffix: &str) -> Value {
    let mut v = v.clone();
    let slot = match tool {
        Tool::Claude => v.pointer_mut("/claudeAiOauth/refreshToken"),
        Tool::Codex => v.pointer_mut("/tokens/refresh_token"),
        Tool::Pi => v.pointer_mut("/refresh"),
    };
    if let Some(Value::String(s)) = slot {
        s.push_str(suffix);
    }
    // A refresh also moves the expiry forward.
    let expiry = match tool {
        Tool::Claude => v.pointer_mut("/claudeAiOauth/expiresAt"),
        Tool::Pi => v.pointer_mut("/expires"),
        Tool::Codex => None,
    };
    if let Some(e) = expiry
        && let Some(n) = e.as_i64()
    {
        *e = Value::from(n + 1000);
    }
    v
}
