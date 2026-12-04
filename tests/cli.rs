//! End-to-end tests against fixture homes. Every native location is redirected through env vars,
//! so these never touch real logins. All tokens are fake.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_agentctl");

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    extra: Vec<(String, String)>,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        for d in ["home", "claude", "codex", "pi"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        Env {
            _tmp: tmp,
            root,
            extra: vec![],
        }
    }
    fn store(&self) -> PathBuf {
        self.root.join("store")
    }
    fn claude(&self) -> PathBuf {
        self.root.join("claude")
    }
    fn codex(&self) -> PathBuf {
        self.root.join("codex")
    }
    fn pi(&self) -> PathBuf {
        self.root.join("pi")
    }
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env("AGENTCTL_HOME", self.store())
            .env("CLAUDE_CONFIG_DIR", self.claude())
            .env("CODEX_HOME", self.codex())
            .env("PI_CODING_AGENT_DIR", self.pi())
            .env("AGENTCTL_CLAUDE_STORE", "file")
            .env("AGENTCTL_OFFLINE", "1")
            .env("HOME", self.root.join("home"))
            .env("USERPROFILE", self.root.join("home"))
            .env("AGENTCTL_CLAUDE_BIN", BIN)
            .env("AGENTCTL_CODEX_BIN", BIN)
            .env("AGENTCTL_PI_BIN", BIN)
            .env("PASEO_HOME", self.root.join("paseo"))
            .env("AGENTCTL_PASEO_BIN", BIN)
            .env(
                "AGENTCTL_FAKE_PASEO_OUT",
                self.root.join("paseo-reload.txt"),
            )
            .env_remove("XDG_CONFIG_HOME")
            .stdin(std::process::Stdio::null());
        for (k, v) in &self.extra {
            c.env(k, v);
        }
        c
    }
    fn run(&self, args: &[&str]) -> Output {
        self.cmd(args).output().unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        let out = String::from_utf8_lossy(&o.stdout).to_string();
        let err = String::from_utf8_lossy(&o.stderr).to_string();
        assert!(
            o.status.success(),
            "agentctl {args:?} failed\nstdout:\n{out}\nstderr:\n{err}"
        );
        out + &err
    }
    fn fails(&self, args: &[&str]) -> String {
        let o = self.run(args);
        assert!(
            !o.status.success(),
            "agentctl {args:?} unexpectedly succeeded"
        );
        String::from_utf8_lossy(&o.stderr).to_string()
    }
    fn state(&self) -> Value {
        read(&self.store().join("state.json"))
    }
    fn id_of(&self, name: &str) -> u64 {
        self.state()["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap_or_else(|| panic!("no account {name}"))["id"]
            .as_u64()
            .unwrap()
    }
    /// `state` of a saved account from `list --json`.
    fn state_of(&self, tool: &str, name: &str) -> String {
        let v: Value = serde_json::from_str(&self.ok(&[tool, "list", "--json"])).unwrap();
        v["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|a| a["name"] == name)
            .unwrap_or_else(|| panic!("no account {name} in {v}"))["state"]
            .as_str()
            .unwrap()
            .to_string()
    }
    /// `tool[/provider]` -> active account name, "unsaved" or "logged out", from `status --json`.
    fn status_map(&self, args: &[&str]) -> std::collections::BTreeMap<String, String> {
        let mut a = args.to_vec();
        a.push("--json");
        let v: Value = serde_json::from_str(&self.ok(&a)).unwrap();
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| {
                let key = match s["provider"].as_str() {
                    Some(p) => format!("{}/{p}", s["tool"].as_str().unwrap()),
                    None => s["tool"].as_str().unwrap().to_string(),
                };
                let val = if s["logged_in"] == false {
                    "logged out".to_string()
                } else {
                    s["account"]["name"]
                        .as_str()
                        .unwrap_or("unsaved")
                        .to_string()
                };
                (key, val)
            })
            .collect()
    }
    fn secret(&self, name: &str) -> Value {
        read(
            &self
                .store()
                .join(format!("secrets/{}.json", self.id_of(name))),
        )
    }
}

fn read(p: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .unwrap()
}

fn write(p: &Path, v: &Value) {
    fs::write(p, serde_json::to_string_pretty(v).unwrap()).unwrap();
}

fn jwt(claims: &Value) -> String {
    format!(
        "e30.{}.sig",
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
    )
}

// ---------- Claude ----------

fn claude_login(e: &Env, who: &str, refresh: &str) {
    write(
        &e.claude().join(".credentials.json"),
        &json!({
            "claudeAiOauth": {"accessToken": format!("acc-{who}"), "refreshToken": refresh, "expiresAt": 1, "subscriptionType": "max", "rateLimitTier": "default_claude_max_5x"},
            "mcpOAuth": {"server": {"token": "keep-me"}}
        }),
    );
    let gpath = e.claude().join(".claude.json");
    let mut g = if gpath.exists() {
        read(&gpath)
    } else {
        json!({"numStartups": 7, "projects": {"/x": {"allowedTools": []}}})
    };
    g["oauthAccount"] = json!({"accountUuid": format!("uuid-{who}"), "organizationUuid": "org", "emailAddress": format!("{who}@example.com"), "organizationName": format!("{who} org")});
    write(&gpath, &g);
}

