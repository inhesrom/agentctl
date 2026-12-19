//! Human and JSON output for `list` and `status`.
//!
//! Human output is a tree grouped by tool (and, for pi, by provider). Colors come from
//! `anstream`, which strips them when stdout is not a terminal or `NO_COLOR` is set and enables
//! ANSI support on Windows consoles.

use crate::ops::{LiveInfo, inspect_live};
use crate::store::{Account, Store};
use crate::tools::{self, Homes, Meta, Slot, Tool};
use anstyle::{AnsiColor, Style};
use anyhow::Result;
use serde::Serialize;

/// Friendly plan name: `self_serve_business_prolite` → `Business Pro Lite`, `max 20x` → `Max 20x`.
pub fn plan_label(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "api key" {
        return "API key".into();
    }
    let lower = lower.strip_prefix("self_serve_").unwrap_or(&lower);
    lower
        .split(['_', ' ', '-'])
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "prolite" => "Pro Lite".to_string(),
            "chatgpt" => "ChatGPT".to_string(),
            w if w.starts_with(|c: char| c.is_ascii_digit()) => w.to_string(),
            w => {
                let mut c = w.chars();
                c.next()
                    .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Org names worth showing: skip Claude's auto-created personal org.
pub fn shown_org(meta: &Meta) -> Option<&str> {
    meta.org
        .as_deref()
        .filter(|o| !o.ends_with("'s Organization") && !o.ends_with("’s Organization"))
}

// ---------- view model ----------

/// The live login of a slot, without the credential itself.
#[derive(Clone, Debug)]
pub struct Live {
    pub meta: Meta,
    /// Saved account this login verifiably belongs to.
    pub account: Option<u32>,
    /// Account agentctl last put in this slot, when the login changed in a way that cannot be
    /// verified offline (see [`LiveInfo::probable`]).
    pub probable: Option<u32>,
}

impl Live {
    fn of(info: &LiveInfo) -> Live {
        Live {
            meta: info.meta.clone(),
            account: info.account,
            probable: info.probable,
        }
    }
    /// Logged in with a login agentctl has not saved.
    pub fn unsaved(&self) -> bool {
        self.account.is_none() && self.probable.is_none()
    }
}

/// A live slot and its login, if any.
#[derive(Clone, Debug)]
pub struct LiveSlot {
    pub slot: Slot,
    pub live: Option<Live>,
}

/// Everything `list`/`status` (and the TUI) show for one tool.
#[derive(Clone, Debug)]
pub struct ToolSnap {
    pub tool: Tool,
    /// Live slots in native order: one for claude/codex, one per provider entry for pi.
    pub slots: Vec<LiveSlot>,
    /// Saved accounts in store order, with their state.
    pub accounts: Vec<(Account, State)>,
    /// Where the tool's live credential is stored (for display).
    #[cfg_attr(not(feature = "tui"), allow(dead_code))]
    pub location: String,
}

/// Accounts and live logins of several tools at one point in time.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub tools: Vec<ToolSnap>,
}

/// One row of the grouped account list.
#[derive(Clone, Debug)]
pub enum Row {
    Account(Account, State),
    /// A live login agentctl has not saved.
    Unsaved(Meta),
}

/// The rows of one slot (`claude`, `pi/anthropic`, …) in display order.
#[derive(Clone, Debug)]
pub struct Group {
    pub slot: Slot,
    pub rows: Vec<Row>,
}

/// Inspect live logins and saved accounts of `tools`, optionally only one pi `provider`.
/// Identities looked up along the way are cached in `store` (the caller saves it).
pub fn snapshot(
    store: &mut Store,
    homes: &Homes,
    tools: &[Tool],
    provider: Option<&str>,
) -> Result<Snapshot> {
    let mut out = vec![];
    for &tool in tools {
        let mut slots = vec![];
        for slot in tools::live_slots(homes, tool)? {
            if provider.is_some_and(|p| slot.provider.as_deref() != Some(p)) {
                continue;
            }
            let info = inspect_live(store, homes, &slot, true, None)?;
            slots.push(LiveSlot {
                slot,
                live: info.as_ref().map(Live::of),
            });
        }
        let accounts = store
            .accounts(tool)
            .filter(|a| provider.is_none_or(|p| a.provider.as_deref() == Some(p)))
            .map(|a| (a.clone(), state_of(a, &slots)))
            .collect();
        out.push(ToolSnap {
            tool,
            slots,
            accounts,
            location: homes.describe(tool),
        });
    }
    Ok(Snapshot { tools: out })
}

impl ToolSnap {
    /// Rows grouped by slot, in display order: pi providers with saved accounts first. Slots
    /// with nothing to show are left out; no groups at all means "not logged in".
    pub fn groups(&self) -> Vec<Group> {
        let unsaved_of = |slot: &Slot| {
            self.slots.iter().find_map(|v| {
                (v.slot == *slot)
                    .then_some(v.live.as_ref())
                    .flatten()
                    .filter(|l| l.unsaved())
            })
        };
        let has_accounts = |p: &str| {
            self.accounts
                .iter()
                .any(|(a, _)| a.provider.as_deref() == Some(p))
        };
        let slots: Vec<Slot> = if self.tool == Tool::Pi {
            let mut providers: Vec<String> = self
                .slots
                .iter()
                .filter_map(|v| v.slot.provider.clone())
                .collect();
            for (a, _) in &self.accounts {
                if let Some(p) = &a.provider
                    && !providers.contains(p)
                {
                    providers.push(p.clone());
                }
            }
            providers.sort_by_key(|p| !has_accounts(p));
            providers
                .into_iter()
                .map(|p| Slot::new(Tool::Pi, Some(p)))
                .collect()
        } else {
            vec![Slot::new(self.tool, None)]
        };
        slots
            .into_iter()
            .filter_map(|slot| {
                let mut rows: Vec<Row> = self
                    .accounts
                    .iter()
                    .filter(|(a, _)| a.provider == slot.provider)
                    .map(|(a, st)| Row::Account(a.clone(), *st))
                    .collect();
                if let Some(l) = unsaved_of(&slot) {
                    rows.push(Row::Unsaved(l.meta.clone()));
                }
                (!rows.is_empty()).then_some(Group { slot, rows })
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Active,
    /// The slot's token changed since agentctl set it and the identity could not be verified.
    Unverified,
    Inactive,
}

#[derive(Serialize)]
struct AccountJson<'a> {
    id: u32,
    tool: Tool,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'a str>,
    name: &'a str,
    state: State,
    email: Option<&'a str>,
    plan: Option<String>,
    plan_raw: Option<&'a str>,
    org: Option<&'a str>,
}

#[derive(Serialize)]
struct SlotJson<'a> {
    tool: Tool,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider: Option<&'a str>,
    logged_in: bool,
    /// Saved account this login belongs to (or probably belongs to, see `state`).
    account: Option<AccountRef<'a>>,
    state: Option<State>,
    email: Option<&'a str>,
    plan: Option<String>,
}

#[derive(Serialize)]
struct AccountRef<'a> {
    id: u32,
    name: &'a str,
}

fn state_of(a: &Account, slots: &[LiveSlot]) -> State {
    let lives = || slots.iter().filter_map(|v| v.live.as_ref());
    if lives().any(|l| l.account == Some(a.id)) {
        State::Active
    } else if lives().any(|l| l.probable == Some(a.id)) {
        State::Unverified
    } else {
        State::Inactive
    }
}

fn print_json<T: Serialize>(v: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(v)?);
    Ok(())
}

