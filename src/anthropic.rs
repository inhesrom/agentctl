//! Best-effort Anthropic OAuth profile lookup, used only to identify an Anthropic OAuth token that
//! carries no offline identity (pi stores just access/refresh/expires). Never refreshes tokens.

use crate::tools::Meta;
use serde_json::Value;
use std::time::Duration;

fn base() -> String {
    std::env::var("AGENTCTL_ANTHROPIC_API_BASE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://api.anthropic.com".into())
}

pub fn profile(access_token: &str) -> Option<Meta> {
    if crate::paths::offline() {
        return None;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut resp = agent
        .get(format!("{}/api/oauth/profile", base()))
        .header("Authorization", format!("Bearer {access_token}"))
        .header("anthropic-beta", "oauth-2025-04-20")
        .header(
            "User-Agent",
            concat!("agentctl/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let body = resp.body_mut().read_to_string().ok()?;
    parse_profile(&serde_json::from_str(&body).ok()?)
}

pub fn parse_profile(v: &Value) -> Option<Meta> {
    let s = |o: Option<&Value>, k: &str| {
        o.and_then(|o| o.get(k))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let account = v.get("account");
    let org = v.get("organization");
    let uuid = s(account, "uuid")?;
    let org_uuid = s(org, "uuid").unwrap_or_default();
    let truthy = |o: Option<&Value>, k: &str| {
        o.and_then(|o| o.get(k))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    };
    let plan = s(org, "plan_display_name").or_else(|| {
        if truthy(account, "has_claude_max") {
            Some("max".into())
        } else if truthy(account, "has_claude_pro") {
            Some("pro".into())
        } else {
            s(org, "organization_type")
        }
    });
    Some(Meta {
        identity: Some(format!("anthropic:{uuid}:{org_uuid}")),
        email: s(account, "email").or_else(|| s(account, "email_address")),
        plan,
        org: s(org, "name"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_profile() {
        let m = parse_profile(&json!({
            "account": {"uuid": "u1", "email": "a@b.c", "has_claude_max": true},
            "organization": {"uuid": "o1", "name": "Org"}
        }))
        .unwrap();
        assert_eq!(m.identity.as_deref(), Some("anthropic:u1:o1"));
        assert_eq!(m.email.as_deref(), Some("a@b.c"));
        assert_eq!(m.plan.as_deref(), Some("max"));
        assert_eq!(m.org.as_deref(), Some("Org"));
        assert!(parse_profile(&json!({"error": "x"})).is_none());
    }
}