#[test]
fn claude_save_list_switch_writeback_rename_remove() {
    let e = Env::new();
    assert!(
        e.fails(&["claude", "save", "work"])
            .contains("no claude login")
    );

    claude_login(&e, "alice", "r-alice");
    assert!(
        e.ok(&["claude", "save", "work"])
            .contains("alice@example.com")
    );
    claude_login(&e, "bob", "r-bob");
    e.ok(&["claude", "save", "personal"]);
    // name collision without --force
    claude_login(&e, "carol", "r-carol");
    assert!(
        e.fails(&["claude", "save", "work"])
            .contains("already used")
    );
    claude_login(&e, "bob", "r-bob");

    let list = e.ok(&["claude", "list"]);
    assert!(list.contains("work") && list.contains("personal"), "{list}");
    let active_line = list.lines().find(|l| l.contains("personal")).unwrap();
    assert!(active_line.trim_start().starts_with('●'), "{list}");
    assert!(list.contains("Max 5x"), "{list}");
    assert_eq!(e.state_of("claude", "personal"), "active");
    assert_eq!(e.state_of("claude", "work"), "inactive");

    // Claude refreshes bob's token on its own; switching away must save it first.
    claude_login(&e, "bob", "r-bob-rotated");
    let out = e.ok(&["claude", "switch", "work"]);
    assert!(out.contains("Switched claude to 'work'"), "{out}");
    assert_eq!(
        e.secret("personal")["claudeAiOauth"]["refreshToken"],
        "r-bob-rotated"
    );

    let creds = read(&e.claude().join(".credentials.json"));
    assert_eq!(creds["claudeAiOauth"]["refreshToken"], "r-alice");
    assert_eq!(
        creds["mcpOAuth"]["server"]["token"], "keep-me",
        "other credential keys preserved"
    );
    let g = read(&e.claude().join(".claude.json"));
    assert_eq!(g["oauthAccount"]["emailAddress"], "alice@example.com");
    assert_eq!(g["numStartups"], 7, "other .claude.json keys preserved");
    assert!(g["projects"]["/x"].is_object());

    // switching by id, back to the rotated token
    let pid = e.id_of("personal").to_string();
    e.ok(&["claude", "switch", &pid]);
    assert_eq!(
        read(&e.claude().join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-bob-rotated"
    );
    assert!(e.ok(&["claude", "switch", &pid]).contains("already using"));

    // first overwrite of each native file was backed up
    let backups: Vec<_> = fs::read_dir(e.store().join("backups/claude"))
        .unwrap()
        .collect();
    assert!(backups.len() >= 2);

    e.ok(&["claude", "rename", "personal", "bob"]);
    assert_eq!(e.status_map(&["claude", "status"])["claude"], "bob");
    assert!(
        e.fails(&["claude", "rename", "bob", "work"])
            .contains("already used")
    );
    assert!(e.fails(&["claude", "remove", "work"]).contains("--yes"));
    e.ok(&["claude", "remove", "work", "--yes"]);
    assert!(!e.ok(&["claude", "list"]).contains("alice"));
    // live login untouched by remove
    assert_eq!(
        read(&e.claude().join(".claude.json"))["oauthAccount"]["emailAddress"],
        "bob@example.com"
    );
}

#[test]
fn switching_away_from_unsaved_login_keeps_a_copy() {
    let e = Env::new();
    claude_login(&e, "alice", "r-alice");
    e.ok(&["claude", "save", "work"]);
    claude_login(&e, "zed", "r-zed");
    let out = e.ok(&["claude", "switch", "work"]);
    assert!(out.contains("was not saved"), "{out}");
    let kept = fs::read_dir(e.store().join("backups/claude"))
        .unwrap()
        .filter_map(|d| d.ok())
        .any(|d| {
            d.file_name()
                .to_string_lossy()
                .starts_with("unsaved-claude")
        });
    assert!(kept);
}

#[cfg(unix)]
#[test]
fn store_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let e = Env::new();
    claude_login(&e, "alice", "r");
    e.ok(&["claude", "save", "work"]);
    let mode = |p: PathBuf| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(e.store()), 0o700);
    assert_eq!(mode(e.store().join("secrets")), 0o700);
    assert_eq!(mode(e.store().join("secrets/1.json")), 0o600);
    assert_eq!(mode(e.store().join("state.json")), 0o600);
}

// ---------- Codex ----------

fn codex_login(e: &Env, who: &str, refresh: &str, plan: &str) {
    let id = jwt(&json!({
        "email": format!("{who}@example.com"),
        "sub": format!("sub-{who}"),
        "https://api.openai.com/auth": {"chatgpt_user_id": format!("user-{who}"), "chatgpt_account_id": format!("acct-{who}"), "chatgpt_plan_type": plan}
    }));
    write(
        &e.codex().join("auth.json"),
        &json!({"auth_mode": "chatgpt", "OPENAI_API_KEY": null, "tokens": {"id_token": id, "access_token": format!("a-{who}"), "refresh_token": refresh, "account_id": format!("acct-{who}")}, "last_refresh": "2026-01-01T00:00:00Z"}),
    );
}

#[test]
fn codex_save_switch_writeback_dedupe() {
    let e = Env::new();
    codex_login(&e, "alice", "r-alice", "pro");
    e.ok(&["codex", "save", "work"]);
    codex_login(&e, "bob", "r-bob", "plus");
    e.ok(&["codex", "save", "home"]);

    // same identity saved again under another name → no duplicate
    let out = e.ok(&["codex", "save", "other"]);
    assert!(out.contains("already saved as 'home'"), "{out}");
    assert_eq!(e.state()["accounts"].as_array().unwrap().len(), 2);

    let list = e.ok(&["codex", "list"]);
    assert!(
        list.contains("alice@example.com") && list.contains("Pro") && list.contains("Plus"),
        "{list}"
    );

    codex_login(&e, "bob", "r-bob-2", "plus");
    e.ok(&["codex", "use", "work"]);
    assert_eq!(e.secret("home")["tokens"]["refresh_token"], "r-bob-2");
    assert_eq!(
        read(&e.codex().join("auth.json"))["tokens"]["refresh_token"],
        "r-alice"
    );
    let status = e.status_map(&["status"]);
    assert_eq!(status["codex"], "work");
    assert_eq!(status["claude"], "logged out");
    assert!(e.ok(&["status"]).contains("not logged in"));
}

