//! Pieces every screen draws with.

use super::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};

/// Smallest terminal the interface is drawn in.
pub(super) const MIN_COLUMNS: u16 = 80;
/// Smallest terminal height the interface is drawn in.
pub(super) const MIN_ROWS: u16 = 24;

/// Width of the help window.
const HELP_WIDTH: u16 = 62;
/// Width of the key column in the help window.
const HELP_KEY_WIDTH: usize = 17;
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
        Line::styled("q quits", theme.muted()),
    ];
    frame.render_widget(Paragraph::new(lines).centered(), area);
    false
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
