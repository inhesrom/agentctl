//! Rendering. Pure function of `App`; tested against ratatui's `TestBackend`.

use super::app::{
    App, BINDINGS, Confirm, Modal, MsgKind, Panel, Prompt, RowKind, RowView, Show, TABS,
    UpdateState,
};
use super::form::{Field, LoginForm};
use super::input::Input;
use crate::render::{State, UNVERIFIED_NOTE, not_logged_in_hint, plan_label, shown_org};
use crate::tools::{ALL_TOOLS, Meta, Tool};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Paragraph, Row, Table, TableState, Tabs, Wrap};

/// `~/x` for paths inside the home directory.
pub fn tilde(p: &std::path::Path) -> String {
    if let Some(h) = dirs::home_dir()
        && let Ok(rest) = p.strip_prefix(&h)
    {
        return format!("~/{}", rest.display());
    }
    p.display().to_string()
}

/// Smallest usable screen.
pub const MIN_WIDTH: u16 = 50;
pub const MIN_HEIGHT: u16 = 12;
/// Narrower than this, the details pane is left out.
pub const DETAILS_MIN_WIDTH: u16 = 90;

pub fn draw(f: &mut Frame, app: &App) {
    let area = f.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        f.render_widget(
            Paragraph::new(format!(
                "agentctl needs at least {MIN_WIDTH}×{MIN_HEIGHT} (this is {}×{}). Resize, or press q to quit.",
                area.width, area.height
            ))
            .wrap(Wrap { trim: true }),
            area,
        );
    } else {
        draw_screen(f, app);
    }
    if app.header.no_color {
        monochrome(f.buffer_mut());
    }
}

/// `NO_COLOR`: keep bold/dim/reverse, drop colours.
fn monochrome(buf: &mut ratatui::buffer::Buffer) {
    for cell in buf.content.iter_mut() {
        cell.fg = Color::Reset;
        cell.bg = Color::Reset;
    }
}

fn draw_screen(f: &mut Frame, app: &App) {
    let area = f.area();
    // Short screens get a one-line message area.
    let message_lines = if area.height < 20 { 1 } else { 4 };
    let [header, tabs, body, messages, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(message_lines + 2),
        Constraint::Length(1),
    ])
    .areas(area);
    f.render_widget(header_line(app), header);
    f.render_widget(tabs_line(app), tabs);
    if area.width >= DETAILS_MIN_WIDTH {
        let [list, details] =
            Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)])
                .areas(body);
        draw_accounts(f, app, list);
        draw_details(f, app, details);
    } else {
        draw_accounts(f, app, body);
    }
    draw_messages(f, app, messages);
    f.render_widget(footer_line(app, footer.width), footer);
    match app.panel {
        Some(Panel::Paseo) => draw_paseo(f, app),
        Some(Panel::Update) => draw_update(f, app),
        None => {}
    }
    if let Some(m) = &app.modal {
        draw_modal(f, app, m);
    }
    if app.help {
        draw_help(f);
    }
}

fn msg_style(kind: MsgKind) -> Style {
    match kind {
        MsgKind::Command => Style::new().dim(),
        MsgKind::Info => Style::new(),
        MsgKind::Warn => Style::new().fg(Color::Yellow),
        MsgKind::Error => Style::new().fg(Color::Red).bold(),
    }
}

/// Rows `text` takes when wrapped at `width` columns.
fn wrapped_rows(text: &str, width: u16) -> usize {
    let w = Span::raw(text).width().max(1);
    w.div_ceil(width.max(1) as usize)
}

/// Split `text` into rows of at most `width` characters (exact, unlike word wrapping, so the
/// message area can keep the newest line in view).
fn hard_wrap(text: &str, width: u16) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars
        .chunks(width.max(1) as usize)
        .map(|c| c.iter().collect())
        .collect()
}

fn draw_messages(f: &mut Frame, app: &App, area: Rect) {
    let end = app.log.len() - app.log_scroll.min(app.log.len());
    let mut title = vec![Span::raw(" Messages ")];
    if app.log_scroll > 0 {
        title.push(Span::raw(format!("(↑{} — ] for newer) ", app.log_scroll)).dim());
    }
    let block = Block::bordered().title(Line::from(title));
    let inner = block.inner(area);
    let mut lines: Vec<Line> = app.log[..end]
        .iter()
        .flat_map(|m| {
            hard_wrap(&m.text, inner.width)
                .into_iter()
                .map(|t| Line::styled(t, msg_style(m.kind)))
        })
        .collect();
    // Newest at the bottom.
    let keep = lines.len().saturating_sub(inner.height as usize);
    lines.drain(..keep);
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn draw_modal(f: &mut Frame, app: &App, m: &Modal) {
    match m {
        Modal::Confirm(c) => draw_confirm(f, c),
        Modal::Prompt(p) => draw_prompt(f, p),
        Modal::Login(form) => draw_login(f, app, form),
    }
}

fn input_spans(input: &Input, focused: bool) -> Vec<Span<'static>> {
    let (before, at, after) = input.split();
    if focused {
        vec![
            Span::raw(before),
            Span::raw(at).reversed(),
            Span::raw(after),
        ]
    } else {
        vec![Span::raw(input.text())]
    }
}