// ---------- pi ----------

fn pi_codex_entry(who: &str, refresh: &str) -> Value {
    let access = jwt(&json!({
        "https://api.openai.com/auth": {"chatgpt_user_id": format!("user-{who}"), "chatgpt_plan_type": "pro"},
        "https://api.openai.com/profile": {"email": format!("{who}@example.com")}
    }));
    json!({"type": "oauth", "access": access, "refresh": refresh, "expires": 1, "accountId": format!("acct-{who}")})
}

fn anthropic_entry(token: &str, refresh: &str) -> Value {
    json!({"type": "oauth", "access": token, "refresh": refresh, "expires": 1})
}

fn pi_set(e: &Env, provider: &str, v: Value) {
    let p = e.pi().join("auth.json");
    let mut doc = if p.exists() { read(&p) } else { json!({}) };
    doc[provider] = v;
    write(&p, &doc);
}

#[test]
fn pi_per_provider_switch_preserves_other_entries() {
    let e = Env::new();
    pi_set(&e, "anthropic", anthropic_entry("acc-A", "ref-A"));
    pi_set(&e, "openai-codex", pi_codex_entry("xena", "r-xena"));
    pi_set(
        &e,
        "xai",
        json!({"type": "oauth", "access": "xai-tok", "refresh": "xai-r", "expires": 1}),
    );

    assert!(e.fails(&["pi", "save", "a"]).contains("--provider"));
    e.ok(&["pi", "save", "claude-a", "--provider", "anthropic"]);
    e.ok(&["pi", "save", "gpt-x", "-p", "openai-codex"]);
    pi_set(&e, "anthropic", anthropic_entry("acc-B", "ref-B"));
    e.ok(&["pi", "save", "claude-b", "--provider", "anthropic"]);
    pi_set(&e, "openai-codex", pi_codex_entry("yuri", "r-yuri"));
    e.ok(&["pi", "save", "gpt-y", "--provider", "openai-codex"]);

    let list = e.ok(&["pi", "list", "--provider", "anthropic"]);
    assert!(
        list.contains("claude-a") && !list.contains("gpt-x"),
        "{list}"
    );

    // anthropic switch touches only the anthropic entry
    e.ok(&["pi", "switch", "claude-a"]);
    let doc = read(&e.pi().join("auth.json"));
    assert_eq!(doc["anthropic"]["refresh"], "ref-A");
    assert_eq!(doc["openai-codex"]["refresh"], "r-yuri");
    assert_eq!(doc["xai"]["refresh"], "xai-r");

    // pi refreshed yuri's token; switching to gpt-x writes it back first
    pi_set(&e, "openai-codex", pi_codex_entry("yuri", "r-yuri-2"));
    e.ok(&["pi", "switch", "gpt-x"]);
    assert_eq!(e.secret("gpt-y")["refresh"], "r-yuri-2");
    let doc = read(&e.pi().join("auth.json"));
    assert_eq!(doc["openai-codex"]["refresh"], "r-xena");
    assert_eq!(doc["anthropic"]["refresh"], "ref-A");

    let status = e.status_map(&["pi", "status"]);
    assert_eq!(status["pi/anthropic"], "claude-a");
    assert_eq!(status["pi/openai-codex"], "gpt-x");
    assert_eq!(status["pi/xai"], "unsaved");
    assert!(
        e.ok(&["pi", "status"])
            .contains("→ agentctl pi save <name> -p xai")
    );
}

/// Minimal HTTP server standing in for api.anthropic.com/api/oauth/profile.
fn mock_profile_server() -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut auth = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if line.to_ascii_lowercase().starts_with("authorization:") {
                    auth = line.trim().to_string();
                }
            }
            let who = if auth.contains("acc-A") {
                Some("A")
            } else if auth.contains("acc-B") {
                Some("B")
            } else {
                None
            };
            let (status, body) = match who {
                Some(w) => ("200 OK", json!({"account": {"uuid": format!("u-{w}"), "email": format!("{w}@anthropic.test"), "has_claude_max": true}, "organization": {"uuid": "o", "name": "Org"}}).to_string()),
                None => ("401 Unauthorized", "{}".to_string()),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://{addr}")
}

#[test]
fn pi_anthropic_identity_via_profile_and_rotation_writeback() {
    let mut e = Env::new();
    e.extra.push(("AGENTCTL_OFFLINE".into(), "0".into()));
    e.extra
        .push(("AGENTCTL_ANTHROPIC_API_BASE".into(), mock_profile_server()));

    pi_set(&e, "anthropic", anthropic_entry("acc-A1", "ref-A1"));
    let out = e.ok(&["pi", "save", "a"]);
    assert!(out.contains("A@anthropic.test"), "{out}");
    pi_set(&e, "anthropic", anthropic_entry("acc-B1", "ref-B1"));
    e.ok(&["pi", "save", "b"]);
    // pi refreshes B: both opaque tokens change; identity resolved online
    pi_set(&e, "anthropic", anthropic_entry("acc-B2", "ref-B2"));
    assert_eq!(e.state_of("pi", "b"), "active");
    assert_eq!(e.state_of("pi", "a"), "inactive");
    e.ok(&["pi", "switch", "a"]);
    assert_eq!(e.secret("b")["refresh"], "ref-B2");
    assert_eq!(
        read(&e.pi().join("auth.json"))["anthropic"]["refresh"],
        "ref-A1"
    );
}

// ---------- exec ----------

fn probe_line<'a>(out: &'a str, key: &str) -> &'a str {
    out.lines()
        .find_map(|l| l.strip_prefix(&format!("{key}=")))
        .unwrap_or_else(|| panic!("no {key}= in {out}"))
}

