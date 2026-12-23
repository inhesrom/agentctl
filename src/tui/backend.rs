//! The TUI's only way to reach the store and the native logins. `Real` calls the same core
//! functions as the CLI; tests use a fake.

use crate::login::LoginOpts;
use crate::paseo::PaseoInfo;
use crate::render::{self, Snapshot};
use crate::store::Store;
use crate::tools::{ALL_TOOLS, Homes, Slot, Tool};
use crate::ui::Sink;
use crate::update::UpdateInfo;
use anyhow::Result;

/// Every method opens the store only for the duration of the call, so CLI commands run next to
/// the TUI never wait on it. Messages and questions go to `sink`.
pub trait Backend {
    /// Accounts and live logins of every tool.
    fn snapshot(&mut self) -> Result<Snapshot>;
    /// `agentctl <tool> switch <id>`
    fn switch(&mut self, tool: Tool, id: u32, sink: &mut dyn Sink) -> Result<()>;
    /// `agentctl <tool> save <name> [-p <provider>] [--force]`: save the live login of `slot`.
    fn save(&mut self, slot: &Slot, name: &str, force: bool, sink: &mut dyn Sink) -> Result<()>;
    /// `agentctl <tool> rename <id> <to>`
    fn rename(&mut self, tool: Tool, id: u32, to: &str, sink: &mut dyn Sink) -> Result<()>;
    /// `agentctl <tool> remove <id> --yes` (the TUI asks first)
    fn remove(&mut self, tool: Tool, id: u32, sink: &mut dyn Sink) -> Result<()>;
    /// `agentctl <tool> exec <id> -- <args>`: runs the tool on the user's terminal (the caller
    /// has suspended the TUI) and returns its exit status.
    fn exec(&mut self, tool: Tool, id: u32, args: &[String], sink: &mut dyn Sink) -> Result<i32>;
    /// `agentctl <tool> login <name> …`: runs the tool's own sign-in on the user's terminal (the
    /// caller has suspended the TUI).
    fn login(
        &mut self,
        tool: Tool,
        name: &str,
        opts: LoginOpts,
        sink: &mut dyn Sink,
    ) -> Result<i32>;
    /// `agentctl paseo status`
    fn paseo_info(&mut self) -> Result<PaseoInfo>;
    /// `agentctl paseo sync`
    fn paseo_sync(&mut self, sink: &mut dyn Sink) -> Result<()>;
    /// `agentctl paseo off`
    fn paseo_off(&mut self, sink: &mut dyn Sink) -> Result<()>;
    /// `agentctl update --check` (talks to GitHub)
    fn update_check(&mut self) -> Result<UpdateInfo>;
    /// `agentctl update [--force]`: download, verify and replace this binary.
    fn update_install(&mut self, info: &UpdateInfo, sink: &mut dyn Sink) -> Result<()>;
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

    fn switch(&mut self, tool: Tool, id: u32, sink: &mut dyn Sink) -> Result<()> {
        crate::ops::switch(tool, &id.to_string(), None, sink)
    }

    fn save(&mut self, slot: &Slot, name: &str, force: bool, sink: &mut dyn Sink) -> Result<()> {
        crate::ops::save(slot.tool, name, slot.provider.clone(), force, sink)
    }

    fn rename(&mut self, tool: Tool, id: u32, to: &str, sink: &mut dyn Sink) -> Result<()> {
        crate::ops::rename(tool, &id.to_string(), to, sink)
    }

    fn remove(&mut self, tool: Tool, id: u32, sink: &mut dyn Sink) -> Result<()> {
        crate::ops::remove(tool, &id.to_string(), true, sink)
    }

    fn exec(&mut self, tool: Tool, id: u32, args: &[String], sink: &mut dyn Sink) -> Result<i32> {
        let args = args.iter().map(Into::into).collect();
        crate::exec::exec(tool, &id.to_string(), None, args, sink)
    }

    fn login(
        &mut self,
        tool: Tool,
        name: &str,
        opts: LoginOpts,
        sink: &mut dyn Sink,
    ) -> Result<i32> {
        crate::login::login(tool, name, opts, sink)
    }

    fn paseo_info(&mut self) -> Result<PaseoInfo> {
        crate::paseo::info(&Store::open()?)
    }

    fn paseo_sync(&mut self, sink: &mut dyn Sink) -> Result<()> {
        crate::paseo::sync_cmd(sink)
    }

    fn paseo_off(&mut self, sink: &mut dyn Sink) -> Result<()> {
        crate::paseo::off_cmd(sink)
    }

    fn update_check(&mut self) -> Result<UpdateInfo> {
        crate::update::check()
    }

