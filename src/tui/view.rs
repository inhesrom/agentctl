//! Rendering. Pure function of `App`; tested against ratatui's `TestBackend`.

use super::app::{App, BINDINGS};
use ratatui::Frame;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

pub fn draw(f: &mut Frame, app: &App) {
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    f.render_widget(header_line(app), header);
    f.render_widget(
        Paragraph::new("No accounts loaded yet.")
            .dim()
            .block(Block::bordered()),
        body,
    );
    f.render_widget(footer_line(), footer);
    if app.help {
        draw_help(f);
    }
}

fn header_line(app: &App) -> Line<'static> {
    let h = &app.header;
    let sep = || Span::raw("  ·  ").dim();
    Line::from(vec![
        Span::raw(format!(" agentctl v{}", h.version)).bold(),
        sep(),
        Span::raw(format!("store {}", h.store)),
        sep(),
        Span::raw(if h.offline { "offline" } else { "online" }),
    ])
    .style(Style::new().add_modifier(Modifier::REVERSED))
}

fn footer_line() -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for b in BINDINGS {
        spans.push(Span::raw(b.keys).bold());
        spans.push(Span::raw(format!(" {}  ", b.action)).dim());
    }
    Line::from(spans)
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
    use crate::tui::app::tests::key;
    use crate::tui::app::{App, Header};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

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
            store: "/tmp/store".into(),
            offline: true,
        })
    }

    #[test]
    fn header_and_footer() {
        let s = render(&app(), 80, 10);
        let lines: Vec<&str> = s.lines().collect();
        assert!(lines[0].contains("agentctl v9.9.9"), "{s}");
        assert!(lines[0].contains("store /tmp/store"), "{s}");
        assert!(lines[0].contains("offline"), "{s}");
        assert!(lines[9].contains("? help"), "{s}");
        assert!(lines[9].contains("q quit"), "{s}");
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
}
