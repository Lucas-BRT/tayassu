//! The list of accounts with the five hour and weekly quota of each.

use super::AccountState;
use super::view::AccountsFrame;
use crate::tui::accounts::AccountsData;
use crate::tui::accounts::AccountsState;
use crate::tui::accounts::DetailAction;
use crate::tui::accounts::SortMode;
use crate::tui::quota::{span, state_style, summarize_buckets};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::fmt::Write as _;
use toly_core::{
    AccountConfig, AccountStatus, ModelBucket, QuotaWindow, WindowPeriod, WindowState,
};

/// Accounts shown at once; the list scrolls beyond that.
const VISIBLE_ROWS: u16 = 8;

/// Width of the account column.
const NAME_WIDTH: usize = 17;
/// Width of the state column.
const STATE_WIDTH: usize = 11;
/// Width of a quota left column.
const LEFT_WIDTH: usize = 10;
/// Width of a reset column.
const RESET_WIDTH: usize = 8;

/// The window of `period` that limits the account most: one of the default bucket when
/// there is one.
fn limiting(status: &AccountStatus, period: WindowPeriod) -> Option<&QuotaWindow> {
    let default_bucket = ModelBucket::default_bucket();
    status
        .windows
        .iter()
        .filter(|window| window.period() == Some(period) && window.remaining.is_some())
        .min_by_key(|window| (window.bucket != default_bucket, window.remaining))
}

/// What is left of `period` and when it comes back.
fn quota_cells(
    status: Option<&AccountStatus>,
    period: WindowPeriod,
    now: DateTime<Utc>,
) -> (String, String) {
    let none = || ("-".to_owned(), String::new());
    let Some(status) = status else {
        return none();
    };
    let Some(window) = limiting(status, period) else {
        // An unlimited plan has no window of a known length.
        return if period == WindowPeriod::FiveHours
            && status.windows.iter().any(QuotaWindow::is_unlimited)
        {
            ("unlimited".to_owned(), String::new())
        } else {
            none()
        };
    };
    let Some(remaining) = window.remaining else {
        return none();
    };
    if window.has_reset_at(now) {
        return ("-".to_owned(), "reset".to_owned());
    }
    let fresh = status.last_probe_error.is_none()
        && window.state(status.last_probed_at, now) == WindowState::Fresh;
    let left = if fresh {
        remaining.to_string()
    } else {
        format!("~{remaining}")
    };
    let reset = window
        .resets_at
        .map_or_else(String::new, |at| span(at.signed_duration_since(now)));
    (left, reset)
}

