//! Dashboard rendering.

use super::mascot::{self, Mascot};
use super::quota::{
    account_state, account_state_cell, compact_bucket_summaries, model_scopes, quota_column_width,
    quota_view_lines, summarize_buckets,
};
use super::state::{AccountState, DashboardState};
use super::theme::Theme;
use super::{
    COL_ACCOUNT_WIDTH, COL_LABEL_MIN_WIDTH, COL_PRIORITY_WIDTH, COL_PROVIDER_WIDTH,
    COL_SESSIONS_WIDTH, COL_STATE_WIDTH, FOOTER_HEIGHT, HEADER_HEIGHT, QUOTA_PAGE_SIZE,
};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, Paragraph, Row, Table, TableState,
};
use std::fmt::Write as _;
use tayassu_core::{AccountConfig, AccountStatus, ModelBucket};

/// Smallest terminal the interface is drawn in.
pub(super) const MIN_COLUMNS: u16 = 80;
/// Smallest terminal height the interface is drawn in.
pub(super) const MIN_ROWS: u16 = 24;

/// Width of the help window.
const HELP_WIDTH: u16 = 58;
/// Width of the key column in the help window.
const HELP_KEY_WIDTH: usize = 14;
/// Rows taken by a panel's top and bottom borders.
const PANEL_BORDERS: u16 = 2;

/// Keys named in the footer; the rest are in the help window.
const FOOTER_KEYS: &[(&str, &str)] = &[
    ("?", "help"),
    ("j/k", "move"),
    ("r", "probe"),
    ("q", "quit"),
];

/// Every key of the dashboard.
const HELP_KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "select an account"),
    ("Home End", "first or last account"),
    ("PgUp PgDn", "page the quota details"),
    ("m", "switch between quota windows and models"),
    ("g", "next model scope"),
    ("p", "filter by provider"),
    ("s", "change the sort order"),
    ("f", "filter by state"),
    ("r", "probe every account"),
    ("c", "clear the account's cooldowns"),
    ("? or esc", "close this help"),
    ("q, ctrl+c", "quit"),
];

