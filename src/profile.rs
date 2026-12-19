//! Per-account profile homes (`<store>/profiles/<id>`).
//!
//! A profile home is a complete harness home for one saved account: its own credential plus the
//! user's shared configuration linked in from the default home. `exec` runs the tool in it, and
//! Paseo provider entries written by `agentctl paseo sync` point at it, so a tool may refresh
//! tokens there at any time while agentctl is not running.
//!
//! `reconcile` keeps the profile and the store in agreement with a three-way merge: each account
//! remembers the fingerprint both sides had at the last sync (`Account::sync`), so whichever side
//! changed since then wins. When both changed (the same account was refreshed in two places),
//! the credential that expires later wins.

use crate::exec::link_shared;
use crate::fsutil::{self, read_json, write_json};
use crate::store::{Account, Store};
use crate::tools::{self, Homes, Slot, Tool, fingerprint, freshness, no_backup};
use crate::ui::Sink;
use anyhow::{Context, Result};
use serde_json::{Map, Value};

const SELF_KEY: &str = "self";

#[derive(Debug, PartialEq, Eq)]
enum Pick {
    Same,
    /// Copy the profile copy over the other side.
    Profile,
    /// Copy the other side over the profile copy.
    Other,
}

/// Decide which copy is current. `base` is the fingerprint both sides had at the last sync.
fn pick(tool: Tool, base: Option<&str>, profile: &Value, other: &Value) -> Pick {
    let (pf, of) = (fingerprint(profile), fingerprint(other));
    if pf == of {
        return Pick::Same;
    }
    match base {
        Some(b) if b == pf => Pick::Other,
        Some(b) if b == of => Pick::Profile,
        _ => match (freshness(tool, profile), freshness(tool, other)) {
            (Some(p), Some(o)) if p > o => Pick::Profile,
            (Some(p), Some(o)) if o > p => Pick::Other,
            // No basis to prefer the profile: the store / default login is authoritative.
            _ => Pick::Other,
        },
    }
}

/// Create the profile home if needed and make its credentials current. Returns the profile homes.
pub fn prepare(
    store: &mut Store,
    native: &Homes,
    acct: &Account,
    sink: &mut dyn Sink,
) -> Result<Homes> {
    let dir = store.profile_dir(acct.id);
    fsutil::ensure_private_dir(&dir)?;
    let ph = native.with_home(acct.tool, &dir);
    link_shared(acct.tool, native.home_of(acct.tool), &dir, sink)?;
    if acct.tool == Tool::Claude && !ph.claude_json.exists() {
        // Start from the user's global config (projects, MCP servers, onboarding state); the
        // account's own oauthAccount is swapped in by write_live.
        let g = read_json(&native.claude_json)?.unwrap_or_else(|| Value::Object(Map::new()));
        write_json(&ph.claude_json, &g, true)?;
    }
    reconcile(store, native, &ph, acct.id, sink)?;
    Ok(ph)
}

/// Reconcile an existing profile home with the store (and, for pi, the other provider entries
/// with the default auth.json). No-op if the profile does not exist.
pub fn reconcile_existing(
    store: &mut Store,
    native: &Homes,
    id: u32,
    sink: &mut dyn Sink,
) -> Result<()> {
    let Some(acct) = store.get(id) else {
        return Ok(());
    };
    let dir = store.profile_dir(id);
    if !dir.exists() {
        return Ok(());
    }
    let ph = native.with_home(acct.tool, &dir);
    reconcile(store, native, &ph, id, sink)
}

fn reconcile(
    store: &mut Store,
    native: &Homes,
    ph: &Homes,
    id: u32,
    sink: &mut dyn Sink,
) -> Result<()> {
    let acct = store.get(id).context("account vanished")?.clone();
    let slot = acct.slot();
    let saved = store.read_secret(id)?;
    let base = acct.sync.get(SELF_KEY).cloned();

    match tools::read_live(ph, &slot)? {
        None => write_profile(ph, &slot, &saved)?,
        Some(current) => match pick(acct.tool, base.as_deref(), &current, &saved) {
            Pick::Same => {}
            Pick::Other => write_profile(ph, &slot, &saved)?,
            Pick::Profile => {
                let meta = tools::identify(&slot, &current, true);
                match (&meta.identity, &acct.meta.identity) {
                    (Some(now), Some(was)) if now != was => {
                        let kept = store.backup_always(
                            acct.tool,
                            &format!("profile-{id}-other-account"),
                            &fsutil::to_pretty(&current),
                        )?;
                        sink.warn(format!(
                            "warning: the profile of '{}' was logged into a different account ({}); \
                             restored '{}' (the other login was kept at {})",
                            acct.name,
                            meta.email.as_deref().unwrap_or("unknown"),
                            acct.name,
                            kept.display()
                        ));
                        write_profile(ph, &slot, &saved)?;
                    }
                    _ => {
                        store.update_secret(id, &current, &meta)?;
                        store.observe(&fingerprint(&current), &meta);
                        carry_to_default(store, native, &slot, id, &current)?;
                    }
                }
            }
        },
    }
    let now = tools::read_live(ph, &slot)?
        .map(|v| fingerprint(&v))
        .context("could not write the profile credential")?;
    set_sync(store, id, SELF_KEY, now);

    if acct.tool == Tool::Pi {
        reconcile_pi_others(store, native, ph, &acct)?;
    }
    Ok(())
}