impl AccountsFrame<'_> {
    pub(super) fn render_list(&self, frame: &mut Frame<'_>, area: Rect) {
        let [counts, view, groups, heading, rows, _, strip] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(VISIBLE_ROWS),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);
        frame.render_widget(Paragraph::new(self.counts()), counts);
        let visible = self.state.visible(self.data);
        let selected = self.state.selected_row(&visible);
        let skipped = (selected + 1).saturating_sub(usize::from(VISIBLE_ROWS));
        let mut choices = format!(
            " sort: {}   filter: {}   provider: {}   (s/f/p · space on/off)",
            self.state.sort.label(),
            self.state.filter.label(),
            self.state
                .provider_filter
                .map_or("all", |kind| kind.as_str()),
        );
        if visible.len() > usize::from(VISIBLE_ROWS) {
            let end = (skipped + usize::from(VISIBLE_ROWS)).min(visible.len());
            let _ = write!(choices, "  {}-{end}/{}", skipped + 1, visible.len());
        }
        frame.render_widget(
            Paragraph::new(Line::styled(choices, self.theme.muted())),
            view,
        );
        let blank = "";
        let five_hours = format!(
            "{blank:<pad$}{:<group$}WEEK",
            "5H",
            pad = NAME_WIDTH + STATE_WIDTH + 3,
            group = LEFT_WIDTH + RESET_WIDTH,
        );
        frame.render_widget(
            Paragraph::new(Line::styled(five_hours, self.theme.heading())),
            groups,
        );
        let titles = format!(
            "   {:<NAME_WIDTH$}{:<STATE_WIDTH$}{:<LEFT_WIDTH$}{:<RESET_WIDTH$}{:<LEFT_WIDTH$}{:<RESET_WIDTH$}CHECKED",
            "ACCOUNT", "STATE", "LEFT", "RESET", "LEFT", "RESET"
        );
        frame.render_widget(
            Paragraph::new(Line::styled(titles, self.theme.heading())),
            heading,
        );

        let lines: Vec<_> = visible
            .iter()
            .enumerate()
            .skip(skipped)
            .take(usize::from(VISIBLE_ROWS))
            .map(|(row, account)| self.row(account, row == selected))
            .collect();
        frame.render_widget(Paragraph::new(lines), rows);
        if let Some(account) = visible.get(selected) {
            self.render_strip(frame, strip, account);
        } else {
            let nothing = if self.data.accounts.is_empty() {
                " No accounts yet. Press i to import installed CLIs or a to add one."
            } else {
                " No account matches. Press f or p to change filters, or a/i to add."
            };
            frame.render_widget(Paragraph::new(nothing), strip);
        }
    }

    /// How many accounts are in each state.
    fn counts(&self) -> Line<'static> {
        let (mut ready, mut partial, mut unknown) = (0, 0, 0);
        let (mut unavailable, mut failed, mut disabled) = (0, 0, 0);
        for account in self.data.accounts {
            match self.data.state_of(account) {
                AccountState::Ready => ready += 1,
                AccountState::Unknown => unknown += 1,
                AccountState::Partial => partial += 1,
                AccountState::Cooling(_) | AccountState::Exhausted => unavailable += 1,
                AccountState::AuthRequired | AccountState::ProbeError => failed += 1,
                AccountState::Disabled => disabled += 1,
            }
        }
        let mut counts = format!(
            " {ready} ready | {partial} partial | {unknown} unknown | {unavailable} unavailable | {failed} failed"
        );
        if disabled > 0 {
            let _ = write!(counts, " | {disabled} off");
        }
        Line::raw(counts)
    }

    fn checked(&self, account: &AccountConfig) -> String {
        let status = self.data.status(account);
        if let Some(done) = self.probed {
            return if !done.contains(&account.id) {
                "checking"
            } else if status.is_some_and(|s| s.last_probe_error.is_some()) {
                "failed"
            } else {
                "updated"
            }
            .to_owned();
        }
        status.and_then(|s| s.last_probed_at).map_or_else(
            || "-".to_owned(),
            |at| span(self.data.now.signed_duration_since(at)),
        )
    }

    fn row(&self, account: &AccountConfig, selected: bool) -> Line<'static> {
        let status = self.data.status(account);
        let state = self.data.state_of(account);
        let badge = match state {
            AccountState::Disabled => "DISABLED",
            AccountState::AuthRequired => "AUTH",
            AccountState::ProbeError => "ERROR",
            AccountState::Cooling(_) => "COOLDOWN",
            AccountState::Exhausted => "EXHAUSTED",
            AccountState::Partial => "PARTIAL",
            AccountState::Unknown => "UNKNOWN",
            AccountState::Ready => "READY",
        };
        let (five_left, five_reset) = quota_cells(status, WindowPeriod::FiveHours, self.data.now);
        let (week_left, week_reset) = quota_cells(status, WindowPeriod::Week, self.data.now);
        let name: String = account.id.as_str().chars().take(NAME_WIDTH - 1).collect();
        let line = Line::from(vec![
            Span::raw(if selected { " > " } else { "   " }),
            Span::raw(format!("{name:<NAME_WIDTH$}")),
            Span::styled(
                format!("{badge:<STATE_WIDTH$}"),
                state_style(state, self.theme),
            ),
            Span::raw(format!(
                "{five_left:<LEFT_WIDTH$}{five_reset:<RESET_WIDTH$}{week_left:<LEFT_WIDTH$}{week_reset:<RESET_WIDTH$}{}",
                self.checked(account)
            )),
        ]);
        if selected {
            line.style(self.theme.selected())
        } else {
            line
        }
    }

    /// What the columns leave out about the selected account, and what to do about it.
    fn render_strip(&self, frame: &mut Frame<'_>, area: Rect, account: &AccountConfig) {
        let status = self.data.status(account);
        let sessions = status.map_or(0, |s| s.sessions.count());
        let mut lines = vec![Line::styled(
            format!(
                " {}, {}, priority {}, \"{}\", {sessions} sessions",
                account.id, account.provider, account.priority, account.label
            ),
            self.theme.heading(),
        )];
        match self.data.state_of(account) {
            AccountState::AuthRequired => lines.push(Line::styled(
                " Sign-in needed. Press l to run provider login (leaves toly).",
                self.theme.warn(),
            )),
            AccountState::ProbeError => {
                if let Some(failure) = status.and_then(|s| s.last_probe_error.as_ref()) {
                    lines.push(Line::styled(
                        format!(" Probe error: {}", failure.message),
                        self.theme.danger(),
                    ));
                }
            }
            AccountState::Disabled => lines.push(Line::styled(
                " Disabled: routing skips it. space enables it.",
                self.theme.muted(),
            )),
            _ => {}
        }
        lines.push(Line::raw(format!(
            " {}",
            summarize_buckets(status, self.data.now).join("  ")
        )));
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }
}