#[test]
fn codex_exec_uses_profile_and_writes_back() {
    let e = Env::new();
    fs::write(e.codex().join("config.toml"), "model = \"x\"\n").unwrap();
    codex_login(&e, "alice", "r-alice", "pro");
    e.ok(&["codex", "save", "work"]);
    codex_login(&e, "bob", "r-bob", "plus");
    e.ok(&["codex", "save", "home"]);
    let id = e.id_of("work");

    let o = e
        .cmd(&[
            "codex", "exec", "work", "--", "__probe", "codex", "--rotate", "-x", "--exit", "3",
        ])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert_eq!(o.status.code(), Some(3), "exit code propagates: {out}");
    let profile = e.store().join("profiles").join(id.to_string());
    assert_eq!(Path::new(probe_line(&out, "home")), profile);
    assert!(profile.join("config.toml").exists(), "shared config linked");
    assert_eq!(
        read(&profile.join("auth.json"))["tokens"]["refresh_token"],
        "r-alice-x"
    );
    // saved copy got the refreshed token; default login unchanged
    assert_eq!(e.secret("work")["tokens"]["refresh_token"], "r-alice-x");
    assert_eq!(
        read(&e.codex().join("auth.json"))["tokens"]["refresh_token"],
        "r-bob"
    );

    // exec of the already-active account just runs the tool on the default home
    let out = e.ok(&["codex", "exec", "home", "__probe", "codex"]);
    assert_eq!(Path::new(probe_line(&out, "home")), e.codex());
}

