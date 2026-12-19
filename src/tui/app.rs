//! TUI state machine. `App::on_key` turns a key press into state changes and, when the key asks
//! for real work, an [`Op`]; `App::perform` runs an `Op` against a [`Backend`]. No terminal
//! access happens here, so everything is unit-testable with a fake backend.

use super::backend::Backend;
use super::form::{FormKey, LoginForm};
use super::input::Input;
use crate::ops::label;
use crate::paseo::PaseoInfo;
use crate::render::{Group, Live, Row, Snapshot, State};
use crate::store::Account;
use crate::tools::{Meta, Slot, Tool};
use crate::ui::{Collect, Level};
use crate::update::UpdateInfo;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::path::PathBuf;

/// Static facts shown in the header.
#[derive(Clone, Debug, Default)]
pub struct Header {
    pub version: String,
    pub store_root: PathBuf,
    pub offline: bool,
    /// `NO_COLOR` is set: no colours, only bold/dim/reverse.
    pub no_color: bool,
}

/// Work the event loop must perform (possibly slow, touching the store).
///
/// `answer` is the user's reply, given in the TUI beforehand, to the question the operation is
/// expected to ask ("is this unverified login still X?"); `None` when no question is expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Refresh,
    Switch {
        tool: Tool,
        id: u32,
        name: String,
        answer: Option<bool>,
    },
    /// Save the live login of `slot` as `name`.
    Save {
        slot: Slot,
        name: String,
        force: bool,
        answer: Option<bool>,
    },
    Rename {
        tool: Tool,
        id: u32,
        from: String,
        to: String,
    },
    Remove {
        tool: Tool,
        id: u32,
        name: String,
    },
    /// Run the tool under account `id`, on the user's terminal.
    Exec {
        tool: Tool,
        id: u32,
        name: String,
        args: Vec<String>,
        answer: Option<bool>,
    },
    PaseoSync,
    PaseoOff,
    UpdateCheck,
    /// Install the release found by the last check (`reinstall`: it is not newer; `--force`).
    UpdateInstall {
        reinstall: bool,
    },
    /// Sign in to a new account with the tool's own login, on the user's terminal.
    Login {
        tool: Tool,
        name: String,
        provider: Option<String>,
        headless: bool,
        switch: bool,
        force: bool,
        args: Vec<String>,
    },
}

/// ` -p <provider>` for pi slots.
fn provider_flag(slot: &Slot) -> String {
    slot.provider
        .as_ref()
        .map(|p| format!(" -p {p}"))
        .unwrap_or_default()
}

impl Op {
    /// Shown while the op runs.
    pub fn busy_label(&self) -> &'static str {
        match self {
            Op::Refresh => "Loading accounts…",
            Op::Switch { .. } => "Switching…",
            Op::Save { .. } => "Saving…",
            Op::Rename { .. } => "Renaming…",
            Op::Remove { .. } => "Removing…",
            Op::Exec { .. } => "Running…",
            Op::Login { .. } => "Signing in…",
            Op::PaseoSync => "Updating Paseo providers…",
            Op::PaseoOff => "Removing Paseo providers…",
            Op::UpdateCheck => "Checking GitHub for a newer agentctl…",
            Op::UpdateInstall { .. } => "Downloading and installing agentctl…",
        }
    }

    /// The options `agentctl <tool> login` gets for this op.
    pub fn login_opts(&self) -> Option<crate::login::LoginOpts> {
        match self {
            Op::Login {
                provider,
                headless,
                switch,
                force,
                args,
                ..
            } => Some(crate::login::LoginOpts {
                provider: provider.clone(),
                force: *force,
                headless: *headless,
                switch: *switch,
                args: args.iter().map(Into::into).collect(),
            }),
            _ => None,
        }
    }

    /// The op hands the terminal to a child process: the event loop must suspend the TUI around
    /// it. Returns the line to print on the plain terminal first.
    pub fn suspends(&self) -> Option<String> {
        match self {
            Op::Exec { tool, name, .. } => Some(format!(
                "agentctl: starting {tool} as '{name}'; the agentctl TUI comes back when it exits."
            )),
            Op::Login { tool, name, .. } => Some(format!(
                "agentctl: signing in to a new {tool} account '{name}' with {tool}'s own sign-in. \
                 Your current login is not affected; the agentctl TUI comes back afterwards."
            )),
            _ => None,
        }
    }
    /// The equivalent command line, logged in the message area.
    pub fn command(&self) -> Option<String> {
        match self {
            Op::Refresh => None,
            Op::PaseoSync => Some("agentctl paseo sync".into()),
            Op::PaseoOff => Some("agentctl paseo off".into()),
            Op::UpdateCheck => Some("agentctl update --check".into()),
            Op::UpdateInstall { reinstall } => Some(if *reinstall {
                "agentctl update --force".into()
            } else {
                "agentctl update".into()
            }),
            Op::Switch { tool, name, .. } => Some(format!("agentctl {tool} switch {name}")),
            Op::Save {
                slot, name, force, ..
            } => Some(format!(
                "agentctl {} save {name}{}{}",
                slot.tool,
                provider_flag(slot),
                if *force { " --force" } else { "" }
            )),
            Op::Rename { tool, from, to, .. } => {
                Some(format!("agentctl {tool} rename {from} {to}"))
            }
            Op::Remove { tool, name, .. } => Some(format!("agentctl {tool} remove {name} --yes")),
            Op::Exec {
                tool, name, args, ..
            } => Some(if args.is_empty() {
                format!("agentctl {tool} exec {name}")
            } else {
                format!("agentctl {tool} exec {name} -- {}", shell_words::join(args))
            }),
            Op::Login {
                tool,
                name,
                provider,
                headless,
                switch,
                force,
                args,
            } => {
                let mut c = format!("agentctl {tool} login {name}");
                if let Some(p) = provider {
                    c.push_str(&format!(" -p {p}"));
                }
                for (on, flag) in [
                    (*headless, " --headless"),
                    (*switch, " --switch"),
                    (*force, " --force"),
                ] {
                    if on {
                        c.push_str(flag);
                    }
                }
                if !args.is_empty() {
                    c.push_str(&format!(" -- {}", shell_words::join(args)));
                }
                Some(c)
            }
        }
    }
}

/// A line in the message area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Msg {
    pub kind: MsgKind,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MsgKind {
    /// The command an operation corresponds to.
    Command,
    Info,
    Warn,
    Error,
}

/// A question that must be answered before anything happens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirm {
    pub question: String,
    /// Run on `y`.
    pub yes: Op,
    /// Run on `n` (`None`: `n` cancels like Esc).
    pub no: Option<Op>,
}

/// What a text prompt is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptFor {
    /// Save the live login of `slot`; `live` is the saved account it already belongs to.
    Save { slot: Slot, live: Option<u32> },
    /// Rename account `id`.
    Rename { tool: Tool, id: u32, from: String },
    /// Extra arguments for running the tool as account `id`.
    ExecArgs { slot: Slot, id: u32, name: String },
}

/// Split a command line the way a POSIX shell would (quotes, escapes).
pub fn split_args(text: &str) -> Result<Vec<String>, String> {
    shell_words::split(text).map_err(|e| format!("cannot split the arguments: {e}"))
}

/// A one-line text prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub title: String,
    pub label: String,
    pub input: Input,
    pub purpose: PromptFor,
    /// Why the current input cannot be used.
    pub error: Option<String>,
    /// What Enter does, e.g. "save".
    pub submit: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Modal {
    Confirm(Confirm),
    Prompt(Prompt),
    Login(LoginForm),
}

/// A full panel over the account list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    /// `agentctl paseo status|sync|off`
    Paseo,
    /// `agentctl update [--check] [--force]`
    Update,
}

/// What the update panel knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateState {
    #[default]
    NotChecked,
    Checked(UpdateInfo),
    Failed(String),
    /// Installed this tag; the running TUI is still the old binary.
    Installed(String),
}

/// Problems with a login form: `error` blocks submitting, `warning` is advice.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoginCheck {
    pub error: Option<String>,
    pub warning: Option<String>,
}

/// When the footer offers a key (the help overlay always lists every key).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    /// Always.
    Always,
    /// When a saved account is selected.
    Account,
    /// When an unsaved live login is selected.
    Unsaved,
    /// Only in the help overlay.
    HelpOnly,
}

/// One key binding of the main screen.
pub struct Binding {
    pub keys: &'static str,
    pub action: &'static str,
    /// The equivalent command line, shown in the help overlay.
    pub cli: &'static str,
    /// The CLI commands this key covers, e.g. `<tool> switch` (checked by the parity test).
    #[cfg_attr(not(test), allow(dead_code))]
    pub covers: &'static [&'static str],
    pub show: Show,
}

const fn bind(
    keys: &'static str,
    action: &'static str,
    cli: &'static str,
    covers: &'static [&'static str],
    show: Show,
) -> Binding {
    Binding {
        keys,
        action,
        cli,
        covers,
        show,
    }
}