// ---------- styling ----------

fn paint(style: Style, text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    format!("{}{text}{}", style.render(), style.render_reset())
}

fn bold() -> Style {
    Style::new().bold()
}
fn dim() -> Style {
    Style::new().dimmed()
}
fn fg(c: AnsiColor) -> Style {
    Style::new().fg_color(Some(c.into()))
}

#[derive(Clone, Copy)]
enum Mark {
    Active,
    Unverified,
    Inactive,
    Unsaved,
}

impl Mark {
    fn glyph(self) -> &'static str {
        match self {
            Mark::Active => "●",
            Mark::Unverified => "?",
            Mark::Inactive => " ",
            Mark::Unsaved => "○",
        }
    }
    fn style(self) -> Style {
        match self {
            Mark::Active => fg(AnsiColor::Green).bold(),
            Mark::Unverified => fg(AnsiColor::Yellow).bold(),
            Mark::Inactive | Mark::Unsaved => dim(),
        }
    }
}

enum Line {
    Item(Item),
    Note(usize, String),
    Blank,
}

struct Item {
    indent: usize,
    mark: Mark,
    name: String,
    email: String,
    plan: String,
    /// Dimmed trailing detail: org, account id or a hint.
    tail: String,
    /// Plain (unstyled) prefix label for `status`, e.g. `pi/anthropic`.
    label: Option<String>,
}

