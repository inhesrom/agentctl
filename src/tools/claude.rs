//! Claude Code.
//!
//! Live credential: `claudeAiOauth` inside `<config>/.credentials.json` (Linux/Windows) or the
//! macOS Keychain item `Claude Code-credentials[-<hash>]`. Other keys of that document (e.g. MCP
//! OAuth tokens) are left untouched on switch.
//! Identity: the `oauthAccount` block of `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`),
//! which is swapped together with the token; every other key of that file is preserved.
//!
//! Saved account value: `{"claudeAiOauth": {...}, "oauthAccount": {...}|null}`.

use super::{BackupFn, Homes, Meta};
use crate::fsutil::{read_bytes, read_json, write_json};
use crate::jwt::str_at;
use crate::keychain;
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

pub fn creds_path(h: &Homes) -> PathBuf {
    h.claude_dir.join(".credentials.json")
}

fn service(h: &Homes) -> String {
    keychain::service_name(h.claude_dir_override.as_deref())
}

fn parse_doc(raw: &[u8], what: &str) -> Result<Value> {
    let v: Value =
        serde_json::from_slice(raw).with_context(|| format!("{what} is not valid JSON"))?;
    if !v.is_object() {
        bail!("{what} is not a JSON object");
    }
    Ok(v)
}

/// The whole credentials document (keychain first on macOS, then the file).
fn read_doc(h: &Homes) -> Result<Option<Value>> {
    if h.keychain
        && let Some(raw) = keychain::read(&service(h))?
    {
        return parse_doc(raw.as_bytes(), "Claude Keychain credential").map(Some);
    }
    read_json(&creds_path(h))
}

pub fn read_live(h: &Homes) -> Result<Option<Value>> {
    let Some(doc) = read_doc(h)? else {
        return Ok(None);
    };
    let Some(oauth) = doc.get("claudeAiOauth").filter(|v| v.is_object()) else {
        return Ok(None);
    };
    let oa = read_json(&h.claude_json)?
        .and_then(|g| g.get("oauthAccount").cloned())
        .unwrap_or(Value::Null);
    Ok(Some(json!({"claudeAiOauth": oauth, "oauthAccount": oa})))
}

pub fn write_live(h: &Homes, v: &Value, backup: BackupFn) -> Result<()> {
    let oauth = v
        .get("claudeAiOauth")
        .filter(|o| o.is_object())
        .context("saved Claude account has no claudeAiOauth credential")?;

    if h.keychain {
        let svc = service(h);
        let existing = keychain::read(&svc)?;
        let mut doc = match &existing {
            Some(raw) => {
                backup(&format!("keychain:{svc}"), raw.as_bytes())?;
                parse_doc(raw.as_bytes(), "Claude Keychain credential")
                    .unwrap_or_else(|_| json!({}))
            }
            None => json!({}),
        };
        doc["claudeAiOauth"] = oauth.clone();
        keychain::write(&svc, &serde_json::to_string(&doc)?)?;
    } else {
        let path = creds_path(h);
        let existing = read_bytes(&path)?;
        let mut doc = match &existing {
            Some(raw) => {
                backup(&path.display().to_string(), raw)?;
                parse_doc(raw, &path.display().to_string())?
            }
            None => json!({}),
        };
        doc["claudeAiOauth"] = oauth.clone();
        write_json(&path, &doc, true)?;
    }

    let gpath = &h.claude_json;
    let existing = read_bytes(gpath)?;
    let mut g = match &existing {
        Some(raw) => {
            backup(&gpath.display().to_string(), raw)?;
            parse_doc(raw, &gpath.display().to_string())?
        }
        None => Value::Object(Map::new()),
    };
    let obj = g.as_object_mut().expect("checked object");
    match v.get("oauthAccount") {
        Some(oa) if oa.is_object() => {
            obj.insert("oauthAccount".into(), oa.clone());
        }
        _ => {
            obj.remove("oauthAccount");
        }
    }
    write_json(gpath, &g, false)
}

fn tier_plan(oauth: &Value) -> Option<String> {
    let sub = str_at(oauth, &["subscriptionType"])?;
    let tier = str_at(oauth, &["rateLimitTier"]).unwrap_or("");
    let mult = ["20x", "5x"].into_iter().find(|m| tier.contains(m));
    Some(match mult {
        Some(m) => format!("{sub} {m}"),
        None => sub.to_string(),
    })
}

pub fn identify(v: &Value, net: bool) -> Meta {
    let oauth = v.get("claudeAiOauth").cloned().unwrap_or(Value::Null);
    let oa = v.get("oauthAccount").cloned().unwrap_or(Value::Null);
    let plan = str_at(&oa, &["planDisplayName"])
        .map(String::from)
        .or_else(|| tier_plan(&oauth));
    if let Some(acct) = str_at(&oa, &["accountUuid"]) {
        let org = str_at(&oa, &["organizationUuid"]).unwrap_or("");
        return Meta {
            identity: Some(format!("anthropic:{acct}:{org}")),
            email: str_at(&oa, &["emailAddress"]).map(String::from),
            plan,
            org: str_at(&oa, &["organizationName"]).map(String::from),
        };
    }
    if net
        && let Some(tok) = str_at(&oauth, &["accessToken"])
        && let Some(mut m) = crate::anthropic::profile(tok)
    {
        if plan.is_some() {
            m.plan = plan;
        }
        return m;
    }
    Meta {
        plan,
        ..Meta::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_from_oauth_account() {
        let v = json!({
            "claudeAiOauth": {"accessToken": "a", "subscriptionType": "max", "rateLimitTier": "default_claude_max_20x"},
            "oauthAccount": {"accountUuid": "u", "organizationUuid": "o", "emailAddress": "x@y.z", "organizationName": "Acme"}
        });
        let m = identify(&v, false);
        assert_eq!(m.identity.as_deref(), Some("anthropic:u:o"));
        assert_eq!(m.email.as_deref(), Some("x@y.z"));
        assert_eq!(m.plan.as_deref(), Some("max 20x"));
        assert_eq!(m.org.as_deref(), Some("Acme"));
    }

    #[test]
    fn no_identity_offline_without_oauth_account() {
        let v = json!({"claudeAiOauth": {"accessToken": "a", "subscriptionType": "pro"}, "oauthAccount": null});
        let m = identify(&v, false);
        assert_eq!(m.identity, None);
        assert_eq!(m.plan.as_deref(), Some("pro"));
    }
}
