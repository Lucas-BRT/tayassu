//! Drawing the sessions recovery browser inside the 80x24 minimum.

use super::SessionsState;
use crate::ops::sessions::ListedSession;
use crate::tui::theme::Theme;
use crate::tui::view::{padded, panel, render_footer, render_keys, scroll_offset, truncate_end};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::path::Path;
use toly_providers::SessionState;

/// Minimum width reserved for the account column.
const ACCOUNT_MIN_WIDTH: usize = 10;
/// Maximum width reserved for the account column.
const ACCOUNT_MAX_WIDTH: usize = 24;
/// Width of the provider column.
const PROVIDER_WIDTH: usize = 9;
/// Fixed width of marker, provider, status, and relative age columns.
const FIXED_PREFIX_WIDTH: usize = 2 + PROVIDER_WIDTH + 1 + 9 + 6;
/// Minimum width preserved for session titles.
const MIN_TITLE_WIDTH: usize = 12;
/// Maximum columns shown for the inline search input.
const SEARCH_INPUT_WIDTH: usize = 32;
/// Seconds in one minute.
const SECS_PER_MINUTE: i64 = 60;
/// Seconds in one hour.
const SECS_PER_HOUR: i64 = 3600;
/// Seconds in one day.
const SECS_PER_DAY: i64 = 86_400;

/// Every key of the sessions recovery screen.
const KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "move selection"),
    ("home / end", "jump to first / last session"),
    ("enter", "recover / resume selected session"),
    ("m", "load more recent sessions per account"),
    ("a", "toggle this folder / all folders"),
    ("c", "clear folder, account and search scope"),
    ("/", "search within loaded scope"),
    ("r", "reload sessions"),
    ("? or esc", "close this help"),
    ("q or esc", "back"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the sessions screen is drawn from.
pub(in crate::tui) struct SessionsFrame<'a> {
    pub(in crate::tui) state: &'a SessionsState,
    pub(in crate::tui) theme: &'a Theme,
}