impl AccountsState {
    /// The accounts the list shows, in its order.
    pub(in crate::tui) fn visible<'a>(&self, data: AccountsData<'a>) -> Vec<&'a AccountConfig> {
        let mut visible: Vec<&AccountConfig> = data
            .accounts
            .iter()
            .filter(|account| {
                self.provider_filter
                    .is_none_or(|kind| account.provider == kind)
            })
            .filter(|account| self.filter.matches(data.state_of(account)))
            .collect();
        let by_priority = |a: &&AccountConfig, b: &&AccountConfig| {
            a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id))
        };
        match self.sort {
            SortMode::Configured => {}
            SortMode::Priority => visible.sort_by(by_priority),
            SortMode::Provider => visible.sort_by(|a, b| {
                a.provider
                    .as_str()
                    .cmp(b.provider.as_str())
                    .then_with(|| by_priority(a, b))
            }),
            SortMode::State => visible.sort_by(|a, b| {
                data.state_of(a)
                    .severity()
                    .cmp(&data.state_of(b).severity())
                    .then_with(|| by_priority(a, b))
            }),
        }
        visible
    }

    /// The row of the selected account, or the first one.
    fn selected_row(&self, visible: &[&AccountConfig]) -> usize {
        visible
            .iter()
            .position(|account| Some(&account.id) == self.selected.as_ref())
            .unwrap_or_default()
    }

    /// The account the keys act on: the one in detail, else the selected row.
    pub(in crate::tui::accounts) fn current<'a>(
        &self,
        data: AccountsData<'a>,
    ) -> Option<&'a AccountConfig> {
        if let Some(id) = &self.detail {
            return data.accounts.iter().find(|account| &account.id == id);
        }
        let visible = self.visible(data);
        visible.get(self.selected_row(&visible)).copied()
    }

    pub(in crate::tui::accounts) fn select_row(&mut self, row: usize, data: AccountsData<'_>) {
        self.selected = self.visible(data).get(row).map(|a| a.id.clone());
    }

    /// Moves the selection one line, wrapping around.
    pub(in crate::tui::accounts) fn step(&mut self, forward: bool, data: AccountsData<'_>) {
        let count = if self.detail.is_some() {
            DetailAction::ALL.len()
        } else {
            self.visible(data).len()
        };
        if count == 0 {
            return;
        }
        let step = if forward { 1 } else { count - 1 };
        if self.detail.is_some() {
            self.action = (self.action + step) % count;
        } else {
            let row = self.selected_row(&self.visible(data));
            self.select_row((row + step) % count, data);
        }
    }

    /// Cycles through all providers and each one that has an account.
    pub(in crate::tui::accounts) fn next_provider(&mut self, accounts: &[AccountConfig]) {
        let mut providers: Vec<_> = accounts.iter().map(|account| account.provider).collect();
        providers.sort_unstable_by_key(|kind| kind.as_str());
        providers.dedup();
        let next = providers
            .iter()
            .position(|kind| Some(*kind) == self.provider_filter)
            .map_or(0, |index| index + 1);
        self.provider_filter = providers.get(next).copied();
        self.selected = None;
    }
}