pub const BINDINGS: &[Binding] = &[
    bind(
        "⏎",
        "switch",
        "agentctl <tool> switch <account>",
        &["<tool> switch"],
        Show::Account,
    ),
    bind(
        "x",
        "run",
        "agentctl <tool> exec <account> [-- args]",
        &["<tool> exec"],
        Show::Account,
    ),
    bind(
        "e",
        "rename",
        "agentctl <tool> rename <account> <new-name>",
        &["<tool> rename"],
        Show::Account,
    ),
    bind(
        "d",
        "remove",
        "agentctl <tool> remove <account> --yes",
        &["<tool> remove"],
        Show::Account,
    ),
    bind(
        "a",
        "save",
        "agentctl <tool> save <name> [-p <provider>] [--force]",
        &["<tool> save"],
        Show::Unsaved,
    ),
    bind(
        "n",
        "new login",
        "agentctl <tool> login <name> [-p] [--headless] [--switch] [--force]",
        &["<tool> login"],
        Show::Always,
    ),
    bind(
        "p",
        "Paseo",
        "agentctl paseo status | sync | off",
        &["paseo status", "paseo sync", "paseo off"],
        Show::Always,
    ),
    bind(
        "u",
        "update",
        "agentctl update [--check] [--force]",
        &["update"],
        Show::Always,
    ),
    bind(
        "r",
        "refresh",
        "agentctl list · agentctl status",
        &["list", "status", "<tool> list", "<tool> status"],
        Show::HelpOnly,
    ),
    bind(
        "tab 1-4",
        "tool tab",
        "agentctl <tool> list",
        &[],
        Show::HelpOnly,
    ),
    bind(
        "f",
        "pi provider",
        "agentctl pi list -p <provider>",
        &[],
        Show::HelpOnly,
    ),
    bind("↑↓ jk", "move", "", &[], Show::HelpOnly),
    bind("[ ]", "scroll messages", "", &[], Show::HelpOnly),
    bind("?", "help", "", &[], Show::Always),
    bind("q esc", "quit", "", &[], Show::Always),
];

/// Which tools the account list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    All,
    Tool(Tool),
}

pub const TABS: [Tab; 4] = [
    Tab::All,
    Tab::Tool(Tool::Claude),
    Tab::Tool(Tool::Codex),
    Tab::Tool(Tool::Pi),
];

impl Tab {
    pub fn title(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Tool(t) => t.name(),
        }
    }
    fn shows(self, tool: Tool) -> bool {
        self == Tab::All || self == Tab::Tool(tool)
    }
}

/// What a row of the account list stands for.
#[derive(Clone, Debug)]
pub enum RowKind {
    Account(Account, State),
    /// A live login agentctl has not saved.
    Unsaved(Meta),
    /// No live login and no saved accounts.
    NotLoggedIn,
}

#[derive(Clone, Debug)]
pub struct RowView {
    /// `claude`, `pi/anthropic`, … on the first row of a slot; empty on the others.
    pub label: String,
    pub slot: Slot,
    pub kind: RowKind,
}

/// Identity of a row, to keep the selection across refreshes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum RowKey {
    Account(u32),
    Unsaved(String),
    NotLoggedIn(String),
}

impl RowView {
    fn key(&self) -> RowKey {
        match &self.kind {
            RowKind::Account(a, _) => RowKey::Account(a.id),
            RowKind::Unsaved(_) => RowKey::Unsaved(self.slot.key()),
            RowKind::NotLoggedIn => RowKey::NotLoggedIn(self.slot.key()),
        }
    }
}

pub fn slot_label(slot: &Slot) -> String {
    match &slot.provider {
        Some(p) => format!("{}/{p}", slot.tool),
        None => slot.tool.name().to_string(),
    }
}

pub struct App {
    pub header: Header,
    pub help: bool,
    pub quit: bool,
    pub snap: Snapshot,
    /// Why the last refresh failed.
    pub load_error: Option<String>,
    pub tab: Tab,
    /// pi provider filter (`agentctl pi list --provider`).
    pub provider: Option<String>,
    /// Index into `rows()`.
    pub selected: usize,
    /// Label of the op being run, shown while the UI waits for it.
    pub busy: Option<&'static str>,
    /// Message log, oldest first.
    pub log: Vec<Msg>,
    /// How many messages at the end of `log` are scrolled out of view.
    pub log_scroll: usize,
    pub modal: Option<Modal>,
    pub panel: Option<Panel>,
    /// Paseo integration state, refreshed with the accounts.
    pub paseo: Option<PaseoInfo>,
    pub update: UpdateState,
}

impl App {
    pub fn new(header: Header) -> App {
        App {
            header,
            help: false,
            quit: false,
            snap: Snapshot::default(),
            load_error: None,
            tab: Tab::All,
            provider: None,
            selected: 0,
            busy: None,
            log: vec![],
            log_scroll: 0,
            modal: None,
            panel: None,
            paseo: None,
            update: UpdateState::NotChecked,
        }
    }

    pub fn say(&mut self, kind: MsgKind, text: impl Into<String>) {
        self.log.push(Msg {
            kind,
            text: text.into(),
        });
        self.log_scroll = 0;
    }

    fn account(&self, id: u32) -> Option<&Account> {
        self.snap
            .tools
            .iter()
            .flat_map(|t| &t.accounts)
            .map(|(a, _)| a)
            .find(|a| a.id == id)
    }

    /// The live login of `slot`, if logged in.
    pub fn live_of(&self, slot: &Slot) -> Option<&Live> {
        self.snap
            .tools
            .iter()
            .flat_map(|t| &t.slots)
            .find(|s| s.slot == *slot)?
            .live
            .as_ref()
    }

    /// Select the row of `tool`'s account `name`, if it is shown.
    fn select_account(&mut self, tool: Tool, name: &str) {
        if let Some(i) = self.rows().iter().position(
            |r| matches!(&r.kind, RowKind::Account(a, _) if a.tool == tool && a.name == name),
        ) {
            self.selected = i;
        }
    }

    /// The question `inspect_live` will ask before touching `slot` when its login changed since
    /// agentctl set it and cannot be verified (the `?` state). Same wording as the CLI.
    pub fn unverified_question(&self, slot: &Slot) -> Option<String> {
        let live = self
            .snap
            .tools
            .iter()
            .flat_map(|t| &t.slots)
            .find(|s| s.slot == *slot)?
            .live
            .as_ref()?;
        let a = self.account(live.probable?)?;
        Some(format!(
            "The {slot} login changed since agentctl set it to '{}' and its identity cannot be \
             verified (offline or expired token). Is it still '{}' (e.g. a token refresh)? \
             Saying yes updates the saved credential.",
            a.name, a.name
        ))
    }

    /// Run `op` right away, or first ask the unverified-login question for `slot` if needed.
    fn guarded(&mut self, slot: &Slot, op: impl Fn(Option<bool>) -> Op) -> Option<Op> {
        match self.unverified_question(slot) {
            Some(question) => {
                self.modal = Some(Modal::Confirm(Confirm {
                    question,
                    yes: op(Some(true)),
                    no: Some(op(Some(false))),
                }));
                None
            }
            None => Some(op(None)),
        }
    }

    /// `a`: ask for a name to save the selected slot's live login under.
    fn on_save(&mut self) {
        let Some(row) = self.selected_row() else {
            return;
        };
        let slot = row.slot.clone();
        let Some(live) = self.live_of(&slot).cloned() else {
            self.say(
                MsgKind::Warn,
                format!(
                    "There is no live {slot} login to save. Log in with `{}` first.",
                    slot.tool
                ),
            );
            return;
        };
        let who = crate::ops::describe(&live.meta);
        let prefill = live
            .account
            .and_then(|id| self.account(id))
            .map(|a| a.name.clone())
            .unwrap_or_default();
        self.modal = Some(Modal::Prompt(Prompt {
            title: format!(" Save {slot} login "),
            label: format!("Save the live {slot} login ({who}) as:"),
            input: Input::new(&prefill),
            purpose: PromptFor::Save {
                slot,
                live: live.account,
            },
            error: None,
            submit: "save",
        }));
    }

    /// Why `text` cannot be used for the prompt's purpose.
    fn validate(&self, purpose: &PromptFor, text: &str) -> Result<(), String> {
        match purpose {
            PromptFor::Save { .. } => crate::store::valid_name(text).map_err(|e| e.to_string()),
            PromptFor::Rename { tool, id, .. } => {
                crate::store::valid_name(text).map_err(|e| e.to_string())?;
                match self
                    .snap
                    .tools
                    .iter()
                    .flat_map(|t| &t.accounts)
                    .find(|(a, _)| a.tool == *tool && a.name == text && a.id != *id)
                {
                    Some((other, _)) => Err(format!(
                        "name '{text}' is already used by {tool} account id {}",
                        other.id
                    )),
                    None => Ok(()),
                }
            }
            PromptFor::ExecArgs { .. } => split_args(text).map(|_| ()),
        }
    }

    /// The saved account on the selected row, or a message saying there is none.
    fn selected_account(&mut self, what: &str) -> Option<Account> {
        match self.selected_row().map(|r| r.kind) {
            Some(RowKind::Account(a, _)) => Some(a),
            _ => {
                self.say(MsgKind::Warn, format!("Select a saved account to {what}."));
                None
            }
        }
    }

    /// `e`: rename the selected account.
    fn on_rename(&mut self) {
        let Some(a) = self.selected_account("rename") else {
            return;
        };
        self.modal = Some(Modal::Prompt(Prompt {
            title: format!(" Rename {} account ", a.tool),
            label: format!("New name for {} account {}:", a.tool, label(&a)),
            input: Input::new(&a.name),
            purpose: PromptFor::Rename {
                tool: a.tool,
                id: a.id,
                from: a.name.clone(),
            },
            error: None,
            submit: "rename",
        }));
    }

