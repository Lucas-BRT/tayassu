//! Pieces every screen draws with.

use super::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use toly_mascot::{Appearance, Mascot};

/// Smallest terminal the interface is drawn in.
pub(super) const MIN_COLUMNS: u16 = 80;
/// Smallest terminal height the interface is drawn in.
pub(super) const MIN_ROWS: u16 = 24;

/// Width of the help window.
const HELP_WIDTH: u16 = 62;
/// Width of the key column in the help window.
const HELP_KEY_WIDTH: usize = 17;
/// Rows inside a framed screen at the minimum size, above its keys.
pub(super) const FRAMED_ROWS: u16 = MIN_ROWS - 4;
/// Rows taken by a panel's top and bottom borders.
const PANEL_BORDERS: u16 = 2;

/// Paints the background and, in a terminal too small for the interface, the notice that
/// replaces it. Returns whether a screen may be drawn.
pub(super) fn render_backdrop(frame: &mut Frame<'_>, theme: &Theme) -> bool {
    let area = frame.area();
    frame.render_widget(Block::default().style(theme.base()), area);
    if fits_minimum(area) {
        return true;
    }
    let lines = vec![
        Line::styled("Terminal too small", theme.heading()),
        Line::raw(format!("need {MIN_COLUMNS}x{MIN_ROWS}")),
        Line::raw(format!("now {}x{}", area.width, area.height)),
        Line::styled("q or esc quits", theme.muted()),
    ];
    frame.render_widget(Paragraph::new(lines).centered(), area);
    false
}

/// Columns inside the frame of a screen at the minimum size.
const STAGE_COLUMNS: u16 = MIN_COLUMNS - 2;

/// The middle of `area` where a screen laid out in `rows` rows of the minimum size is
/// drawn. At the minimum size it is `area` itself.
pub(super) fn stage(area: Rect, rows: u16) -> Rect {
    area.centered(Constraint::Length(STAGE_COLUMNS), Constraint::Length(rows))
}

/// Frames a screen, with its keys in the last row, and returns the area inside.
pub(super) fn framed(
    frame: &mut Frame<'_>,
    title: &str,
    keys: &[(&str, &str)],
    theme: &Theme,
) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.line())
        .title(Span::styled(format!(" {title} "), theme.heading()));
    let inner = block.inner(frame.area());
    frame.render_widget(block, frame.area());
    let footer: Vec<_> = keys
        .iter()
        .flat_map(|(key, action)| {
            [
                Span::styled(format!(" {key} "), theme.heading()),
                Span::raw(format!("{action} ")),
            ]
        })
        .collect();
    let [body, rule, keys_row] = [
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(2),
        ),
        Rect::new(inner.x, inner.bottom().saturating_sub(2), inner.width, 1),
        Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
    ];
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(theme.line()),
        rule,
    );
    frame.render_widget(Paragraph::new(Line::from(footer)), keys_row);
    body
}

/// Writes `line` `row` rows below the top of `area`, if that row is inside it.
pub(super) fn put_line(frame: &mut Frame<'_>, area: Rect, row: u16, line: Line<'_>) {
    let at = Rect::new(area.x, area.y.saturating_add(row), area.width, 1).intersection(area);
    frame.render_widget(Paragraph::new(line), at);
}

/// Draws the help window listing `keys` over a screen.
pub(super) fn render_keys(frame: &mut Frame<'_>, area: Rect, keys: &[(&str, &str)], theme: &Theme) {
    let lines: Vec<Line<'_>> = keys
        .iter()
        .map(|(key, action)| {
            Line::from(vec![
                Span::styled(format!(" {key:<HELP_KEY_WIDTH$}"), theme.heading()),
                Span::raw((*action).to_owned()),
            ])
        })
        .collect();
    let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    let popup = area.centered(
        Constraint::Length(HELP_WIDTH),
        Constraint::Length(rows.saturating_add(PANEL_BORDERS)),
    );
    frame.render_widget(Clear, popup);
    let block = panel(" Keys ".to_owned(), true, theme).style(theme.base());
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// Whether `area` is large enough for the interface.
pub(super) const fn fits_minimum(area: Rect) -> bool {
    area.width >= MIN_COLUMNS && area.height >= MIN_ROWS
}

pub(super) fn panel(title: String, active: bool, theme: &Theme) -> Block<'static> {
    Block::default()
        .title(title)
        .title_style(if active {
            theme.heading()
        } else {
            theme.ink().add_modifier(Modifier::BOLD)
        })
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(if active { theme.accent() } else { theme.line() })
}

/// A line of a list, marked and styled when it is the selected one.
pub(super) fn choice_line(theme: &Theme, selected: bool, text: &str) -> Line<'static> {
    let marker = if selected { "> " } else { "  " };
    let line = Line::raw(format!("{marker}{text}"));
    if selected {
        line.style(theme.selected())
    } else {
        line
    }
}

/// A rule and, under it, the keys of the screen with what they do.
pub(super) fn render_footer(
    frame: &mut Frame<'_>,
    area: Rect,
    keys: &[(&str, &str)],
    theme: &Theme,
) {
    let [rule, footer] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(theme.line()),
        rule,
    );
    let spans: Vec<_> = keys
        .iter()
        .flat_map(|(key, action)| {
            [
                Span::styled(format!(" {key} "), theme.heading()),
                Span::raw(format!("{action} ")),
            ]
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(spans)), footer);
}

/// Whether armadillos are drawn. As text only, the screens say each state themselves,
/// next to where the drawing would be: the mascot's own word names its posture, which
/// several states share.
pub(super) fn draws_armadillos(mascot: Mascot) -> bool {
    mascot.appearance == Appearance::Armadillo
}