/// The same account may also be the active default login. A refresh in the profile spends the
/// refresh token the default login holds, so give the default login the new tokens too.
fn carry_to_default(
    store: &mut Store,
    native: &Homes,
    slot: &Slot,
    id: u32,
    current: &Value,
) -> Result<()> {
    let Some(live) = crate::ops::inspect_live(store, native, slot, true, None)? else {
        return Ok(());
    };
    if live.account != Some(id) || live.fp == fingerprint(current) {
        return Ok(());
    }
    if freshness(slot.tool, &live.value) > freshness(slot.tool, current) {
        return Ok(());
    }
    let tool = slot.tool;
    tools::write_live(native, slot, current, &mut |loc, bytes| {
        store.backup_once(tool, loc, bytes)
    })?;
    store.state.last.insert(
        slot.key(),
        crate::store::LastWrite {
            id,
            fingerprint: fingerprint(current),
        },
    );
    Ok(())
}

fn write_profile(ph: &Homes, slot: &Slot, v: &Value) -> Result<()> {
    tools::write_live(ph, slot, v, &mut no_backup)
}

fn set_sync(store: &mut Store, id: u32, key: &str, fp: String) {
    if let Some(a) = store.get_mut(id) {
        a.sync.insert(key.to_string(), fp);
    }
}

/// A pi profile also holds copies of the user's other providers so every model keeps working.
/// Carry refreshes in either direction; entries only present in the profile are left alone.
fn reconcile_pi_others(
    store: &mut Store,
    native: &Homes,
    ph: &Homes,
    acct: &Account,
) -> Result<()> {
    let own = acct.provider.as_deref().unwrap_or("");
    let mut prof = tools::pi::read_doc(ph)?;
    let mut live = tools::pi::read_doc(native)?;
    let (mut prof_changed, mut live_changed) = (false, false);
    let mut syncs = vec![];

    for (k, lv) in live.clone() {
        if k == own || !lv.is_object() {
            continue;
        }
        let key = format!("pi:{k}");
        let base = acct.sync.get(&key).map(String::as_str);
        match prof.get(&k).cloned() {
            None => {
                prof.insert(k.clone(), lv.clone());
                prof_changed = true;
                syncs.push((key, fingerprint(&lv)));
            }
            Some(pv) => match pick(Tool::Pi, base, &pv, &lv) {
                Pick::Same => syncs.push((key, fingerprint(&lv))),
                Pick::Other => {
                    prof.insert(k.clone(), lv.clone());
                    prof_changed = true;
                    syncs.push((key, fingerprint(&lv)));
                }
                Pick::Profile => {
                    live.insert(k.clone(), pv.clone());
                    live_changed = true;
                    syncs.push((key, fingerprint(&pv)));
                }
            },
        }
    }
    if prof_changed {
        tools::pi::write_doc(ph, prof)?;
    }
    if live_changed {
        let path = tools::pi::auth_path(native);
        if let Some(raw) = fsutil::read_bytes(&path)? {
            store.backup_once(Tool::Pi, &path.display().to_string(), &raw)?;
        }
        tools::pi::write_doc(native, live)?;
    }
    for (k, fp) in syncs {
        set_sync(store, acct.id, &k, fp);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn three_way_pick() {
        let a = json!({"refresh": "a", "expires": 1});
        let b = json!({"refresh": "b", "expires": 2});
        assert_eq!(pick(Tool::Pi, None, &a, &a), Pick::Same);
        // only the other side changed since the last sync
        assert_eq!(pick(Tool::Pi, Some(&fingerprint(&a)), &a, &b), Pick::Other);
        // only the profile changed
        assert_eq!(
            pick(Tool::Pi, Some(&fingerprint(&b)), &a, &b),
            Pick::Profile
        );
        // both changed / unknown base: later expiry wins
        assert_eq!(pick(Tool::Pi, None, &b, &a), Pick::Profile);
        assert_eq!(pick(Tool::Pi, Some("zzz"), &a, &b), Pick::Other);
        // no expiry info: store wins
        assert_eq!(
            pick(Tool::Codex, None, &json!({"x": 1}), &json!({"x": 2})),
            Pick::Other
        );
    }
}
