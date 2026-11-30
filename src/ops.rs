//! Account operations shared by every tool: save, list, switch, status, remove, rename.

use crate::fsutil::to_pretty;
use crate::store::{Account, LastWrite, Store, valid_name};
use crate::tools::{self, ALL_TOOLS, Homes, Meta, Slot, Tool, fingerprint};
use anyhow::{Result, bail};
use serde_json::Value;
use std::io::{BufRead, IsTerminal, Write};

/// The live credential of a slot and which saved account (if any) it belongs to.
pub struct LiveInfo {
    pub value: Value,
    pub fp: String,
    pub meta: Meta,
    /// Saved account this login verifiably belongs to.
    pub account: Option<u32>,
    /// Account agentctl last put in this slot, when the login changed in a way that cannot be
    /// verified offline (e.g. a refreshed opaque Anthropic token while offline).
    pub probable: Option<u32>,
}

pub fn confirm(question: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        return Ok(false);
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush()?;
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes" | "Yes"))
}

/// Inspect a slot's live credential. With `writeback`, a login that belongs to a saved account
/// but differs from the saved copy (the tool refreshed/rotated its token) is copied back into the
/// store so the saved account never holds a stale refresh token.
pub fn inspect_live(
    store: &mut Store,
    homes: &Homes,
    slot: &Slot,
    net: bool,
    writeback: bool,
) -> Result<Option<LiveInfo>> {
    let Some(value) = tools::read_live(homes, slot)? else {
        return Ok(None);
    };
    let fp = fingerprint(&value);

    if let Some(a) = store.in_slot(slot).find(|a| a.fingerprint == fp) {
        return Ok(Some(LiveInfo {
            meta: a.meta.clone(),
            account: Some(a.id),
            probable: None,
            value,
            fp,
        }));
    }

    let meta = match store.observed(&fp) {
        Some(m) => m,
        None => {
            let m = tools::identify(slot, &value, net);
            store.observe(&fp, &m);
            m
        }
    };

    if let Some(identity) = &meta.identity {
        let found = store
            .in_slot(slot)
            .find(|a| a.meta.identity.as_deref() == Some(identity))
            .map(|a| a.id);
        if let Some(id) = found {
            if writeback {
                store.update_secret(id, &value, &meta)?;
                store.state.last.insert(
                    slot.key(),
                    LastWrite {
                        id,
                        fingerprint: fp.clone(),
                    },
                );
            }
            return Ok(Some(LiveInfo {
                value,
                fp,
                meta,
                account: Some(id),
                probable: None,
            }));
        }
        return Ok(Some(LiveInfo {
            value,
            fp,
            meta,
            account: None,
            probable: None,
        }));
    }

    // Identity unknown: fall back to what agentctl last put into this slot.
    let last = store
        .state
        .last
        .get(&slot.key())
        .and_then(|l| store.get(l.id))
        .filter(|a| a.tool == slot.tool && a.provider == slot.provider)
        .cloned();
    let mut info = LiveInfo {
        value,
        fp,
        meta,
        account: None,
        probable: last.as_ref().map(|a| a.id),
    };
    if writeback && let Some(a) = last {
        let q = format!(
            "The {slot} login changed since agentctl set it to '{}' and its identity cannot be \
             verified (offline or expired token). Is it still '{}' (e.g. a token refresh)? \
             Saying yes updates the saved credential.",
            a.name, a.name
        );
        if confirm(&q)? {
            store.update_secret(a.id, &info.value, &info.meta)?;
            store.state.last.insert(
                slot.key(),
                LastWrite {
                    id: a.id,
                    fingerprint: info.fp.clone(),
                },
            );
            info.account = Some(a.id);
            info.probable = None;
        } else {
            eprintln!(
                "warning: could not verify the current {slot} login; saved account '{}' was not \
                 updated",
                a.name
            );
        }
    }
    Ok(Some(info))
}