fn print_lines(lines: &[Line]) {
    let items = || {
        lines.iter().filter_map(|l| match l {
            Line::Item(i) => Some(i),
            _ => None,
        })
    };
    let w = |f: &dyn Fn(&Item) -> usize| items().map(f).max().unwrap_or(0);
    let label_w = w(&|i| i.label.as_ref().map_or(0, |l| l.chars().count()));
    let head_w = w(&|i| i.indent + 2 + i.name.chars().count());
    let email_w = w(&|i| i.email.chars().count());
    let plan_w = w(&|i| i.plan.chars().count());

    let mut out = anstream::stdout();
    use std::io::Write;
    for line in lines {
        let text = match line {
            Line::Blank => String::new(),
            Line::Note(indent, t) => format!("{:indent$}{}", "", paint(dim(), t)),
            Line::Item(i) => {
                let mut s = String::new();
                if let Some(l) = &i.label {
                    s.push_str(&paint(bold(), l));
                    s.push_str(&" ".repeat(label_w - l.chars().count() + 2));
                }
                s.push_str(&" ".repeat(i.indent));
                s.push_str(&paint(i.mark.style(), i.mark.glyph()));
                s.push(' ');
                let name_style = match i.mark {
                    Mark::Active => bold(),
                    Mark::Unsaved => dim().italic(),
                    _ => Style::new(),
                };
                s.push_str(&paint(name_style, &i.name));
                let used = i.indent + 2 + i.name.chars().count();
                let rest = [
                    (i.email.as_str(), email_w, Style::new()),
                    (i.plan.as_str(), plan_w, fg(AnsiColor::Cyan)),
                ];
                let has_details = rest.iter().any(|(t, _, _)| !t.is_empty());
                if !has_details && matches!(i.mark, Mark::Unsaved) && !i.tail.is_empty() {
                    // Nothing to align (e.g. an unidentified login): keep the hint close.
                    s.push_str("  ");
                    s.push_str(&paint(dim(), &i.tail));
                } else if has_details || !i.tail.is_empty() {
                    s.push_str(&" ".repeat(head_w - used + 2));
                    for (t, width, style) in rest {
                        if width == 0 {
                            continue;
                        }
                        s.push_str(&paint(style, t));
                        s.push_str(&" ".repeat(width - t.chars().count() + 2));
                    }
                    s.push_str(&paint(dim(), &i.tail));
                }
                s.trim_end().to_string()
            }
        };
        let _ = writeln!(out, "{}", text.trim_end());
    }
}

fn slot_label(slot: &Slot) -> String {
    match &slot.provider {
        Some(p) => format!("{}/{p}", slot.tool),
        None => slot.tool.name().to_string(),
    }
}

fn plan_of(meta: &Meta) -> String {
    meta.plan.as_deref().map(plan_label).unwrap_or_default()
}