    /// `x`: ask for extra arguments, then run the tool as the selected account.
    fn on_exec(&mut self) {
        let Some(a) = self.selected_account("run a session as") else {
            return;
        };
        self.modal = Some(Modal::Prompt(Prompt {
            title: format!(" Run {} as '{}' ", a.tool, a.name),
            label: format!(
                "Start `{}` as {} without changing the active login. Extra arguments \
                 (optional, e.g. --resume):",
                a.tool,
                label(&a)
            ),
            input: Input::default(),
            purpose: PromptFor::ExecArgs {
                slot: a.slot(),
                id: a.id,
                name: a.name.clone(),
            },
            error: None,
            submit: "run",
        }));
    }

    /// `n`: open the sign-in form for the selected row's tool.
    fn on_login(&mut self) {
        let tool = self
            .selected_row()
            .map(|r| r.slot.tool)
            .unwrap_or(match self.tab {
                Tab::Tool(t) => t,
                Tab::All => Tool::Claude,
            });
        let mut providers = self.pi_providers();
        if let Some(p) = self.selected_row().and_then(|r| r.slot.provider) {
            // Prefer the selected row's provider.
            providers.retain(|x| *x != p);
            providers.insert(0, p);
        }
        self.modal = Some(Modal::Login(LoginForm::new(tool, providers)));
    }

    /// What stands in the way of submitting `form`, and what the user should know.
    pub fn login_check(&self, form: &LoginForm) -> LoginCheck {
        let name = form.name.text();
        let mut check = LoginCheck::default();
        let error = if name.is_empty() {
            Some("Enter a name to save the new account under.".to_string())
        } else if let Err(e) = crate::store::valid_name(&name) {
            Some(e.to_string())
        } else if form.provider().is_some_and(|p| p.is_empty()) {
            Some("Choose the pi provider to sign in to, e.g. anthropic.".to_string())
        } else {
            split_args(&form.args.text()).err()
        };
        check.error = error;
        let existing = self
            .snap
            .tools
            .iter()
            .flat_map(|t| &t.accounts)
            .map(|(a, _)| a)
            .find(|a| a.tool == form.tool && a.name == name);
        if let Some(a) = existing {
            if a.provider != form.provider() {
                check.error.get_or_insert(format!(
                    "name '{name}' is already used by {} account {}; choose another name",
                    a.tool,
                    label(a)
                ));
            } else if form.force {
                check.warning = Some(format!(
                    "'{name}' ({}) will be replaced by whichever account you sign in to.",
                    label(a)
                ));
            } else {
                check.warning = Some(format!(
                    "'{name}' already exists ({}). Signing in to that same account refreshes it; \
                     to replace it with a different account, tick “Replace”.",
                    label(a)
                ));
            }
        }
        check
    }

    fn submit_login(&mut self, mut form: LoginForm) -> Option<Op> {
        if let Some(e) = self.login_check(&form).error {
            form.error = Some(e);
            self.modal = Some(Modal::Login(form));
            return None;
        }
        Some(Op::Login {
            tool: form.tool,
            name: form.name.text(),
            provider: form.provider(),
            headless: form.headless,
            switch: form.switch,
            force: form.force,
            args: split_args(&form.args.text()).unwrap_or_default(),
        })
    }

    fn on_panel_key(&mut self, panel: Panel, key: KeyEvent) -> Option<Op> {
        match (panel, key.code) {
            (_, KeyCode::Esc | KeyCode::Char('q')) => self.panel = None,
            (Panel::Paseo, KeyCode::Char('r')) => return Some(Op::Refresh),
            (Panel::Update, KeyCode::Char('r')) => return Some(Op::UpdateCheck),
            (Panel::Update, KeyCode::Char('u')) => self.panel = None,
            (Panel::Update, KeyCode::Char('i')) => match &self.update {
                UpdateState::Checked(info) => {
                    let question = if info.newer {
                        format!(
                            "Download agentctl {} from GitHub, verify its checksum and replace \
                             this binary (v{})?",
                            info.tag, info.current
                        )
                    } else {
                        format!(
                            "agentctl v{} is already the latest release. Download and reinstall \
                             {} anyway?",
                            info.current, info.tag
                        )
                    };
                    self.modal = Some(Modal::Confirm(Confirm {
                        question,
                        yes: Op::UpdateInstall {
                            reinstall: !info.newer,
                        },
                        no: None,
                    }));
                }
                UpdateState::Installed(tag) => {
                    let msg = format!("{tag} is installed; restart agentctl tui to use it.");
                    self.say(MsgKind::Info, msg);
                }
                _ => self.say(MsgKind::Warn, "Check for updates first (r)."),
            },
            (_, KeyCode::Char('?')) => self.help = true,
            (_, KeyCode::Char('[')) => {
                self.log_scroll = (self.log_scroll + 1).min(self.log.len().saturating_sub(1))
            }
            (_, KeyCode::Char(']')) => self.log_scroll = self.log_scroll.saturating_sub(1),
            (Panel::Paseo, KeyCode::Char('p')) => self.panel = None,
            (Panel::Paseo, KeyCode::Char('s')) => match &self.paseo {
                Some(i) if !i.detected => {
                    let msg = format!(
                        "Paseo not found ({} does not exist; set PASEO_HOME if it lives \
                         elsewhere)",
                        i.config.display()
                    );
                    self.say(MsgKind::Error, format!("error: {msg}"));
                }
                _ => return Some(Op::PaseoSync),
            },
            (Panel::Paseo, KeyCode::Char('o')) => {
                self.modal = Some(Modal::Confirm(Confirm {
                    question: "Remove all agentctl providers from Paseo and stop updating Paseo \
                               automatically? (`s` turns it back on.)"
                        .into(),
                    yes: Op::PaseoOff,
                    no: None,
                }));
            }
            _ => {}
        }
        None
    }

    /// `d`: remove the selected account after confirmation.
    fn on_remove(&mut self) {
        let Some(a) = self.selected_account("remove") else {
            return;
        };
        self.modal = Some(Modal::Confirm(Confirm {
            question: format!(
                "Remove saved {} account {}? Its saved credential and profile home are deleted; \
                 the live login is not changed.",
                a.tool,
                label(&a)
            ),
            yes: Op::Remove {
                tool: a.tool,
                id: a.id,
                name: a.name.clone(),
            },
            no: None,
        }));
    }

    /// Enter in a prompt: validate, then run (or confirm) the operation.
    fn submit(&mut self, p: Prompt) -> Option<Op> {
        let text = p.input.text();
        if let Err(e) = self.validate(&p.purpose, &text) {
            self.modal = Some(Modal::Prompt(Prompt {
                error: Some(e),
                ..p
            }));
            return None;
        }
        match p.purpose {
            PromptFor::Save { slot, live } => {
                let taken = self
                    .snap
                    .tools
                    .iter()
                    .flat_map(|t| &t.accounts)
                    .map(|(a, _)| a)
                    .find(|a| a.tool == slot.tool && a.name == text)
                    .cloned();
                let unsaved = self.live_of(&slot).is_some_and(|l| l.unsaved());
                let op = |force, answer| Op::Save {
                    slot: slot.clone(),
                    name: text.clone(),
                    force,
                    answer,
                };
                match taken {
                    // Would replace another account: the CLI needs --force for that.
                    Some(a) if unsaved && live != Some(a.id) => {
                        self.modal = Some(Modal::Confirm(Confirm {
                            question: format!(
                                "The name '{text}' is already used by {} account {}. Replace \
                                 that account with the live {slot} login?",
                                a.tool,
                                label(&a)
                            ),
                            yes: op(true, None),
                            no: None,
                        }));
                        None
                    }
                    _ => self.guarded(&slot, |answer| op(false, answer)),
                }
            }
            PromptFor::ExecArgs { slot, id, name } => {
                let args = split_args(&text).unwrap_or_default();
                self.guarded(&slot, |answer| Op::Exec {
                    tool: slot.tool,
                    id,
                    name: name.clone(),
                    args: args.clone(),
                    answer,
                })
            }
            PromptFor::Rename { tool, id, from } => {
                if text == from {
                    self.say(MsgKind::Info, "Name unchanged.");
                    return None;
                }
                Some(Op::Rename {
                    tool,
                    id,
                    from,
                    to: text,
                })
            }
        }
    }

    fn on_enter(&mut self) -> Option<Op> {
        let row = self.selected_row()?;
        match row.kind {
            RowKind::Account(a, _) => self.guarded(&row.slot, |answer| Op::Switch {
                tool: a.tool,
                id: a.id,
                name: a.name.clone(),
                answer,
            }),
            RowKind::Unsaved(_) => {
                self.say(
                    MsgKind::Warn,
                    "This login is not saved yet, so there is nothing to switch to.",
                );
                None
            }
            RowKind::NotLoggedIn => {
                self.say(MsgKind::Warn, "No saved account here to switch to.");
                None
            }
        }
    }

