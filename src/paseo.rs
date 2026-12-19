//! Paseo integration: one Paseo provider entry per saved account, so the account can be picked
//! in Paseo's launcher. Each entry extends the matching built-in provider and points its home
//! (`CLAUDE_CONFIG_DIR` / `CODEX_HOME` / `PI_CODING_AGENT_DIR`) at the account's profile home.
//!
//! agentctl only touches the `agents.providers.agentctl-*` entries it created (tracked in
//! `state.json`) and leaves everything else in Paseo's config.json untouched.

use crate::fsutil::{read_json, write_json};
use crate::store::{Account, Store};
use crate::tools::{Homes, Tool};
use crate::ui::Sink;
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn home() -> Result<PathBuf> {
    match crate::paths::env_os("PASEO_HOME") {
        Some(p) => Ok(PathBuf::from(p)),
        None => Ok(crate::paths::home()?.join(".paseo")),
    }
}

fn config_path() -> Result<PathBuf> {
    Ok(home()?.join("config.json"))
}

pub fn detected() -> bool {
    config_path().is_ok_and(|p| p.is_file())
}

pub fn provider_id(a: &Account) -> String {
    format!("agentctl-{}-{}", a.tool, a.id)
}

fn tool_label(t: Tool) -> &'static str {
    match t {
        Tool::Claude => "Claude",
        Tool::Codex => "Codex",
        Tool::Pi => "pi",
    }
}

pub fn entry(a: &Account, profile: &std::path::Path) -> Value {
    let mut label = format!("{} · {}", tool_label(a.tool), a.name);
    if let Some(p) = &a.provider {
        label.push_str(&format!(" ({p})"));
    }
    let who = a.meta.email.as_deref().unwrap_or("saved account");
    let mut env = Map::new();
    env.insert(
        a.tool.home_env().into(),
        Value::String(profile.to_string_lossy().into_owned()),
    );
    json!({
        "extends": a.tool.name(),
        "label": label,
        "description": format!("{who} · managed by agentctl (account #{})", a.id),
        "env": env,
    })
}

pub struct Report {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub reload: Reload,
}

pub enum Reload {
    Done,
    Unchanged,
    Failed(String),
}

fn load_config() -> Result<(PathBuf, Value)> {
    let path = config_path()?;
    let v = read_json(&path)?
        .with_context(|| format!("Paseo config not found at {}", path.display()))?;
    if !v.is_object() {
        bail!("{} is not a JSON object", path.display());
    }
    Ok((path, v))
}

fn providers_mut(cfg: &mut Value) -> Result<&mut Map<String, Value>> {
    let root = cfg.as_object_mut().expect("checked object");
    let agents = root
        .entry("agents")
        .or_insert_with(|| Value::Object(Map::new()));
    let agents = agents
        .as_object_mut()
        .context("Paseo config: `agents` is not an object")?;
    agents
        .entry("providers")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .context("Paseo config: `agents.providers` is not an object")
}