fn account_item(a: &Account, state: State, indent: usize) -> Item {
    let id = format!("#{}", a.id);
    Item {
        indent,
        mark: match state {
            State::Active => Mark::Active,
            State::Unverified => Mark::Unverified,
            State::Inactive => Mark::Inactive,
        },
        name: a.name.clone(),
        email: a.meta.email.clone().unwrap_or_default(),
        plan: plan_of(&a.meta),
        tail: match shown_org(&a.meta) {
            Some(o) => format!("{id}  {o}"),
            None => id,
        },
        label: None,
    }
}

fn unsaved_item(slot: &Slot, meta: &Meta, indent: usize) -> Item {
    let flag = slot
        .provider
        .as_ref()
        .map(|p| format!(" -p {p}"))
        .unwrap_or_default();
    Item {
        indent,
        mark: Mark::Unsaved,
        name: "not saved".into(),
        email: meta.email.clone().unwrap_or_default(),
        plan: plan_of(meta),
        tail: format!("→ agentctl {} save <name>{flag}", slot.tool),
        label: None,
    }
}

// ---------- list ----------

/// Hint shown for a tool with no live login and no saved accounts.
pub fn not_logged_in_hint(tool: Tool) -> String {
    match tool {
        Tool::Pi => "→ /login in pi, then: agentctl pi save <name>".into(),
        t => format!("→ log in with `{t}`, then: agentctl {t} save <name>"),
    }
}

pub fn list(
    store: &mut Store,
    homes: &Homes,
    tools: &[Tool],
    provider: Option<&str>,
    json: bool,
) -> Result<()> {
    let snap = snapshot(store, homes, tools, provider)?;

    if json {
        #[derive(Serialize)]
        struct Out<'a> {
            accounts: Vec<AccountJson<'a>>,
            unsaved: Vec<SlotJson<'a>>,
        }
        let out = Out {
            accounts: snap
                .tools
                .iter()
                .flat_map(|t| &t.accounts)
                .map(|(a, st)| AccountJson {
                    id: a.id,
                    tool: a.tool,
                    provider: a.provider.as_deref(),
                    name: &a.name,
                    state: *st,
                    email: a.meta.email.as_deref(),
                    plan: a.meta.plan.as_deref().map(plan_label),
                    plan_raw: a.meta.plan.as_deref(),
                    org: a.meta.org.as_deref(),
                })
                .collect(),
            unsaved: snap
                .tools
                .iter()
                .flat_map(|t| &t.slots)
                .filter_map(|v| Some((&v.slot, v.live.as_ref().filter(|l| l.unsaved())?)))
                .map(|(s, l)| SlotJson {
                    tool: s.tool,
                    provider: s.provider.as_deref(),
                    logged_in: true,
                    account: None,
                    state: None,
                    email: l.meta.email.as_deref(),
                    plan: l.meta.plan.as_deref().map(plan_label),
                })
                .collect(),
        };
        return print_json(&out);
    }

    let mut lines = vec![];
    for ts in &snap.tools {
        let groups = ts.groups();
        for g in &groups {
            for (k, row) in g.rows.iter().enumerate() {
                let mut item = match row {
                    Row::Account(a, st) => account_item(a, *st, 0),
                    Row::Unsaved(meta) => unsaved_item(&g.slot, meta, 0),
                };
                item.label = Some(if k == 0 {
                    slot_label(&g.slot)
                } else {
                    String::new()
                });
                lines.push(Line::Item(item));
            }
        }
        if groups.is_empty() {
            lines.push(Line::Item(Item {
                indent: 0,
                mark: Mark::Unsaved,
                name: "not logged in".into(),
                email: String::new(),
                plan: String::new(),
                tail: not_logged_in_hint(ts.tool),
                label: Some(ts.tool.name().into()),
            }));
        }
    }

    let any_unverified = snap
        .tools
        .iter()
        .flat_map(|t| &t.accounts)
        .any(|(_, st)| *st == State::Unverified);
    if any_unverified {
        lines.push(Line::Blank);
        lines.push(Line::Note(0, UNVERIFIED_NOTE.into()));
    }
    print_lines(&lines);
    Ok(())
}

