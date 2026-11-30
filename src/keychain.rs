//! macOS Keychain access through the `security` CLI, matching the generic-password items that
//! Claude Code itself reads and writes.
//!
//! Service name: `Claude Code-credentials`, or with `CLAUDE_CONFIG_DIR` set
//! `Claude Code-credentials-<first 8 hex of sha256(CLAUDE_CONFIG_DIR)>`. Account: `$USER`.

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::io::Write;
use std::process::{Command, Stdio};

pub const SERVICE_PREFIX: &str = "Claude Code-credentials";
/// `security -i` reads one command line; keep the hex-encoded password well inside its buffer.
const MAX_SECRET_BYTES: usize = 1900;

pub fn service_name(config_dir: Option<&OsStr>) -> String {
    match config_dir {
        None => SERVICE_PREFIX.to_string(),
        Some(dir) => {
            let digest = Sha256::digest(dir.to_string_lossy().as_bytes());
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            format!("{SERVICE_PREFIX}-{}", &hex[..8])
        }
    }
}

fn security_bin() -> std::ffi::OsString {
    crate::paths::env_os("AGENTCTL_SECURITY_BIN").unwrap_or_else(|| "security".into())
}

fn account() -> String {
    if let Ok(u) = std::env::var("USER")
        && !u.is_empty()
    {
        return u;
    }
    Command::new("id")
        .arg("-un")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "user".into())
}

/// Read an item's password. Item-not-found (exit 44) is `None`; other failures are errors so a
/// locked keychain never looks like "logged out".
pub fn read(service: &str) -> Result<Option<String>> {
    let out = Command::new(security_bin())
        .args([
            "find-generic-password",
            "-s",
            service,
            "-a",
            &account(),
            "-w",
        ])
        .stdin(Stdio::null())
        .output()?;
    if out.status.code() == Some(44) {
        return Ok(None);
    }
    if !out.status.success() {
        bail!(
            "macOS Keychain read failed for '{service}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Ok((!s.is_empty()).then_some(s))
}

fn quote(v: &str) -> Result<String> {
    if v.chars().any(char::is_control) {
        bail!("keychain argument contains a control character");
    }
    Ok(format!(
        "\"{}\"",
        v.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

pub fn add_command(service: &str, account: &str, secret: &str) -> Result<String> {
    if secret.len() > MAX_SECRET_BYTES {
        bail!(
            "credential too large for the macOS security CLI ({} bytes)",
            secret.len()
        );
    }
    let hex: String = secret.bytes().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "add-generic-password -U -s {} -a {} -X {hex}\n",
        quote(service)?,
        quote(account)?
    ))
}

/// Create or update an item. The secret travels hex-encoded over stdin (`security -i`), never in
/// argv, so it does not show up in process listings.
pub fn write(service: &str, secret: &str) -> Result<()> {
    let cmd = add_command(service, &account(), secret)?;
    let mut child = Command::new(security_bin())
        .args(["-q", "-i"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(cmd.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "macOS Keychain write failed for '{service}': {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    // `security -i` can exit 0 even when the command failed; confirm by reading back.
    match read(service)? {
        Some(s) if s == secret => Ok(()),
        _ => bail!("macOS Keychain write for '{service}' could not be verified"),
    }
}

pub fn delete(service: &str) -> Result<()> {
    let status = Command::new(security_bin())
        .args(["delete-generic-password", "-s", service, "-a", &account()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() || status.code() == Some(44) {
        Ok(())
    } else {
        bail!("macOS Keychain delete failed for '{service}'")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_names() {
        assert_eq!(service_name(None), "Claude Code-credentials");
        let s = service_name(Some(OsStr::new("/some/dir")));
        assert!(s.starts_with("Claude Code-credentials-"));
        assert_eq!(s.len(), SERVICE_PREFIX.len() + 9);
        // sha256("/some/dir")
        let expect = Sha256::digest(b"/some/dir");
        assert_eq!(
            &s[SERVICE_PREFIX.len() + 1..],
            &format!(
                "{:02x}{:02x}{:02x}{:02x}",
                expect[0], expect[1], expect[2], expect[3]
            )
        );
    }

    #[test]
    fn add_command_hex_encodes_secret() {
        let c = add_command("svc", "me", "{\"a\":1}").unwrap();
        assert!(c.starts_with("add-generic-password -U -s \"svc\" -a \"me\" -X 7b"));
        assert!(!c.contains("\"a\""));
        assert!(add_command("svc", "bad\nuser", "x").is_err());
        assert!(add_command("svc", "u", &"x".repeat(5000)).is_err());
    }

    /// Real Keychain round trip. Opt-in (`AGENTCTL_TEST_KEYCHAIN=1`, set in macOS CI with a
    /// throwaway default keychain) so a developer machine never gets prompted.
    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_roundtrip() {
        if std::env::var("AGENTCTL_TEST_KEYCHAIN").as_deref() != Ok("1") {
            eprintln!("skipping: AGENTCTL_TEST_KEYCHAIN!=1");
            return;
        }
        let svc = format!("agentctl-test-{}", std::process::id());
        assert_eq!(read(&svc).unwrap(), None);
        write(&svc, "{\"claudeAiOauth\":{\"accessToken\":\"fake\"}}").unwrap();
        assert_eq!(
            read(&svc).unwrap().as_deref(),
            Some("{\"claudeAiOauth\":{\"accessToken\":\"fake\"}}")
        );
        write(&svc, "second").unwrap();
        assert_eq!(read(&svc).unwrap().as_deref(), Some("second"));
        delete(&svc).unwrap();
        assert_eq!(read(&svc).unwrap(), None);
    }
}