/// Write one provider entry per saved account (creating/refreshing profile homes) and remove
/// entries of accounts that no longer exist.
pub fn sync(store: &mut Store, native: &Homes, sink: &mut dyn Sink) -> Result<Report> {
    let (path, mut cfg) = load_config()?;
    // Pull refreshes of the active logins into the store first, so profiles get current tokens.
    for tool in crate::tools::ALL_TOOLS {
        for slot in crate::tools::live_slots(native, tool)? {
            crate::ops::inspect_live(store, native, &slot, true, Some(&mut *sink))?;
        }
    }
    let accounts: Vec<Account> = store.state.accounts.clone();
    let mut wanted = Map::new();
    for a in &accounts {
        crate::profile::prepare(store, native, a, sink)?;
        wanted.insert(provider_id(a), entry(a, &store.profile_dir(a.id)));
    }

    let providers = providers_mut(&mut cfg)?;
    let (mut added, mut updated, mut removed) = (0, 0, 0);
    let stale: Vec<String> = store
        .state
        .paseo_managed
        .iter()
        .filter(|id| !wanted.contains_key(*id))
        .cloned()
        .collect();
    for id in &stale {
        if providers.remove(id).is_some() {
            removed += 1;
        }
    }
    for (id, e) in &wanted {
        match providers.get(id) {
            None => {
                providers.insert(id.clone(), e.clone());
                added += 1;
            }
            Some(old) if old != e => {
                // Keep fields the user added in Paseo (models, options, order…); own the rest.
                let mut merged = old.clone();
                for (k, v) in e.as_object().expect("entry is an object") {
                    merged[k] = v.clone();
                }
                if &merged != old {
                    providers.insert(id.clone(), merged);
                    updated += 1;
                }
            }
            Some(_) => {}
        }
    }
    store.state.paseo_managed = wanted.keys().cloned().collect();
    let changed = added + updated + removed > 0;
    if changed {
        write_config(store, &path, &cfg)?;
    }
    Ok(Report {
        added,
        updated,
        removed,
        reload: if changed { reload() } else { Reload::Unchanged },
    })
}

fn write_config(store: &mut Store, path: &std::path::Path, cfg: &Value) -> Result<()> {
    if let Some(raw) = crate::fsutil::read_bytes(path)? {
        store.backup_once_in("paseo", &path.display().to_string(), &raw)?;
    }
    write_json(path, cfg, false)
}

/// `agentctl paseo sync`: (re)create one provider per saved account and turn automatic sync back
/// on.
pub fn sync_cmd(sink: &mut dyn Sink) -> Result<()> {
    let mut store = Store::open()?;
    if !detected() {
        bail!(
            "Paseo not found ({} does not exist; set PASEO_HOME if it lives elsewhere)",
            home()?.join("config.json").display()
        );
    }
    store.state.paseo_auto = None;
    let r = sync(&mut store, &Homes::native()?, sink)?;
    store.save()?;
    sink.info(describe(&r));
    Ok(())
}

/// `agentctl paseo off`: remove agentctl's providers and stop syncing automatically.
pub fn off_cmd(sink: &mut dyn Sink) -> Result<()> {
    let mut store = Store::open()?;
    let n = off(&mut store)?;
    store.save()?;
    sink.info(format!(
        "Removed {n} agentctl provider(s) from Paseo; automatic sync is off."
    ));
    Ok(())
}

/// Remove every entry agentctl created and stop syncing automatically.
pub fn off(store: &mut Store) -> Result<usize> {
    store.state.paseo_auto = Some(false);
    if !detected() || store.state.paseo_managed.is_empty() {
        store.state.paseo_managed.clear();
        return Ok(0);
    }
    let (path, mut cfg) = load_config()?;
    let providers = providers_mut(&mut cfg)?;
    let mut removed = 0;
    for id in std::mem::take(&mut store.state.paseo_managed) {
        if providers.remove(&id).is_some() {
            removed += 1;
        }
    }
    if removed > 0 {
        write_config(store, &path, &cfg)?;
        reload();
    }
    Ok(removed)
}

fn auto_enabled(store: &Store) -> bool {
    store.state.paseo_auto != Some(false)
        && crate::paths::env_os("AGENTCTL_PASEO").is_none_or(|v| v != "0")
        && detected()
}

pub fn describe(r: &Report) -> String {
    let mut parts = vec![];
    if r.added > 0 {
        parts.push(format!("{} added", r.added));
    }
    if r.updated > 0 {
        parts.push(format!("{} updated", r.updated));
    }
    if r.removed > 0 {
        parts.push(format!("{} removed", r.removed));
    }
    if parts.is_empty() {
        return "Paseo providers already up to date".into();
    }
    let reload = match &r.reload {
        Reload::Done => " (Paseo reloaded)".to_string(),
        Reload::Unchanged => String::new(),
        Reload::Failed(why) => {
            format!(" — {why}; restart Paseo or run `paseo daemon reload` to see the change")
        }
    };
    format!("Paseo providers: {}{reload}", parts.join(", "))
}