    fn on_modal_key(&mut self, key: KeyEvent) -> Option<Op> {
        match self.modal.take()? {
            Modal::Confirm(c) => match key.code {
                KeyCode::Char('y' | 'Y') => Some(c.yes),
                KeyCode::Char('n' | 'N') => c.no,
                KeyCode::Esc | KeyCode::Char('q') => None,
                _ => {
                    self.modal = Some(Modal::Confirm(c));
                    None
                }
            },
            Modal::Login(mut form) => match form.on_key(key) {
                FormKey::Cancel => None,
                FormKey::Submit => self.submit_login(form),
                FormKey::Handled => {
                    self.modal = Some(Modal::Login(form));
                    None
                }
            },
            Modal::Prompt(mut p) => match key.code {
                KeyCode::Esc => None,
                KeyCode::Enter => self.submit(p),
                _ => {
                    p.input.edit(key);
                    let text = p.input.text();
                    p.error = if text.is_empty() {
                        None
                    } else {
                        self.validate(&p.purpose, &text).err()
                    };
                    self.modal = Some(Modal::Prompt(p));
                    None
                }
            },
        }
    }

    /// Rows of the account list for the current tab and provider filter.
    pub fn rows(&self) -> Vec<RowView> {
        let mut out = vec![];
        for ts in &self.snap.tools {
            if !self.tab.shows(ts.tool) {
                continue;
            }
            let filter = self.provider.as_deref().filter(|_| ts.tool == Tool::Pi);
            let groups: Vec<Group> = ts
                .groups()
                .into_iter()
                .filter(|g| filter.is_none_or(|p| g.slot.provider.as_deref() == Some(p)))
                .collect();
            if groups.is_empty() {
                out.push(RowView {
                    label: ts.tool.name().into(),
                    slot: Slot::new(ts.tool, filter.map(String::from)),
                    kind: RowKind::NotLoggedIn,
                });
            }
            for g in groups {
                for (k, row) in g.rows.into_iter().enumerate() {
                    out.push(RowView {
                        label: if k == 0 {
                            slot_label(&g.slot)
                        } else {
                            String::new()
                        },
                        slot: g.slot.clone(),
                        kind: match row {
                            Row::Account(a, st) => RowKind::Account(a, st),
                            Row::Unsaved(m) => RowKind::Unsaved(m),
                        },
                    });
                }
            }
        }
        out
    }

    pub fn selected_row(&self) -> Option<RowView> {
        self.rows().into_iter().nth(self.selected)
    }

