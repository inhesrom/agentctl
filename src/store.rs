//! agentctl's own store:
//!
//! ```text
//! <root>/state.json          account metadata, observed identities, bookkeeping (no secrets)
//! <root>/secrets/<id>.json   saved credential per account (0600)
//! <root>/backups/<tool>/     copies of native files taken before agentctl overwrote them
//! <root>/profiles/<id>/      per-account harness homes used by `exec`
//! ```

use crate::fsutil::{self, ensure_private_dir, now_secs, read_json, write_json};
use crate::tools::{Meta, Slot, Tool};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Account {
    pub id: u32,
    pub tool: Tool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub name: String,
    #[serde(flatten)]
    pub meta: Meta,
    /// Fingerprint of the saved credential.
    pub fingerprint: String,
    pub created: u64,
    pub updated: u64,
    /// Fingerprints both the profile home and the store/default login had at the last sync,
    /// keyed by `self` (the account's credential) or `pi:<provider>` (other pi providers).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sync: BTreeMap<String, String>,
}

impl Account {
    pub fn slot(&self) -> Slot {
        Slot::new(self.tool, self.provider.clone())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Observed {
    pub fingerprint: String,
    #[serde(flatten)]
    pub meta: Meta,
}

/// What agentctl last put into a live slot.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LastWrite {
    pub id: u32,
    pub fingerprint: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    pub next_id: u32,
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// Identity cache keyed by credential fingerprint (avoids repeated network lookups).
    #[serde(default)]
    pub observed: Vec<Observed>,
    #[serde(default)]
    pub last: BTreeMap<String, LastWrite>,
    /// Native locations already backed up once.
    #[serde(default)]
    pub backed_up: Vec<String>,
    /// Paseo provider ids agentctl created in Paseo's config.json.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paseo_managed: Vec<String>,
    /// `Some(false)` after `agentctl paseo off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paseo_auto: Option<bool>,
}

impl Default for State {
    fn default() -> Self {
        State {
            version: 1,
            next_id: 1,
            accounts: vec![],
            observed: vec![],
            last: BTreeMap::new(),
            backed_up: vec![],
            paseo_managed: vec![],
            paseo_auto: None,
        }
    }
}

const OBSERVED_CAP: usize = 64;

pub struct Store {
    pub root: PathBuf,
    pub state: State,
    _lock: Lock,
}

struct Lock(PathBuf);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn acquire_lock(root: &Path) -> Result<Lock> {
    let path = root.join(".lock");
    let start = Instant::now();
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => return Ok(Lock(path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let stale = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .is_some_and(|age| age > Duration::from_secs(60));
                if stale {
                    let _ = fs::remove_file(&path);
                    continue;
                }
                if start.elapsed() > Duration::from_secs(10) {
                    bail!(
                        "agentctl store is locked by another process (remove {} if stale)",
                        path.display()
                    );
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(e).with_context(|| format!("locking {}", path.display())),
        }
    }
}

pub fn valid_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '@' | '+'))
        || name.starts_with('.')
    {
        bail!("invalid name '{name}': use letters, digits and - _ . @ + (max 64)");
    }
    if name.chars().all(|c| c.is_ascii_digit()) {
        bail!("invalid name '{name}': names cannot be all digits (those are ids)");
    }
    Ok(())
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim_matches('_')
        .to_string()
}

impl Store {
    pub fn open() -> Result<Store> {
        Self::open_at(crate::paths::store_root()?)
    }

    pub fn open_at(root: PathBuf) -> Result<Store> {
        ensure_private_dir(&root)?;
        let lock = acquire_lock(&root)?;
        let state = match read_json(&root.join("state.json"))? {
            Some(v) => serde_json::from_value(v).context("state.json is corrupt")?,
            None => State::default(),
        };
        if state.version > 1 {
            bail!("state.json was written by a newer agentctl; run `agentctl update`");
        }
        Ok(Store {
            root,
            state,
            _lock: lock,
        })
    }

    pub fn save(&self) -> Result<()> {
        let v = serde_json::to_value(&self.state)?;
        write_json(&self.root.join("state.json"), &v, true)
    }

    fn secret_path(&self, id: u32) -> PathBuf {
        self.root.join("secrets").join(format!("{id}.json"))
    }

    pub fn profile_dir(&self, id: u32) -> PathBuf {
        self.root.join("profiles").join(id.to_string())
    }

