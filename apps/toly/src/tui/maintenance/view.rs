//! Drawing the update and uninstall screen inside the 80x24 minimum.

use super::{Item, MaintenanceState, Search};
use crate::ops::uninstall::UninstallPlan;
use crate::tui::theme::Theme;
use crate::tui::view::{choice_line, panel, render_footer, render_keys};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

/// Rows of the answer to a choice.
const NOTICE_ROWS: u16 = 3;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;

/// Every key of the screen.
const KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "select a line, or scroll"),
    ("enter", "do the selected line"),
    ("? or esc", "close this help"),
    ("q or esc", "back"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the screen is drawn from.
pub(in crate::tui) struct MaintenanceFrame<'a> {
    pub(in crate::tui) state: &'a MaintenanceState,
    pub(in crate::tui) theme: &'a Theme,
    /// The running version.
    pub(in crate::tui) version: &'a str,
}

impl MaintenanceFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block = panel(" Update and uninstall ".to_owned(), true, self.theme)
            .border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body, notice, bottom] = Layout::vertical([
            Constraint::Min(0),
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
        let (paragraph, keys): (_, &[(&str, &str)]) =
            if let Some((tag, update)) = &self.state.confirmation {
                (
                    Paragraph::new(self.confirmation_lines(tag, *update)),
                    &[
                        ("j/k", "choose"),
                        ("enter", "select"),
                        ("?", "help"),
                        ("esc", "cancel"),
                    ],
                )
            } else if let Some(plan) = &self.state.plan {
                let lines = self.plan_lines(plan);
                let inner = padded(body);
                let wrap_w = usize::from(inner.width.max(1));
                let total_rows: usize = lines
                    .iter()
                    .map(|line| line.width().max(1).div_ceil(wrap_w))
                    .sum();
                let last = total_rows.saturating_sub(usize::from(inner.height));
                let scroll = u16::try_from(self.state.scroll.min(last)).unwrap_or(u16::MAX);
                (
                    Paragraph::new(lines).scroll((scroll, 0)),
                    &[("j/k", "scroll"), ("?", "help"), ("esc", "back")],
                )
            } else {
                (
                    Paragraph::new(self.menu_lines()),
                    &[("enter", "select"), ("?", "help"), ("esc", "back")],
                )
            };
        frame.render_widget(paragraph.wrap(Wrap { trim: false }), padded(body));
        if let Some(text) = &self.state.notice {
            let paragraph = Paragraph::new(Line::styled(text.clone(), self.theme.ink()))
                .wrap(Wrap { trim: true });
            frame.render_widget(paragraph, padded(notice));
        }
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn menu_lines(&self) -> Vec<Line<'static>> {
        let status = match &self.state.search {
            Search::NotYet => "Not looked for a newer release yet.".to_owned(),
            Search::Running => "Looking for a newer release...".to_owned(),
            Search::Found(check) if check.is_newer => format!("Newer: {}", check.latest),
            Search::Found(check) => format!("Up to date; the newest release is {}", check.latest),
            Search::Failed(why) => format!("Could not look: {why}"),
        };
        let mut lines = vec![
            Line::styled(format!("toly v{}", self.version), self.theme.heading()),
            Line::raw(status),
            Line::raw(""),
        ];
        lines.extend(
            self.state
                .items()
                .into_iter()
                .enumerate()
                .map(|(at, item)| {
                    let label = match item {
                        Item::Check => "look for a newer release",
                        Item::Update => "update now (asks to confirm)",
                        Item::Uninstall => "see what uninstall would remove",
                    };
                    choice_line(self.theme, at == self.state.line, label)
                }),
        );
        lines.extend([
            Line::raw(""),
            Line::styled("to uninstall:  toly uninstall", self.theme.muted()),
            Line::styled(
                "to update the agent CLIs:  toly providers update",
                self.theme.muted(),
            ),
        ]);
        lines
    }

    fn confirmation_lines(&self, tag: &str, update: bool) -> Vec<Line<'static>> {
        vec![
            Line::styled(format!("Update toly to {tag}?"), self.theme.heading()),
            Line::raw(""),
            Line::raw("It downloads the release, checks its checksum and replaces this program."),
            Line::raw("The interface closes afterwards; start toly again to use the new one."),
            Line::raw(""),
            choice_line(self.theme, !update, "Cancel"),
            choice_line(self.theme, update, "Update now"),
        ]
    }

    fn plan_lines(&self, plan: &UninstallPlan) -> Vec<Line<'static>> {
        let listed = |items: &[String], none: &str| -> Vec<Line<'static>> {
            if items.is_empty() {
                return vec![Line::styled(format!("  {none}"), self.theme.muted())];
            }
            items
                .iter()
                .map(|item| Line::raw(format!("  {item}")))
                .collect()
        };
        let mut lines = vec![Line::styled(
            "toly uninstall would remove",
            self.theme.heading(),
        )];
        lines.extend(listed(&plan.removes, "nothing"));
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "With --purge it would also delete, for good and logins included",
            self.theme.danger(),
        ));
        lines.extend(listed(&plan.purge_also, "nothing more"));
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Nothing was removed. This screen never removes anything.",
            self.theme.muted(),
        ));
        lines
    }
}
