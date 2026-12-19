//! Rendering. Pure function of `App`; tested against ratatui's `TestBackend`.

use super::app::{App, BINDINGS, RowKind, RowView, TABS};
use crate::render::{State, UNVERIFIED_NOTE, not_logged_in_hint, plan_label};
use crate::tools::{Meta, Tool};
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

pub fn draw(f: &mut Frame, app: &App) {
    let [header, tabs, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    f.render_widget(header_line(app), header);
    f.render_widget(tabs_line(app), tabs);
    let [list, details] =
        Layout::horizontal([Constraint::Percentage(62), Constraint::Percentage(38)]).areas(body);
    draw_accounts(f, app, list);
    draw_details(f, app, details);
    f.render_widget(footer_line(app), footer);
    if app.help {
        draw_help(f);
    }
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
    ])
    .style(Style::new().add_modifier(Modifier::REVERSED))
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

fn footer_line(app: &App) -> Line<'static> {
    if let Some(b) = app.busy {
        return Line::from(format!(" {b}")).fg(Color::Yellow).bold();
    }
    let mut spans = vec![Span::raw(" ")];
    for b in BINDINGS {
        spans.push(Span::raw(b.keys).bold());
        spans.push(Span::raw(format!(" {}  ", b.action)).dim());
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
                Span::raw(format!("#{}", a.id)).dim(),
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
        Span::raw(format!("{name:<9}")).dim(),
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
                b.action.into(),
            ])
        })
        .collect();
    lines.push(Line::from(vec![
        Span::raw(" 1-4     ").bold(),
        "tool tab".into(),
    ]));
    lines.push(Line::default());
    lines.push(Line::from(" Press any key to close.").dim());
    let area = centered(f.area(), 60, lines.len() as u16 + 2);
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
    use crate::tui::app::{App, Header};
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
        })
    }

    fn line_with<'a>(s: &'a str, needle: &str) -> &'a str {
        s.lines()
            .find(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("no line with {needle:?} in\n{s}"))
    }

    #[test]
    fn header_and_footer() {
        let s = render(&app(), 100, 10);
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[0].contains("agentctl v9.9.9"), "{s}");
        assert!(lines[0].contains("store /tmp/store"), "{s}");
        assert!(lines[0].contains("offline"), "{s}");
        assert!(
            lines[1].contains("1 All") && lines[1].contains("4 pi"),
            "{s}"
        );
        assert!(lines[9].contains("? help"), "{s}");
        assert!(lines[9].contains("q quit"), "{s}");
    }

    #[test]
    fn busy_replaces_footer() {
        let mut a = app();
        a.busy = Some("Loading accounts…");
        let s = render(&a, 100, 10);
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
        let s = render(&a, 140, 16);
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
        let s = render(&a, 140, 20);
        assert!(s.contains("active login"), "{s}");
        assert!(
            s.contains("/tmp/store/profiles/1") || s.contains("profiles/1"),
            "{s}"
        );
        assert!(
            s.contains("? = token changed since agentctl set it;"),
            "legend shown when something is unverified:\n{s}"
        );
        a.on_key(key('j'));
        assert!(render(&a, 140, 20).contains("saved, not active"));
        a.on_key(key('j'));
        let s = render(&a, 140, 20);
        assert!(s.contains("codex — not logged in"), "{s}");
        assert!(s.contains("/h/.codex/auth.json"), "{s}");
        a.on_key(code(KeyCode::End));
        let s = render(&a, 140, 20);
        assert!(s.contains("Live login, not saved"), "{s}");
        assert!(s.contains("agentctl pi save <name> -p zai"), "{s}");
        a.on_key(key('k'));
        assert!(render(&a, 140, 20).contains("probably active (unverified)"));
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

    #[test]
    fn load_error_shown() {
        let mut a = app();
        a.load_error = Some("store is locked".into());
        let s = render(&a, 120, 12);
        assert!(s.contains("Could not load accounts."), "{s}");
        assert!(s.contains("error: store is locked"), "{s}");
    }
}
