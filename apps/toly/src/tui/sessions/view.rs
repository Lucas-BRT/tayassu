//! Drawing the sessions browser screen inside the 80x24 minimum.

use super::SessionsState;
use crate::ops::sessions::ListedSession;
use crate::tui::theme::Theme;
use crate::tui::view::{panel, render_footer, render_keys};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::path::Path;
use toly_providers::SessionState;

/// Every key of the sessions screen.
const KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "move selection"),
    ("enter", "resume selected session"),
    ("a", "toggle this folder / all folders"),
    ("/", "search title, account, provider, or id"),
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
        let block =
            panel(" Sessions ".to_owned(), true, self.theme).border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let [header, _, body, notice_area, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(inner);

        let padded = |rect: Rect| {
            Rect::new(
                rect.x + 2,
                rect.y,
                rect.width.saturating_sub(3),
                rect.height,
            )
        };

        frame.render_widget(Paragraph::new(self.header_line()), padded(header));
        self.render_list(frame, padded(body));
        if let Some(notice) = &self.state.notice {
            frame.render_widget(
                Paragraph::new(Line::styled(notice.clone(), self.theme.warn())),
                padded(notice_area),
            );
        }

        let keys: &[(&str, &str)] = if self.state.searching {
            &[("type", "filter"), ("enter", "done"), ("esc", "clear")]
        } else {
            &[
                ("enter", "resume"),
                ("a", "all/folder"),
                ("/", "search"),
                ("r", "reload"),
                ("esc", "back"),
            ]
        };
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn header_line(&self) -> Line<'static> {
        let scope = match &self.state.filter.directory {
            Some(dir) => format!("folder: {}", short_path(dir)),
            None => "all folders".to_owned(),
        };
        let mut spans = vec![Span::styled(scope, self.theme.ink())];
        if let Some(provider) = self.state.filter.provider {
            spans.push(Span::styled(format!(" · {provider}"), self.theme.accent()));
        }
        if let Some(account) = &self.state.filter.account {
            spans.push(Span::styled(format!(" · {account}"), self.theme.muted()));
        }
        if self.state.searching || !self.state.query.is_empty() {
            let cursor = if self.state.searching { "_" } else { "" };
            spans.push(Span::styled(
                format!("   /{}{}", self.state.query, cursor),
                self.theme.selected(),
            ));
        }
        Line::from(spans)
    }

    fn render_list(&self, frame: &mut Frame<'_>, area: Rect) {
        if self.state.loading {
            frame.render_widget(
                Paragraph::new(Line::styled(
                    "Scanning provider profiles...",
                    self.theme.muted(),
                )),
                area,
            );
            return;
        }
        let visible = self.state.visible();
        if visible.is_empty() {
            let msg = if self.state.query.is_empty() {
                "No resumable sessions found. Press `a` for all folders."
            } else {
                "No sessions match your filter."
            };
            frame.render_widget(Paragraph::new(Line::styled(msg, self.theme.muted())), area);
            return;
        }

        let rows = usize::from(area.height).max(1);
        let offset = self.state.cursor.saturating_sub(rows.saturating_sub(1));
        let now = Utc::now();
        let show_dir = self.state.filter.directory.is_none();
        let account_width = visible
            .iter()
            .map(|item| item.account_id.as_str().chars().count())
            .max()
            .unwrap_or(10)
            .clamp(10, 24);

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

        let prefix_len = 2 + 9 + account_width + 1 + 9 + 6;
        let max_title = usize::from(width).saturating_sub(prefix_len).max(12);
        let title_trimmed = truncate_chars(&title, max_title);

        Line::from(vec![
            Span::styled(marker, self.theme.selected()),
            Span::styled(
                format!("{:<9}", item.provider.as_str()),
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
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() && max_chars > 3 {
        let shorter: String = head.chars().take(max_chars - 3).collect();
        format!("{shorter}...")
    } else {
        head
    }
}