    /// pi providers known from live logins or saved accounts.
    pub fn pi_providers(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        for ts in self.snap.tools.iter().filter(|t| t.tool == Tool::Pi) {
            let live = ts.slots.iter().filter_map(|s| s.slot.provider.clone());
            let saved = ts.accounts.iter().filter_map(|(a, _)| a.provider.clone());
            for p in live.chain(saved) {
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out.sort();
        out
    }

    pub fn any_unverified(&self) -> bool {
        self.snap
            .tools
            .iter()
            .flat_map(|t| &t.accounts)
            .any(|(_, st)| *st == State::Unverified)
    }

    /// Replace the data, keeping the selected row if it still exists.
    pub fn set_snapshot(&mut self, snap: Snapshot) {
        let key = self.selected_row().map(|r| r.key());
        self.snap = snap;
        self.load_error = None;
        self.reselect(key);
    }

    fn reselect(&mut self, key: Option<RowKey>) {
        let rows = self.rows();
        self.selected = key
            .and_then(|k| rows.iter().position(|r| r.key() == k))
            .unwrap_or(self.selected)
            .min(rows.len().saturating_sub(1));
    }

    fn set_tab(&mut self, tab: Tab) {
        let key = self.selected_row().map(|r| r.key());
        self.tab = tab;
        if tab != Tab::Tool(Tool::Pi) {
            self.provider = None;
        }
        self.selected = 0;
        self.reselect(key);
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    /// `f`: show pi, then cycle through its providers and back to all of them.
    fn cycle_provider(&mut self) {
        let providers = self.pi_providers();
        self.provider = if self.tab != Tab::Tool(Tool::Pi) {
            None
        } else {
            match &self.provider {
                None => providers.first().cloned(),
                Some(p) => {
                    let i = providers.iter().position(|x| x == p);
                    i.and_then(|i| providers.get(i + 1)).cloned()
                }
            }
        };
        self.tab = Tab::Tool(Tool::Pi);
        self.selected = 0;
    }

    fn move_by(&mut self, delta: isize) {
        let n = self.rows().len();
        if n == 0 {
            return;
        }
        self.selected = self.selected.saturating_add_signed(delta).min(n - 1);
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Option<Op> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return None;
        }
        if self.modal.is_some() {
            return self.on_modal_key(key);
        }
        if let Some(panel) = self.panel {
            return self.on_panel_key(panel, key);
        }
        if self.help {
            // Any key closes help; q still quits.
            self.help = false;
            if key.code == KeyCode::Char('q') {
                self.quit = true;
            }
            return None;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('?') => self.help = true,
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-10),
            KeyCode::PageDown => self.move_by(10),
            KeyCode::Home | KeyCode::Char('g') => self.selected = 0,
            KeyCode::End | KeyCode::Char('G') => self.move_by(isize::MAX),
            KeyCode::Tab | KeyCode::BackTab => {
                let i = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
                let n = TABS.len();
                let next = if key.code == KeyCode::Tab {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                };
                self.set_tab(TABS[next]);
            }
            KeyCode::Char(c @ '1'..='4') => self.set_tab(TABS[c as usize - '1' as usize]),
            KeyCode::Char('f') => self.cycle_provider(),
            KeyCode::Char('r') => return Some(Op::Refresh),
            KeyCode::Enter => return self.on_enter(),
            KeyCode::Char('a') => self.on_save(),
            KeyCode::Char('e') => self.on_rename(),
            KeyCode::Char('d') => self.on_remove(),
            KeyCode::Char('x') => self.on_exec(),
            KeyCode::Char('n') => self.on_login(),
            KeyCode::Char('p') => {
                self.panel = Some(Panel::Paseo);
                return Some(Op::Refresh);
            }
            KeyCode::Char('u') => {
                self.panel = Some(Panel::Update);
                return Some(Op::UpdateCheck);
            }
            KeyCode::Char('[') => {
                self.log_scroll = (self.log_scroll + 1).min(self.log.len().saturating_sub(1))
            }
            KeyCode::Char(']') => self.log_scroll = self.log_scroll.saturating_sub(1),
            _ => {}
        }
        None
    }

    /// Run `op`. Errors end up in the app state, never as a crash.
    pub fn perform(&mut self, op: Op, backend: &mut dyn Backend) {
        if let Some(cmd) = op.command() {
            self.say(MsgKind::Command, format!("› {cmd}"));
        }
        match op {
            Op::Refresh => self.reload(backend),
            Op::Switch {
                tool, id, answer, ..
            } => {
                let mut sink = Collect::answering(answer.unwrap_or(false));
                let r = backend.switch(tool, id, &mut sink);
                self.finish(sink, answer, r.map(|_| ()));
                self.reload(backend);
            }
            Op::Save {
                slot,
                name,
                force,
                answer,
            } => {
                let mut sink = Collect::answering(answer.unwrap_or(false));
                let r = backend.save(&slot, &name, force, &mut sink);
                let ok = r.is_ok();
                self.finish(sink, answer, r);
                self.reload(backend);
                if ok {
                    self.select_account(slot.tool, &name);
                }
            }
            Op::Rename { tool, id, to, .. } => {
                let mut sink = Collect::default();
                let r = backend.rename(tool, id, &to, &mut sink);
                self.finish(sink, None, r);
                self.reload(backend);
            }
            Op::Remove { tool, id, .. } => {
                let mut sink = Collect::default();
                let r = backend.remove(tool, id, &mut sink);
                self.finish(sink, None, r);
                self.reload(backend);
            }
            Op::Exec {
                tool,
                id,
                args,
                answer,
                ..
            } => {
                let mut sink = Collect::answering(answer.unwrap_or(false));
                let r = backend.exec(tool, id, &args, &mut sink);
                let code = r.as_ref().ok().copied();
                self.finish(sink, answer, r.map(|_| ()));
                match code {
                    Some(0) => self.say(MsgKind::Info, format!("{tool} exited with status 0")),
                    Some(c) => self.say(MsgKind::Warn, format!("{tool} exited with status {c}")),
                    None => {}
                }
                self.reload(backend);
            }
            Op::PaseoSync => {
                let mut sink = Collect::default();
                let r = backend.paseo_sync(&mut sink);
                self.finish(sink, None, r);
                self.reload(backend);
            }
            Op::PaseoOff => {
                let mut sink = Collect::default();
                let r = backend.paseo_off(&mut sink);
                self.finish(sink, None, r);
                self.reload(backend);
            }
            Op::UpdateCheck => match backend.update_check() {
                Ok(info) => {
                    self.say(
                        MsgKind::Info,
                        if info.newer {
                            format!("Update available: v{} -> {}.", info.current, info.tag)
                        } else {
                            format!(
                                "agentctl v{} is up to date (latest release: {})",
                                info.current, info.tag
                            )
                        },
                    );
                    self.update = UpdateState::Checked(info);
                }
                Err(e) => {
                    let e = format!("{e:#}");
                    self.say(MsgKind::Error, format!("error: {e}"));
                    self.update = UpdateState::Failed(e);
                }
            },
            Op::UpdateInstall { .. } => {
                let UpdateState::Checked(info) = self.update.clone() else {
                    self.say(MsgKind::Warn, "Check for updates first (r).");
                    return;
                };
                let mut sink = Collect::default();
                let r = backend.update_install(&info, &mut sink);
                let ok = r.is_ok();
                self.finish(sink, None, r);
                if ok {
                    self.say(
                        MsgKind::Info,
                        format!("Restart agentctl tui to use {}.", info.tag),
                    );
                    self.update = UpdateState::Installed(info.tag);
                }
            }
            ref login @ Op::Login { tool, ref name, .. } => {
                let opts = login.login_opts().expect("login op");
                let mut sink = Collect::default();
                let r = backend.login(tool, name, opts, &mut sink);
                let ok = r.is_ok();
                self.finish(sink, None, r.map(|_| ()));
                self.reload(backend);
                if ok {
                    self.select_account(tool, name);
                }
            }
        }
    }

    /// Move an operation's output into the message log.
    fn finish(&mut self, sink: Collect, answer: Option<bool>, result: anyhow::Result<()>) {
        if answer.is_none() {
            // Not anticipated: say how agentctl answered on the user's behalf.
            for q in &sink.asked {
                self.say(MsgKind::Warn, format!("{q} → answered no"));
            }
        }
        for (level, text) in sink.lines {
            let kind = match level {
                Level::Info => MsgKind::Info,
                Level::Warn => MsgKind::Warn,
            };
            self.say(kind, text);
        }
        if let Err(e) = result {
            self.say(MsgKind::Error, format!("error: {e:#}"));
        }
    }

    fn reload(&mut self, backend: &mut dyn Backend) {
        match backend.snapshot() {
            Ok(s) => self.set_snapshot(s),
            Err(e) => {
                self.load_error = Some(format!("{e:#}"));
                return;
            }
        }
        match backend.paseo_info() {
            Ok(i) => self.paseo = Some(i),
            Err(e) => {
                self.paseo = None;
                if self.panel == Some(Panel::Paseo) {
                    self.say(MsgKind::Error, format!("error: {e:#}"));
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tui::backend::fake::{Fake, sample};

    pub fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    pub fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    /// An app loaded with the fake backend's sample data.
    pub fn loaded() -> (App, Fake) {
        let mut b = Fake {
            snap: sample(),
            ..Fake::default()
        };
        let mut app = App::new(Header::default());
        app.perform(Op::Refresh, &mut b);
        (app, b)
    }

    fn names(app: &App) -> Vec<String> {
        app.rows()
            .iter()
            .map(|r| match &r.kind {
                RowKind::Account(a, _) => a.name.clone(),
                RowKind::Unsaved(_) => format!("unsaved:{}", r.slot.key()),
                RowKind::NotLoggedIn => format!("none:{}", r.slot.key()),
            })
            .collect()
    }

    #[test]
    fn q_esc_and_ctrl_c_quit() {
        for k in [
            key('q'),
            code(KeyCode::Esc),
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        ] {
            let mut app = App::new(Header::default());
            assert_eq!(app.on_key(k), None);
            assert!(app.quit, "{k:?} quits");
        }
    }

    #[test]
    fn help_toggles() {
        let mut app = App::new(Header::default());
        app.on_key(key('?'));
        assert!(app.help);
        app.on_key(code(KeyCode::Esc));
        assert!(!app.help, "any key closes help");
        assert!(!app.quit, "closing help with Esc does not quit");
        app.on_key(key('?'));
        app.on_key(key('q'));
        assert!(app.quit);
    }

    #[test]
    fn rows_follow_list_grouping() {
        let (app, _) = loaded();
        assert_eq!(
            names(&app),
            [
                "work",
                "personal",
                "none:codex",
                // pi: providers with saved accounts first, in native order; then unsaved ones
                "gpt",
                "claude-a",
                "unsaved:pi:zai",
            ]
        );
        let labels: Vec<String> = app.rows().into_iter().map(|r| r.label).collect();
        assert_eq!(
            labels,
            [
                "claude",
                "",
                "codex",
                "pi/openai-codex",
                "pi/anthropic",
                "pi/zai"
            ]
        );
        assert!(app.any_unverified());
    }

    #[test]
    fn tabs_narrow_rows() {
        let (mut app, _) = loaded();
        app.on_key(key('2'));
        assert_eq!(app.tab, Tab::Tool(Tool::Claude));
        assert_eq!(names(&app), ["work", "personal"]);
        app.on_key(code(KeyCode::Tab));
        assert_eq!(names(&app), ["none:codex"]);
        app.on_key(code(KeyCode::Tab));
        assert_eq!(app.tab, Tab::Tool(Tool::Pi));
        app.on_key(code(KeyCode::Tab));
        assert_eq!(app.tab, Tab::All);
        app.on_key(code(KeyCode::BackTab));
        assert_eq!(app.tab, Tab::Tool(Tool::Pi));
    }

    #[test]
    fn provider_filter_cycles_pi_providers() {
        let (mut app, _) = loaded();
        assert_eq!(app.pi_providers(), ["anthropic", "openai-codex", "zai"]);
        app.on_key(key('f'));
        assert_eq!(app.tab, Tab::Tool(Tool::Pi));
        assert_eq!(app.provider, None, "first f just shows pi");
        app.on_key(key('f'));
        assert_eq!(app.provider.as_deref(), Some("anthropic"));
        assert_eq!(names(&app), ["claude-a"]);
        app.on_key(key('f'));
        assert_eq!(names(&app), ["gpt"]);
        app.on_key(key('f'));
        assert_eq!(names(&app), ["unsaved:pi:zai"]);
        app.on_key(key('f'));
        assert_eq!(app.provider, None);
        assert_eq!(names(&app).len(), 3);
        // leaving the pi tab drops the filter
        app.on_key(key('f'));
        app.on_key(key('1'));
        assert_eq!(app.provider, None);
    }

    #[test]
    fn selection_moves_and_survives_refresh() {
        let (mut app, mut b) = loaded();
        app.on_key(key('j'));
        app.on_key(code(KeyCode::Down));
        app.on_key(key('j'));
        assert_eq!(names(&app)[app.selected], "gpt");
        app.on_key(code(KeyCode::End));
        assert_eq!(app.selected, 5);
        app.on_key(key('j'));
        assert_eq!(app.selected, 5, "stops at the end");
        app.on_key(key('g'));
        assert_eq!(app.selected, 0);
        app.on_key(key('k'));
        assert_eq!(app.selected, 0, "stops at the top");

        // select gpt, then a refresh where a new claude account appears above it
        app.selected = 3;
        b.snap.tools[0].accounts.push((
            crate::tui::backend::fake::account(9, Tool::Claude, None, "new"),
            State::Inactive,
        ));
        assert_eq!(app.on_key(key('r')), Some(Op::Refresh));
        app.perform(Op::Refresh, &mut b);
        assert_eq!(
            names(&app)[app.selected],
            "gpt",
            "selection follows the row"
        );

        // the selected row disappears: selection is clamped
        app.on_key(code(KeyCode::End));
        b.snap.tools[2]
            .slots
            .retain(|s| s.slot.provider.as_deref() != Some("zai"));
        app.perform(Op::Refresh, &mut b);
        assert_eq!(app.selected, app.rows().len() - 1);
    }

    fn select(app: &mut App, name: &str) {
        app.selected = names(app)
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("no row {name}"));
    }

    fn log_of(app: &App) -> Vec<(MsgKind, String)> {
        app.log.iter().map(|m| (m.kind, m.text.clone())).collect()
    }

    #[test]
    fn enter_switches_and_logs_output() {
        let (mut app, mut b) = loaded();
        select(&mut app, "personal");
        let op = app.on_key(code(KeyCode::Enter)).expect("switch op");
        assert_eq!(
            op,
            Op::Switch {
                tool: Tool::Claude,
                id: 2,
                name: "personal".into(),
                answer: None
            }
        );
        b.say = vec![
            (Level::Warn, "warning: kept a copy".into()),
            (Level::Info, "Switched claude to 'personal'".into()),
        ];
        app.perform(op, &mut b);
        assert_eq!(
            b.calls,
            ["snapshot", "switch claude 2", "snapshot"],
            "refreshes after"
        );
        assert_eq!(
            log_of(&app),
            [
                (MsgKind::Command, "› agentctl claude switch personal".into()),
                (MsgKind::Warn, "warning: kept a copy".into()),
                (MsgKind::Info, "Switched claude to 'personal'".into()),
            ]
        );
        assert_eq!(names(&app)[app.selected], "personal", "selection kept");
    }

    #[test]
    fn unverified_row_asks_first() {
        let (mut app, mut b) = loaded();
        select(&mut app, "claude-a");
        assert_eq!(app.on_key(code(KeyCode::Enter)), None, "nothing runs yet");
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("confirm modal expected")
        };
        assert!(
            c.question.starts_with(
                "The pi (anthropic) login changed since agentctl set it to 'claude-a'"
            ),
            "{}",
            c.question
        );
        // other keys are swallowed while the question is open
        assert_eq!(app.on_key(key('j')), None);
        assert!(app.modal.is_some());

        let yes = app.on_key(key('y')).expect("op on yes");
        assert!(app.modal.is_none());
        assert!(matches!(
            yes,
            Op::Switch {
                id: 4,
                answer: Some(true),
                ..
            }
        ));
        b.ask = Some("is it still claude-a?".into());
        app.perform(yes, &mut b);
        assert_eq!(b.answers, [true], "the TUI's answer reaches the operation");
        assert!(
            !log_of(&app).iter().any(|(_, t)| t.contains("answered")),
            "an anticipated question is not reported again"
        );

        app.on_key(code(KeyCode::Enter));
        let no = app.on_key(key('n')).expect("op on no");
        assert!(matches!(
            no,
            Op::Switch {
                answer: Some(false),
                ..
            }
        ));
        app.perform(no, &mut b);
        assert_eq!(b.answers, [true, false]);

        app.on_key(code(KeyCode::Enter));
        assert_eq!(app.on_key(code(KeyCode::Esc)), None, "esc cancels");
        assert!(app.modal.is_none());
        assert!(!app.quit);
    }

    #[test]
    fn unexpected_question_is_answered_no_and_reported() {
        let (mut app, mut b) = loaded();
        b.ask = Some("Really?".into());
        let op = app.on_key(code(KeyCode::Enter)).unwrap();
        app.perform(op, &mut b);
        assert_eq!(b.answers, [false]);
        assert!(log_of(&app).contains(&(MsgKind::Warn, "Really? → answered no".into())));
    }

    #[test]
    fn operation_error_is_a_red_message() {
        let (mut app, mut b) = loaded();
        b.fail_op = Some("no saved claude account 'x'".into());
        let op = app.on_key(code(KeyCode::Enter)).unwrap();
        app.perform(op, &mut b);
        assert_eq!(
            log_of(&app).last().unwrap(),
            &(MsgKind::Error, "error: no saved claude account 'x'".into())
        );
        assert!(!app.quit, "errors never end the TUI");
        assert_eq!(app.rows().len(), 6, "still refreshed");
    }

    #[test]
    fn enter_on_rows_without_an_account_explains() {
        let (mut app, _) = loaded();
        for row in ["unsaved:pi:zai", "none:codex"] {
            select(&mut app, row);
            assert_eq!(app.on_key(code(KeyCode::Enter)), None);
            assert_eq!(app.log.last().unwrap().kind, MsgKind::Warn);
        }
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            assert_eq!(app.on_key(key(c)), None);
        }
    }

    fn prompt(app: &App) -> &Prompt {
        match &app.modal {
            Some(Modal::Prompt(p)) => p,
            m => panic!("prompt expected, got {m:?}"),
        }
    }

    #[test]
    fn save_unsaved_login_with_validated_name() {
        let (mut app, mut b) = loaded();
        select(&mut app, "unsaved:pi:zai");
        assert_eq!(app.on_key(key('a')), None);
        let p = prompt(&app);
        assert_eq!(
            p.input.text(),
            "",
            "nothing to prefill for an unsaved login"
        );
        assert_eq!(
            p.purpose,
            PromptFor::Save {
                slot: Slot::new(Tool::Pi, Some("zai".into())),
                live: None
            }
        );

        // invalid while typing, and Enter refuses it
        type_text(&mut app, "q/");
        assert!(!app.quit, "q is text inside a prompt");
        assert!(
            prompt(&app)
                .error
                .as_deref()
                .unwrap()
                .contains("invalid name 'q/'")
        );
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        assert!(prompt(&app).error.is_some(), "still open with the error");
        type_text(&mut app, "1");
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(prompt(&app).error, None, "empty input shows no error");
        type_text(&mut app, "zed");

        // pi provider comes from the row
        let op = app.on_key(code(KeyCode::Enter)).expect("save op");
        assert!(app.modal.is_none());
        assert_eq!(
            op,
            Op::Save {
                slot: Slot::new(Tool::Pi, Some("zai".into())),
                name: "zed".into(),
                force: false,
                answer: None
            }
        );
        // the new account shows up and gets selected
        b.snap.tools[2]
            .slots
            .retain(|s| s.slot.provider.as_deref() != Some("zai"));
        b.snap.tools[2].accounts.push((
            crate::tui::backend::fake::account(7, Tool::Pi, Some("zai"), "zed"),
            State::Active,
        ));
        app.perform(op, &mut b);
        assert_eq!(b.calls[1], "save pi:zai zed force=false");
        assert_eq!(app.log[0].text, "› agentctl pi save zed -p zai");
        assert_eq!(names(&app)[app.selected], "zed");
    }

    #[test]
    fn save_under_a_taken_name_confirms_then_forces() {
        let (mut app, mut b) = loaded();
        select(&mut app, "unsaved:pi:zai");
        app.on_key(key('a'));
        type_text(&mut app, "gpt");
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("overwrite confirm expected")
        };
        assert!(
            c.question
                .starts_with("The name 'gpt' is already used by pi account 'gpt' (id 3,"),
            "{}",
            c.question
        );
        assert_eq!(app.on_key(key('n')), None, "n cancels");
        assert!(app.modal.is_none());

        app.on_key(key('a'));
        type_text(&mut app, "gpt");
        app.on_key(code(KeyCode::Enter));
        let op = app.on_key(key('y')).expect("forced save");
        assert!(matches!(&op, Op::Save { force: true, name, .. } if name == "gpt"));
        app.perform(op, &mut b);
        assert_eq!(b.calls[1], "save pi:zai gpt force=true");
        assert_eq!(app.log[0].text, "› agentctl pi save gpt -p zai --force");
    }

    #[test]
    fn save_active_login_prefills_its_name_and_refreshes() {
        let (mut app, _) = loaded();
        select(&mut app, "personal"); // same slot as the active 'work'
        app.on_key(key('a'));
        assert_eq!(prompt(&app).input.text(), "work");
        let op = app
            .on_key(code(KeyCode::Enter))
            .expect("no overwrite question");
        assert!(matches!(op, Op::Save { force: false, ref name, .. } if name == "work"));
    }

    #[test]
    fn save_needs_a_live_login_and_asks_when_unverified() {
        let (mut app, _) = loaded();
        select(&mut app, "none:codex");
        app.on_key(key('a'));
        assert!(app.modal.is_none());
        assert!(app.log.last().unwrap().text.contains("no live codex login"));

        select(&mut app, "claude-a");
        app.on_key(key('a'));
        type_text(&mut app, "ca");
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("unverified question expected")
        };
        assert!(
            c.question
                .contains("login changed since agentctl set it to 'claude-a'")
        );
        let op = app.on_key(key('y')).unwrap();
        assert!(matches!(
            op,
            Op::Save {
                answer: Some(true),
                ..
            }
        ));
    }