fn draw_login(f: &mut Frame, app: &App, form: &LoginForm) {
    let focus = |field: Field| form.focus == field;
    let label = |field: Field, text: &str| {
        let s = Span::raw(format!("{text:<11}"));
        if focus(field) {
            Span::raw(format!("▸ {}", s.content)).bold().fg(Color::Cyan)
        } else {
            Span::raw(format!("  {}", s.content))
        }
    };
    let check = |field: Field, on: bool, text: &str| {
        let mark = if on { "[x] " } else { "[ ] " };
        let line = Line::from(vec![
            Span::raw(if focus(field) { "▸ " } else { "  " }),
            Span::raw(mark).bold(),
            Span::raw(text.to_string()),
        ]);
        if focus(field) {
            line.fg(Color::Cyan)
        } else {
            line
        }
    };
    let mut lines = vec![];
    let mut tool = vec![label(Field::Tool, "Tool")];
    for t in ALL_TOOLS {
        let s = Span::raw(format!(" {t} "));
        tool.push(if t == form.tool {
            s.reversed()
        } else {
            s.dim()
        });
    }
    lines.push(Line::from(tool));
    let mut name = vec![label(Field::Name, "Name")];
    name.extend(input_spans(&form.name, focus(Field::Name)));
    lines.push(Line::from(name));
    if form.tool == Tool::Pi {
        let mut p = vec![label(Field::Provider, "Provider")];
        p.extend(input_spans(&form.provider, focus(Field::Provider)));
        lines.push(Line::from(p));
        if !form.known_providers.is_empty() {
            lines.push(
                Line::from(format!(
                    "             known: {}",
                    form.known_providers.join(", ")
                ))
                .dim(),
            );
        }
    }
    lines.push(check(
        Field::Headless,
        form.headless,
        "No browser on this machine (device code / paste a code)",
    ));
    lines.push(check(
        Field::Switch,
        form.switch,
        "Make it the active login afterwards",
    ));
    lines.push(check(
        Field::Force,
        form.force,
        "Replace an existing account with this name",
    ));
    let mut args = vec![label(Field::Args, "Extra args")];
    args.extend(input_spans(&form.args, focus(Field::Args)));
    if form.args.text().is_empty() && !focus(Field::Args) {
        args.push(Span::raw("for the tool's login, e.g. --sso").dim());
    }
    lines.push(Line::from(args));
    lines.push(Line::default());
    let check = app.login_check(form);
    if let Some(w) = check.warning {
        lines.push(Line::from(w).fg(Color::Yellow));
    }
    if let Some(e) = &form.error {
        lines.push(Line::from(e.clone()).fg(Color::Red));
    }
    lines.push(
        Line::from(
            "Runs the tool's own sign-in in this terminal; your current login is not affected.",
        )
        .dim(),
    );
    lines.push(key_hint(&[
        ("⏎", "sign in"),
        ("tab ↑↓", "field"),
        ("←→", "tool"),
        ("space", "toggle"),
        ("esc", "cancel"),
    ]));
    draw_box(f, " Sign in to a new account ", lines, Color::Cyan);
}

fn key_hint(keys: &[(&str, &str)]) -> Line<'static> {
    let mut spans = vec![];
    for (k, what) in keys {
        spans.push(Span::raw(k.to_string()).bold());
        spans.push(Span::raw(format!(" {what}   ")).dim());
    }
    Line::from(spans)
}

/// A bordered box sized to its (wrapped) lines, centered on screen.
fn draw_box(f: &mut Frame, title: &str, lines: Vec<Line<'static>>, color: Color) {
    let w = 72.min(f.area().width);
    let h: u16 = lines
        .iter()
        .map(|l| wrapped_rows(&l.to_string(), w.saturating_sub(2)) as u16)
        .sum::<u16>()
        + 2;
    let area = centered(f.area(), w, h);
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).block(
            Block::bordered()
                .title(title.to_string())
                .border_style(Style::new().fg(color)),
        ),
        area,
    );
}

fn draw_confirm(f: &mut Frame, c: &Confirm) {
    let lines = vec![
        Line::from(c.question.clone()),
        Line::default(),
        key_hint(&[
            ("y", "yes"),
            ("n", if c.no.is_some() { "no" } else { "cancel" }),
            ("esc", "cancel"),
        ]),
    ];
    draw_box(f, " Confirm ", lines, Color::Yellow);
}