/// Keep Paseo in step after an account change, when Paseo is installed. Never fails the caller.
pub fn auto(store: &mut Store, native: &Homes, sink: &mut dyn Sink) {
    if !auto_enabled(store) {
        return;
    }
    match sync(store, native, sink) {
        Ok(r) if r.added + r.updated + r.removed > 0 => sink.info(describe(&r)),
        Ok(_) => {}
        Err(e) => sink.warn(format!(
            "warning: could not update Paseo providers: {e:#} (run `agentctl paseo sync`)"
        )),
    }
}

/// The `paseo` CLI: `AGENTCTL_PASEO_BIN`, PATH, or the copy bundled with the desktop app.
fn paseo_bin() -> Option<PathBuf> {
    if let Some(p) = crate::paths::env_os("AGENTCTL_PASEO_BIN") {
        return Some(PathBuf::from(p));
    }
    let exe = if cfg!(windows) { "paseo.cmd" } else { "paseo" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        for name in [exe, "paseo.exe", "paseo"] {
            let c = dir.join(name);
            if c.is_file() {
                return Some(c);
            }
        }
    }
    let mut bundled: Vec<PathBuf> = vec![PathBuf::from(
        "/Applications/Paseo.app/Contents/Resources/bin/paseo",
    )];
    // A running Linux AppImage is mounted at /tmp/.mount_Paseo*/.
    if let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(".mount_Paseo") {
                bundled.push(e.path().join("resources/bin/paseo"));
            }
        }
    }
    if let Some(local) = dirs::data_local_dir() {
        bundled.push(local.join("Programs/Paseo/resources/bin/paseo.cmd"));
    }
    bundled.into_iter().find(|p| p.is_file())
}

fn reload() -> Reload {
    let Some(bin) = paseo_bin() else {
        return Reload::Failed("paseo CLI not found".into());
    };
    let mut cmd = if bin.extension().is_some_and(|e| e == "cmd") {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(&bin);
        c
    } else {
        Command::new(&bin)
    };
    let child = cmd
        .args(["daemon", "reload"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return Reload::Failed("could not run the paseo CLI".into());
    };
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Reload::Done,
            Ok(Some(_)) => return Reload::Failed("Paseo is not running".into()),
            Ok(None) if start.elapsed() > Duration::from_secs(15) => {
                let _ = child.kill();
                return Reload::Failed("`paseo daemon reload` timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return Reload::Failed("could not run the paseo CLI".into()),
        }
    }
}

/// What `agentctl paseo status` reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaseoInfo {
    pub config: PathBuf,
    /// Paseo's config.json exists.
    pub detected: bool,
    /// Automatic sync after login/save/rename/remove (off after `agentctl paseo off`).
    pub auto: bool,
    /// `AGENTCTL_PASEO=0` keeps agentctl away from Paseo whatever `auto` says.
    #[cfg_attr(not(feature = "tui"), allow(dead_code))]
    pub env_off: bool,
    /// Provider ids agentctl manages and their label in Paseo's config (`None`: missing there).
    pub providers: Vec<(String, Option<String>)>,
    /// Paseo's config could not be read.
    pub error: Option<String>,
}

pub fn info(store: &Store) -> Result<PaseoInfo> {
    Ok(info_at(store, config_path()?))
}

fn info_at(store: &Store, config: PathBuf) -> PaseoInfo {
    let mut info = PaseoInfo {
        detected: config.is_file(),
        auto: store.state.paseo_auto != Some(false),
        env_off: crate::paths::env_os("AGENTCTL_PASEO").is_some_and(|v| v == "0"),
        providers: vec![],
        error: None,
        config,
    };
    if !info.detected {
        return info;
    }
    let cfg = match read_json(&info.config) {
        Ok(Some(v)) if v.is_object() => v,
        Ok(Some(_)) => {
            info.error = Some(format!("{} is not a JSON object", info.config.display()));
            return info;
        }
        Ok(None) => {
            info.error = Some(format!(
                "Paseo config not found at {}",
                info.config.display()
            ));
            return info;
        }
        Err(e) => {
            info.error = Some(format!("{e:#}"));
            return info;
        }
    };
    let providers = cfg.pointer("/agents/providers").and_then(Value::as_object);
    info.providers = store
        .state
        .paseo_managed
        .iter()
        .map(|id| {
            let label = providers
                .and_then(|p| p.get(id))
                .and_then(|e| e.get("label"))
                .and_then(Value::as_str)
                .map(String::from);
            (id.clone(), label)
        })
        .collect();
    info
}

