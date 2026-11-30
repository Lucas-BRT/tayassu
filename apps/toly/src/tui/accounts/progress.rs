//! The progress of a probe, one line per account as each provider answers.

use super::view::AccountsFrame;
use crate::tui::quota::summarize_buckets;
use crate::tui::view::stage;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

/// Rows of the progress at the minimum size.
const PROGRESS_ROWS: u16 = 18;
/// Rows above the list of accounts.
const HEADING_ROWS: u16 = 4;
/// Cells of the progress bar.
const BAR_WIDTH: usize = 30;
/// Width of the account column.
const NAME_WIDTH: usize = 17;

impl AccountsFrame<'_> {
    pub(super) fn render_progress(&self, frame: &mut Frame<'_>, area: Rect) {
        let listed = u16::try_from(self.data.accounts.len()).unwrap_or(u16::MAX);
        let area = stage(area, PROGRESS_ROWS.max(HEADING_ROWS.saturating_add(listed)));
        let [_, title, bar, _, lines] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);
        let total = self.data.accounts.len();
        let done = self.probed.map_or(total, |done| done.len().min(total));
        let heading = if self.probed.is_some() {
            format!("Checking quotas, {done} of {total} done")
        } else {
            "Probe finished".to_owned()
        };
        frame.render_widget(
            Paragraph::new(Line::styled(heading, self.theme.heading())).centered(),
            title,
        );
        let filled = (done * BAR_WIDTH).checked_div(total).unwrap_or(BAR_WIDTH);
        let gauge = format!("{}{}", "█".repeat(filled), "░".repeat(BAR_WIDTH - filled));
        frame.render_widget(
            Paragraph::new(Line::styled(gauge, self.theme.accent())).centered(),
            bar,
        );

        let rows = usize::from(lines.height);
        let shown = if total > rows {
            rows.saturating_sub(1)
        } else {
            total
        };
        let mut result: Vec<Line<'_>> = self
            .data
            .accounts
            .iter()
            .take(shown)
            .map(|account| {
                let status = self.data.status(account);
                let failure = status.and_then(|s| s.last_probe_error.as_ref());
                let waiting = self.probed.is_some_and(|done| !done.contains(&account.id));
                let (mark, detail, style) = if waiting {
                    ("...", "checking".to_owned(), self.theme.muted())
                } else if let Some(failure) = failure {
                    let detail = if failure.is_authentication() {
                        "sign-in needed".to_owned()
                    } else {
                        failure.message.clone()
                    };
                    ("fail", detail, self.theme.danger())
                } else {
                    let detail = summarize_buckets(status, self.data.now).join("  ");
                    ("ok", detail, self.theme.leaf())
                };
                let name: String = account.id.as_str().chars().take(NAME_WIDTH - 1).collect();
                Line::from(vec![
                    Span::styled(format!("  {mark:<6}"), style),
                    Span::raw(format!("{name:<NAME_WIDTH$}{detail}")),
                ])
            })
            .collect();
        if shown < total {
            result.push(Line::styled(
                format!("  and {} more, listed in the table", total - shown),
                self.theme.muted(),
            ));
        }
        frame.render_widget(Paragraph::new(result), lines);
    }
}