    #[test]
    fn esc_cancels_a_prompt() {
        let (mut app, b) = loaded();
        app.on_key(key('a'));
        type_text(&mut app, "x");
        assert_eq!(app.on_key(code(KeyCode::Esc)), None);
        assert!(app.modal.is_none() && !app.quit);
        assert_eq!(b.calls, ["snapshot"]);
    }

    #[test]
    fn rename_prefills_and_validates() {
        let (mut app, mut b) = loaded();
        select(&mut app, "personal");
        app.on_key(key('e'));
        let p = prompt(&app);
        assert_eq!(
            p.input.text(),
            "personal",
            "prefilled with the current name"
        );
        assert!(p.label.contains("'personal' (id 2,"), "{}", p.label);

        // taken by another claude account: same wording as the CLI, refused on Enter
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut app, "work");
        assert_eq!(
            prompt(&app).error.as_deref(),
            Some("name 'work' is already used by claude account id 1")
        );
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        assert!(app.modal.is_some());
        // a name used by another tool is fine
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut app, "gpt");
        assert_eq!(prompt(&app).error, None);
        app.on_key(code(KeyCode::Backspace));
        type_text(&mut app, "!");
        assert!(
            prompt(&app)
                .error
                .as_deref()
                .unwrap()
                .starts_with("invalid name 'gp!'")
        );
        app.on_key(code(KeyCode::Backspace));
        type_text(&mut app, "s");

        let op = app.on_key(code(KeyCode::Enter)).expect("rename op");
        assert_eq!(
            op,
            Op::Rename {
                tool: Tool::Claude,
                id: 2,
                from: "personal".into(),
                to: "gps".into()
            }
        );
        b.say = vec![(
            Level::Info,
            "Paseo providers: 1 updated (Paseo reloaded)".into(),
        )];
        app.perform(op, &mut b);
        assert_eq!(b.calls[1], "rename claude 2 gps");
        assert_eq!(
            log_of(&app),
            [
                (
                    MsgKind::Command,
                    "› agentctl claude rename personal gps".into()
                ),
                (
                    MsgKind::Info,
                    "Paseo providers: 1 updated (Paseo reloaded)".into()
                ),
            ]
        );

        // unchanged name: nothing runs
        app.on_key(key('e'));
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        assert_eq!(app.log.last().unwrap().text, "Name unchanged.");
    }

    #[test]
    fn remove_asks_and_cancel_does_nothing() {
        let (mut app, b) = loaded();
        select(&mut app, "gpt");
        assert_eq!(app.on_key(key('d')), None);
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("confirm expected")
        };
        assert!(
            c.question
                .starts_with("Remove saved pi account 'gpt' (id 3,")
                && c.question.ends_with("the live login is not changed."),
            "{}",
            c.question
        );
        assert_eq!(app.on_key(key('n')), None);
        assert!(app.modal.is_none());
        app.on_key(key('d'));
        assert_eq!(app.on_key(code(KeyCode::Esc)), None);
        assert!(app.modal.is_none() && !app.quit);
        assert_eq!(b.calls, ["snapshot"], "nothing ran");
    }

    #[test]
    fn remove_confirmed_runs_with_yes() {
        let (mut app, mut b) = loaded();
        select(&mut app, "gpt");
        app.on_key(key('d'));
        let op = app.on_key(key('y')).expect("remove op");
        assert_eq!(
            op,
            Op::Remove {
                tool: Tool::Pi,
                id: 3,
                name: "gpt".into()
            }
        );
        b.say = vec![(Level::Info, "Removed pi account 'gpt'".into())];
        b.snap.tools[2].accounts.retain(|(a, _)| a.id != 3);
        app.perform(op, &mut b);
        assert_eq!(b.calls, ["snapshot", "remove pi 3", "snapshot"]);
        assert_eq!(app.log[0].text, "› agentctl pi remove gpt --yes");
        assert_eq!(app.log[1].text, "Removed pi account 'gpt'");
        assert!(!names(&app).contains(&"gpt".to_string()));
    }

    #[test]
    fn rename_and_remove_need_an_account_row() {
        let (mut app, _) = loaded();
        select(&mut app, "none:codex");
        for k in ['e', 'd', 'x'] {
            app.on_key(key(k));
            assert!(app.modal.is_none());
            assert_eq!(app.log.last().unwrap().kind, MsgKind::Warn);
        }
    }

    #[test]
    fn exec_args_are_split_like_a_shell() {
        assert_eq!(split_args("").unwrap(), Vec::<String>::new());
        assert_eq!(split_args("  --resume  ").unwrap(), ["--resume"]);
        assert_eq!(
            split_args(r#"--model gpt-5 -p "fix the bug" it\'s 'a b'"#).unwrap(),
            ["--model", "gpt-5", "-p", "fix the bug", "it's", "a b"]
        );
        assert!(
            split_args("say \"hi")
                .unwrap_err()
                .starts_with("cannot split")
        );
    }

    #[test]
    fn exec_prompts_for_args_and_suspends() {
        let (mut app, mut b) = loaded();
        select(&mut app, "personal");
        app.on_key(key('x'));
        let p = prompt(&app);
        assert_eq!(p.input.text(), "");
        assert!(p.label.contains("without changing the active login"));
        type_text(&mut app, "--model 'x y");
        assert!(prompt(&app).error.is_some(), "unbalanced quote flagged");
        assert_eq!(app.on_key(code(KeyCode::Enter)), None, "refused");
        type_text(&mut app, "'");
        let op = app.on_key(code(KeyCode::Enter)).expect("exec op");
        assert_eq!(
            op,
            Op::Exec {
                tool: Tool::Claude,
                id: 2,
                name: "personal".into(),
                args: vec!["--model".into(), "x y".into()],
                answer: None
            }
        );
        // the event loop must hand the terminal over for this op, and only this kind of op
        let banner = op.suspends().expect("exec suspends the TUI");
        assert!(banner.contains("starting claude as 'personal'"), "{banner}");
        assert_eq!(Op::Refresh.suspends(), None);
        assert_eq!(
            Op::Remove {
                tool: Tool::Pi,
                id: 1,
                name: "x".into()
            }
            .suspends(),
            None
        );

        b.exit = 3;
        b.say = vec![(Level::Warn, "warning: could not share x".into())];
        app.perform(op, &mut b);
        assert_eq!(b.calls[1], r#"exec claude 2 ["--model", "x y"]"#);
        assert_eq!(
            log_of(&app),
            [
                (
                    MsgKind::Command,
                    "› agentctl claude exec personal -- --model 'x y'".into()
                ),
                (MsgKind::Warn, "warning: could not share x".into()),
                (MsgKind::Warn, "claude exited with status 3".into()),
            ]
        );
        assert_eq!(b.calls.last().unwrap(), "snapshot", "refreshed afterwards");
    }

    #[test]
    fn exec_status_zero_and_errors() {
        let (mut app, mut b) = loaded();
        app.on_key(key('x'));
        let op = app.on_key(code(KeyCode::Enter)).unwrap();
        app.perform(op.clone(), &mut b);
        assert_eq!(app.log[0].text, "› agentctl claude exec work");
        assert_eq!(
            app.log.last().unwrap(),
            &Msg {
                kind: MsgKind::Info,
                text: "claude exited with status 0".into()
            }
        );
        b.fail_op = Some("`claude` was not found on PATH".into());
        app.perform(op, &mut b);
        assert_eq!(
            app.log.last().unwrap(),
            &Msg {
                kind: MsgKind::Error,
                text: "error: `claude` was not found on PATH".into()
            }
        );
    }

    #[test]
    fn exec_of_unverified_account_asks_first() {
        let (mut app, _) = loaded();
        select(&mut app, "claude-a");
        app.on_key(key('x'));
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        assert!(matches!(app.modal, Some(Modal::Confirm(_))));
        let op = app.on_key(key('n')).unwrap();
        assert!(matches!(
            op,
            Op::Exec {
                answer: Some(false),
                id: 4,
                ..
            }
        ));
    }

    fn form(app: &App) -> &LoginForm {
        match &app.modal {
            Some(Modal::Login(f)) => f,
            m => panic!("login form expected, got {m:?}"),
        }
    }

    #[test]
    fn login_form_opens_for_the_selected_tool() {
        let (mut app, _) = loaded();
        select(&mut app, "personal");
        app.on_key(key('n'));
        assert_eq!(form(&app).tool, Tool::Claude);
        app.on_key(code(KeyCode::Esc));
        assert!(app.modal.is_none(), "esc cancels");

        // on a pi row, the row's provider is suggested first
        select(&mut app, "claude-a");
        app.on_key(key('n'));
        let f = form(&app);
        assert_eq!(f.tool, Tool::Pi);
        assert_eq!(f.provider.text(), "anthropic");
        assert_eq!(f.known_providers, ["anthropic", "openai-codex", "zai"]);
    }

    #[test]
    fn login_needs_a_name_and_a_pi_provider() {
        let (mut app, _) = loaded();
        select(&mut app, "gpt");
        app.on_key(key('n'));
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        assert_eq!(
            form(&app).error.as_deref(),
            Some("Enter a name to save the new account under.")
        );
        type_text(&mut app, "new");
        // clear the provider
        app.on_key(code(KeyCode::Tab));
        assert_eq!(form(&app).focus, crate::tui::form::Field::Provider);
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(app.on_key(code(KeyCode::Enter)), None, "refused");
        assert_eq!(
            form(&app).error.as_deref(),
            Some("Choose the pi provider to sign in to, e.g. anthropic.")
        );
        type_text(&mut app, "anthropic");
        let op = app.on_key(code(KeyCode::Enter)).expect("login op");
        assert!(matches!(&op, Op::Login { provider: Some(p), .. } if p == "anthropic"));

        // a name taken by another pi provider's account is refused like the CLI does
        app.on_key(key('n'));
        type_text(&mut app, "gpt");
        app.on_key(code(KeyCode::Tab));
        app.on_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_text(&mut app, "anthropic");
        assert_eq!(app.on_key(code(KeyCode::Enter)), None);
        assert!(
            form(&app)
                .error
                .as_deref()
                .unwrap()
                .starts_with("name 'gpt' is already used by pi account 'gpt' (id 3,"),
            "{:?}",
            form(&app).error
        );
    }

    #[test]
    fn login_flags_map_to_login_opts() {
        let (mut app, mut b) = loaded();
        select(&mut app, "gpt");
        app.on_key(key('n'));
        type_text(&mut app, "team");
        app.on_key(code(KeyCode::Tab)); // provider (openai-codex, from the row)
        app.on_key(code(KeyCode::Tab)); // headless
        app.on_key(key(' '));
        app.on_key(code(KeyCode::Tab)); // switch
        app.on_key(key(' '));
        app.on_key(code(KeyCode::Tab)); // force
        app.on_key(code(KeyCode::Tab)); // args
        type_text(&mut app, "--sso --org 'a b'");
        let op = app.on_key(code(KeyCode::Enter)).expect("login op");
        assert_eq!(
            op.login_opts().unwrap(),
            crate::login::LoginOpts {
                provider: Some("openai-codex".into()),
                force: false,
                headless: true,
                switch: true,
                args: vec!["--sso".into(), "--org".into(), "a b".into()],
            }
        );
        assert!(
            op.suspends()
                .unwrap()
                .contains("signing in to a new pi account 'team'")
        );
        assert_eq!(
            op.command().unwrap(),
            "agentctl pi login team -p openai-codex --headless --switch -- --sso --org 'a b'"
        );
        b.snap.tools[2].accounts.push((
            crate::tui::backend::fake::account(8, Tool::Pi, Some("openai-codex"), "team"),
            State::Active,
        ));
        app.perform(op, &mut b);
        assert!(
            b.calls[1].starts_with("login pi team LoginOpts {"),
            "{:?}",
            b.calls
        );
        assert_eq!(names(&app)[app.selected], "team", "new account selected");

        // claude: no provider, force
        select(&mut app, "work");
        app.on_key(key('n'));
        type_text(&mut app, "x");
        for _ in 0..3 {
            app.on_key(code(KeyCode::Tab));
        }
        app.on_key(key('x'));
        let op = app.on_key(code(KeyCode::Enter)).unwrap();
        let opts = op.login_opts().unwrap();
        assert_eq!(opts.provider, None);
        assert!(opts.force && !opts.headless && !opts.switch && opts.args.is_empty());
        assert_eq!(op.command().unwrap(), "agentctl claude login x --force");
    }

    #[test]
    fn login_warns_when_the_name_exists() {
        let (mut app, _) = loaded();
        select(&mut app, "work");
        app.on_key(key('n'));
        type_text(&mut app, "personal");
        let w = app.login_check(form(&app)).warning.unwrap();
        assert!(
            w.starts_with("'personal' already exists ('personal' (id 2,")
                && w.contains("refreshes it")
                && w.contains("tick “Replace”"),
            "{w}"
        );
        assert_eq!(app.login_check(form(&app)).error, None, "only a warning");
        for _ in 0..3 {
            app.on_key(code(KeyCode::Tab));
        }
        app.on_key(key(' ')); // replace
        let w = app.login_check(form(&app)).warning.unwrap();
        assert!(w.contains("will be replaced"), "{w}");
        assert!(app.on_key(code(KeyCode::Enter)).is_some());
        app.on_key(key('n'));
        type_text(&mut app, "brand-new");
        assert_eq!(app.login_check(form(&app)), LoginCheck::default());
    }

    #[test]
    fn paseo_panel_opens_refreshes_and_closes() {
        let (mut app, mut b) = loaded();
        assert!(
            app.paseo.as_ref().unwrap().detected,
            "loaded with the accounts"
        );
        assert_eq!(app.on_key(key('p')), Some(Op::Refresh));
        assert_eq!(app.panel, Some(Panel::Paseo));
        app.perform(Op::Refresh, &mut b);
        // account keys do nothing while the panel is open
        assert_eq!(app.on_key(key('d')), None);
        assert!(app.modal.is_none());
        assert_eq!(app.on_key(key('r')), Some(Op::Refresh));
        app.on_key(code(KeyCode::Esc));
        assert_eq!(app.panel, None);
        assert!(!app.quit, "esc closes the panel, not the app");
        app.on_key(key('p'));
        app.on_key(key('p'));
        assert_eq!(app.panel, None, "p toggles");
    }

    #[test]
    fn paseo_sync_runs_and_logs() {
        let (mut app, mut b) = loaded();
        app.on_key(key('p'));
        let op = app.on_key(key('s')).expect("sync");
        assert_eq!(op, Op::PaseoSync);
        b.say = vec![(
            Level::Info,
            "Paseo providers: 2 added (Paseo reloaded)".into(),
        )];
        app.perform(op, &mut b);
        assert_eq!(b.calls[1], "paseo sync");
        assert_eq!(
            log_of(&app),
            [
                (MsgKind::Command, "› agentctl paseo sync".into()),
                (
                    MsgKind::Info,
                    "Paseo providers: 2 added (Paseo reloaded)".into()
                ),
            ]
        );
        assert_eq!(app.panel, Some(Panel::Paseo), "panel stays open");
    }

    #[test]
    fn paseo_off_asks_first() {
        let (mut app, mut b) = loaded();
        app.on_key(key('p'));
        assert_eq!(app.on_key(key('o')), None);
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("confirm expected")
        };
        assert!(
            c.question
                .starts_with("Remove all agentctl providers from Paseo")
        );
        assert_eq!(app.on_key(key('n')), None, "n cancels");
        assert!(app.modal.is_none());
        assert_eq!(app.panel, Some(Panel::Paseo));
        assert_eq!(b.calls, ["snapshot"]);

        app.on_key(key('o'));
        let op = app.on_key(key('y')).expect("off");
        assert_eq!(op, Op::PaseoOff);
        b.paseo.auto = false;
        b.paseo.providers.clear();
        app.perform(op, &mut b);
        assert_eq!(b.calls[1], "paseo off");
        assert_eq!(app.log[0].text, "› agentctl paseo off");
        assert!(!app.paseo.as_ref().unwrap().auto, "state refreshed");
    }

    #[test]
    fn paseo_not_detected_refuses_sync() {
        let mut b = Fake {
            snap: sample(),
            ..Fake::default()
        };
        b.paseo.detected = false;
        b.paseo.providers.clear();
        let mut app = App::new(Header::default());
        app.perform(Op::Refresh, &mut b);
        app.on_key(key('p'));
        assert_eq!(app.on_key(key('s')), None, "nothing to sync with");
        assert_eq!(
            log_of(&app),
            [(
                MsgKind::Error,
                "error: Paseo not found (/h/.paseo/config.json does not exist; set PASEO_HOME \
                 if it lives elsewhere)"
                    .into()
            )]
        );
        // off still works (it also turns automatic sync off), after asking
        app.on_key(key('o'));
        assert_eq!(app.on_key(key('y')), Some(Op::PaseoOff));
    }

    fn update_app(info: Result<UpdateInfo, String>) -> (App, Fake) {
        let (mut app, mut b) = loaded();
        b.update = info;
        let op = app.on_key(key('u')).expect("check");
        assert_eq!(op, Op::UpdateCheck);
        assert_eq!(app.panel, Some(Panel::Update));
        app.perform(op, &mut b);
        (app, b)
    }

    #[test]
    fn update_newer_release_installs_after_confirm() {
        let (mut app, mut b) = update_app(Ok(UpdateInfo::fake("0.1.4", "v0.2.0", true)));
        assert!(matches!(&app.update, UpdateState::Checked(i) if i.newer));
        assert_eq!(
            log_of(&app),
            [
                (MsgKind::Command, "› agentctl update --check".into()),
                (MsgKind::Info, "Update available: v0.1.4 -> v0.2.0.".into()),
            ]
        );
        assert_eq!(app.on_key(key('i')), None);
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("confirm expected")
        };
        assert!(
            c.question
                .starts_with("Download agentctl v0.2.0 from GitHub")
        );
        let op = app.on_key(key('y')).expect("install");
        assert_eq!(op, Op::UpdateInstall { reinstall: false });
        b.say = vec![(Level::Info, "Updated agentctl v0.1.4 -> v0.2.0".into())];
        app.perform(op, &mut b);
        assert_eq!(b.calls.last().unwrap(), "update install v0.2.0");
        assert_eq!(app.update, UpdateState::Installed("v0.2.0".into()));
        assert!(log_of(&app).ends_with(&[
            (MsgKind::Command, "› agentctl update".into()),
            (MsgKind::Info, "Updated agentctl v0.1.4 -> v0.2.0".into()),
            (MsgKind::Info, "Restart agentctl tui to use v0.2.0.".into()),
        ]));
    }

    #[test]
    fn update_up_to_date_offers_reinstall() {
        let (mut app, mut b) = update_app(Ok(UpdateInfo::fake("0.1.4", "v0.1.4", false)));
        assert_eq!(
            app.log.last().unwrap().text,
            "agentctl v0.1.4 is up to date (latest release: v0.1.4)"
        );
        app.on_key(key('i'));
        let Some(Modal::Confirm(c)) = &app.modal else {
            panic!("confirm expected")
        };
        assert!(c.question.contains("already the latest release"));
        assert_eq!(app.on_key(code(KeyCode::Esc)), None, "cancel");
        assert_eq!(
            b.calls
                .iter()
                .filter(|c| c.starts_with("update install"))
                .count(),
            0
        );
        app.on_key(key('i'));
        let op = app.on_key(key('y')).unwrap();
        assert_eq!(op, Op::UpdateInstall { reinstall: true });
        assert_eq!(op.command().unwrap(), "agentctl update --force");
        // a failed download keeps the checked state and shows the error
        b.fail_op = Some("checksum mismatch for x".into());
        app.perform(op, &mut b);
        assert!(matches!(app.update, UpdateState::Checked(_)));
        assert_eq!(
            app.log.last().unwrap().text,
            "error: checksum mismatch for x"
        );
        assert_eq!(app.log.last().unwrap().kind, MsgKind::Error);
    }

    #[test]
    fn update_check_error_is_shown_and_retried() {
        let (mut app, mut b) = update_app(Err("GET …/releases/latest: connection refused".into()));
        assert_eq!(
            app.update,
            UpdateState::Failed("GET …/releases/latest: connection refused".into())
        );
        assert_eq!(app.log.last().unwrap().kind, MsgKind::Error);
        assert!(!app.quit);
        app.on_key(key('i'));
        assert!(app.modal.is_none(), "nothing to install");
        assert_eq!(
            app.on_key(key('r')),
            Some(Op::UpdateCheck),
            "r checks again"
        );
        b.update = Ok(UpdateInfo::fake("0.1.4", "v0.1.4", false));
        app.perform(Op::UpdateCheck, &mut b);
        assert!(matches!(app.update, UpdateState::Checked(_)));
        app.on_key(code(KeyCode::Esc));
        assert_eq!(app.panel, None);
    }

    #[test]
    fn message_scrolling() {
        let mut app = App::new(Header::default());
        for i in 0..5 {
            app.say(MsgKind::Info, format!("m{i}"));
        }
        app.on_key(key('['));
        app.on_key(key('['));
        assert_eq!(app.log_scroll, 2);
        app.on_key(key(']'));
        assert_eq!(app.log_scroll, 1);
        for _ in 0..10 {
            app.on_key(key('['));
        }
        assert_eq!(app.log_scroll, 4, "the oldest message stays visible");
        app.say(MsgKind::Info, "new");
        assert_eq!(app.log_scroll, 0, "new output scrolls to the bottom");
    }

    #[test]
    fn load_error_is_kept_not_fatal() {
        let (mut app, mut b) = loaded();
        b.fail = Some("agentctl store is locked".into());
        app.perform(Op::Refresh, &mut b);
        assert_eq!(app.load_error.as_deref(), Some("agentctl store is locked"));
        assert_eq!(app.rows().len(), 6, "last good data stays visible");
        assert!(!app.quit);
        b.fail = None;
        app.perform(Op::Refresh, &mut b);
        assert_eq!(app.load_error, None);
    }
}
