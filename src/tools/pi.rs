//! pi coding agent. All providers share `$PI_CODING_AGENT_DIR/auth.json` (default
//! `~/.pi/agent/auth.json`); an agentctl pi account is ONE provider entry (e.g. `anthropic`,
//! `openai-codex`). Switching replaces only that entry and leaves the others untouched.

use super::{BackupFn, Homes, Meta, short_hash};
use crate::fsutil::{read_bytes, read_json, write_json};
use crate::jwt::{claims, str_at};
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};
use std::path::PathBuf;

pub fn auth_path(h: &Homes) -> PathBuf {
    h.pi_dir.join("auth.json")
}

pub fn read_doc(h: &Homes) -> Result<Map<String, Value>> {
    let path = auth_path(h);
    match read_json(&path)? {
        None => Ok(Map::new()),
        Some(Value::Object(m)) => Ok(m),
        Some(_) => bail!("{} is not a JSON object", path.display()),
    }
}

pub fn write_doc(h: &Homes, doc: Map<String, Value>) -> Result<()> {
    write_json(&auth_path(h), &Value::Object(doc), true)
}

pub fn providers(h: &Homes) -> Result<Vec<String>> {
    Ok(read_doc(h)?
        .into_iter()
        .filter(|(_, v)| v.is_object())
        .map(|(k, _)| k)
        .collect())
}

pub fn read_live(h: &Homes, provider: &str) -> Result<Option<Value>> {
    Ok(read_doc(h)?
        .get(provider)
        .filter(|v| v.is_object())
        .cloned())
}

pub fn write_live(h: &Homes, provider: &str, v: &Value, backup: BackupFn) -> Result<()> {
    if provider.is_empty() || !v.is_object() {
        bail!("invalid pi account entry");
    }
    let path = auth_path(h);
    let mut doc = match read_bytes(&path)? {
        Some(raw) => {
            backup(&path.display().to_string(), &raw)?;
            match serde_json::from_slice::<Value>(&raw)
                .with_context(|| format!("{} is not valid JSON", path.display()))?
            {
                Value::Object(m) => m,
                _ => bail!("{} is not a JSON object", path.display()),
            }
        }
        None => Map::new(),
    };
    doc.insert(provider.to_string(), v.clone());
    write_doc(h, doc)
}

pub fn identify(provider: &str, v: &Value, net: bool) -> Meta {
    if str_at(v, &["type"]) == Some("api_key") {
        let key = str_at(v, &["key"])
            .map(String::from)
            .unwrap_or_else(|| v.to_string());
        return Meta {
            identity: Some(format!("apikey:{provider}:{}", short_hash(&key))),
            plan: Some("api key".into()),
            ..Meta::default()
        };
    }
    let access = str_at(v, &["access"]);
    if let Some(c) = access.and_then(claims) {
        if let Some(auth) = c.get("https://api.openai.com/auth") {
            let user = str_at(auth, &["chatgpt_user_id"])
                .or_else(|| str_at(auth, &["user_id"]))
                .or_else(|| str_at(&c, &["sub"]))
                .unwrap_or("");
            let account = str_at(v, &["accountId"])
                .or_else(|| str_at(auth, &["chatgpt_account_id"]))
                .unwrap_or("");
            return Meta {
                identity: Some(format!("openai:{user}:{account}")),
                email: str_at(&c, &["https://api.openai.com/profile", "email"])
                    .or_else(|| str_at(&c, &["email"]))
                    .map(String::from),
                plan: str_at(auth, &["chatgpt_plan_type"]).map(String::from),
                org: None,
            };
        }
        if let Some(sub) = str_at(&c, &["sub"]) {
            return Meta {
                identity: Some(format!("jwt:{}:{sub}", str_at(&c, &["iss"]).unwrap_or(""))),
                email: str_at(&c, &["email"]).map(String::from),
                ..Meta::default()
            };
        }
    }
    if let Some(email) = str_at(v, &["email"]) {
        return Meta {
            identity: Some(format!("email:{provider}:{email}")),
            email: Some(email.to_string()),
            ..Meta::default()
        };
    }
    if provider == "anthropic"
        && net
        && let Some(tok) = access
        && let Some(m) = crate::anthropic::profile(tok)
    {
        return m;
    }
    Meta::default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jwt::make;
    use serde_json::json;

    #[test]
    fn codex_entry_identity() {
        let access = make(&json!({
            "https://api.openai.com/auth": {"chatgpt_user_id": "u", "chatgpt_plan_type": "plus"},
            "https://api.openai.com/profile": {"email": "p@q.r"}
        }));
        let m = identify(
            "openai-codex",
            &json!({"type": "oauth", "access": access, "accountId": "acc"}),
            false,
        );
        assert_eq!(m.identity.as_deref(), Some("openai:u:acc"));
        assert_eq!(m.email.as_deref(), Some("p@q.r"));
        assert_eq!(m.plan.as_deref(), Some("plus"));
    }

    #[test]
    fn anthropic_opaque_token_has_no_offline_identity() {
        let m = identify(
            "anthropic",
            &json!({"type": "oauth", "access": "sk-ant-oat-fake", "refresh": "r"}),
            false,
        );
        assert_eq!(m.identity, None);
        let m = identify(
            "anthropic",
            &json!({"type": "oauth", "access": "x", "email": "e@f.g"}),
            false,
        );
        assert_eq!(m.identity.as_deref(), Some("email:anthropic:e@f.g"));
    }

    #[test]
    fn api_key_entry() {
        let m = identify("openai", &json!({"type": "api_key", "key": "sk-1"}), false);
        assert!(m.identity.unwrap().starts_with("apikey:openai:"));
    }
}