    pub fn read_secret(&self, id: u32) -> Result<Value> {
        read_json(&self.secret_path(id))?
            .with_context(|| format!("saved credential for account {id} is missing"))
    }

    pub fn write_secret(&self, id: u32, v: &Value) -> Result<()> {
        ensure_private_dir(&self.root.join("secrets"))?;
        write_json(&self.secret_path(id), v, true)
    }

    pub fn accounts(&self, tool: Tool) -> impl Iterator<Item = &Account> {
        self.state.accounts.iter().filter(move |a| a.tool == tool)
    }

    pub fn in_slot<'a>(&'a self, slot: &'a Slot) -> impl Iterator<Item = &'a Account> {
        self.state
            .accounts
            .iter()
            .filter(move |a| a.tool == slot.tool && a.provider == slot.provider)
    }

    pub fn get(&self, id: u32) -> Option<&Account> {
        self.state.accounts.iter().find(|a| a.id == id)
    }

    pub fn get_mut(&mut self, id: u32) -> Option<&mut Account> {
        self.state.accounts.iter_mut().find(|a| a.id == id)
    }

    pub fn by_name(&self, tool: Tool, name: &str) -> Option<&Account> {
        self.accounts(tool).find(|a| a.name == name)
    }

    /// Resolve `<id|name>` within a tool (optionally a pi provider).
    pub fn resolve(&self, tool: Tool, target: &str, provider: Option<&str>) -> Result<Account> {
        let matches = |a: &&Account| provider.is_none_or(|p| a.provider.as_deref() == Some(p));
        let found = if let Ok(id) = target.parse::<u32>() {
            self.accounts(tool).filter(matches).find(|a| a.id == id)
        } else {
            self.accounts(tool)
                .filter(matches)
                .find(|a| a.name == target)
        };
        match found {
            Some(a) => Ok(a.clone()),
            None => bail!("no saved {tool} account '{target}' (see `agentctl {tool} list`)"),
        }
    }

    pub fn add(&mut self, slot: &Slot, name: &str, meta: Meta, secret: &Value) -> Result<u32> {
        let id = self.state.next_id;
        self.write_secret(id, secret)?;
        self.state.next_id += 1;
        let now = now_secs();
        self.state.accounts.push(Account {
            id,
            tool: slot.tool,
            provider: slot.provider.clone(),
            name: name.to_string(),
            meta,
            fingerprint: crate::tools::fingerprint(secret),
            created: now,
            updated: now,
            sync: BTreeMap::new(),
        });
        Ok(id)
    }

    /// Replace an account's saved credential. Metadata fields that are known in `meta` win.
    pub fn update_secret(&mut self, id: u32, secret: &Value, meta: &Meta) -> Result<()> {
        self.write_secret(id, secret)?;
        let a = self.get_mut(id).context("account vanished")?;
        a.fingerprint = crate::tools::fingerprint(secret);
        if meta.identity.is_some() {
            a.meta.identity = meta.identity.clone();
        }
        if meta.email.is_some() {
            a.meta.email = meta.email.clone();
        }
        if meta.plan.is_some() {
            a.meta.plan = meta.plan.clone();
        }
        if meta.org.is_some() {
            a.meta.org = meta.org.clone();
        }
        a.updated = now_secs();
        Ok(())
    }

    pub fn remove(&mut self, id: u32) -> Result<()> {
        let _ = fs::remove_file(self.secret_path(id));
        let profile = self.profile_dir(id);
        if profile.exists() {
            // Remove links without following them, then the directory.
            fs::remove_dir_all(&profile)
                .with_context(|| format!("removing {}", profile.display()))?;
        }
        self.state.accounts.retain(|a| a.id != id);
        self.state.last.retain(|_, l| l.id != id);
        Ok(())
    }

    pub fn observed(&self, fp: &str) -> Option<Meta> {
        self.state
            .observed
            .iter()
            .find(|o| o.fingerprint == fp)
            .map(|o| o.meta.clone())
    }

    pub fn observe(&mut self, fp: &str, meta: &Meta) {
        if meta.identity.is_none() {
            return;
        }
        self.state.observed.retain(|o| o.fingerprint != fp);
        self.state.observed.push(Observed {
            fingerprint: fp.to_string(),
            meta: meta.clone(),
        });
        let n = self.state.observed.len();
        if n > OBSERVED_CAP {
            self.state.observed.drain(..n - OBSERVED_CAP);
        }
    }