fn draw_prompt(f: &mut Frame, p: &Prompt) {
    let (before, at, after) = p.input.split();
    let mut lines = vec![
        Line::from(p.label.clone()),
        Line::from(vec![
            Span::raw("› ").bold(),
            Span::raw(before),
            Span::raw(at).reversed(),
            Span::raw(after),
        ]),
    ];
    if let Some(e) = &p.error {
        lines.push(Line::from(e.clone()).fg(Color::Red));
    }
    lines.push(Line::default());
    lines.push(key_hint(&[("⏎", p.submit), ("esc", "cancel")]));
    draw_box(f, &p.title, lines, Color::Cyan);
}

fn header_line(app: &App) -> Line<'static> {
    let h = &app.header;
    let sep = || Span::raw("  ·  ");
    Line::from(vec![
        Span::raw(format!(" agentctl v{}", h.version)).bold(),
        sep(),
        Span::raw(format!("store {}", tilde(&h.store_root))),
        sep(),
        Span::raw(if h.offline { "offline" } else { "online" }),
        sep(),
        Span::raw(format!("Paseo {}", paseo_state(app))),
    ])
    .style(Style::new().add_modifier(Modifier::REVERSED))
}

/// Short Paseo state for the header.
fn paseo_state(app: &App) -> &'static str {
    match &app.paseo {
        None => "?",
        Some(i) if !i.detected => "not installed",
        Some(i) if i.env_off => "off (AGENTCTL_PASEO=0)",
        Some(i) if !i.auto => "sync off",
        Some(_) => "sync on",
    }
}

fn draw_paseo(f: &mut Frame, app: &App) {
    let mut lines = vec![];
    match &app.paseo {
        None => lines.push(Line::from("Loading…").dim()),
        Some(i) => {
            lines.push(field("config", tilde(&i.config)));
            if !i.detected {
                lines.push(Line::default());
                lines.push(
                    Line::from(format!(
                        "Paseo not detected ({} not found). Set PASEO_HOME if it lives \
                         elsewhere.",
                        tilde(&i.config)
                    ))
                    .fg(Color::Yellow),
                );
            } else {
                lines.push(if i.env_off {
                    field("auto-sync", "off: AGENTCTL_PASEO=0 is set").fg(Color::Yellow)
                } else if i.auto {
                    field("auto-sync", "on — login/save/rename/remove update Paseo")
                } else {
                    field("auto-sync", "off (s turns it back on)").fg(Color::Yellow)
                });
                lines.push(Line::default());
                if let Some(e) = &i.error {
                    lines.push(Line::from(format!("error: {e}")).fg(Color::Red));
                } else if i.providers.is_empty() {
                    lines.push(
                        Line::from("No agentctl providers in Paseo yet (s to add them).").dim(),
                    );
                } else {
                    lines.push(Line::from("Providers in Paseo's launcher:").bold());
                    for (id, label) in &i.providers {
                        lines.push(Line::from(vec![
                            Span::raw(format!("  {id:<22} ")).dim(),
                            match label {
                                Some(l) => Span::raw(l.clone()),
                                None => Span::raw("(missing — s to sync)").fg(Color::Yellow),
                            },
                        ]));
                    }
                }
            }
        }
    }
    lines.push(Line::default());
    lines.push(
        Line::from("Each saved account can appear as its own provider in Paseo's agent launcher.")
            .dim(),
    );
    lines.push(key_hint(&[
        ("s", "sync"),
        ("o", "off"),
        ("r", "reload"),
        ("esc", "close"),
    ]));
    draw_box(f, " Paseo ", lines, Color::Magenta);
}

fn draw_update(f: &mut Frame, app: &App) {
    let mut lines = vec![field("installed", format!("v{}", app.header.version))];
    let mut keys = vec![("r", "check again"), ("esc", "close")];
    match &app.update {
        UpdateState::NotChecked => lines.push(Line::from("Checking GitHub…").dim()),
        UpdateState::Failed(e) => {
            lines.push(Line::default());
            lines.push(Line::from(format!("error: {e}")).fg(Color::Red));
        }
        UpdateState::Checked(info) => {
            lines.push(field("latest", info.tag.clone()));
            lines.push(Line::default());
            if info.newer {
                lines.push(Line::from(format!("{} is available.", info.tag)).fg(Color::Green));
                keys.insert(0, ("i", "install"));
            } else {
                lines.push(Line::from("agentctl is up to date."));
                keys.insert(0, ("i", "reinstall"));
            }
        }
        UpdateState::Installed(tag) => {
            lines.push(field("latest", tag.clone()));
            lines.push(Line::default());
            lines.push(
                Line::from(format!(
                    "Installed {tag}. Quit and restart agentctl tui to use it."
                ))
                .fg(Color::Green),
            );
        }
    }
    lines.push(Line::default());
    lines.push(
        Line::from("Downloads come from GitHub releases and are checked against SHA256SUMS.").dim(),
    );
    lines.push(key_hint(&keys));
    draw_box(f, " Update agentctl ", lines, Color::Green);
}