fn no_login(homes: &Homes, tool: Tool) -> anyhow::Error {
    anyhow::anyhow!(
        "no {tool} login found ({}). Log in with `{tool}` first, then run `agentctl {tool} save <name>`",
        homes.describe(tool)
    )
}

fn check_provider(tool: Tool, provider: &Option<String>) -> Result<()> {
    if tool != Tool::Pi && provider.is_some() {
        bail!("--provider only applies to pi");
    }
    Ok(())
}

/// The slot `save` acts on. For pi, `--provider` or the only provider present.
fn save_slot(homes: &Homes, tool: Tool, provider: Option<String>) -> Result<Slot> {
    if tool != Tool::Pi {
        return Ok(Slot::new(tool, None));
    }
    let providers = tools::pi::providers(homes)?;
    match provider {
        Some(p) => {
            if !providers.contains(&p) {
                bail!(
                    "pi has no '{p}' login in {} (logged in: {})",
                    homes.describe(Tool::Pi),
                    if providers.is_empty() {
                        "none".into()
                    } else {
                        providers.join(", ")
                    }
                );
            }
            Ok(Slot::new(Tool::Pi, Some(p)))
        }
        None => match providers.len() {
            0 => Err(no_login(homes, Tool::Pi)),
            1 => Ok(Slot::new(Tool::Pi, providers.into_iter().next())),
            _ => bail!(
                "pi is logged in to several providers ({}); choose one with --provider <name>",
                providers.join(", ")
            ),
        },
    }
}

fn describe(meta: &Meta) -> String {
    let mut parts = vec![];
    if let Some(e) = &meta.email {
        parts.push(e.clone());
    }
    if let Some(p) = &meta.plan {
        parts.push(p.clone());
    }
    if parts.is_empty() {
        "unknown account".into()
    } else {
        parts.join(", ")
    }
}

fn label(a: &Account) -> String {
    format!("'{}' (id {}, {})", a.name, a.id, describe(&a.meta))
}

pub fn save(tool: Tool, name: &str, provider: Option<String>, force: bool) -> Result<()> {
    check_provider(tool, &provider)?;
    valid_name(name)?;
    let homes = Homes::native()?;
    let slot = save_slot(&homes, tool, provider)?;
    let mut store = Store::open()?;
    let info = inspect_live(&mut store, &homes, &slot, true, true)?
        .ok_or_else(|| no_login(&homes, tool))?;

    if let Some(id) = info.account {
        store.state.last.insert(
            slot.key(),
            LastWrite {
                id,
                fingerprint: info.fp.clone(),
            },
        );
        store.save()?;
        let a = store.get(id).expect("matched account exists");
        if a.name == name {
            println!("Updated saved {slot} account {}", label(a));
        } else {
            println!(
                "This {slot} login is already saved as {} — credential refreshed.\n\
                 Rename it with: agentctl {tool} rename {} {name}",
                label(a),
                a.name
            );
        }
        return Ok(());
    }

    let id = if let Some(existing) = store.by_name(tool, name).cloned() {
        if !force {
            bail!(
                "name '{name}' is already used by {tool} account {}; pass --force to overwrite it \
                 with the current login",
                label(&existing)
            );
        }
        store.update_secret(existing.id, &info.value, &info.meta)?;
        let a = store.get_mut(existing.id).expect("exists");
        a.meta = info.meta.clone();
        a.provider = slot.provider.clone();
        existing.id
    } else {
        store.add(&slot, name, info.meta.clone(), &info.value)?
    };
    store.state.last.insert(
        slot.key(),
        LastWrite {
            id,
            fingerprint: info.fp.clone(),
        },
    );
    store.save()?;
    let a = store.get(id).expect("just saved");
    println!("Saved {slot} account {}", label(a));
    if a.meta.identity.is_none() {
        eprintln!(
            "note: this login has no offline identity, so agentctl recognises it by its exact \
             token until verified online"
        );
    }
    Ok(())
}

struct SlotView {
    slot: Slot,
    info: Option<LiveInfo>,
}

