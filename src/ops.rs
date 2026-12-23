//! Account operations shared by every tool: save, list, switch, status, remove, rename.

use crate::fsutil::to_pretty;
use crate::store::{Account, LastWrite, Store, valid_name};
use crate::tools::{self, ALL_TOOLS, Homes, Meta, Slot, Tool, fingerprint};
use crate::ui::Sink;
use anyhow::{Result, bail};
use serde_json::Value;
use std::io::IsTerminal;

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

/// Inspect a slot's live credential. With `writeback`, a login that belongs to a saved account
/// but differs from the saved copy (the tool refreshed/rotated its token) is copied back into the
/// store so the saved account never holds a stale refresh token. When that login cannot be
/// verified, the writeback sink is asked whether it is still the same account.
pub fn inspect_live(
    store: &mut Store,
    homes: &Homes,
    slot: &Slot,
    net: bool,
    writeback: Option<&mut dyn Sink>,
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
            if writeback.is_some() {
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
    if let Some(sink) = writeback
        && let Some(a) = last
    {
        let q = format!(
            "The {slot} login changed since agentctl set it to '{}' and its identity cannot be \
             verified (offline or expired token). Is it still '{}' (e.g. a token refresh)? \
             Saying yes updates the saved credential.",
            a.name, a.name
        );
        if sink.confirm(&q)? {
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
            sink.warn(format!(
                "warning: could not verify the current {slot} login; saved account '{}' was not \
                 updated",
                a.name
            ));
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

pub fn describe(meta: &Meta) -> String {
    let mut parts = vec![];
    if let Some(e) = &meta.email {
        parts.push(e.clone());
    }
    if let Some(p) = &meta.plan {
        parts.push(crate::render::plan_label(p));
    }
    if parts.is_empty() {
        "unknown account".into()
    } else {
        parts.join(", ")
    }
}

pub fn label(a: &Account) -> String {
    format!("'{}' (id {}, {})", a.name, a.id, describe(&a.meta))
}

pub fn save(
    tool: Tool,
    name: &str,
    provider: Option<String>,
    force: bool,
    sink: &mut dyn Sink,
) -> Result<()> {
    check_provider(tool, &provider)?;
    valid_name(name)?;
    let homes = Homes::native()?;
    let slot = save_slot(&homes, tool, provider)?;
    let mut store = Store::open()?;
    let info = inspect_live(&mut store, &homes, &slot, true, Some(&mut *sink))?
        .ok_or_else(|| no_login(&homes, tool))?;

    if let Some(id) = info.account {
        store.state.last.insert(
            slot.key(),
            LastWrite {
                id,
                fingerprint: info.fp.clone(),
            },
        );
        crate::paseo::auto(&mut store, &homes, sink);
        store.save()?;
        let a = store.get(id).expect("matched account exists");
        if a.name == name {
            sink.info(format!("Updated saved {slot} account {}", label(a)));
        } else {
            sink.info(format!(
                "This {slot} login is already saved as {} — credential refreshed.\n\
                 Rename it with: agentctl {tool} rename {} {name}",
                label(a),
                a.name
            ));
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
    crate::paseo::auto(&mut store, &homes, sink);
    store.save()?;
    let a = store.get(id).expect("just saved");
    sink.info(format!("Saved {slot} account {}", label(a)));
    if a.meta.identity.is_none() {
        sink.warn(
            "note: this login has no offline identity, so agentctl recognises it by its exact \
             token until verified online"
                .into(),
        );
    }
    Ok(())
}

fn tool_list(tool: Option<Tool>) -> Vec<Tool> {
    tool.map(|t| vec![t]).unwrap_or(ALL_TOOLS.to_vec())
}

pub fn list(tool: Option<Tool>, provider: Option<String>, json: bool) -> Result<()> {
    if let Some(t) = tool {
        check_provider(t, &provider)?;
    }
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    crate::render::list(
        &mut store,
        &homes,
        &tool_list(tool),
        provider.as_deref(),
        json,
    )?;
    store.save()
}

pub fn status(tool: Option<Tool>, json: bool) -> Result<()> {
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    crate::render::status(&mut store, &homes, &tool_list(tool), json)?;
    store.save()
}

pub fn switch(
    tool: Tool,
    target: &str,
    provider: Option<String>,
    sink: &mut dyn Sink,
) -> Result<()> {
    check_provider(tool, &provider)?;
    let homes = Homes::native()?;
    let mut store = Store::open()?;
    switch_in(&mut store, &homes, tool, target, provider, sink)
}

/// `switch` against an open store and explicit homes.
pub fn switch_in(
    store: &mut Store,
    homes: &Homes,
    tool: Tool,
    target: &str,
    provider: Option<String>,
    sink: &mut dyn Sink,
) -> Result<()> {
    let acct = store.resolve(tool, target, provider.as_deref())?;
    let slot = acct.slot();

    if let Some(info) = inspect_live(store, homes, &slot, true, Some(&mut *sink))? {
        if info.account == Some(acct.id) {
            store.state.last.insert(
                slot.key(),
                LastWrite {
                    id: acct.id,
                    fingerprint: info.fp,
                },
            );
            store.save()?;
            sink.info(format!("{slot} is already using {}", label(&acct)));
            return Ok(());
        }
        if info.account.is_none() {
            let path = store.backup_always(
                tool,
                &format!("unsaved-{}", slot.key()),
                &to_pretty(&info.value),
            )?;
            sink.warn(format!(
                "warning: the current {slot} login ({}) was not saved by agentctl; a copy was kept at {}",
                describe(&info.meta),
                path.display()
            ));
        }
    }

    // A Paseo/exec session may have refreshed this account inside its profile home.
    crate::profile::reconcile_existing(store, homes, acct.id, sink)?;
    let secret = store.read_secret(acct.id)?;
    tools::write_live(homes, &slot, &secret, &mut |loc, bytes| {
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
    sink.info(format!("Switched {slot} to {}", label(&acct)));
    sink.info(match tool {
        Tool::Claude | Tool::Codex => {
            format!("Restart running {tool} sessions to pick up the new login.")
        }
        Tool::Pi => "Running pi sessions: use /reload or restart to pick up the new login.".into(),
    });
    Ok(())
}

pub fn remove(tool: Tool, target: &str, yes: bool, sink: &mut dyn Sink) -> Result<()> {
    let mut store = Store::open()?;
    let acct = store.resolve(tool, target, None)?;
    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("refusing to remove without confirmation; pass --yes");
        }
        if !sink.confirm(&format!(
            "Remove saved {tool} account {}? (the live login is not changed)",
            label(&acct)
        ))? {
            sink.info("Cancelled.".into());
            return Ok(());
        }
    }
    if tool == Tool::Claude && tools::use_keychain() {
        let profile = store.profile_dir(acct.id);
        let _ = crate::keychain::delete(&crate::keychain::service_name(Some(profile.as_os_str())));
    }
    store.remove(acct.id)?;
    crate::paseo::auto(&mut store, &Homes::native()?, sink);
    store.save()?;
    sink.info(format!("Removed {tool} account '{}'", acct.name));
    Ok(())
}

pub fn rename(tool: Tool, from: &str, to: &str, sink: &mut dyn Sink) -> Result<()> {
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
    crate::paseo::auto(&mut store, &Homes::native()?, sink);
    store.save()?;
    sink.info(format!(
        "Renamed {tool} account {} '{}' -> '{to}'",
        acct.id, acct.name
    ));
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::ui::{Collect, Level};
    use serde_json::json;

    /// Fixture homes and store in a temp dir (nothing touches real logins).
    pub struct Fixture {
        pub dir: tempfile::TempDir,
        pub homes: Homes,
    }

    impl Fixture {
        pub fn new() -> Fixture {
            let dir = tempfile::tempdir().unwrap();
            for d in ["claude", "codex", "pi"] {
                std::fs::create_dir_all(dir.path().join(d)).unwrap();
            }
            let homes = Homes {
                claude_dir_override: None,
                claude_dir: dir.path().join("claude"),
                claude_json: dir.path().join("claude/.claude.json"),
                codex_home: dir.path().join("codex"),
                pi_dir: dir.path().join("pi"),
                keychain: false,
            };
            Fixture { dir, homes }
        }
        pub fn store(&self) -> Store {
            Store::open_at(self.dir.path().join("store")).unwrap()
        }
        pub fn write(&self, rel: &str, v: &Value) {
            std::fs::write(self.dir.path().join(rel), v.to_string()).unwrap();
        }
        pub fn add(&self, store: &mut Store, slot: &Slot, name: &str, v: &Value) -> u32 {
            let meta = tools::identify(slot, v, false);
            store.add(slot, name, meta, v).unwrap()
        }
    }

    fn lines(c: &Collect) -> Vec<(Level, String)> {
        c.lines.clone()
    }

    /// The TUI's `Collect` sink receives exactly the lines `agentctl codex switch` prints
    /// (stdout = Info, stderr = Warn), in order.
    #[test]
    fn switch_messages_through_a_sink() {
        let fx = Fixture::new();
        let mut store = fx.store();
        let slot = Slot::new(Tool::Codex, None);
        fx.write("codex/auth.json", &json!({"OPENAI_API_KEY": "sk-live"}));
        let a = fx.add(&mut store, &slot, "a", &json!({"OPENAI_API_KEY": "sk-a"}));
        assert_eq!(a, 1);

        let mut c = Collect::default();
        switch_in(&mut store, &fx.homes, Tool::Codex, "a", None, &mut c).unwrap();
        let got = lines(&c);
        assert_eq!(got.len(), 3, "{got:?}");
        assert_eq!(got[0].0, Level::Warn);
        let backups = store.root.join("backups").join("codex");
        assert!(
            got[0].1.starts_with(&format!(
                "warning: the current codex login (API key) was not saved by agentctl; a copy was \
                 kept at {}",
                backups.join("unsaved-codex.").display()
            )),
            "{got:?}"
        );
        assert_eq!(
            got[1..],
            [
                (Level::Info, "Switched codex to 'a' (id 1, API key)".into()),
                (
                    Level::Info,
                    "Restart running codex sessions to pick up the new login.".into()
                ),
            ]
        );
        assert!(c.asked.is_empty());

        let mut c = Collect::default();
        switch_in(&mut store, &fx.homes, Tool::Codex, "1", None, &mut c).unwrap();
        assert_eq!(
            lines(&c),
            [(
                Level::Info,
                "codex is already using 'a' (id 1, API key)".into()
            )]
        );
    }

    /// An unverifiable login asks the sink; the answer decides whether the saved account is
    /// updated, like answering the CLI's [y/N] prompt.
    #[test]
    fn unverified_login_asks_the_sink() {
        for answer in [true, false] {
            let fx = Fixture::new();
            let mut store = fx.store();
            let slot = Slot::new(Tool::Pi, Some("moon".into()));
            let then = json!({"type": "oauth", "access": "o1", "refresh": "r1"});
            let now = json!({"type": "oauth", "access": "o1", "refresh": "r2"});
            let m = fx.add(&mut store, &slot, "m", &then);
            let other = fx.add(
                &mut store,
                &slot,
                "other",
                &json!({"type": "oauth", "access": "o9"}),
            );
            store.state.last.insert(
                slot.key(),
                LastWrite {
                    id: m,
                    fingerprint: fingerprint(&then),
                },
            );
            fx.write("pi/auth.json", &json!({"moon": now}));

            let mut c = Collect::answering(answer);
            switch_in(&mut store, &fx.homes, Tool::Pi, "other", None, &mut c).unwrap();
            assert_eq!(c.asked.len(), 1);
            assert!(
                c.asked[0].starts_with(
                    "The pi (moon) login changed since agentctl set it to 'm' and its identity \
                     cannot be verified"
                ),
                "{:?}",
                c.asked
            );
            let warned = c.lines.iter().any(|(l, t)| {
                *l == Level::Warn
                    && t == "warning: could not verify the current pi (moon) login; saved account \
                             'm' was not updated"
            });
            assert_eq!(warned, !answer, "{:?}", c.lines);
            assert_eq!(
                store.read_secret(m).unwrap() == now,
                answer,
                "yes updates the saved credential"
            );
            assert!(c.lines.contains(&(
                Level::Info,
                format!("Switched pi (moon) to 'other' (id {other}, unknown account)")
            )));
        }
    }
}