fn tabs_line(app: &App) -> Tabs<'static> {
    let titles = TABS
        .iter()
        .enumerate()
        .map(|(i, t)| format!("{} {}", i + 1, t.title()));
    let selected = TABS.iter().position(|t| *t == app.tab);
    Tabs::new(titles)
        .select(selected)
        .highlight_style(Style::new().bold().reversed())
        .divider(" ")
        .padding(" ", " ")
}

/// Keys the footer offers right now: what applies to the selected row first, then the rest.
pub fn footer_keys(app: &App) -> Vec<(&'static str, &'static str)> {
    if app.panel.is_some() {
        return vec![("esc", "close"), ("?", "help")];
    }
    let row = app.selected_row().map(|r| r.kind);
    let applies = |show: Show| match show {
        Show::Always => true,
        Show::Account => matches!(row, Some(RowKind::Account(..))),
        Show::Unsaved => matches!(row, Some(RowKind::Unsaved(_))),
        Show::HelpOnly => false,
    };
    BINDINGS
        .iter()
        .filter(|b| applies(b.show))
        .map(|b| (b.keys.split(' ').next().unwrap_or(b.keys), b.action))
        .collect()
}

fn footer_line(app: &App, width: u16) -> Line<'static> {
    if let Some(b) = app.busy {
        return Line::from(format!(" {b}")).fg(Color::Yellow).bold();
    }
    let keys = footer_keys(app);
    // Drop keys from the middle until it fits; `?` and `q` (last) always stay.
    let (mut head, tail) = keys.split_at(keys.len().saturating_sub(2));
    let len = |ks: &[(&str, &str)]| -> usize {
        ks.iter()
            .map(|(k, a)| k.chars().count() + a.chars().count() + 3)
            .sum::<usize>()
            + 1
    };
    while !head.is_empty() && len(head) + len(tail) > width as usize {
        head = &head[..head.len() - 1];
    }
    let mut spans = vec![Span::raw(" ")];
    for (k, a) in head.iter().chain(tail) {
        spans.push(Span::raw(k.to_string()).bold());
        spans.push(Span::raw(format!(" {a}  ")).dim());
    }
    Line::from(spans)
}

fn mark(kind: &RowKind) -> Span<'static> {
    match kind {
        RowKind::Account(_, State::Active) => Span::raw("●").fg(Color::Green).bold(),
        RowKind::Account(_, State::Unverified) => Span::raw("?").fg(Color::Yellow).bold(),
        RowKind::Account(_, State::Inactive) => Span::raw(" "),
        RowKind::Unsaved(_) | RowKind::NotLoggedIn => Span::raw("○").dim(),
    }
}

fn plan_of(meta: &Meta) -> String {
    meta.plan.as_deref().map(plan_label).unwrap_or_default()
}

/// Cells after the label: mark, name, email, plan, detail.
fn cells(r: &RowView) -> [Span<'static>; 5] {
    match &r.kind {
        RowKind::Account(a, st) => {
            let name = Span::raw(a.name.clone());
            [
                mark(&r.kind),
                if *st == State::Active {
                    name.bold()
                } else {
                    name
                },
                Span::raw(a.meta.email.clone().unwrap_or_default()),
                Span::raw(plan_of(&a.meta)).fg(Color::Cyan),
                Span::raw(match shown_org(&a.meta) {
                    Some(o) => format!("#{}  {o}", a.id),
                    None => format!("#{}", a.id),
                })
                .dim(),
            ]
        }
        RowKind::Unsaved(meta) => [
            mark(&r.kind),
            Span::raw("not saved").dim().italic(),
            Span::raw(meta.email.clone().unwrap_or_default()),
            Span::raw(plan_of(meta)).fg(Color::Cyan),
            Span::raw(""),
        ],
        RowKind::NotLoggedIn => [
            mark(&r.kind),
            Span::raw("not logged in").dim().italic(),
            Span::raw(""),
            Span::raw(""),
            Span::raw(""),
        ],
    }
}

fn draw_accounts(f: &mut Frame, app: &App, area: Rect) {
    let mut title = vec![Span::raw(" Accounts ")];
    if let Some(p) = &app.provider {
        title.push(Span::raw(format!("· pi provider {p} ")).fg(Color::Cyan));
    }
    let block = Block::bordered().title(Line::from(title));
    let rows = app.rows();
    if rows.is_empty() {
        let text = match &app.load_error {
            Some(_) => "Could not load accounts.",
            None if app.busy.is_some() => "",
            None => "Nothing to show.",
        };
        f.render_widget(Paragraph::new(text).dim().block(block), area);
        return;
    }
    let cells: Vec<(String, [Span<'static>; 5])> =
        rows.iter().map(|r| (r.label.clone(), cells(r))).collect();
    let width = |i: usize| cells.iter().map(|(_, c)| c[i].width()).max().unwrap_or(0) as u16;
    let label_w = cells
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0) as u16;
    let widths = [
        Constraint::Length(label_w),
        Constraint::Length(1),
        Constraint::Length(width(1)),
        Constraint::Length(width(2)),
        Constraint::Length(width(3)),
        Constraint::Fill(1),
    ];
    let table_rows = cells.into_iter().map(|(label, c)| {
        let mut v = vec![Cell::from(Span::raw(label).bold())];
        v.extend(c.into_iter().map(Cell::from));
        Row::new(v)
    });
    let table = Table::new(table_rows, widths)
        .block(block)
        .column_spacing(2)
        .row_highlight_style(Style::new().reversed());
    let mut state = TableState::default().with_selected(Some(app.selected));
    f.render_stateful_widget(table, area, &mut state);
}

fn field(name: &str, value: impl Into<String>) -> Line<'static> {
    Line::from(vec![
        Span::raw(format!("{name:<10}")).dim(),
        Span::raw(value.into()),
    ])
}