fn live_views(
    store: &mut Store,
    homes: &Homes,
    tool: Tool,
    provider: Option<&str>,
) -> Result<Vec<SlotView>> {
    let mut out = vec![];
    for slot in tools::live_slots(homes, tool)? {
        if provider.is_some_and(|p| slot.provider.as_deref() != Some(p)) {
            continue;
        }
        let info = inspect_live(store, homes, &slot, true, false)?;
        out.push(SlotView { slot, info });
    }
    Ok(out)
}

fn print_table(rows: &[Vec<String>]) {
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..cols)
        .map(|c| {
            rows.iter()
                .map(|r| r.get(c).map_or(0, |s| s.chars().count()))
                .max()
                .unwrap_or(0)
        })
        .collect();
    for r in rows {
        let mut line = String::new();
        for (c, cell) in r.iter().enumerate() {
            if c + 1 == r.len() {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:<w$}  ", w = widths[c]));
            }
        }
        println!("{}", line.trim_end());
    }
}

fn list_tool(store: &mut Store, homes: &Homes, tool: Tool, provider: Option<&str>) -> Result<()> {
    let views = live_views(store, homes, tool, provider)?;
    let accounts: Vec<Account> = store
        .accounts(tool)
        .filter(|a| provider.is_none_or(|p| a.provider.as_deref() == Some(p)))
        .cloned()
        .collect();
    println!("{tool}:");
    if accounts.is_empty() {
        println!(
            "  (no saved accounts — log in with `{tool}`, then `agentctl {tool} save <name>`)"
        );
    } else {
        let pi = tool == Tool::Pi;
        let mut header = vec!["".to_string(), "ID".into(), "NAME".into()];
        if pi {
            header.push("PROVIDER".into());
        }
        header.extend(["EMAIL".into(), "PLAN".into(), "ORG".into()]);
        let mut rows = vec![header];
        for a in &accounts {
            let mark = if views
                .iter()
                .any(|v| v.info.as_ref().is_some_and(|i| i.account == Some(a.id)))
            {
                "*"
            } else if views
                .iter()
                .any(|v| v.info.as_ref().is_some_and(|i| i.probable == Some(a.id)))
            {
                "?"
            } else {
                ""
            };
            let mut row = vec![format!("  {mark}"), a.id.to_string(), a.name.clone()];
            if pi {
                row.push(a.provider.clone().unwrap_or_default());
            }
            let dash = |o: &Option<String>| o.clone().unwrap_or_else(|| "-".into());
            row.extend([dash(&a.meta.email), dash(&a.meta.plan), dash(&a.meta.org)]);
            rows.push(row);
        }
        print_table(&rows);
    }
    for v in &views {
        if let Some(i) = &v.info
            && i.account.is_none()
            && i.probable.is_none()
        {
            let flag = v
                .slot
                .provider
                .as_ref()
                .map(|p| format!(" --provider {p}"))
                .unwrap_or_default();
            println!(
                "  current {} login ({}) is not saved: agentctl {tool} save <name>{flag}",
                v.slot,
                describe(&i.meta)
            );
        }
    }
    Ok(())
}

pub fn list(tool: Option<Tool>, provider: Option<String>) -> Result<()> {
    if let Some(t) = tool {
        check_provider(t, &provider)?;
    }
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    let tools: Vec<Tool> = tool.map(|t| vec![t]).unwrap_or(ALL_TOOLS.to_vec());
    for (i, t) in tools.iter().enumerate() {
        if i > 0 {
            println!();
        }
        list_tool(&mut store, &homes, *t, provider.as_deref())?;
    }
    if tools.iter().any(|t| store.accounts(*t).count() > 0) {
        println!("\n  * active   ? probably active (unverified)");
    }
    store.save()
}

