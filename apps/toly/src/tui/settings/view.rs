//! Drawing the settings screen inside the 80x24 minimum.

use super::{Chooser, Preferences, SettingsState, Tab};
use crate::tui::theme::Theme;
use crate::tui::view::{choice_line, panel, render_footer, render_keys};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

/// Rows of the answer to a choice.
const NOTICE_ROWS: u16 = 2;
/// Rows of the warning about older accounts.
const WARNING_ROWS: u16 = 1;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;
/// Columns of the name of a setting.
const NAME_WIDTH: usize = 20;

/// Every key of the screen.
const KEYS: &[(&str, &str)] = &[
    ("tab, arrows", "next or previous tab"),
    ("j k, arrows", "select a setting"),
    ("enter", "list its values"),
    ("? or esc", "close this help"),
    ("q or esc", "back"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the settings screen is drawn from.
pub(in crate::tui) struct SettingsFrame<'a> {
    pub(in crate::tui) state: &'a SettingsState,
    pub(in crate::tui) theme: &'a Theme,
}

impl SettingsFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block =
            panel(" Settings ".to_owned(), true, self.theme).border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [tabs, _, body, warning, notice, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(WARNING_ROWS),
            Constraint::Length(NOTICE_ROWS),
            Constraint::Length(BOTTOM_ROWS),
        ])
        .areas(inner);
        let padded = |area: Rect| {
            Rect::new(
                area.x + 2,
                area.y,
                area.width.saturating_sub(3),
                area.height,
            )
        };
        frame.render_widget(Paragraph::new(self.tab_line()), padded(tabs));
        if let Some(preferences) = &self.state.preferences {
            let lines = self.state.chooser.as_ref().map_or_else(
                || self.setting_lines(preferences),
                |chooser| self.chooser_lines(chooser),
            );
            frame.render_widget(
                Paragraph::new(lines).wrap(Wrap { trim: false }),
                padded(body),
            );
            if preferences.older_accounts > 0 {
                let accounts = match preferences.older_accounts {
                    1 => "1 account shares".to_owned(),
                    count => format!("{count} accounts share"),
                };
                let line = Line::styled(
                    format!("! {accounts} as when added: see toly doctor"),
                    self.theme.warn(),
                );
                frame.render_widget(Paragraph::new(line), padded(warning));
            }
        }
        if let Some(text) = &self.state.notice {
            let paragraph = Paragraph::new(Line::styled(text.clone(), self.theme.ink()))
                .wrap(Wrap { trim: true });
            frame.render_widget(paragraph, padded(notice));
        }
        let keys: &[(&str, &str)] = if self.state.chooser.is_some() {
            &[("j/k", "choose"), ("enter", "save"), ("esc", "cancel")]
        } else {
            &[
                ("tab", "next"),
                ("enter", "change"),
                ("?", "help"),
                ("esc", "back"),
            ]
        };
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn tab_line(&self) -> Line<'static> {
        let spans: Vec<_> = Tab::ALL
            .into_iter()
            .flat_map(|tab| {
                let span = if self.state.tab == tab {
                    Span::styled(format!("[{}]", tab.name()), self.theme.heading())
                } else {
                    Span::styled(format!(" {} ", tab.name()), self.theme.muted())
                };
                [span, Span::raw("  ")]
            })
            .collect();
        Line::from(spans)
    }

    fn setting_lines(&self, preferences: &Preferences) -> Vec<Line<'static>> {
        let settings = self.state.tab.lines();
        let mut lines: Vec<_> = settings
            .iter()
            .enumerate()
            .map(|(at, setting)| {
                let name = setting.name();
                let value = setting.value(preferences);
                let text = format!("{name:<NAME_WIDTH$}{value}");
                choice_line(self.theme, at == self.state.line, &text)
            })
            .collect();
        if let Some(setting) = settings.get(self.state.line) {
            lines.push(Line::raw(""));
            lines.push(Line::styled(setting.hint(), self.theme.muted()));
        }
        lines
    }

    fn chooser_lines(&self, chooser: &Chooser) -> Vec<Line<'static>> {
        let mut lines = vec![
            Line::styled(
                chooser.setting.name().trim().to_owned(),
                self.theme.heading(),
            ),
            Line::raw(""),
        ];
        lines.extend(
            chooser
                .choices
                .iter()
                .enumerate()
                .map(|(at, (label, _, in_force))| {
                    let now = if *in_force { "  (now)" } else { "" };
                    choice_line(self.theme, at == chooser.cursor, &format!("{label}{now}"))
                }),
        );
        lines.push(Line::raw(""));
        lines.push(Line::styled(chooser.setting.hint(), self.theme.muted()));
        lines
    }
}