fn tool_line(r: &RowView) -> Line<'static> {
    match &r.slot.provider {
        Some(p) => field("tool", format!("pi · provider {p}")),
        None => field("tool", r.slot.tool.name()),
    }
}

fn plan_field(meta: &Meta) -> Option<Line<'static>> {
    let raw = meta.plan.as_deref()?;
    let label = plan_label(raw);
    Some(if label.eq_ignore_ascii_case(raw) {
        field("plan", label)
    } else {
        field("plan", format!("{label} ({raw})"))
    })
}

fn location(app: &App, tool: Tool) -> String {
    app.snap
        .tools
        .iter()
        .find(|t| t.tool == tool)
        .map(|t| t.location.clone())
        .unwrap_or_default()
}

fn details(app: &App) -> Vec<Line<'static>> {
    let Some(r) = app.selected_row() else {
        return vec![];
    };
    let mut lines = vec![];
    match &r.kind {
        RowKind::Account(a, st) => {
            lines.push(Line::from(vec![
                Span::raw(a.name.clone()).bold(),
                Span::raw(format!("  #{}", a.id)).dim(),
            ]));
            lines.push(Line::default());
            lines.push(tool_line(&r));
            lines.push(match st {
                State::Active => field("state", "active login").fg(Color::Green),
                State::Unverified => {
                    field("state", "probably active (unverified)").fg(Color::Yellow)
                }
                State::Inactive => field("state", "saved, not active"),
            });
            if let Some(e) = &a.meta.email {
                lines.push(field("email", e.clone()));
            }
            lines.extend(plan_field(&a.meta));
            if let Some(o) = &a.meta.org {
                lines.push(field("org", o.clone()));
            }
            let profile = app
                .header
                .store_root
                .join("profiles")
                .join(a.id.to_string());
            lines.push(field("profile", tilde(&profile)));
        }
        RowKind::Unsaved(meta) => {
            lines.push(Line::from("Live login, not saved").bold());
            lines.push(Line::default());
            lines.push(tool_line(&r));
            if let Some(e) = &meta.email {
                lines.push(field("email", e.clone()));
            }
            lines.extend(plan_field(meta));
            lines.push(field("stored", location(app, r.slot.tool)));
            lines.push(Line::default());
            let flag = r
                .slot
                .provider
                .as_ref()
                .map(|p| format!(" -p {p}"))
                .unwrap_or_default();
            lines.push(
                Line::from(format!(
                    "Save it with: agentctl {} save <name>{flag}",
                    r.slot.tool
                ))
                .dim(),
            );
        }
        RowKind::NotLoggedIn => {
            lines.push(Line::from(format!("{} — not logged in", r.slot.tool)).bold());
            lines.push(Line::default());
            if let Some(p) = &r.slot.provider {
                lines.push(field("provider", p.clone()));
            }
            lines.push(field("stored", location(app, r.slot.tool)));
            lines.push(Line::default());
            lines.push(Line::from(not_logged_in_hint(r.slot.tool)).dim());
        }
    }
    if app.any_unverified() {
        lines.push(Line::default());
        lines.push(Line::from(UNVERIFIED_NOTE).fg(Color::Yellow));
    }
    lines
}

fn draw_details(f: &mut Frame, app: &App, area: Rect) {
    let mut lines = details(app);
    if let Some(e) = &app.load_error {
        lines.insert(0, Line::from(format!("error: {e}")).fg(Color::Red));
        lines.insert(1, Line::default());
    }
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(Block::bordered().title(" Details ")),
        area,
    );
}