impl DashboardState {
    /// Renders the full dashboard into `frame` at instant `now`.
    pub fn render(
        &self,
        frame: &mut Frame<'_>,
        accounts: &[AccountConfig],
        statuses: &[AccountStatus],
        now: DateTime<Utc>,
    ) {
        let visible = self.visible_accounts(accounts, statuses, now);
        let area = frame.area();
        let header_height = if Mascot::fits(area.as_size()) {
            mascot::HEADER_HEIGHT
        } else {
            HEADER_HEIGHT
        };
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(header_height),
                Constraint::Min(0),
                Constraint::Length(FOOTER_HEIGHT),
            ])
            .split(frame.area());
        render_header(
            frame,
            chunks[0],
            accounts,
            statuses,
            now,
            &self.mascot,
            &self.theme,
        );
        self.render_table(frame, chunks[1], &visible, statuses, now);
        self.render_footer(frame, chunks[2]);
    }

    fn render_table(
        &self,
        frame: &mut Frame<'_>,
        area: ratatui::layout::Rect,
        accounts: &[&AccountConfig],
        statuses: &[AccountStatus],
        now: DateTime<Utc>,
    ) {
        let default_bucket = ModelBucket::default_bucket();
        let header = Row::new([
            "ACCOUNT", "PROVIDER", "PRI", "SESS", "STATE", "QUOTA", "LABEL",
        ])
        .style(self.theme.heading())
        .bottom_margin(1);

        let rows: Vec<Row<'_>> = accounts
            .iter()
            .enumerate()
            .map(|(index, account)| {
                let status = statuses.iter().find(|entry| entry.account_id == account.id);
                self.account_row(
                    account,
                    status,
                    &default_bucket,
                    index == self.selected,
                    area.height,
                    now,
                )
            })
            .collect();

        let quota_width = quota_column_width(accounts, statuses, now, area.width);
        let widths = [
            Constraint::Length(COL_ACCOUNT_WIDTH),
            Constraint::Length(COL_PROVIDER_WIDTH),
            Constraint::Length(COL_PRIORITY_WIDTH),
            Constraint::Length(COL_SESSIONS_WIDTH),
            Constraint::Length(COL_STATE_WIDTH),
            Constraint::Length(quota_width),
            Constraint::Min(COL_LABEL_MIN_WIDTH),
        ];

        let title = format!(
            " Accounts [provider: {} | sort: {} | filter: {}] ",
            self.provider_filter.map_or("all", |kind| kind.as_str()),
            self.sort_mode.label(),
            self.filter_mode.label()
        );
        let table = Table::new(rows, widths)
            .header(header)
            .block(panel(title, true, &self.theme))
            .row_highlight_style(self.theme.selected())
            .highlight_symbol("> ");

        let mut table_state = TableState::default();
        if !accounts.is_empty() {
            table_state.select(Some(self.selected.min(accounts.len() - 1)));
        }
        frame.render_stateful_widget(table, area, &mut table_state);
    }

    fn account_row<'a>(
        &self,
        account: &'a AccountConfig,
        status: Option<&AccountStatus>,
        default_bucket: &ModelBucket,
        selected: bool,
        area_height: u16,
        now: DateTime<Utc>,
    ) -> Row<'a> {
        let (state_text, state_style) =
            account_state_cell(account, status, default_bucket, now, &self.theme);
        let mut quota_lines: Vec<Line<'_>> =
            compact_bucket_summaries(summarize_buckets(status, now), selected)
                .into_iter()
                .map(Line::from)
                .collect();
        if selected {
            if let Some(failure) = status.and_then(|st| st.last_probe_error.as_ref()) {
                quota_lines.push(Line::styled(
                    format!("Probe error: {}", failure.message),
                    self.theme.danger(),
                ));
            }
            let entries = quota_view_lines(
                Some(account.provider),
                status,
                now,
                self.show_models,
                self.scope_index,
                &self.theme,
            );
            let max_lines = usize::from(area_height.saturating_sub(7))
                .saturating_sub(quota_lines.len())
                .clamp(1, QUOTA_PAGE_SIZE);
            let offset = usize::from(self.detail_scroll)
                .min(entries.len().saturating_sub(1) / max_lines * max_lines);
            let end = (offset + max_lines).min(entries.len());
            let scope = status.and_then(|st| {
                model_scopes(st)
                    .get(self.scope_index % model_scopes(st).len().max(1))
                    .cloned()
            });
            let title = if self.show_models {
                scope.map_or_else(|| "Models".to_owned(), |name| format!("Models: {name}"))
            } else {
                "Quota windows".to_owned()
            };
            quota_lines.push(Line::styled(
                format!("  {title} {}-{end}/{} (m)", offset + 1, entries.len()),
                self.theme.accent(),
            ));
            quota_lines.extend(entries.into_iter().skip(offset).take(max_lines));
        }
        let sessions = status.map_or(0, |st| st.active_sessions);
        let quota_height = u16::try_from(quota_lines.len()).unwrap_or(u16::MAX);
        Row::new([
            Cell::from(account.id.as_str().to_owned()),
            Cell::from(account.provider.as_str().to_owned()),
            Cell::from(account.priority.to_string()),
            Cell::from(sessions.to_string()),
            Cell::from(state_text).style(state_style),
            Cell::from(Text::from(quota_lines)),
            Cell::from(account.label.clone()),
        ])
        .height(quota_height)
    }

    fn render_footer(&self, frame: &mut Frame<'_>, area: ratatui::layout::Rect) {
        let mut spans = Vec::new();
        for (key, action) in FOOTER_KEYS {
            spans.push(Span::styled(format!(" {key} "), self.theme.heading()));
            spans.push(Span::raw(format!("{action} ")));
        }
        spans.push(Span::styled(
            format!("| {}", self.status_message),
            self.theme.muted(),
        ));
        frame.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// Draws the whole terminal: the dashboard with its help, or a notice when it is too small.
    pub fn render_screen(
        &self,
        frame: &mut Frame<'_>,
        accounts: &[AccountConfig],
        statuses: &[AccountStatus],
        now: DateTime<Utc>,
    ) {
        let area = frame.area();
        frame.render_widget(Block::default().style(self.theme.base()), area);
        if !fits_minimum(area) {
            self.render_too_small(frame, area);
            return;
        }
        self.render(frame, accounts, statuses, now);
        if self.show_help {
            self.render_help(frame, area);
        }
    }

    fn render_too_small(&self, frame: &mut Frame<'_>, area: Rect) {
        let lines = vec![
            Line::styled("Terminal too small", self.theme.heading()),
            Line::raw(format!("need {MIN_COLUMNS}x{MIN_ROWS}")),
            Line::raw(format!("now {}x{}", area.width, area.height)),
            Line::styled("q quits", self.theme.muted()),
        ];
        frame.render_widget(Paragraph::new(lines).centered(), area);
    }

    fn render_help(&self, frame: &mut Frame<'_>, area: Rect) {
        let lines: Vec<Line<'_>> = HELP_KEYS
            .iter()
            .map(|(key, action)| {
                Line::from(vec![
                    Span::styled(format!(" {key:<HELP_KEY_WIDTH$}"), self.theme.heading()),
                    Span::raw(*action),
                ])
            })
            .collect();
        let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
        let popup = area.centered(
            Constraint::Length(HELP_WIDTH),
            Constraint::Length(rows.saturating_add(PANEL_BORDERS)),
        );
        frame.render_widget(Clear, popup);
        let block = panel(" Keys ".to_owned(), true, &self.theme).style(self.theme.base());
        frame.render_widget(Paragraph::new(lines).block(block), popup);
    }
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

pub(super) fn render_header(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    accounts: &[AccountConfig],
    statuses: &[AccountStatus],
    now: DateTime<Utc>,
    mascot: &Mascot,
    theme: &Theme,
) {
    let default_bucket = ModelBucket::default_bucket();
    let total = accounts.len();
    let mut unknown = 0u16;
    let mut ready = 0u16;
    let mut partial = 0u16;
    let mut unavailable = 0u16;
    let mut failed = 0u16;
    let mut disabled = 0u16;

    for account in accounts {
        let status = statuses.iter().find(|st| st.account_id == account.id);
        match account_state(account, status, &default_bucket, now) {
            AccountState::Ready => ready += 1,
            AccountState::Unknown => unknown += 1,
            AccountState::Partial => partial += 1,
            AccountState::Cooling(_) | AccountState::Exhausted => unavailable += 1,
            AccountState::AuthRequired | AccountState::ProbeError => failed += 1,
            AccountState::Disabled => disabled += 1,
        }
    }

    let mut alerts = format!("{failed} failed");
    if disabled > 0 {
        let _ = write!(alerts, "  |  {disabled} disabled");
    }
    let title = theme.heading();
    let block = panel(" Overview ".to_owned(), false, theme);
    let content = block.inner(area);
    frame.render_widget(block, area);
    if area.height >= mascot::HEADER_HEIGHT {
        let [lane, summary] = Layout::horizontal([
            Constraint::Length(Mascot::lane_width(content)),
            Constraint::Min(0),
        ])
        .areas(content);
        // The mascot is drawn with fixed colours, so it is left out without colour.
        if theme.has_color() {
            mascot.render(frame, lane);
        }
        let version = Span::styled(concat!("tayassu v", env!("CARGO_PKG_VERSION")), title);
        let lines = if summary.width >= mascot::FULL_SUMMARY_WIDTH {
            vec![
                Line::from(vec![
                    version,
                    Span::raw(format!("  |  {}", now.format("%H:%M:%S UTC"))),
                ]),
                Line::raw(format!(
                    "{total} accounts  |  {ready} ready  |  {partial} partial"
                )),
                Line::raw(format!("{unknown} unknown  |  {unavailable} unavailable")),
                Line::raw(alerts),
            ]
        } else {
            let mut accounts_line = format!("{total} total, {ready} ready");
            if disabled > 0 {
                let _ = write!(accounts_line, ", {disabled} off");
            }
            vec![
                Line::from(version),
                Line::raw(accounts_line),
                Line::raw(format!("{partial} partial, {unknown} unknown")),
                Line::raw(format!("{unavailable} unavailable, {failed} failed")),
            ]
        };
        frame.render_widget(Paragraph::new(lines), summary);
    } else {
        let line = Line::from(vec![
            Span::styled(" tayassu ", title),
            Span::raw(format!(
                "{total} accounts  |  {ready} ready  |  {partial} partial  |  {unknown} unknown  |  {unavailable} unavailable  |  {alerts}"
            )),
        ]);
        frame.render_widget(Paragraph::new(line), content);
    }
}