impl SessionsFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block = panel(" Sessions · recovery ".to_owned(), true, self.theme)
            .border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let [scope_row, search_row, _, body, notice_area, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(inner);

        frame.render_widget(Paragraph::new(self.scope_line()), padded(scope_row));
        frame.render_widget(Paragraph::new(self.context_line()), padded(search_row));
        self.render_list(frame, padded(body));
        if let Some(notice) = &self.state.notice {
            frame.render_widget(
                Paragraph::new(Line::styled(notice.clone(), self.theme.warn())),
                padded(notice_area),
            );
        }

        let keys: &[(&str, &str)] = if self.state.searching {
            &[
                ("type", "filter loaded scope"),
                ("ctrl+u", "clear"),
                ("enter", "done"),
                ("esc", "cancel"),
            ]
        } else if self.state.has_scope_restriction() {
            &[
                ("enter", "resume"),
                ("m", "more"),
                ("c", "clear"),
                ("a", "folder/all"),
                ("/", "search"),
                ("?", "help"),
                ("esc", "back"),
            ]
        } else {
            &[
                ("enter", "resume"),
                ("m", "more"),
                ("a", "folder/all"),
                ("/", "search"),
                ("r", "reload"),
                ("?", "help"),
                ("esc", "back"),
            ]
        };
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn scope_line(&self) -> Line<'static> {
        let folder = match &self.state.filter.directory {
            Some(dir) => format!("folder {}", short_path(dir)),
            None => "all folders".to_owned(),
        };
        let mut spans = vec![
            Span::styled("Scope: ", self.theme.heading()),
            Span::styled(folder, self.theme.ink()),
        ];
        if let Some(provider) = self.state.filter.provider {
            spans.push(Span::styled(format!(" · {provider}"), self.theme.accent()));
        }
        if let Some(account) = &self.state.filter.account {
            spans.push(Span::styled(format!(" · {account}"), self.theme.ink()));
        } else if self.state.filter.provider.is_none() {
            spans.push(Span::styled(" · all accounts", self.theme.muted()));
        }
        let limit = self.state.filter.limit_per_account;
        let cap_label = if self.state.may_have_more() {
            format!(" · cap {limit} recent/acct (m: more)")
        } else {
            format!(" · up to {limit} recent/acct")
        };
        spans.push(Span::styled(cap_label, self.theme.muted()));
        Line::from(spans)
    }

    fn context_line(&self) -> Line<'static> {
        let total = self.state.report.sessions.len();
        let shown = self.state.visible().len();
        if self.state.searching || !self.state.query.is_empty() {
            let query = self
                .state
                .query
                .visible_window(SEARCH_INPUT_WIDTH, self.state.searching);
            return Line::from(vec![
                Span::styled("Search loaded scope: ", self.theme.muted()),
                Span::styled(format!("/{query}"), self.theme.selected()),
                Span::styled(format!("  ({shown} of {total})"), self.theme.muted()),
            ]);
        }
        let recovery = "Session recovery: resumes on owning account (failover off)";
        let summary = if self.state.loading {
            recovery.to_owned()
        } else {
            format!("{recovery} · {total} loaded")
        };
        Line::styled(summary, self.theme.muted())
    }

    fn render_list(&self, frame: &mut Frame<'_>, area: Rect) {
        if self.state.loading {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "Scanning provider profiles for recoverable sessions...",
                    self.theme.muted(),
                )),
                area,
            );
            return;
        }
        let visible = self.state.visible();
        if visible.is_empty() {
            let limit = self.state.filter.limit_per_account;
            let msg = if !self.state.query.is_empty() {
                "No sessions in the loaded scope match your search. Press `c` to clear scope."
                    .to_owned()
            } else if self.state.has_scope_restriction() {
                format!(
                    "No recoverable sessions in this scope (up to {limit}/acct). Press `c` to clear scope or `m` for more."
                )
            } else {
                format!(
                    "No recoverable sessions found across all folders (up to {limit}/acct). Press `m` for more or `r` to reload."
                )
            };
            frame.render_widget(Paragraph::new(Line::styled(msg, self.theme.muted())), area);
            return;
        }

        let rows = usize::from(area.height).max(1);
        let offset = scroll_offset(self.state.cursor, rows);
        let now = Utc::now();
        let show_dir = self.state.filter.directory.is_none();
        let account_width = visible
            .iter()
            .map(|item| item.account_id.as_str().chars().count())
            .max()
            .unwrap_or(ACCOUNT_MIN_WIDTH)
            .clamp(ACCOUNT_MIN_WIDTH, ACCOUNT_MAX_WIDTH);

        let lines: Vec<Line<'static>> = visible
            .iter()
            .enumerate()
            .skip(offset)
            .take(rows)
            .map(|(idx, item)| {
                self.row_line(
                    item,
                    idx == self.state.cursor,
                    now,
                    show_dir,
                    account_width,
                    area.width,
                )
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn row_line(
        &self,
        item: &ListedSession,
        selected: bool,
        now: DateTime<Utc>,
        show_dir: bool,
        account_width: usize,
        width: u16,
    ) -> Line<'static> {
        let marker = if selected { "> " } else { "  " };
        let (status, status_style) = match item.state() {
            SessionState::Active => ("● active ", self.theme.leaf()),
            SessionState::LikelyActive => ("◐ recent ", self.theme.accent()),
            SessionState::Saved => ("saved    ", self.theme.muted()),
        };
        let age = relative_age(now, item.session.updated_at);
        let mut title = item
            .session
            .title
            .clone()
            .unwrap_or_else(|| item.session.id.as_str().to_owned());
        if show_dir && let Some(dir) = &item.session.directory {
            title = format!("{title} ({})", short_path(dir));
        }

        let prefix_len = FIXED_PREFIX_WIDTH + account_width;
        let max_title = usize::from(width)
            .saturating_sub(prefix_len)
            .max(MIN_TITLE_WIDTH);
        let title_trimmed = truncate_end(&title, max_title);

        Line::from(vec![
            Span::styled(marker, self.theme.selected()),
            Span::styled(
                format!("{:<PROVIDER_WIDTH$}", item.provider.as_str()),
                self.theme.accent(),
            ),
            Span::styled(
                format!("{:<account_width$} ", item.account_id),
                if selected {
                    self.theme.selected()
                } else {
                    self.theme.ink()
                },
            ),
            Span::styled(status, status_style),
            Span::styled(format!("{age:>4}  "), self.theme.muted()),
            Span::styled(
                title_trimmed,
                if selected {
                    self.theme.ink()
                } else {
                    self.theme.muted()
                },
            ),
        ])
    }
}

fn short_path(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .map_or_else(|| path.display().to_string(), str::to_owned)
}

fn relative_age(now: DateTime<Utc>, then: DateTime<Utc>) -> String {
    let secs = (now - then).num_seconds().max(0);
    if secs < SECS_PER_MINUTE {
        format!("{secs}s")
    } else if secs < SECS_PER_HOUR {
        format!("{}m", secs / SECS_PER_MINUTE)
    } else if secs < SECS_PER_DAY {
        format!("{}h", secs / SECS_PER_HOUR)
    } else {
        format!("{}d", secs / SECS_PER_DAY)
    }
}