#[test]
fn claude_exec_profile_has_account_identity() {
    let e = Env::new();
    fs::write(e.claude().join("settings.json"), "{}").unwrap();
    fs::create_dir_all(e.claude().join("skills")).unwrap();
    claude_login(&e, "alice", "r-alice");
    e.ok(&["claude", "save", "work"]);
    claude_login(&e, "bob", "r-bob");
    e.ok(&["claude", "save", "home"]);

    let out = e.ok(&[
        "claude", "exec", "work", "--", "__probe", "claude", "--rotate", "-z",
    ]);
    let profile = PathBuf::from(probe_line(&out, "home"));
    assert!(profile.starts_with(e.store()));
    let g = read(&profile.join(".claude.json"));
    assert_eq!(g["oauthAccount"]["emailAddress"], "alice@example.com");
    assert_eq!(g["numStartups"], 7);
    assert!(profile.join("settings.json").exists() && profile.join("skills").exists());
    assert_eq!(
        e.secret("work")["claudeAiOauth"]["refreshToken"],
        "r-alice-z"
    );
    assert_eq!(
        read(&e.claude().join(".claude.json"))["oauthAccount"]["emailAddress"],
        "bob@example.com"
    );
    assert_eq!(
        read(&e.claude().join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-bob"
    );
}

#[test]
fn pi_exec_merges_refreshed_other_providers_back() {
    let e = Env::new();
    fs::write(e.pi().join("settings.json"), "{}").unwrap();
    pi_set(&e, "anthropic", anthropic_entry("acc-A", "ref-A"));
    pi_set(
        &e,
        "xai",
        json!({"type": "oauth", "access": "xai-tok", "refresh": "xai-r", "expires": 1}),
    );
    e.ok(&["pi", "save", "a", "--provider", "anthropic"]);
    pi_set(&e, "anthropic", anthropic_entry("acc-B", "ref-B"));
    e.ok(&["pi", "save", "b", "--provider", "anthropic"]);

    let out = e.ok(&[
        "pi",
        "exec",
        "a",
        "--",
        "__probe",
        "pi",
        "--provider",
        "anthropic",
        "--rotate",
        "-n",
        "--rotate-other",
        "xai",
    ]);
    let profile = PathBuf::from(probe_line(&out, "home"));
    assert!(profile.join("settings.json").exists());
    assert_eq!(e.secret("a")["refresh"], "ref-A-n");
    let live = read(&e.pi().join("auth.json"));
    assert_eq!(
        live["anthropic"]["refresh"], "ref-B",
        "default anthropic login unchanged"
    );
    assert_eq!(
        live["xai"]["refresh"], "xai-r-n",
        "refreshed shared provider carried back"
    );
}

// ---------- macOS Keychain (opt-in: AGENTCTL_TEST_KEYCHAIN=1, used in CI with a throwaway keychain) ----------

#[cfg(target_os = "macos")]
mod keychain {
    use super::*;
    use sha2::{Digest, Sha256};

    fn service(dir: &Path) -> String {
        let d = Sha256::digest(dir.as_os_str().to_string_lossy().as_bytes());
        format!(
            "Claude Code-credentials-{:02x}{:02x}{:02x}{:02x}",
            d[0], d[1], d[2], d[3]
        )
    }
    fn user() -> String {
        std::env::var("USER").unwrap()
    }
    fn kc_write(svc: &str, v: &Value) {
        let st = Command::new("security")
            .args([
                "add-generic-password",
                "-U",
                "-s",
                svc,
                "-a",
                &user(),
                "-w",
                &v.to_string(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
    }
    fn kc_read(svc: &str) -> Option<Value> {
        let o = Command::new("security")
            .args(["find-generic-password", "-s", svc, "-a", &user(), "-w"])
            .output()
            .unwrap();
        o.status
            .success()
            .then(|| serde_json::from_slice(&o.stdout).unwrap())
    }
    fn kc_delete(svc: &str) {
        let _ = Command::new("security")
            .args(["delete-generic-password", "-s", svc, "-a", &user()])
            .output();
    }
    fn login(e: &Env, who: &str, refresh: &str) {
        kc_write(
            &service(&e.claude()),
            &json!({"claudeAiOauth": {"accessToken": format!("acc-{who}"), "refreshToken": refresh, "subscriptionType": "pro"}}),
        );
        write(
            &e.claude().join(".claude.json"),
            &json!({"keep": 1, "oauthAccount": {"accountUuid": format!("u-{who}"), "emailAddress": format!("{who}@example.com")}}),
        );
    }

    #[test]
    fn claude_keychain_switch_and_exec() {
        if std::env::var("AGENTCTL_TEST_KEYCHAIN").as_deref() != Ok("1") {
            eprintln!("skipping: AGENTCTL_TEST_KEYCHAIN!=1");
            return;
        }
        let mut e = Env::new();
        e.extra
            .push(("AGENTCTL_CLAUDE_STORE".into(), "keychain".into()));
        // `security` finds the user's keychains through $HOME; keep the real one.
        e.extra
            .push(("HOME".into(), std::env::var("HOME").unwrap()));
        let live = service(&e.claude());
        login(&e, "alice", "r-alice");
        e.ok(&["claude", "save", "work"]);
        login(&e, "bob", "r-bob");
        e.ok(&["claude", "save", "home"]);
        assert!(!e.claude().join(".credentials.json").exists());

        e.ok(&["claude", "switch", "work"]);
        assert_eq!(
            kc_read(&live).unwrap()["claudeAiOauth"]["refreshToken"],
            "r-alice"
        );
        assert_eq!(
            read(&e.claude().join(".claude.json"))["oauthAccount"]["emailAddress"],
            "alice@example.com"
        );

        let out = e.ok(&[
            "claude", "exec", "home", "--", "__probe", "claude", "--rotate", "-k",
        ]);
        let profile = PathBuf::from(probe_line(&out, "home"));
        let psvc = service(&profile);
        assert_eq!(
            kc_read(&psvc).unwrap()["claudeAiOauth"]["refreshToken"],
            "r-bob-k"
        );
        assert_eq!(e.secret("home")["claudeAiOauth"]["refreshToken"], "r-bob-k");
        assert_eq!(
            kc_read(&live).unwrap()["claudeAiOauth"]["refreshToken"],
            "r-alice"
        );

        e.ok(&["claude", "remove", "home", "--yes"]);
        assert!(
            kc_read(&psvc).is_none(),
            "profile keychain item removed with the account"
        );

        // login: the fake harness writes the temp home's keychain item; agentctl saves it and
        // deletes the item together with the temp home.
        let (out, _) = e.login_ok("claude", "carol", &["claude", "login", "carol"]);
        assert!(out.contains("carol@example.com"), "{out}");
        assert_eq!(
            e.secret("carol")["claudeAiOauth"]["refreshToken"],
            "r-carol"
        );
        assert!(e.tmp_empty());
        let dump = Command::new("security")
            .arg("dump-keychain")
            .output()
            .unwrap();
        let dump = String::from_utf8_lossy(&dump.stdout);
        let live_svc = format!("\"{live}\"");
        let leftovers = dump
            .lines()
            .filter(|l| l.contains("Claude Code-credentials-") && !l.contains(&live_svc))
            .count();
        assert_eq!(
            leftovers, 0,
            "temporary login keychain item removed:\n{dump}"
        );
        assert_eq!(
            kc_read(&live).unwrap()["claudeAiOauth"]["refreshToken"],
            "r-alice"
        );
        kc_delete(&live);
    }
}

// ---------- remove / rename for codex and pi ----------

#[test]
fn codex_rename_and_remove() {
    let e = Env::new();
    codex_login(&e, "alice", "r-alice", "pro");
    e.ok(&["codex", "save", "work"]);
    codex_login(&e, "bob", "r-bob", "plus");
    e.ok(&["codex", "save", "home"]);
    let work_id = e.id_of("work").to_string();

    // rename by name and by id; collisions and invalid names rejected
    e.ok(&["codex", "rename", "home", "personal"]);
    assert!(
        e.fails(&["codex", "rename", "personal", "work"])
            .contains("already used")
    );
    assert!(
        e.fails(&["codex", "rename", "personal", "123"])
            .contains("invalid name")
    );
    e.ok(&["codex", "mv", &work_id, "job"]);
    let list = e.ok(&["codex", "list"]);
    assert!(
        list.contains("job") && list.contains("personal") && !list.contains("home"),
        "{list}"
    );
    assert_eq!(e.status_map(&["codex", "status"])["codex"], "personal");
    // renamed account still switches and keeps its credential
    e.ok(&["codex", "switch", "job"]);
    assert_eq!(
        read(&e.codex().join("auth.json"))["tokens"]["refresh_token"],
        "r-alice"
    );

    // remove needs --yes non-interactively; live login is untouched
    assert!(e.fails(&["codex", "remove", "job"]).contains("--yes"));
    e.ok(&["codex", "rm", &work_id, "--yes"]);
    assert!(!e.store().join(format!("secrets/{work_id}.json")).exists());
    let list = e.ok(&["codex", "list"]);
    assert!(!list.contains("job") && list.contains("personal"), "{list}");
    assert_eq!(
        read(&e.codex().join("auth.json"))["tokens"]["refresh_token"],
        "r-alice"
    );
    assert!(
        e.fails(&["codex", "remove", "job", "--yes"])
            .contains("no saved codex account")
    );
    // the now-unsaved live login is reported as such
    assert_eq!(e.status_map(&["codex", "status"])["codex"], "unsaved");
    assert!(e.ok(&["codex", "status"]).contains("not saved"));
}

#[test]
fn pi_rename_and_remove_provider_accounts() {
    let e = Env::new();
    pi_set(&e, "anthropic", anthropic_entry("acc-A", "ref-A"));
    pi_set(&e, "openai-codex", pi_codex_entry("xena", "r-xena"));
    e.ok(&["pi", "save", "claude-a", "--provider", "anthropic"]);
    e.ok(&["pi", "save", "gpt-x", "--provider", "openai-codex"]);
    pi_set(&e, "anthropic", anthropic_entry("acc-B", "ref-B"));
    e.ok(&["pi", "save", "claude-b", "--provider", "anthropic"]);

    // names are unique across pi providers
    assert!(
        e.fails(&["pi", "rename", "claude-a", "gpt-x"])
            .contains("already used")
    );
    e.ok(&["pi", "rename", "claude-a", "anthropic-work"]);
    let list = e.ok(&["pi", "list", "--provider", "anthropic"]);
    assert!(
        list.contains("anthropic-work") && list.contains("claude-b") && !list.contains("gpt-x"),
        "{list}"
    );
    e.ok(&["pi", "switch", "anthropic-work"]);
    let doc = read(&e.pi().join("auth.json"));
    assert_eq!(doc["anthropic"]["refresh"], "ref-A");
    assert_eq!(doc["openai-codex"]["refresh"], "r-xena");

    // removing a provider-specific account only drops that saved account
    let gid = e.id_of("gpt-x").to_string();
    e.ok(&["pi", "remove", &gid, "--yes"]);
    let list = e.ok(&["pi", "list"]);
    assert!(
        !list.contains("gpt-x") && list.contains("anthropic-work") && list.contains("claude-b"),
        "{list}"
    );
    let doc = read(&e.pi().join("auth.json"));
    assert_eq!(
        doc["openai-codex"]["refresh"], "r-xena",
        "live entry untouched by remove"
    );
    assert_eq!(doc["anthropic"]["refresh"], "ref-A");
    let status = e.status_map(&["pi", "status"]);
    assert_eq!(status["pi/openai-codex"], "unsaved");
    assert_eq!(status["pi/anthropic"], "anthropic-work");

    // removing the active anthropic account leaves the other anthropic account switchable
    e.ok(&["pi", "remove", "anthropic-work", "--yes"]);
    e.ok(&["pi", "switch", "claude-b"]);
    assert_eq!(
        read(&e.pi().join("auth.json"))["anthropic"]["refresh"],
        "ref-B"
    );
    assert_eq!(e.state()["accounts"].as_array().unwrap().len(), 1);
}

// ---------- login ----------

impl Env {
    /// Run `agentctl <args>` with the fake harness signing in as `who`.
    fn login_as(&self, tool: &str, who: &str, args: &[&str]) -> (Output, Vec<String>) {
        let args_out = self.root.join("login-args.txt");
        let _ = fs::remove_file(&args_out);
        let o = self
            .cmd(args)
            .env("AGENTCTL_FAKE_HARNESS", tool)
            .env("AGENTCTL_FAKE_WHO", who)
            .env("AGENTCTL_FAKE_ARGS_OUT", &args_out)
            .output()
            .unwrap();
        let seen = fs::read_to_string(&args_out)
            .map(|s| s.lines().map(String::from).collect())
            .unwrap_or_default();
        (o, seen)
    }
    fn login_ok(&self, tool: &str, who: &str, args: &[&str]) -> (String, Vec<String>) {
        let (o, seen) = self.login_as(tool, who, args);
        let out =
            String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "agentctl {args:?} failed:\n{out}");
        (out, seen)
    }
    fn tmp_empty(&self) -> bool {
        fs::read_dir(self.store().join("tmp")).map_or(true, |mut d| d.next().is_none())
    }
}

#[test]
fn codex_login_saves_without_touching_default() {
    let e = Env::new();
    codex_login(&e, "alice", "r-alice", "pro");
    e.ok(&["codex", "save", "work"]);
    let before = fs::read(e.codex().join("auth.json")).unwrap();

    let (out, seen) = e.login_ok("codex", "bob", &["codex", "login", "home", "--headless"]);
    assert!(
        out.contains("Saved codex account 'home'") && out.contains("bob@example.com"),
        "{out}"
    );
    assert_eq!(
        seen,
        [
            "login",
            "-c",
            "cli_auth_credentials_store=\"file\"",
            "--device-auth"
        ]
    );
    assert_eq!(
        fs::read(e.codex().join("auth.json")).unwrap(),
        before,
        "default login untouched"
    );
    assert_eq!(e.secret("home")["tokens"]["refresh_token"], "r-bob");
    assert_eq!(e.state_of("codex", "home"), "inactive");
    assert_eq!(e.state_of("codex", "work"), "active");
    assert!(e.tmp_empty(), "temporary login home removed");

    // signing in again as an already-saved account refreshes it instead of duplicating
    let (out, _) = e.login_ok("codex", "bob", &["codex", "login", "other"]);
    assert!(out.contains("already saved as 'home'"), "{out}");
    assert_eq!(e.state()["accounts"].as_array().unwrap().len(), 2);

    // a different account under an existing name needs --force
    let (o, _) = e.login_as("codex", "carol", &["codex", "login", "home"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("--force"));
    assert_eq!(e.secret("home")["tokens"]["refresh_token"], "r-bob");
    e.login_ok("codex", "carol", &["codex", "login", "home", "--force"]);
    assert_eq!(e.secret("home")["tokens"]["refresh_token"], "r-carol");
    assert!(e.tmp_empty());
}

#[test]
fn claude_login_with_switch_and_passthrough_args() {
    let e = Env::new();
    claude_login(&e, "alice", "r-alice");
    e.ok(&["claude", "save", "work"]);

    let (out, seen) = e.login_ok(
        "claude",
        "bob",
        &[
            "claude",
            "login",
            "personal",
            "--switch",
            "--",
            "--email",
            "bob@example.com",
        ],
    );
    assert_eq!(seen, ["auth", "login", "--email", "bob@example.com"]);
    assert!(out.contains("Switched claude to 'personal'"), "{out}");
    let g = read(&e.claude().join(".claude.json"));
    assert_eq!(g["oauthAccount"]["emailAddress"], "bob@example.com");
    assert_eq!(g["numStartups"], 7, "other .claude.json keys preserved");
    assert_eq!(
        read(&e.claude().join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-bob"
    );
    assert_eq!(e.state_of("claude", "personal"), "active");
    assert!(e.tmp_empty());
}

#[test]
fn login_of_active_account_refreshes_default_login() {
    let e = Env::new();
    codex_login(&e, "alice", "r-old", "pro");
    e.ok(&["codex", "save", "work"]);
    let (out, _) = e.login_ok("codex", "alice", &["codex", "login", "work"]);
    assert!(out.contains("active codex login"), "{out}");
    assert_eq!(
        read(&e.codex().join("auth.json"))["tokens"]["refresh_token"],
        "r-alice"
    );
    assert_eq!(e.secret("work")["tokens"]["refresh_token"], "r-alice");
}

#[test]
fn pi_login_requires_provider_and_saves_one_entry() {
    let e = Env::new();
    pi_set(&e, "anthropic", anthropic_entry("acc-A", "ref-A"));
    pi_set(
        &e,
        "xai",
        json!({"type": "oauth", "access": "x", "refresh": "xr", "expires": 1}),
    );
    let before = fs::read(e.pi().join("auth.json")).unwrap();

    assert!(e.fails(&["pi", "login", "gpt"]).contains("--provider"));
    let (out, seen) = e.login_ok(
        "pi",
        "yuri",
        &["pi", "login", "gpt", "-p", "openai-codex", "--no-browser"],
    );
    assert_eq!(seen, ["auth", "login", "openai-codex", "--no-browser"]);
    assert!(out.contains("yuri@example.com"), "{out}");
    assert_eq!(
        fs::read(e.pi().join("auth.json")).unwrap(),
        before,
        "default auth.json untouched"
    );
    let saved = e.secret("gpt");
    assert_eq!(saved["refresh"], "r-yuri");
    assert!(
        saved.get("anthropic").is_none(),
        "only the provider entry is saved"
    );

    // switching it in adds the provider and keeps the others
    e.ok(&["pi", "switch", "gpt"]);
    let doc = read(&e.pi().join("auth.json"));
    assert_eq!(doc["openai-codex"]["refresh"], "r-yuri");
    assert_eq!(doc["anthropic"]["refresh"], "ref-A");
    assert_eq!(doc["xai"]["refresh"], "xr");
    assert!(e.tmp_empty());
}

#[test]
fn failed_login_saves_nothing_and_cleans_up() {
    let e = Env::new();
    let o = e
        .cmd(&["codex", "login", "x"])
        .env("AGENTCTL_FAKE_HARNESS", "codex")
        .env("AGENTCTL_FAKE_EXIT", "3")
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("nothing was saved"));
    // exited 0 but wrote no credential
    let (o, _) = e.login_as("codex", "", &["codex", "login", "x"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("credential was written"));
    assert!(
        !e.store().join("state.json").exists()
            || e.state()["accounts"].as_array().unwrap().is_empty()
    );
    assert!(e.tmp_empty());
    assert!(
        e.fails(&["claude", "login", "x", "-p", "anthropic"])
            .contains("only applies to pi")
    );

    // leftovers from a killed login are swept once they are stale
    #[cfg(unix)]
    {
        let stale = e.store().join("tmp/login-1-1");
        fs::create_dir_all(&stale).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        fs::File::open(&stale).unwrap().set_modified(old).unwrap();
        let fresh = e.store().join("tmp/login-2-2");
        fs::create_dir_all(&fresh).unwrap();
        let _ = e.login_as("codex", "", &["codex", "login", "y"]);
        assert!(!stale.exists(), "stale login home swept");
        assert!(fresh.exists(), "recent login home left alone");
    }
}

// ---------- Paseo ----------

impl Env {
    fn paseo_cfg(&self) -> PathBuf {
        self.root.join("paseo/config.json")
    }
    fn with_paseo(&self) {
        fs::create_dir_all(self.root.join("paseo")).unwrap();
        write(
            &self.paseo_cfg(),
            &json!({"version": 1, "daemon": {"listen": "127.0.0.1:6767"},
                    "agents": {"providers": {"mine": {"extends": "claude", "label": "Mine"}}}}),
        );
    }
    fn providers(&self) -> serde_json::Map<String, Value> {
        read(&self.paseo_cfg())["agents"]["providers"]
            .as_object()
            .unwrap()
            .clone()
    }
    fn reloaded(&self) -> bool {
        fs::read_to_string(self.root.join("paseo-reload.txt")).is_ok_and(|s| s == "daemon reload")
    }
}

#[test]
fn paseo_absent_is_left_alone() {
    let e = Env::new();
    codex_login(&e, "alice", "r-alice", "pro");
    let out = e.ok(&["codex", "save", "work"]);
    assert!(!out.contains("Paseo"), "{out}");
    assert!(!e.root.join("paseo").exists());
    assert!(e.fails(&["paseo", "sync"]).contains("Paseo not found"));
}

#[test]
fn paseo_sync_entries_follow_accounts() {
    let e = Env::new();
    e.with_paseo();
    claude_login(&e, "alice", "r-alice");
    let out = e.ok(&["claude", "save", "work"]);
    assert!(
        out.contains("Paseo providers: 1 added (Paseo reloaded)"),
        "{out}"
    );
    assert!(e.reloaded());
    let id = e.id_of("work");
    let pid = format!("agentctl-claude-{id}");
    let p = e.providers();
    assert_eq!(p["mine"]["label"], "Mine", "user entries preserved");
    assert_eq!(p[&pid]["extends"], "claude");
    assert_eq!(p[&pid]["label"], "Claude · work");
    let profile = e.store().join("profiles").join(id.to_string());
    assert_eq!(
        Path::new(p[&pid]["env"]["CLAUDE_CONFIG_DIR"].as_str().unwrap()),
        profile
    );
    // the profile home is ready to use directly
    assert_eq!(
        read(&profile.join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-alice"
    );
    assert_eq!(
        read(&profile.join(".claude.json"))["oauthAccount"]["emailAddress"],
        "alice@example.com"
    );
    assert_eq!(read(&e.paseo_cfg())["daemon"]["listen"], "127.0.0.1:6767");

    // user tweaks in Paseo survive; rename keeps the id and updates the label
    let mut cfg = read(&e.paseo_cfg());
    cfg["agents"]["providers"][&pid]["order"] = json!(3);
    write(&e.paseo_cfg(), &cfg);
    let out = e.ok(&["claude", "rename", "work", "job"]);
    assert!(out.contains("1 updated"), "{out}");
    let p = e.providers();
    assert_eq!(p[&pid]["label"], "Claude · job");
    assert_eq!(p[&pid]["order"], 3);

    // pi account entry uses PI_CODING_AGENT_DIR and names the provider
    pi_set(&e, "anthropic", anthropic_entry("acc-A", "ref-A"));
    e.ok(&["pi", "save", "airez"]);
    let pi_id = format!("agentctl-pi-{}", e.id_of("airez"));
    let p = e.providers();
    assert_eq!(p[&pi_id]["label"], "pi · airez (anthropic)");
    assert!(p[&pi_id]["env"]["PI_CODING_AGENT_DIR"].is_string());

    // remove drops the entry
    let out = e.ok(&["claude", "remove", "job", "--yes"]);
    assert!(out.contains("1 removed"), "{out}");
    assert!(!e.providers().contains_key(&pid));

    // off removes everything agentctl added and disables auto sync
    let out = e.ok(&["paseo", "off"]);
    assert!(out.contains("Removed 1"), "{out}");
    assert_eq!(e.providers().keys().collect::<Vec<_>>(), ["mine"]);
    pi_set(&e, "anthropic", anthropic_entry("acc-B", "ref-B"));
    e.ok(&["pi", "save", "other"]);
    assert_eq!(e.providers().len(), 1, "no auto sync while off");
    assert!(e.ok(&["paseo", "status"]).contains("off"));
    // sync turns it back on
    let out = e.ok(&["paseo", "sync"]);
    assert!(out.contains("2 added"), "{out}");
    assert_eq!(e.providers().len(), 3);
    assert!(
        e.ok(&["paseo", "status"])
            .contains("pi · other (anthropic)")
    );
}

#[test]
fn paseo_auto_sync_after_login() {
    let e = Env::new();
    e.with_paseo();
    let (out, _) = e.login_ok("codex", "bob", &["codex", "login", "home"]);
    assert!(out.contains("Paseo providers: 1 added"), "{out}");
    let pid = format!("agentctl-codex-{}", e.id_of("home"));
    assert_eq!(e.providers()[&pid]["label"], "Codex · home");
    assert!(
        e.providers()[&pid]["description"]
            .as_str()
            .unwrap()
            .contains("bob@example.com")
    );
}

/// A tool running in a profile home (as Paseo does) refreshes its token while agentctl is not
/// running; the next agentctl command must carry that refresh over instead of reusing the stale
/// saved copy.
#[test]
fn profile_refresh_outside_agentctl_is_not_lost() {
    let e = Env::new();
    e.with_paseo();
    claude_login(&e, "alice", "r-alice");
    e.ok(&["claude", "save", "work"]);
    claude_login(&e, "bob", "r-bob");
    e.ok(&["claude", "save", "home"]);
    let profile = e.store().join("profiles").join(e.id_of("work").to_string());

    // "Paseo" runs claude for 'work' directly in the profile home and it refreshes.
    let o = Command::new(BIN)
        .args(["__probe", "claude", "--rotate", "-paseo"])
        .env("CLAUDE_CONFIG_DIR", &profile)
        .env("AGENTCTL_CLAUDE_STORE", "file")
        .output()
        .unwrap();
    assert!(o.status.success());
    assert_eq!(
        read(&profile.join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-alice-paseo"
    );
    assert_eq!(
        e.secret("work")["claudeAiOauth"]["refreshToken"],
        "r-alice",
        "store not updated yet"
    );

    // switching to 'work' must use the refreshed token, not the stale saved one
    e.ok(&["claude", "switch", "work"]);
    assert_eq!(
        read(&e.claude().join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-alice-paseo"
    );
    assert_eq!(
        e.secret("work")["claudeAiOauth"]["refreshToken"],
        "r-alice-paseo"
    );

    // and a refresh in the default login flows back into the profile on the next sync
    claude_login(&e, "alice", "r-alice-default");
    let mut creds = read(&e.claude().join(".credentials.json"));
    creds["claudeAiOauth"]["expiresAt"] = json!(5000);
    write(&e.claude().join(".credentials.json"), &creds);
    e.ok(&["paseo", "sync"]);
    assert_eq!(
        read(&profile.join(".credentials.json"))["claudeAiOauth"]["refreshToken"],
        "r-alice-default"
    );
}

#[test]
fn profile_refresh_of_active_account_reaches_default_login() {
    let e = Env::new();
    e.with_paseo();
    codex_login(&e, "alice", "r-alice", "pro");
    e.ok(&["codex", "save", "work"]); // active and synced to Paseo
    let profile = e.store().join("profiles").join(e.id_of("work").to_string());
    let o = Command::new(BIN)
        .args(["__probe", "codex", "--rotate", "-p"])
        .env("CODEX_HOME", &profile)
        .output()
        .unwrap();
    assert!(o.status.success());
    e.ok(&["paseo", "sync"]);
    assert_eq!(e.secret("work")["tokens"]["refresh_token"], "r-alice-p");
    assert_eq!(
        read(&e.codex().join("auth.json"))["tokens"]["refresh_token"],
        "r-alice-p"
    );
    let backups: Vec<_> = fs::read_dir(e.store().join("backups/paseo"))
        .unwrap()
        .collect();
    assert_eq!(backups.len(), 1, "Paseo config backed up once");
}
