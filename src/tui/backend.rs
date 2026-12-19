//! The TUI's only way to reach the store and the native logins. `Real` calls the same core
//! functions as the CLI; tests use a fake.

use crate::render::{self, Snapshot};
use crate::store::Store;
use crate::tools::{ALL_TOOLS, Homes};
use anyhow::Result;

pub trait Backend {
    /// Accounts and live logins of every tool. Opens the store only for the duration of the call.
    fn snapshot(&mut self) -> Result<Snapshot>;
}

pub struct Real;

impl Backend for Real {
    fn snapshot(&mut self) -> Result<Snapshot> {
        let homes = Homes::native()?;
        let mut store = Store::open()?;
        let snap = render::snapshot(&mut store, &homes, &ALL_TOOLS, None)?;
        // Persist identities looked up along the way, like `agentctl list` does.
        store.save()?;
        Ok(snap)
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use crate::render::{Live, LiveSlot, State, ToolSnap};
    use crate::store::Account;
    use crate::tools::{Meta, Slot, Tool};
    use std::collections::BTreeMap;

    /// Records calls; returns canned data.
    #[derive(Default)]
    pub struct Fake {
        pub snap: Snapshot,
        pub fail: Option<String>,
        pub calls: Vec<String>,
    }

    impl Backend for Fake {
        fn snapshot(&mut self) -> Result<Snapshot> {
            self.calls.push("snapshot".into());
            if let Some(e) = &self.fail {
                anyhow::bail!("{e}");
            }
            Ok(self.snap.clone())
        }
    }

    pub fn meta(email: &str, plan: &str) -> Meta {
        Meta {
            identity: Some(format!("id:{email}")),
            email: Some(email.into()),
            plan: Some(plan.into()),
            org: None,
        }
    }

    pub fn account(id: u32, tool: Tool, provider: Option<&str>, name: &str) -> Account {
        Account {
            id,
            tool,
            provider: provider.map(String::from),
            name: name.into(),
            meta: meta(&format!("{name}@example.com"), "pro"),
            fingerprint: format!("fp{id}"),
            created: 0,
            updated: 0,
            sync: BTreeMap::new(),
        }
    }

    pub fn live(account: Option<u32>, probable: Option<u32>, email: &str) -> Option<Live> {
        Some(Live {
            meta: meta(email, "plus"),
            account,
            probable,
        })
    }

    /// claude: work (active) + personal; codex: not logged in;
    /// pi: gpt (openai-codex, active), claude-a (anthropic, unverified), zai unsaved.
    pub fn sample() -> Snapshot {
        let work = account(1, Tool::Claude, None, "work");
        let personal = account(2, Tool::Claude, None, "personal");
        let gpt = account(3, Tool::Pi, Some("openai-codex"), "gpt");
        let ca = account(4, Tool::Pi, Some("anthropic"), "claude-a");
        let pi_slot = |p: &str| Slot::new(Tool::Pi, Some(p.into()));
        Snapshot {
            tools: vec![
                ToolSnap {
                    tool: Tool::Claude,
                    slots: vec![LiveSlot {
                        slot: Slot::new(Tool::Claude, None),
                        live: live(Some(1), None, "work@example.com"),
                    }],
                    accounts: vec![(work, State::Active), (personal, State::Inactive)],
                    location: "/h/.claude/.credentials.json".into(),
                },
                ToolSnap {
                    tool: Tool::Codex,
                    slots: vec![LiveSlot {
                        slot: Slot::new(Tool::Codex, None),
                        live: None,
                    }],
                    accounts: vec![],
                    location: "/h/.codex/auth.json".into(),
                },
                ToolSnap {
                    tool: Tool::Pi,
                    slots: vec![
                        LiveSlot {
                            slot: pi_slot("openai-codex"),
                            live: live(Some(3), None, "gpt@example.com"),
                        },
                        LiveSlot {
                            slot: pi_slot("zai"),
                            live: live(None, None, "zed@example.com"),
                        },
                        LiveSlot {
                            slot: pi_slot("anthropic"),
                            live: live(None, Some(4), "ca@example.com"),
                        },
                    ],
                    accounts: vec![(gpt, State::Active), (ca, State::Unverified)],
                    location: "/h/.pi/agent/auth.json".into(),
                },
            ],
        }
    }
}
