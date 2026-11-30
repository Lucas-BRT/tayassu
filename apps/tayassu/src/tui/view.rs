//! Dashboard rendering.

use super::mascot::{self, Mascot};
use super::quota::{
    account_state, account_state_cell, compact_bucket_summaries, model_scopes, quota_column_width,
    quota_view_lines, summarize_buckets,
};
use super::state::{AccountState, DashboardState};
use super::{
    COL_ACCOUNT_WIDTH, COL_LABEL_MIN_WIDTH, COL_PRIORITY_WIDTH, COL_PROVIDER_WIDTH,
    COL_SESSIONS_WIDTH, COL_STATE_WIDTH, FOOTER_HEIGHT, HEADER_HEIGHT, QUOTA_PAGE_SIZE,
};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, BorderType, Borders, Cell, Paragraph, Row, Table, TableState};
use std::fmt::Write as _;
use tayassu_core::{AccountConfig, AccountStatus, ModelBucket};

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
        render_header(frame, chunks[0], accounts, statuses, now, &self.mascot);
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
        .style(
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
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
            .block(panel(title, true))
            .row_highlight_style(
                Style::default()
                    .bg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD),
            )
            .highlight_symbol("▸ ");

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
        let (state_text, state_color) = account_state_cell(account, status, default_bucket, now);
        let mut quota_lines: Vec<Line<'_>> =
            compact_bucket_summaries(summarize_buckets(status, now), selected)
                .into_iter()
                .map(Line::from)
                .collect();
        if selected {
            if let Some(failure) = status.and_then(|st| st.last_probe_error.as_ref()) {
                quota_lines.push(Line::styled(
                    format!("Probe error: {}", failure.message),
                    Style::default().fg(Color::Red),
                ));
            }
            let entries = quota_view_lines(
                Some(account.provider),
                status,
                now,
                self.show_models,
                self.scope_index,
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
                format!(
                    "  {title} {}–{end}/{} · m switch",
                    offset + 1,
                    entries.len()
                ),
                Style::default().fg(Color::Cyan),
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
            Cell::from(state_text).style(Style::default().fg(state_color)),
            Cell::from(Text::from(quota_lines)),
            Cell::from(account.label.clone()),
        ])
        .height(quota_height)
    }

    fn render_footer(&self, frame: &mut Frame<'_>, area: ratatui::layout::Rect) {
        let footer = Paragraph::new(Line::from(vec![
            Span::styled(
                " j/k ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("account  p provider  "),
            Span::styled(
                "PgUp/PgDn ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("page  "),
            Span::styled(
                "m ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("view  "),
            Span::styled(
                "g ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("scope  "),
            Span::styled(
                "s/f ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("sort/filter  "),
            Span::styled(
                "r ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("probe  "),
            Span::styled(
                "c ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("clear  "),
            Span::styled(
                "q ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("quit  ·  "),
            Span::styled(
                self.status_message.as_str(),
                Style::default().fg(Color::Gray),
            ),
        ]));
        frame.render_widget(footer, area);
    }
}

pub(super) fn panel(title: String, active: bool) -> Block<'static> {
    Block::default()
        .title(title)
        .title_style(
            Style::default()
                .fg(if active { Color::Cyan } else { Color::White })
                .add_modifier(Modifier::BOLD),
        )
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if active { Color::Cyan } else { Color::DarkGray }))
}

pub(super) fn render_header(
    frame: &mut Frame<'_>,
    area: ratatui::layout::Rect,
    accounts: &[AccountConfig],
    statuses: &[AccountStatus],
    now: DateTime<Utc>,
    mascot: &Mascot,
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
        let _ = write!(alerts, "  •  {disabled} disabled");
    }
    let title = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let block = panel(" Overview ".to_owned(), false);
    let content = block.inner(area);
    frame.render_widget(block, area);
    if area.height >= mascot::HEADER_HEIGHT {
        let [lane, summary] = Layout::horizontal([
            Constraint::Length(Mascot::lane_width(content)),
            Constraint::Min(0),
        ])
        .areas(content);
        mascot.render(frame, lane);
        let version = Span::styled(concat!("tayassu v", env!("CARGO_PKG_VERSION")), title);
        let lines = if summary.width >= mascot::FULL_SUMMARY_WIDTH {
            vec![
                Line::from(vec![
                    version,
                    Span::raw(format!("  ·  {}", now.format("%H:%M:%S UTC"))),
                ]),
                Line::raw(format!(
                    "{total} accounts  ·  {ready} ready  ·  {partial} partial"
                )),
                Line::raw(format!("{unknown} unknown  ·  {unavailable} unavailable")),
                Line::raw(alerts),
            ]
        } else {
            let mut accounts_line = format!("{total} total · {ready} ready");
            if disabled > 0 {
                let _ = write!(accounts_line, " · {disabled} off");
            }
            vec![
                Line::from(version),
                Line::raw(accounts_line),
                Line::raw(format!("{partial} partial · {unknown} unknown")),
                Line::raw(format!("{unavailable} unavailable · {failed} failed")),
            ]
        };
        frame.render_widget(Paragraph::new(lines), summary);
    } else {
        let line = Line::from(vec![
            Span::styled(" tayassu ", title),
            Span::raw(format!(
                "{total} accounts  ·  {ready} ready  ·  {partial} partial  ·  {unknown} unknown  ·  {unavailable} unavailable  ·  {alerts}"
            )),
        ]);
        frame.render_widget(Paragraph::new(line), content);
    }
}