/// A centered rectangle of at most `w`×`h` inside `area`.
pub fn centered(area: Rect, w: u16, h: u16) -> Rect {
    let [r] = Layout::vertical([Constraint::Length(h.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [r] = Layout::horizontal([Constraint::Length(w.min(area.width))])
        .flex(Flex::Center)
        .areas(r);
    r
}

fn draw_help(f: &mut Frame) {
    let mut lines: Vec<Line> = BINDINGS
        .iter()
        .map(|b| {
            Line::from(vec![
                Span::raw(format!(" {:<8}", b.keys)).bold(),
                Span::raw(format!("{:<16}", b.action)),
                Span::raw(b.cli).dim(),
            ])
        })
        .collect();
    lines.push(Line::default());
    lines.push(
        Line::from(
            " The right column is the equivalent command line; every action runs the same code.",
        )
        .dim(),
    );
    lines.push(Line::from(" Press any key to close.").dim());
    let area = centered(f.area(), 96, lines.len() as u16 + 2);
    f.render_widget(Clear, area);
    f.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(" Keys ")),
        area,
    );
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tui::app::tests::{code, key, loaded};
    use crate::tui::app::{App, Header, MsgKind};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode;

    /// Render `app` into a `w`×`h` buffer and return it as plain text lines.
    pub fn render(app: &App, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn app() -> App {
        App::new(Header {
            version: "9.9.9".into(),
            store_root: "/tmp/store".into(),
            offline: true,
            no_color: false,
        })
    }

    fn line_with<'a>(s: &'a str, needle: &str) -> &'a str {
        s.lines()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line with {needle:?} in\n{s}"))
    }

    #[test]
    fn header_and_footer() {
        let s = render(&app(), 120, 14);
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[0].contains("agentctl v9.9.9"), "{s}");
        assert!(lines[0].contains("store /tmp/store"), "{s}");
        assert!(lines[0].contains("offline"), "{s}");
        assert!(
            lines[1].contains("1 All") && lines[1].contains("4 pi"),
            "{s}"
        );
        assert!(lines[13].contains("? help"), "{s}");
        assert!(lines[13].contains("q quit"), "{s}");
    }

    #[test]
    fn busy_replaces_footer() {
        let mut a = app();
        a.busy = Some("Loading accounts…");
        let s = render(&a, 100, 14);
        assert!(
            s.lines().last().unwrap().contains("Loading accounts…"),
            "{s}"
        );
    }

    #[test]
    fn help_overlay() {
        let mut a = app();
        assert!(!render(&a, 80, 20).contains("Press any key to close"));
        a.on_key(key('?'));
        let s = render(&a, 80, 20);
        assert!(s.contains("Keys"), "{s}");
        assert!(s.contains("Press any key to close"), "{s}");
    }

    #[test]
    fn marks_and_rows() {
        let (a, _) = loaded();
        let s = render(&a, 140, 22);
        let row = |n| line_with(&s, n);
        assert!(
            row("work").contains("claude") && row("work").contains("●"),
            "{s}"
        );
        assert!(row("work").contains("work@example.com") && row("work").contains("Pro"));
        assert!(row("work").contains("#1"));
        assert!(!row("personal").contains("●") && !row("personal").contains("claude"));
        assert!(row("not logged in").contains("codex") && row("not logged in").contains("○"));
        assert!(row("claude-a").contains("pi/anthropic") && row("claude-a").contains("?"));
        assert!(row("gpt").contains("pi/openai-codex") && row("gpt").contains("●"));
        assert!(row("not saved").contains("pi/zai") && row("not saved").contains("○"));
        assert!(row("not saved").contains("zed@example.com"));
    }

    #[test]
    fn details_follow_selection() {
        let (mut a, _) = loaded();
        let s = render(&a, 140, 26);
        assert!(s.contains("active login"), "{s}");
        // The profile path uses the platform's separator (`profiles\1` on Windows).
        let profile = std::path::Path::new("profiles").join("1");
        assert!(s.contains(&profile.display().to_string()), "{s}");
        assert!(
            s.contains("? = token changed since agentctl set it;"),
            "legend shown when something is unverified:\n{s}"
        );
        a.on_key(key('j'));
        assert!(render(&a, 140, 26).contains("saved, not active"));
        a.on_key(key('j'));
        let s = render(&a, 140, 26);
        assert!(s.contains("codex — not logged in"), "{s}");
        assert!(s.contains("/h/.codex/auth.json"), "{s}");
        a.on_key(code(KeyCode::End));
        let s = render(&a, 140, 26);
        assert!(s.contains("Live login, not saved"), "{s}");
        assert!(s.contains("agentctl pi save <name> -p zai"), "{s}");
        a.on_key(key('k'));
        assert!(render(&a, 140, 26).contains("probably active (unverified)"));
    }

    #[test]
    fn tab_and_filter_render() {
        let (mut a, _) = loaded();
        a.on_key(key('f'));
        a.on_key(key('f'));
        let s = render(&a, 140, 16);
        assert!(s.contains("pi provider anthropic"), "{s}");
        assert!(s.contains("claude-a") && !s.contains("gpt@") && !s.contains("work@"));
    }

    /// The colour of the first cell of the line containing `needle`.
    fn fg_of(app: &App, w: u16, h: u16, needle: &str) -> Option<Color> {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        let text = render(app, w, h);
        let (y, line) = text.lines().enumerate().find(|(_, l)| l.contains(needle))?;
        let x = line[..line.find(needle)?].chars().count() as u16;
        buf[(x, y as u16)].fg.into()
    }

    #[test]
    fn messages_newest_at_bottom_with_colours() {
        let (mut a, _) = loaded();
        for i in 0..6 {
            a.say(MsgKind::Info, format!("line {i}"));
        }
        a.say(MsgKind::Warn, "warning: careful");
        a.say(MsgKind::Error, "error: it broke");
        let s = render(&a, 120, 24);
        assert!(
            s.contains("error: it broke") && s.contains("warning: careful"),
            "{s}"
        );
        assert!(
            s.contains("line 5") && !s.contains("line 3"),
            "only the newest fit:\n{s}"
        );
        assert_eq!(fg_of(&a, 120, 24, "error: it broke"), Some(Color::Red));
        assert_eq!(fg_of(&a, 120, 24, "warning: careful"), Some(Color::Yellow));

        a.on_key(key('['));
        a.on_key(key('['));
        let s = render(&a, 120, 24);
        assert!(
            !s.contains("error: it broke") && s.contains("line 3"),
            "{s}"
        );
        assert!(s.contains("] for newer"), "{s}");

        // long lines wrap and the newest row stays visible
        a.say(MsgKind::Info, format!("{}END", "x".repeat(300)));
        assert!(render(&a, 120, 24).contains("END"));
    }

    #[test]
    fn confirm_modal_renders_question_and_keys() {
        let (mut a, _) = loaded();
        a.selected = 4; // claude-a, unverified
        a.on_key(code(KeyCode::Enter));
        let s = render(&a, 120, 30);
        assert!(s.contains("Confirm"), "{s}");
        assert!(s.contains("login changed since agentctl set it"), "{s}");
        assert!(
            s.contains("y yes") && s.contains("n no") && s.contains("esc cancel"),
            "{s}"
        );
    }

    #[test]
    fn prompt_renders_label_input_and_error() {
        let (mut a, _) = loaded();
        a.on_key(code(KeyCode::End)); // pi/zai, not saved
        a.on_key(key('a'));
        for c in "ze d".chars() {
            a.on_key(key(c));
        }
        let s = render(&a, 120, 30);
        assert!(s.contains("Save pi (zai) login"), "{s}");
        assert!(
            s.contains("Save the live pi (zai) login (zed@example.com, Plus) as:"),
            "{s}"
        );
        assert!(s.contains("› ze d"), "{s}");
        assert!(s.contains("invalid name 'ze d'"), "{s}");
        assert!(s.contains("⏎ save") && s.contains("esc cancel"), "{s}");
    }

    #[test]
    fn login_form_renders_fields_and_warning() {
        let (mut a, _) = loaded();
        a.selected = 4; // pi/anthropic
        a.on_key(key('n'));
        for c in "claude-a".chars() {
            a.on_key(key(c));
        }
        let s = render(&a, 120, 34);
        assert!(s.contains("Sign in to a new account"), "{s}");
        assert!(s.contains("▸ Name") && s.contains("claude-a"), "{s}");
        assert!(s.contains("Provider") && s.contains("known: anthropic, openai-codex, zai"));
        assert!(s.contains("[ ] No browser on this machine"), "{s}");
        assert!(s.contains("already exists"), "{s}");
        assert!(s.contains("⏎ sign in"), "{s}");
    }

    #[test]
    fn paseo_panel_and_header_state() {
        let (mut a, mut b) = loaded();
        assert!(
            render(&a, 140, 30)
                .lines()
                .next()
                .unwrap()
                .contains("Paseo sync on")
        );
        a.on_key(key('p'));
        let s = render(&a, 140, 30);
        assert!(s.contains(" Paseo "), "{s}");
        assert!(
            s.contains("agentctl-claude-1") && s.contains("Claude · work"),
            "{s}"
        );
        assert!(
            s.contains("agentctl-pi-4") && s.contains("(missing — s to sync)"),
            "{s}"
        );
        assert!(s.contains("s sync") && s.contains("o off"), "{s}");

        b.paseo.detected = false;
        a.perform(crate::tui::app::Op::Refresh, &mut b);
        let s = render(&a, 140, 30);
        assert!(s.contains("Paseo not detected"), "{s}");
        assert!(
            s.lines().next().unwrap().contains("Paseo not installed"),
            "{s}"
        );
    }

    #[test]
    fn update_panel_states() {
        use crate::tui::app::Op;
        use crate::update::UpdateInfo;
        let (mut a, mut b) = loaded();
        assert_eq!(a.on_key(key('u')), Some(Op::UpdateCheck));
        assert!(render(&a, 120, 30).contains("Checking GitHub…"));
        b.update = Ok(UpdateInfo::fake("9.9.9", "v9.9.10", true));
        a.perform(Op::UpdateCheck, &mut b);
        let s = render(&a, 120, 30);
        assert!(
            s.contains("Update agentctl") && s.contains("v9.9.10 is available."),
            "{s}"
        );
        assert!(s.contains("i install"), "{s}");
        b.update = Ok(UpdateInfo::fake("9.9.9", "v9.9.9", false));
        a.perform(Op::UpdateCheck, &mut b);
        let s = render(&a, 120, 30);
        assert!(s.contains("up to date") && s.contains("i reinstall"), "{s}");
        b.update = Err("GET https://api.github.com/…: timeout".into());
        a.perform(Op::UpdateCheck, &mut b);
        assert!(render(&a, 120, 30).contains("error: GET https://api.github.com/…: timeout"));
    }

    fn footer(app: &App, w: u16) -> String {
        render(app, w, 30).lines().last().unwrap().to_string()
    }

    #[test]
    fn footer_follows_the_selected_row() {
        let (mut a, _) = loaded();
        let f = footer(&a, 140); // 'work', a saved account
        assert!(f.contains("⏎ switch") && f.contains("x run") && f.contains("d remove"));
        assert!(!f.contains("a save"), "{f}");
        a.on_key(code(KeyCode::End)); // unsaved pi/zai
        let f = footer(&a, 140);
        assert!(f.contains("a save") && f.contains("n new login"), "{f}");
        assert!(!f.contains("switch") && !f.contains("remove"), "{f}");
        a.on_key(key('k'));
        a.on_key(key('k'));
        a.on_key(key('k')); // codex: not logged in
        let f = footer(&a, 140);
        assert!(f.contains("n new login") && !f.contains("a save") && !f.contains("switch"));
        a.on_key(key('p'));
        let f = footer(&a, 140);
        assert!(f.contains("esc close") && f.contains("? help"), "{f}");
        a.on_key(code(KeyCode::Esc));
        // narrow: optional keys go, help and quit stay
        let f = footer(&a, 50);
        assert!(f.contains("? help") && f.contains("q quit"), "{f}");
        assert!(f.chars().count() <= 50);
    }

    #[test]
    fn help_lists_cli_equivalents() {
        let mut a = app();
        a.on_key(key('?'));
        let s = render(&a, 120, 30);
        for cli in [
            "agentctl <tool> switch <account>",
            "agentctl <tool> exec <account> [-- args]",
            "agentctl <tool> save <name> [-p <provider>] [--force]",
            "agentctl paseo status | sync | off",
            "agentctl update [--check] [--force]",
            "agentctl pi list -p <provider>",
        ] {
            assert!(s.contains(cli), "{cli} missing:\n{s}");
        }
    }

    #[test]
    fn small_terminal_60x15() {
        let (mut a, _) = loaded();
        a.say(MsgKind::Info, "older");
        a.say(MsgKind::Info, "newest message");
        let s = render(&a, 60, 15);
        assert!(!s.contains("Details"), "details pane left out:\n{s}");
        assert!(s.contains("Accounts") && s.contains("work"), "{s}");
        assert!(s.contains("newest message") && !s.contains("older"), "{s}");
        let last = s.lines().last().unwrap();
        assert!(last.contains("? help") && last.contains("q quit"), "{s}");
        // the selected row is still on screen when it is far down
        a.on_key(code(KeyCode::End));
        assert!(render(&a, 60, 15).contains("not saved"));
        // modals fit too
        a.on_key(key('n'));
        assert!(render(&a, 60, 15).contains("Sign in"));
    }

    #[test]
    fn large_terminal_120x40() {
        let (a, _) = loaded();
        let s = render(&a, 120, 40);
        assert!(s.contains("Details") && s.contains("active login"), "{s}");
        for name in [
            "work",
            "personal",
            "not logged in",
            "gpt",
            "claude-a",
            "not saved",
        ] {
            assert!(s.contains(name), "{name} missing:\n{s}");
        }
        assert!(s.contains("Messages"));
        assert_eq!(s.lines().count(), 40);
    }

    #[test]
    fn too_small_says_so() {
        let s = render(&app(), 40, 10);
        assert!(s.contains("needs at least 50×12"), "{s}");
    }

    /// Colours of every cell after a draw.
    fn colors(app: &App) -> Vec<Color> {
        let mut t = Terminal::new(TestBackend::new(120, 30)).unwrap();
        t.draw(|f| draw(f, app)).unwrap();
        let buf = t.backend().buffer().clone();
        buf.content.iter().flat_map(|c| [c.fg, c.bg]).collect()
    }

    #[test]
    fn no_color_keeps_text_and_drops_colours() {
        let (mut a, _) = loaded();
        a.say(MsgKind::Error, "error: x");
        assert!(colors(&a).contains(&Color::Green), "colour by default");
        let plain = render(&a, 120, 30);
        a.header.no_color = true;
        assert!(colors(&a).iter().all(|c| *c == Color::Reset));
        assert_eq!(render(&a, 120, 30), plain, "same text");
    }

    #[test]
    fn load_error_shown() {
        let mut a = app();
        a.load_error = Some("store is locked".into());
        let s = render(&a, 120, 12);
        assert!(s.contains("Could not load accounts."), "{s}");
        assert!(s.contains("error: store is locked"), "{s}");
    }
}
