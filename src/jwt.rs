//! Minimal, verification-free JWT payload decoding (used only to read identity claims from
//! tokens the user's own harness already trusts).

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;

pub fn claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let trimmed = payload.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD.decode(trimmed).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    v.is_object().then_some(v)
}

pub fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for key in path {
        cur = cur.get(*key)?;
    }
    cur.as_str().filter(|s| !s.is_empty())
}

#[cfg(test)]
pub fn make(claims: &Value) -> String {
    let enc = |v: &[u8]| URL_SAFE_NO_PAD.encode(v);
    format!(
        "{}.{}.sig",
        enc(br#"{"alg":"none"}"#),
        enc(&serde_json::to_vec(claims).unwrap())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn roundtrip() {
        let t = make(&json!({"email": "a@b.c", "x": {"y": "z"}}));
        let c = claims(&t).unwrap();
        assert_eq!(str_at(&c, &["email"]), Some("a@b.c"));
        assert_eq!(str_at(&c, &["x", "y"]), Some("z"));
        assert!(claims("garbage").is_none());
        assert!(claims("a.!!!.c").is_none());
    }
}