pub fn status(store: &Store) -> Result<()> {
    let info = info(store)?;
    let path = &info.config;
    if !info.detected {
        println!("Paseo not detected ({} not found).", path.display());
        return Ok(());
    }
    let auto = if info.auto {
        "on"
    } else {
        "off (run `agentctl paseo sync` to turn it back on)"
    };
    println!("Paseo config: {}", path.display());
    println!("Automatic sync after login/save/rename/remove: {auto}");
    if let Some(e) = info.error {
        bail!("{e}");
    }
    if info.providers.is_empty() {
        println!("No agentctl providers in Paseo yet (run `agentctl paseo sync`).");
    }
    for (id, label) in &info.providers {
        let label = label
            .as_deref()
            .unwrap_or("(missing — run `agentctl paseo sync`)");
        println!("  {id:<22} {label}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::Meta;
    use std::collections::BTreeMap;

    #[test]
    fn entry_shape() {
        let a = Account {
            id: 5,
            tool: Tool::Pi,
            provider: Some("anthropic".into()),
            name: "airez".into(),
            meta: Meta {
                email: Some("a@b.c".into()),
                ..Meta::default()
            },
            fingerprint: String::new(),
            created: 0,
            updated: 0,
            sync: BTreeMap::new(),
        };
        assert_eq!(provider_id(&a), "agentctl-pi-5");
        let e = entry(&a, std::path::Path::new("/s/profiles/5"));
        assert_eq!(e["extends"], "pi");
        assert_eq!(e["label"], "pi · airez (anthropic)");
        assert_eq!(e["env"]["PI_CODING_AGENT_DIR"], "/s/profiles/5");
        let re = regex_like(&provider_id(&a));
        assert!(re);
    }

    #[test]
    fn info_reports_detection_auto_and_providers() {
        let d = tempfile::tempdir().unwrap();
        let mut store = Store::open_at(d.path().join("store")).unwrap();
        let cfg = d.path().join("paseo/config.json");

        let i = info_at(&store, cfg.clone());
        assert!(!i.detected && i.auto && i.providers.is_empty() && i.error.is_none());

        std::fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        std::fs::write(
            &cfg,
            json!({"agents": {"providers": {
                "agentctl-codex-1": {"label": "Codex · work"},
                "claude": {"label": "not ours"},
            }}})
            .to_string(),
        )
        .unwrap();
        store.state.paseo_managed = vec!["agentctl-codex-1".into(), "agentctl-pi-2".into()];
        store.state.paseo_auto = Some(false);
        let i = info_at(&store, cfg.clone());
        assert!(i.detected && !i.auto);
        assert_eq!(
            i.providers,
            [
                (
                    "agentctl-codex-1".to_string(),
                    Some("Codex · work".to_string())
                ),
                ("agentctl-pi-2".to_string(), None),
            ],
            "only agentctl's entries, missing ones flagged"
        );

        std::fs::write(&cfg, "[1]").unwrap();
        let i = info_at(&store, cfg.clone());
        assert_eq!(
            i.error,
            Some(format!("{} is not a JSON object", cfg.display()))
        );
        assert!(i.providers.is_empty());
    }

    /// Paseo requires provider ids matching ^[a-z][a-z0-9-]*$.
    fn regex_like(id: &str) -> bool {
        id.starts_with(|c: char| c.is_ascii_lowercase())
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    }
}
