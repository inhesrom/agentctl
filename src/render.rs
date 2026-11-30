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
fn shown_org(meta: &Meta) -> Option<&str> {
    meta.org
        .as_deref()
        .filter(|o| !o.ends_with("'s Organization") && !o.ends_with("’s Organization"))
}

// ---------- view model ----------

pub struct SlotView {
    pub slot: Slot,
    pub info: Option<LiveInfo>,
}

pub fn live_views(
    store: &mut Store,
    homes: &Homes,
    tool: Tool,
    provider: Option<&str>,
) -> Result<Vec<SlotView>> {
    let mut out = vec![];
    for slot in tools::live_slots(homes, tool)? {
        if provider.is_some_and(|p| slot.provider.as_deref() != Some(p)) {
            continue;
        }
        let info = inspect_live(store, homes, &slot, true, false)?;
        out.push(SlotView { slot, info });
    }
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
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

fn state_of(a: &Account, views: &[SlotView]) -> State {
    let infos = || views.iter().filter_map(|v| v.info.as_ref());
    if infos().any(|i| i.account == Some(a.id)) {
        State::Active
    } else if infos().any(|i| i.probable == Some(a.id)) {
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
    Heading(usize, String, Style),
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
            Line::Heading(indent, t, s) => format!("{:indent$}{}", "", paint(*s, t)),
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

fn unsaved_item(slot: &Slot, info: &LiveInfo, indent: usize) -> Item {
    let flag = slot
        .provider
        .as_ref()
        .map(|p| format!(" -p {p}"))
        .unwrap_or_default();
    Item {
        indent,
        mark: Mark::Unsaved,
        name: "not saved".into(),
        email: info.meta.email.clone().unwrap_or_default(),
        plan: plan_of(&info.meta),
        tail: format!("→ agentctl {} save <name>{flag}", slot.tool),
        label: None,
    }
}

// ---------- list ----------

pub fn list(
    store: &mut Store,
    homes: &Homes,
    tools: &[Tool],
    provider: Option<&str>,
    json: bool,
) -> Result<()> {
    let mut lines = vec![];
    let mut accounts_json: Vec<(Account, State)> = vec![];
    let mut unsaved_json: Vec<(Slot, Meta)> = vec![];
    let mut any_unverified = false;

    for (n, &tool) in tools.iter().enumerate() {
        let views = live_views(store, homes, tool, provider)?;
        let accounts: Vec<Account> = store
            .accounts(tool)
            .filter(|a| provider.is_none_or(|p| a.provider.as_deref() == Some(p)))
            .cloned()
            .collect();
        for a in &accounts {
            let st = state_of(a, &views);
            any_unverified |= st == State::Unverified;
            accounts_json.push((a.clone(), st));
        }
        for v in &views {
            if let Some(i) = &v.info
                && i.account.is_none()
                && i.probable.is_none()
            {
                unsaved_json.push((v.slot.clone(), i.meta.clone()));
            }
        }
        if json {
            continue;
        }

        if n > 0 {
            lines.push(Line::Blank);
        }
        lines.push(Line::Heading(0, tool.name().into(), bold()));
        let unsaved_of = |slot: &Slot| {
            views.iter().find_map(|v| {
                (v.slot == *slot)
                    .then_some(v.info.as_ref())
                    .flatten()
                    .filter(|i| i.account.is_none() && i.probable.is_none())
            })
        };

        if tool == Tool::Pi {
            // Providers in auth.json order, then providers only known from saved accounts.
            let mut providers: Vec<String> = views
                .iter()
                .filter_map(|v| v.slot.provider.clone())
                .collect();
            for a in &accounts {
                if let Some(p) = &a.provider
                    && !providers.contains(p)
                {
                    providers.push(p.clone());
                }
            }
            // Providers with saved accounts first; stable otherwise.
            providers.sort_by_key(|p| !accounts.iter().any(|a| a.provider.as_deref() == Some(p)));
            if providers.is_empty() {
                lines.push(Line::Note(
                    2,
                    "no logins — log in with `pi` (/login), then `agentctl pi save <name>`".into(),
                ));
            }
            for p in providers {
                lines.push(Line::Heading(2, p.clone(), fg(AnsiColor::Blue)));
                for a in accounts
                    .iter()
                    .filter(|a| a.provider.as_deref() == Some(&p))
                {
                    lines.push(Line::Item(account_item(a, state_of(a, &views), 4)));
                }
                let slot = Slot::new(Tool::Pi, Some(p));
                if let Some(i) = unsaved_of(&slot) {
                    lines.push(Line::Item(unsaved_item(&slot, i, 4)));
                }
            }
        } else {
            for a in &accounts {
                lines.push(Line::Item(account_item(a, state_of(a, &views), 2)));
            }
            let slot = Slot::new(tool, None);
            if let Some(i) = unsaved_of(&slot) {
                lines.push(Line::Item(unsaved_item(&slot, i, 2)));
            } else if accounts.is_empty() {
                lines.push(Line::Note(
                    2,
                    format!("no logins — log in with `{tool}`, then `agentctl {tool} save <name>`"),
                ));
            }
        }
    }

    if json {
        #[derive(Serialize)]
        struct Out<'a> {
            accounts: Vec<AccountJson<'a>>,
            unsaved: Vec<SlotJson<'a>>,
        }
        let out = Out {
            accounts: accounts_json
                .iter()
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
            unsaved: unsaved_json
                .iter()
                .map(|(s, m)| SlotJson {
                    tool: s.tool,
                    provider: s.provider.as_deref(),
                    logged_in: true,
                    account: None,
                    state: None,
                    email: m.email.as_deref(),
                    plan: m.plan.as_deref().map(plan_label),
                })
                .collect(),
        };
        return print_json(&out);
    }

    if any_unverified {
        lines.push(Line::Blank);
        lines.push(Line::Note(
            0,
            "? = token changed since agentctl set it; identity not verified".into(),
        ));
    }
    print_lines(&lines);
    Ok(())
}

// ---------- status ----------

pub fn status(store: &mut Store, homes: &Homes, tools: &[Tool], json: bool) -> Result<()> {
    let mut lines = vec![];
    let mut slots_json = vec![];
    for &tool in tools {
        let views = live_views(store, homes, tool, None)?;
        let views: Vec<SlotView> = views.into_iter().filter(|v| v.info.is_some()).collect();
        if views.is_empty() {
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
        for v in views {
            let info = v.info.expect("filtered");
            let label = match &v.slot.provider {
                Some(p) => format!("{tool}/{p}"),
                None => tool.name().to_string(),
            };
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
                None => unsaved_item(&v.slot, &info, 0),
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
            slots_json.push((v.slot.clone(), Some((info.meta.clone(), saved)), state));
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
