//! Drawing the maintenance screen inside the 80x24 minimum.

use super::{Item, MaintenanceState, Mode, Search, SetupItem};
use crate::ops::setup::TIMER_INTERVAL_PRESETS;
use crate::ops::uninstall::UninstallPlan;
use crate::tui::theme::Theme;
use crate::tui::view::{choice_line, panel, render_footer, render_keys, wrapped_line_count};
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
    ("PgUp PgDn", "page through uninstall preview"),
    ("enter", "open or run the selected action"),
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
        let title = match &self.state.mode {
            Mode::Menu | Mode::ConfirmTolyUpdate { .. } => " Maintenance ",
            Mode::Providers { .. } => " Maintenance · Provider CLI updates ",
            Mode::Setup { .. } | Mode::TimerInterval { .. } => {
                " Maintenance · Background timer & shell setup "
            }
            Mode::UninstallPlan { .. } => " Maintenance · Uninstall preview (read-only) ",
        };
        let block = panel(title.to_owned(), true, self.theme).border_style(self.theme.line());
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
        let body_area = padded(body);
        let (paragraph, keys): (_, &[(&str, &str)]) = match &self.state.mode {
            Mode::ConfirmTolyUpdate { tag, confirm } => (
                Paragraph::new(self.confirmation_lines(tag, *confirm)).wrap(Wrap { trim: false }),
                &[
                    ("j/k", "choose"),
                    ("enter", "select"),
                    ("?", "help"),
                    ("esc", "cancel"),
                ],
            ),
            Mode::Providers { cursor } => (
                Paragraph::new(self.provider_lines(*cursor)).wrap(Wrap { trim: false }),
                &[
                    ("j/k", "select"),
                    ("enter", "update"),
                    ("?", "help"),
                    ("esc", "back"),
                ],
            ),
            Mode::Setup { cursor } => (
                Paragraph::new(self.setup_lines(*cursor)).wrap(Wrap { trim: false }),
                &[
                    ("j/k", "select"),
                    ("enter", "run"),
                    ("?", "help"),
                    ("esc", "back"),
                ],
            ),
            Mode::TimerInterval { cursor } => (
                Paragraph::new(self.timer_interval_lines(*cursor)).wrap(Wrap { trim: false }),
                &[
                    ("j/k", "choose"),
                    ("enter", "install"),
                    ("?", "help"),
                    ("esc", "cancel"),
                ],
            ),
            Mode::UninstallPlan { plan, scroll } => {
                let lines = self.plan_lines(plan);
                let total_rows = wrapped_line_count(&lines, body_area.width);
                let last = total_rows.saturating_sub(usize::from(body_area.height));
                self.state.plan_max_scroll.set(Some(last));
                let clamped = u16::try_from((*scroll).min(last)).unwrap_or(u16::MAX);
                (
                    Paragraph::new(lines)
                        .wrap(Wrap { trim: false })
                        .scroll((clamped, 0)),
                    &[("j/k", "scroll"), ("?", "help"), ("esc", "back")],
                )
            }
            Mode::Menu => (
                Paragraph::new(self.menu_lines()).wrap(Wrap { trim: false }),
                &[("enter", "select"), ("?", "help"), ("esc", "back")],
            ),
        };
        frame.render_widget(paragraph, body_area);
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
        let updatable = self.state.updatable_provider_count();
        let total_providers = self.state.provider_targets.len();
        let provider_detail = if total_providers == 0 {
            "none found".to_owned()
        } else if updatable == 0 {
            format!("{total_providers} found, update via package manager")
        } else {
            format!("{updatable} updatable")
        };
        let setup_detail = self.state.setup_status.as_ref().map_or_else(
            || "inspect".to_owned(),
            |s| format!("timer {}", s.timer_summary()),
        );
        lines.extend(
            self.state
                .items()
                .into_iter()
                .enumerate()
                .map(|(at, item)| {
                    let label = match item {
                        Item::Check => "look for a newer release".to_owned(),
                        Item::Update => "update now (asks to confirm)".to_owned(),
                        Item::Providers => {
                            format!("update provider CLIs ({provider_detail})")
                        }
                        Item::Setup => {
                            format!("background probe timer & shell setup ({setup_detail})")
                        }
                        Item::Uninstall => {
                            "preview what uninstall would remove (read-only)".to_owned()
                        }
                    };
                    choice_line(self.theme, at == self.state.line, &label)
                }),
        );
        lines.extend([
            Line::raw(""),
            Line::styled(
                "To actually remove toly, run `toly uninstall` in a terminal.",
                self.theme.muted(),
            ),
        ]);
        lines
    }

    fn provider_lines(&self, cursor: usize) -> Vec<Line<'static>> {
        let mut lines = vec![
            Line::styled("Installed provider CLIs", self.theme.heading()),
            Line::styled(
                "Runs each CLI's native self-updater using your real host HOME.",
                self.theme.muted(),
            ),
            Line::raw(""),
        ];
        if self.state.provider_targets.is_empty() {
            lines.push(Line::styled(
                "No installed AI CLI agents found in PATH or account overrides.",
                self.theme.muted(),
            ));
            return lines;
        }
        let updatable = self.state.updatable_provider_count();
        let mut row_idx = 0usize;
        if updatable > 0 {
            lines.push(choice_line(
                self.theme,
                cursor == row_idx,
                &format!("Update all updatable CLIs ({updatable})"),
            ));
            row_idx += 1;
        }
        for target in &self.state.provider_targets {
            let label = match target.command_preview() {
                Some(preview) => format!("{:<10} {preview}", target.provider.as_str()),
                None => format!(
                    "{:<10} no built-in updater (update via package manager)",
                    target.provider.as_str()
                ),
            };
            lines.push(choice_line(self.theme, cursor == row_idx, &label));
            row_idx += 1;
        }
        lines
    }

    fn setup_lines(&self, cursor: usize) -> Vec<Line<'static>> {
        let mut lines = vec![
            Line::styled(
                "Background probing & shell integration",
                self.theme.heading(),
            ),
            Line::styled(
                "Systemd timer probes quotas while toly dash is closed (Settings > quota is dashboard-only).",
                self.theme.muted(),
            ),
            Line::raw(""),
        ];
        if let Some(status) = &self.state.setup_status {
            lines.push(Line::raw(format!(
                "  Background timer:  {}",
                status.timer_summary()
            )));
            lines.push(Line::raw(format!(
                "  Shell wrappers:    {}",
                status.shell_summary()
            )));
            lines.push(Line::raw(format!(
                "  Shell completion:  {}",
                status.completion_summary()
            )));
            lines.push(Line::raw(""));
        }
        for (idx, item) in SetupItem::ALL.into_iter().enumerate() {
            lines.push(choice_line(self.theme, idx == cursor, item.label()));
        }
        lines
    }

    fn timer_interval_lines(&self, cursor: usize) -> Vec<Line<'static>> {
        let current = self
            .state
            .setup_status
            .as_ref()
            .and_then(|status| status.systemd_interval);
        let mut lines = vec![
            Line::styled("Background probe timer interval", self.theme.heading()),
            Line::styled(
                "How often systemd --user runs `toly probe --notify` while toly dash is closed.",
                self.theme.muted(),
            ),
            Line::raw(""),
        ];
        for (idx, interval) in TIMER_INTERVAL_PRESETS.into_iter().enumerate() {
            let now = if current == Some(interval) {
                "  (now)"
            } else {
                ""
            };
            lines.push(choice_line(
                self.theme,
                idx == cursor,
                &format!("every {interval} min{now}"),
            ));
        }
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
            "Nothing was removed. This screen never removes anything; run `toly uninstall` in a terminal.",
            self.theme.muted(),
        ));
        lines
    }
}