pub fn status(tool: Option<Tool>) -> Result<()> {
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    let tools: Vec<Tool> = tool.map(|t| vec![t]).unwrap_or(ALL_TOOLS.to_vec());
    for t in tools {
        let views = live_views(&mut store, &homes, t, None)?;
        if views.is_empty() || views.iter().all(|v| v.info.is_none()) {
            println!("{t}: not logged in");
            continue;
        }
        for v in views {
            let name = match &v.slot.provider {
                Some(p) => format!("{t}/{p}"),
                None => t.to_string(),
            };
            match v.info {
                None => println!("{name}: not logged in"),
                Some(i) => {
                    if let Some(a) = i.account.and_then(|id| store.get(id)) {
                        println!("{name}: {}", label(a));
                    } else if let Some(a) = i.probable.and_then(|id| store.get(id)) {
                        println!("{name}: probably {} (token changed; unverified)", label(a));
                    } else {
                        println!("{name}: unsaved login ({})", describe(&i.meta));
                    }
                }
            }
        }
    }
    store.save()
}

pub fn switch(tool: Tool, target: &str, provider: Option<String>) -> Result<()> {
    check_provider(tool, &provider)?;
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    let acct = store.resolve(tool, target, provider.as_deref())?;
    let slot = acct.slot();

    if let Some(info) = inspect_live(&mut store, &homes, &slot, true, true)? {
        if info.account == Some(acct.id) {
            store.state.last.insert(
                slot.key(),
                LastWrite {
                    id: acct.id,
                    fingerprint: info.fp,
                },
            );
            store.save()?;
            println!("{slot} is already using {}", label(&acct));
            return Ok(());
        }
        if info.account.is_none() {
            let path = store.backup_always(
                tool,
                &format!("unsaved-{}", slot.key()),
                &to_pretty(&info.value),
            )?;
            eprintln!(
                "warning: the current {slot} login ({}) was not saved by agentctl; a copy was kept at {}",
                describe(&info.meta),
                path.display()
            );
        }
    }

    let secret = store.read_secret(acct.id)?;
    tools::write_live(&homes, &slot, &secret, &mut |loc, bytes| {
        store.backup_once(tool, loc, bytes)
    })?;
    let fp = fingerprint(&secret);
    store.observe(&fp, &acct.meta);
    store.state.last.insert(
        slot.key(),
        LastWrite {
            id: acct.id,
            fingerprint: fp,
        },
    );
    store.save()?;
    println!("Switched {slot} to {}", label(&acct));
    match tool {
        Tool::Claude | Tool::Codex => {
            println!("Restart running {tool} sessions to pick up the new login.")
        }
        Tool::Pi => {
            println!("Running pi sessions: use /reload or restart to pick up the new login.")
        }
    }
    Ok(())
}

pub fn remove(tool: Tool, target: &str, yes: bool) -> Result<()> {
    let mut store = Store::open()?;
    let acct = store.resolve(tool, target, None)?;
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("refusing to remove without confirmation; pass --yes");
        }
        if !confirm(&format!(
            "Remove saved {tool} account {}? (the live login is not changed)",
            label(&acct)
        ))? {
            println!("Cancelled.");
            return Ok(());
        }
    }
    if tool == Tool::Claude && tools::use_keychain() {
        let profile = store.profile_dir(acct.id);
        let _ = crate::keychain::delete(&crate::keychain::service_name(Some(profile.as_os_str())));
    }
    store.remove(acct.id)?;
    store.save()?;
    println!("Removed {tool} account '{}'", acct.name);
    Ok(())
}

pub fn rename(tool: Tool, from: &str, to: &str) -> Result<()> {
    valid_name(to)?;
    let mut store = Store::open()?;
    let acct = store.resolve(tool, from, None)?;
    if let Some(other) = store.by_name(tool, to)
        && other.id != acct.id
    {
        bail!(
            "name '{to}' is already used by {tool} account id {}",
            other.id
        );
    }
    store.get_mut(acct.id).expect("exists").name = to.to_string();
    store.save()?;
    println!(
        "Renamed {tool} account {} '{}' -> '{to}'",
        acct.id, acct.name
    );
    Ok(())
}
