//! `agentctl <tool> login <name>`: sign in to a new account with the tool's own login command and
//! save it, without logging out of the current default account.
//!
//! The native login runs with its home (`CLAUDE_CONFIG_DIR` / `CODEX_HOME` /
//! `PI_CODING_AGENT_DIR`) pointed at a fresh, private temporary directory inside the store, so the
//! default login is never touched. The resulting credential is saved and the directory removed.

use crate::exec::{command_for, run};
use crate::fsutil::{ensure_private_dir, now_secs};
use crate::ops::{describe, label};
use crate::store::{LastWrite, Store, valid_name};
use crate::tools::{self, Homes, Slot, Tool, fingerprint};
use crate::ui::Sink;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoginOpts {
    pub provider: Option<String>,
    pub force: bool,
    pub headless: bool,
    pub switch: bool,
    pub args: Vec<OsString>,
}

/// The native command line (after the executable) that signs in.
pub fn login_args(tool: Tool, provider: Option<&str>, headless: bool) -> Vec<OsString> {
    let mut a: Vec<OsString> = match tool {
        Tool::Claude => vec!["auth".into(), "login".into()],
        // Force the file credential store so the login lands in auth.json, not the OS keyring.
        Tool::Codex => vec![
            "login".into(),
            "-c".into(),
            "cli_auth_credentials_store=\"file\"".into(),
        ],
        Tool::Pi => vec![
            "auth".into(),
            "login".into(),
            provider.unwrap_or_default().into(),
        ],
    };
    if headless {
        match tool {
            Tool::Codex => a.push("--device-auth".into()),
            Tool::Pi => a.push("--no-browser".into()),
            // Claude prints the sign-in URL and accepts a pasted code without extra flags.
            Tool::Claude => {}
        }
    }
    a
}

/// Temporary login home; removed (with any macOS Keychain item Claude created for it) on drop.
struct TempHome {
    dir: PathBuf,
    tool: Tool,
    keychain: bool,
}