pub const UNVERIFIED_NOTE: &str = "? = token changed since agentctl set it; identity not verified";

// ---------- status ----------

pub fn status(store: &mut Store, homes: &Homes, tools: &[Tool], json: bool) -> Result<()> {
    let snap = snapshot(store, homes, tools, None)?;
    let mut lines = vec![];
    let mut slots_json = vec![];
    for ts in &snap.tools {
        let tool = ts.tool;
        let live: Vec<(&Slot, &Live)> = ts
            .slots
            .iter()
            .filter_map(|v| Some((&v.slot, v.live.as_ref()?)))
            .collect();
        if live.is_empty() {
            slots_json.push((Slot::new(tool, None), None, None));
            lines.push(Line::Item(Item {
                indent: 0,
                mark: Mark::Unsaved,
                name: "not logged in".into(),
                email: String::new(),
                plan: String::new(),
                tail: String::new(),
                label: Some(tool.name().into()),
            }));
            continue;
        }
        for (slot, info) in live {
            let label = slot_label(slot);
            let saved = info
                .account
                .or(info.probable)
                .and_then(|id| store.get(id))
                .cloned();
            let mut item = match &saved {
                Some(a) => account_item(
                    a,
                    if info.account.is_some() {
                        State::Active
                    } else {
                        State::Unverified
                    },
                    0,
                ),
                None => unsaved_item(slot, &info.meta, 0),
            };
            item.label = Some(label);
            lines.push(Line::Item(item));
            let state = saved.as_ref().map(|_| {
                if info.account.is_some() {
                    State::Active
                } else {
                    State::Unverified
                }
            });
            slots_json.push((slot.clone(), Some((info.meta.clone(), saved)), state));
        }
    }
    if json {
        let out: Vec<SlotJson> = slots_json
            .iter()
            .map(|(slot, live, state)| SlotJson {
                tool: slot.tool,
                provider: slot.provider.as_deref(),
                logged_in: live.is_some(),
                account: live
                    .as_ref()
                    .and_then(|(_, a)| a.as_ref())
                    .map(|a| AccountRef {
                        id: a.id,
                        name: &a.name,
                    }),
                state: *state,
                email: live.as_ref().and_then(|(m, _)| m.email.as_deref()),
                plan: live
                    .as_ref()
                    .and_then(|(m, _)| m.plan.as_deref())
                    .map(plan_label),
            })
            .collect();
        return print_json(&out);
    }
    print_lines(&lines);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_labels() {
        assert_eq!(
            plan_label("self_serve_business_prolite"),
            "Business Pro Lite"
        );
        assert_eq!(plan_label("free"), "Free");
        assert_eq!(plan_label("max 20x"), "Max 20x");
        assert_eq!(plan_label("Ultra"), "Ultra");
        assert_eq!(plan_label("api key"), "API key");
        assert_eq!(plan_label("plus"), "Plus");
    }

    /// `snapshot` against fixture homes and a temporary store: states, unsaved logins, and the
    /// grouping/order `list` prints.
    #[test]
    fn snapshot_states_and_groups() {
        use crate::store::LastWrite;
        use serde_json::json;
        let d = tempfile::tempdir().unwrap();
        let homes = Homes {
            claude_dir_override: None,
            claude_dir: d.path().join("claude"),
            claude_json: d.path().join("claude/.claude.json"),
            codex_home: d.path().join("codex"),
            pi_dir: d.path().join("pi"),
            keychain: false,
        };
        for dir in ["claude", "codex", "pi"] {
            std::fs::create_dir_all(d.path().join(dir)).unwrap();
        }
        let write = |p: &str, v: &serde_json::Value| {
            std::fs::write(d.path().join(p), v.to_string()).unwrap();
        };
        let codex_live = json!({"OPENAI_API_KEY": "sk-1"});
        write("codex/auth.json", &codex_live);
        let ant = json!({"type": "oauth", "access": "x", "email": "a@x.y"});
        let moon_now = json!({"type": "oauth", "access": "opaque-2"});
        write(
            "pi/auth.json",
            &json!({
                "openai-codex": {"type": "api_key", "key": "k1"},
                "anthropic": ant,
                "zai": {"type": "api_key", "key": "z"},
                "moonshot": moon_now,
            }),
        );

        let mut store = Store::open_at(d.path().join("store")).unwrap();
        let slot = |t, p: Option<&str>| Slot::new(t, p.map(String::from));
        let id = |s: &Slot, v: &serde_json::Value| tools::identify(s, v, false);
        let codex = slot(Tool::Codex, None);
        store
            .add(&codex, "main", id(&codex, &codex_live), &codex_live)
            .unwrap();
        let old = json!({"OPENAI_API_KEY": "sk-2"});
        store.add(&codex, "old", id(&codex, &old), &old).unwrap();
        let s_ant = slot(Tool::Pi, Some("anthropic"));
        store.add(&s_ant, "ant", id(&s_ant, &ant), &ant).unwrap();
        let s_gem = slot(Tool::Pi, Some("gemini"));
        let gem = json!({"type": "api_key", "key": "g"});
        store.add(&s_gem, "gem", id(&s_gem, &gem), &gem).unwrap();
        // moonshot: agentctl put "moon" there, then the opaque token changed -> unverified
        let s_moon = slot(Tool::Pi, Some("moonshot"));
        let moon_then = json!({"type": "oauth", "access": "opaque-1"});
        let moon = store
            .add(&s_moon, "moon", Meta::default(), &moon_then)
            .unwrap();
        store.state.last.insert(
            s_moon.key(),
            LastWrite {
                id: moon,
                fingerprint: tools::fingerprint(&moon_then),
            },
        );

        let snap = snapshot(&mut store, &homes, &tools::ALL_TOOLS, None).unwrap();
        let names = |t: &ToolSnap| -> Vec<String> {
            t.groups()
                .iter()
                .flat_map(|g| {
                    g.rows.iter().map(|r| match r {
                        Row::Account(a, st) => format!("{}/{}:{st:?}", g.slot.key(), a.name),
                        Row::Unsaved(m) => {
                            format!("{}/unsaved:{}", g.slot.key(), m.plan.clone().unwrap())
                        }
                    })
                })
                .collect()
        };
        let [claude, codex, pi] = &snap.tools[..] else {
            panic!("three tools")
        };
        assert!(claude.groups().is_empty(), "claude: not logged in");
        assert_eq!(claude.slots.len(), 1);
        assert!(claude.slots[0].live.is_none());
        assert!(claude.location.ends_with(".credentials.json"));
        assert_eq!(names(codex), ["codex/main:Active", "codex/old:Inactive"]);
        assert_eq!(
            names(pi),
            [
                "pi:anthropic/ant:Active",
                "pi:moonshot/moon:Unverified",
                "pi:gemini/gem:Inactive",
                "pi:openai-codex/unsaved:api key",
                "pi:zai/unsaved:api key",
            ]
        );
        let moon_live = pi.slots.iter().find(|s| s.slot == s_moon).unwrap();
        let moon_live = moon_live.live.as_ref().unwrap();
        assert_eq!((moon_live.account, moon_live.probable), (None, Some(moon)));
        assert!(!moon_live.unsaved());

        // one pi provider, like `agentctl pi list -p anthropic`
        let snap = snapshot(&mut store, &homes, &[Tool::Pi], Some("anthropic")).unwrap();
        assert_eq!(names(&snap.tools[0]), ["pi:anthropic/ant:Active"]);
        assert_eq!(snap.tools[0].slots.len(), 1);
    }

    #[test]
    fn personal_org_hidden() {
        let m = |o: &str| Meta {
            org: Some(o.into()),
            ..Meta::default()
        };
        assert_eq!(shown_org(&m("me@x.com's Organization")), None);
        assert_eq!(shown_org(&m("Acme")), Some("Acme"));
    }
}