    /// Back up a native location the first time agentctl overwrites it.
    pub fn backup_once(&mut self, tool: Tool, location: &str, contents: &[u8]) -> Result<()> {
        self.backup_once_in(tool.name(), location, contents)
    }

    /// Like `backup_once`, into `backups/<category>/`.
    pub fn backup_once_in(
        &mut self,
        category: &str,
        location: &str,
        contents: &[u8],
    ) -> Result<()> {
        if self.state.backed_up.iter().any(|l| l == location) {
            return Ok(());
        }
        self.backup_in(category, location, contents)?;
        self.state.backed_up.push(location.to_string());
        Ok(())
    }

    pub fn backup_always(&self, tool: Tool, location: &str, contents: &[u8]) -> Result<PathBuf> {
        self.backup_in(tool.name(), location, contents)
    }

    fn backup_in(&self, category: &str, location: &str, contents: &[u8]) -> Result<PathBuf> {
        let dir = self.root.join("backups").join(category);
        ensure_private_dir(&dir)?;
        let mut name = format!("{}.{}.bak", sanitize(location), now_secs());
        let mut n = 1;
        while dir.join(&name).exists() {
            name = format!("{}.{}-{n}.bak", sanitize(location), now_secs());
            n += 1;
        }
        let path = dir.join(name);
        fsutil::write_atomic(&path, contents, true)?;
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn slot() -> Slot {
        Slot::new(Tool::Codex, None)
    }

    #[test]
    fn crud_and_persistence() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("store");
        {
            let mut s = Store::open_at(root.clone()).unwrap();
            let id = s
                .add(
                    &slot(),
                    "work",
                    Meta {
                        email: Some("a@b".into()),
                        ..Meta::default()
                    },
                    &json!({"k": 1}),
                )
                .unwrap();
            assert_eq!(id, 1);
            let id2 = s
                .add(&slot(), "home", Meta::default(), &json!({"k": 2}))
                .unwrap();
            assert_eq!(id2, 2);
            assert_eq!(s.resolve(Tool::Codex, "work", None).unwrap().id, 1);
            assert_eq!(s.resolve(Tool::Codex, "2", None).unwrap().name, "home");
            assert!(s.resolve(Tool::Claude, "work", None).is_err());
            s.update_secret(
                1,
                &json!({"k": 3}),
                &Meta {
                    plan: Some("pro".into()),
                    ..Meta::default()
                },
            )
            .unwrap();
            s.save().unwrap();
        }
        let mut s = Store::open_at(root.clone()).unwrap();
        let a = s.get(1).unwrap();
        assert_eq!(a.meta.email.as_deref(), Some("a@b"));
        assert_eq!(a.meta.plan.as_deref(), Some("pro"));
        assert_eq!(s.read_secret(1).unwrap(), json!({"k": 3}));
        s.remove(1).unwrap();
        assert!(s.get(1).is_none());
        assert!(s.read_secret(1).is_err());
        // ids are never reused
        assert_eq!(s.add(&slot(), "x", Meta::default(), &json!({})).unwrap(), 3);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&root), 0o700);
            assert_eq!(mode(&root.join("secrets")), 0o700);
            assert_eq!(mode(&root.join("secrets/2.json")), 0o600);
            assert_eq!(mode(&root.join("state.json")), 0o600);
        }
    }

    #[test]
    fn lock_is_exclusive_and_released() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().to_path_buf();
        let s = Store::open_at(root.clone()).unwrap();
        assert!(root.join(".lock").exists());
        drop(s);
        assert!(!root.join(".lock").exists());
    }

    #[test]
    fn backups_once_per_location() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Store::open_at(d.path().to_path_buf()).unwrap();
        s.backup_once(Tool::Pi, "/x/auth.json", b"one").unwrap();
        s.backup_once(Tool::Pi, "/x/auth.json", b"two").unwrap();
        let files: Vec<_> = fs::read_dir(d.path().join("backups/pi")).unwrap().collect();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn names() {
        assert!(valid_name("work").is_ok());
        assert!(valid_name("me@corp.com").is_ok());
        assert!(valid_name("12").is_err());
        assert!(valid_name("a b").is_err());
        assert!(valid_name("").is_err());
        assert!(valid_name("../x").is_err());
    }
}
