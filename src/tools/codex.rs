//! Codex CLI. Live credential: the whole `$CODEX_HOME/auth.json` (default `~/.codex`).
//! Identity, email and plan come from the `id_token` JWT claims.
//! Codex must use its file credential store (`cli_auth_credentials_store = "file"`, the default).

use super::{BackupFn, Homes, Meta, short_hash};
use crate::fsutil::{read_bytes, read_json, write_json};
use crate::jwt::{claims, str_at};
use anyhow::{Result, bail};
use serde_json::Value;
use std::path::PathBuf;

pub fn auth_path(h: &Homes) -> PathBuf {
    h.codex_home.join("auth.json")
}

fn has_credential(v: &Value) -> bool {
    v.get("tokens").is_some_and(|t| t.is_object())
        || v.get("OPENAI_API_KEY").is_some_and(|k| k.is_string())
}

pub fn read_live(h: &Homes) -> Result<Option<Value>> {
    let path = auth_path(h);
    let Some(v) = read_json(&path)? else {
        return Ok(None);
    };
    if !v.is_object() {
        bail!("{} is not a JSON object", path.display());
    }
    Ok(has_credential(&v).then_some(v))
}

pub fn write_live(h: &Homes, v: &Value, backup: BackupFn) -> Result<()> {
    if !v.is_object() || !has_credential(v) {
        bail!("saved Codex account has no credential");
    }
    let path = auth_path(h);
    if let Some(raw) = read_bytes(&path)? {
        backup(&path.display().to_string(), &raw)?;
    }
    write_json(&path, v, true)
}

pub fn identify(v: &Value) -> Meta {
    let tokens = v.get("tokens").cloned().unwrap_or(Value::Null);
    if let Some(c) = str_at(&tokens, &["id_token"]).and_then(claims) {
        let auth = c
            .get("https://api.openai.com/auth")
            .cloned()
            .unwrap_or(Value::Null);
        let user = str_at(&auth, &["chatgpt_user_id"])
            .or_else(|| str_at(&auth, &["user_id"]))
            .or_else(|| str_at(&c, &["sub"]))
            .unwrap_or("");
        let account = str_at(&tokens, &["account_id"])
            .or_else(|| str_at(&auth, &["chatgpt_account_id"]))
            .unwrap_or("");
        return Meta {
            identity: (!user.is_empty() || !account.is_empty())
                .then(|| format!("openai:{user}:{account}")),
            email: str_at(&c, &["email"])
                .or_else(|| str_at(v, &["email"]))
                .map(String::from),
            plan: str_at(&auth, &["chatgpt_plan_type"]).map(String::from),
            org: None,
        };
    }
    if let Some(key) = v.get("OPENAI_API_KEY").and_then(Value::as_str) {
        return Meta {
            identity: Some(format!("apikey:{}", short_hash(key))),
            plan: Some("api key".into()),
            ..Meta::default()
        };
    }
    Meta::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jwt::make;
    use serde_json::json;

    #[test]
    fn identity_from_id_token() {
        let id = make(&json!({
            "email": "c@d.e", "sub": "s",
            "https://api.openai.com/auth": {"chatgpt_user_id": "user-1", "chatgpt_account_id": "acct-1", "chatgpt_plan_type": "pro"}
        }));
        let v = json!({"auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": {"id_token": id, "access_token": "a", "refresh_token": "r", "account_id": "acct-1"}});
        let m = identify(&v);
        assert_eq!(m.identity.as_deref(), Some("openai:user-1:acct-1"));
        assert_eq!(m.email.as_deref(), Some("c@d.e"));
        assert_eq!(m.plan.as_deref(), Some("pro"));
    }

    #[test]
    fn api_key_identity() {
        let m = identify(&json!({"OPENAI_API_KEY": "sk-fake"}));
        assert!(m.identity.unwrap().starts_with("apikey:"));
        assert!(!has_credential(
            &json!({"OPENAI_API_KEY": null, "tokens": null})
        ));
    }
}