impl Drop for TempHome {
    fn drop(&mut self) {
        if self.tool == Tool::Claude && self.keychain {
            let svc = crate::keychain::service_name(Some(self.dir.as_os_str()));
            let _ = crate::keychain::delete(&svc);
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Remove login homes left behind by a crashed or killed `agentctl login` (sign-in codes expire
/// long before an hour).
fn sweep_stale(tmp_root: &std::path::Path, keychain: bool) {
    let Ok(rd) = std::fs::read_dir(tmp_root) else {
        return;
    };
    for e in rd.flatten() {
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > std::time::Duration::from_secs(3600));
        if old && e.file_name().to_string_lossy().starts_with("login-") {
            drop(TempHome {
                dir: e.path(),
                tool: Tool::Claude,
                keychain,
            });
        }
    }
}

pub fn login(tool: Tool, name: &str, opts: LoginOpts, sink: &mut dyn Sink) -> Result<i32> {
    valid_name(name)?;
    let provider = match (tool, opts.provider) {
        (Tool::Pi, Some(p)) if !p.is_empty() => Some(p),
        (Tool::Pi, _) => bail!(
            "choose the pi provider to sign in to, e.g. `agentctl pi login {name} --provider anthropic`"
        ),
        (_, Some(_)) => bail!("--provider only applies to pi"),
        (_, None) => None,
    };
    let slot = Slot::new(tool, provider.clone());
    let native = Homes::native()?;
    let cmd = command_for(tool)?;

    // Fail before the browser round trip if the name obviously cannot be used.
    let root = {
        let store = Store::open()?;
        if let Some(a) = store.by_name(tool, name) {
            if a.provider != slot.provider {
                bail!(
                    "name '{name}' is already used by {tool} account {}; choose another name",
                    label(a)
                );
            }
            if !opts.force {
                sink.warn(format!(
                    "note: '{name}' already exists; signing in to the same account refreshes it \
                     (use --force to replace it with a different account)"
                ));
            }
        }
        store.root.clone()
    };

    let tmp_root = root.join("tmp");
    ensure_private_dir(&tmp_root)?;
    sweep_stale(&tmp_root, native.keychain);
    let dir = tmp_root.join(format!("login-{}-{}", std::process::id(), now_secs()));
    ensure_private_dir(&dir)?;
    let temp = TempHome {
        dir: dir.clone(),
        tool,
        keychain: native.keychain,
    };
    let homes = native.with_home(tool, &temp.dir);

    let mut args = login_args(tool, provider.as_deref(), opts.headless);
    args.extend(opts.args);
    sink.warn(format!(
        "agentctl: signing in to a new {slot} account (your current login is not affected)..."
    ));
    let mut cmd = cmd;
    cmd.env(tool.home_env(), &temp.dir);
    let code = run(cmd, &args)?;
    if code != 0 {
        bail!("`{tool}` login exited with status {code}; nothing was saved");
    }

    let value = tools::read_live(&homes, &slot)?.with_context(|| {
        format!(
            "no {slot} credential was written (sign-in cancelled or not completed); nothing was saved"
        )
    })?;
    let meta = tools::identify(&slot, &value, true);
    let fp = fingerprint(&value);

    let mut store = Store::open()?;
    store.observe(&fp, &meta);
    let by_identity = meta.identity.as_ref().and_then(|id| {
        store
            .in_slot(&slot)
            .find(|a| a.meta.identity.as_deref() == Some(id))
            .map(|a| a.id)
    });
    let by_name = store.by_name(tool, name).cloned();

    let id = match (by_identity, &by_name) {
        // Signed in to an account that is already saved: refresh it.
        (Some(id), _) => {
            store.update_secret(id, &value, &meta)?;
            let a = store.get(id).expect("exists");
            if a.name != name {
                sink.info(format!(
                    "This {slot} account is already saved as {} — its credential was refreshed.\n\
                     Rename it with: agentctl {tool} rename {} {name}",
                    label(a),
                    a.name
                ));
            } else {
                sink.info(format!("Refreshed saved {slot} account {}", label(a)));
            }
            id
        }
        (None, Some(existing)) => {
            let same_unknown = existing.meta.identity.is_none() && meta.identity.is_none();
            if !opts.force && !same_unknown {
                bail!(
                    "you signed in as {} but '{name}' is {}; nothing was saved. \
                     Use another name, or --force to replace '{name}'",
                    describe(&meta),
                    describe(&existing.meta)
                );
            }
            store.update_secret(existing.id, &value, &meta)?;
            store.get_mut(existing.id).expect("exists").meta = meta.clone();
            let a = store.get(existing.id).expect("exists");
            sink.info(format!("Replaced saved {slot} account {}", label(a)));
            existing.id
        }
        (None, None) => {
            let id = store.add(&slot, name, meta.clone(), &value)?;
            sink.info(format!(
                "Saved {slot} account {}",
                label(store.get(id).expect("added"))
            ));
            id
        }
    };

    // If this account is the one currently active, give the default login the fresh tokens too.
    let live_is_this = crate::ops::inspect_live(&mut store, &native, &slot, true, None)?
        .is_some_and(|i| i.account == Some(id));
    if live_is_this && !opts.switch {
        tools::write_live(&native, &slot, &value, &mut |loc, bytes| {
            store.backup_once(tool, loc, bytes)
        })?;
        store.state.last.insert(
            slot.key(),
            LastWrite {
                id,
                fingerprint: fp,
            },
        );
        sink.info(format!(
            "It is the active {slot} login, so that was refreshed too."
        ));
    }
    crate::paseo::auto(&mut store, &native, sink);
    store.save()?;
    drop(store);
    drop(temp);

    if opts.switch {
        crate::ops::switch(tool, &id.to_string(), provider, sink)?;
    } else if !live_is_this {
        sink.info(format!(
            "Use it with: agentctl {tool} switch {name}   (or: agentctl {tool} exec {name})"
        ));
    }
    Ok(0)
}

/// Stand-in for `claude auth login` / `codex login` / `pi auth login` used by the integration
/// tests. Only reachable when `AGENTCTL_FAKE_HARNESS` is set and agentctl is invoked with a
/// harness login command line, which agentctl itself never accepts.
pub fn fake_harness(args: &[String]) -> Option<i32> {
    use crate::fsutil::write_json;
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use serde_json::json;

    let tool = std::env::var("AGENTCTL_FAKE_HARNESS").ok()?;
    let is_login = matches!(args.first().map(String::as_str), Some("auth" | "login"));
    if !is_login {
        return None;
    }
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    if let Ok(out) = std::env::var("AGENTCTL_FAKE_ARGS_OUT") {
        let _ = std::fs::write(out, args.join("\n"));
    }
    let who = env("AGENTCTL_FAKE_WHO");
    let code: i32 = env("AGENTCTL_FAKE_EXIT").parse().unwrap_or(0);
    if code != 0 || who.is_empty() {
        return Some(code);
    }
    let jwt = |c: serde_json::Value| {
        format!(
            "e30.{}.sig",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&c).unwrap())
        )
    };
    let result = (|| -> Result<()> {
        match tool.as_str() {
            "claude" => {
                let dir = PathBuf::from(env("CLAUDE_CONFIG_DIR"));
                let creds = json!({"claudeAiOauth": {"accessToken": format!("acc-{who}"), "refreshToken": format!("r-{who}"), "subscriptionType": "pro"}});
                if crate::tools::use_keychain() {
                    let svc = crate::keychain::service_name(Some(dir.as_os_str()));
                    crate::keychain::write(&svc, &creds.to_string())?;
                } else {
                    write_json(&dir.join(".credentials.json"), &creds, true)?;
                }
                write_json(
                    &dir.join(".claude.json"),
                    &json!({"oauthAccount": {"accountUuid": format!("u-{who}"), "organizationUuid": "o", "emailAddress": format!("{who}@example.com")}}),
                    false,
                )
            }
            "codex" => write_json(
                &PathBuf::from(env("CODEX_HOME")).join("auth.json"),
                &json!({"auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": {
                    "id_token": jwt(json!({"email": format!("{who}@example.com"), "https://api.openai.com/auth": {"chatgpt_user_id": format!("user-{who}"), "chatgpt_account_id": format!("acct-{who}"), "chatgpt_plan_type": "plus"}})),
                    "access_token": format!("a-{who}"), "refresh_token": format!("r-{who}"), "account_id": format!("acct-{who}")}}),
                true,
            ),
            "pi" => {
                let provider = args.get(2).cloned().unwrap_or_default();
                let entry = if provider == "openai-codex" {
                    json!({"type": "oauth", "access": jwt(json!({"https://api.openai.com/auth": {"chatgpt_user_id": format!("user-{who}"), "chatgpt_plan_type": "pro"}, "https://api.openai.com/profile": {"email": format!("{who}@example.com")}})), "refresh": format!("r-{who}"), "expires": 1, "accountId": format!("acct-{who}")})
                } else {
                    json!({"type": "oauth", "access": format!("acc-{who}"), "refresh": format!("r-{who}"), "expires": 1, "email": format!("{who}@example.com")})
                };
                write_json(
                    &PathBuf::from(env("PI_CODING_AGENT_DIR")).join("auth.json"),
                    &json!({ provider: entry }),
                    true,
                )
            }
            _ => Ok(()),
        }
    })();
    Some(if result.is_ok() { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: Vec<OsString>) -> Vec<String> {
        v.into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn native_login_commands() {
        assert_eq!(s(login_args(Tool::Claude, None, false)), ["auth", "login"]);
        assert_eq!(
            s(login_args(Tool::Codex, None, true)),
            [
                "login",
                "-c",
                "cli_auth_credentials_store=\"file\"",
                "--device-auth"
            ]
        );
        assert_eq!(
            s(login_args(Tool::Pi, Some("anthropic"), true)),
            ["auth", "login", "anthropic", "--no-browser"]
        );
    }
}