    fn update_install(&mut self, info: &UpdateInfo, sink: &mut dyn Sink) -> Result<()> {
        crate::update::install(info, sink)
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use crate::render::{Live, LiveSlot, State, ToolSnap};
    use crate::store::Account;
    use crate::tools::Meta;
    use std::collections::BTreeMap;

    /// Records calls; returns canned data. `say` lines are sent to the sink by every operation;
    /// `ask` questions are asked (answers recorded in `answers`); `fail` makes `snapshot` fail and
    /// `fail_op` every other call.
    pub struct Fake {
        pub snap: Snapshot,
        pub fail: Option<String>,
        pub fail_op: Option<String>,
        pub calls: Vec<String>,
        pub say: Vec<(crate::ui::Level, String)>,
        pub ask: Option<String>,
        pub answers: Vec<bool>,
        /// Exit status `exec` reports.
        pub exit: i32,
        pub paseo: PaseoInfo,
        /// What `update_check` returns.
        pub update: Result<UpdateInfo, String>,
    }

    impl Default for Fake {
        fn default() -> Self {
            Fake {
                snap: Snapshot::default(),
                fail: None,
                fail_op: None,
                calls: vec![],
                say: vec![],
                ask: None,
                answers: vec![],
                exit: 0,
                paseo: PaseoInfo::default(),
                update: Ok(UpdateInfo::fake("0.1.4", "v0.1.4", false)),
            }
        }
    }

    impl Default for PaseoInfo {
        fn default() -> Self {
            PaseoInfo {
                config: "/h/.paseo/config.json".into(),
                detected: true,
                auto: true,
                env_off: false,
                providers: vec![
                    ("agentctl-claude-1".into(), Some("Claude · work".into())),
                    ("agentctl-pi-4".into(), None),
                ],
                error: None,
            }
        }
    }

    impl Fake {
        fn op(&mut self, call: String, sink: &mut dyn Sink) -> Result<()> {
            self.calls.push(call);
            if let Some(q) = &self.ask {
                let a = sink.confirm(q)?;
                self.answers.push(a);
            }
            for (level, line) in &self.say {
                match level {
                    crate::ui::Level::Info => sink.info(line.clone()),
                    crate::ui::Level::Warn => sink.warn(line.clone()),
                }
            }
            match &self.fail_op {
                Some(e) => anyhow::bail!("{e}"),
                None => Ok(()),
            }
        }
    }

    impl Backend for Fake {
        fn snapshot(&mut self) -> Result<Snapshot> {
            self.calls.push("snapshot".into());
            if let Some(e) = &self.fail {
                anyhow::bail!("{e}");
            }
            Ok(self.snap.clone())
        }
        fn switch(&mut self, tool: Tool, id: u32, sink: &mut dyn Sink) -> Result<()> {
            self.op(format!("switch {tool} {id}"), sink)
        }
        fn save(
            &mut self,
            slot: &Slot,
            name: &str,
            force: bool,
            sink: &mut dyn Sink,
        ) -> Result<()> {
            self.op(format!("save {} {name} force={force}", slot.key()), sink)
        }
        fn rename(&mut self, tool: Tool, id: u32, to: &str, sink: &mut dyn Sink) -> Result<()> {
            self.op(format!("rename {tool} {id} {to}"), sink)
        }
        fn remove(&mut self, tool: Tool, id: u32, sink: &mut dyn Sink) -> Result<()> {
            self.op(format!("remove {tool} {id}"), sink)
        }
        fn exec(
            &mut self,
            tool: Tool,
            id: u32,
            args: &[String],
            sink: &mut dyn Sink,
        ) -> Result<i32> {
            self.op(format!("exec {tool} {id} {args:?}"), sink)?;
            Ok(self.exit)
        }
        fn login(
            &mut self,
            tool: Tool,
            name: &str,
            opts: LoginOpts,
            sink: &mut dyn Sink,
        ) -> Result<i32> {
            self.op(format!("login {tool} {name} {opts:?}"), sink)?;
            Ok(0)
        }
        fn paseo_info(&mut self) -> Result<PaseoInfo> {
            Ok(self.paseo.clone())
        }
        fn paseo_sync(&mut self, sink: &mut dyn Sink) -> Result<()> {
            self.op("paseo sync".into(), sink)
        }
        fn paseo_off(&mut self, sink: &mut dyn Sink) -> Result<()> {
            self.op("paseo off".into(), sink)
        }
        fn update_check(&mut self) -> Result<UpdateInfo> {
            self.calls.push("update check".into());
            self.update.clone().map_err(|e| anyhow::anyhow!("{e}"))
        }
        fn update_install(&mut self, info: &UpdateInfo, sink: &mut dyn Sink) -> Result<()> {
            self.op(format!("update install {}", info.tag), sink)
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
