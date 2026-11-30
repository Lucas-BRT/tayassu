//! The screens of a run: handoff, failover countdown and summary.

use super::{FAILOVER_DELAY, Limit, Outcome, SessionEnd, SummaryState};
use crate::tui::quota::{span, windows_left};
use crate::tui::theme::Theme;
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use std::time::Duration;
use toly_core::{AccountConfig, AccountId, AccountStatus, ModelBucket};
use toly_mascot::{
    Armadillo, COMPANION_COLUMNS, Coat, MAIN_COLUMNS, Mascot, Posture, SPRITE_ROWS, SpriteSize,
};

/// Columns before the text of the summary.
const MARGIN: u16 = 4;
/// Width of the names of the summary's facts.
const FACT_WIDTH: usize = 16;
/// Width of the countdown bar.
const BAR_WIDTH: u16 = 30;

/// Frames a screen, with its keys in the last row, and returns the area inside.
fn framed(frame: &mut Frame<'_>, title: &str, keys: &[(&str, &str)], theme: &Theme) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(theme.line())
        .title(Span::styled(format!(" {title} "), theme.heading()));
    let inner = block.inner(frame.area());
    frame.render_widget(block, frame.area());
    let footer: Vec<_> = keys
        .iter()
        .flat_map(|(key, action)| {
            [
                Span::styled(format!(" {key} "), theme.heading()),
                Span::raw(format!("{action} ")),
            ]
        })
        .collect();
    let [body, rule, keys_row] = [
        Rect::new(
            inner.x,
            inner.y,
            inner.width,
            inner.height.saturating_sub(2),
        ),
        Rect::new(inner.x, inner.bottom().saturating_sub(2), inner.width, 1),
        Rect::new(inner.x, inner.bottom().saturating_sub(1), inner.width, 1),
    ];
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(theme.line()),
        rule,
    );
    frame.render_widget(Paragraph::new(Line::from(footer)), keys_row);
    body
}

/// Writes one line `row` rows below the top of `area`.
fn put(frame: &mut Frame<'_>, area: Rect, row: u16, line: Line<'_>, align: Alignment) {
    let at = Rect::new(area.x, area.y.saturating_add(row), area.width, 1).intersection(area);
    frame.render_widget(Paragraph::new(line).alignment(align), at);
}

fn centered(frame: &mut Frame<'_>, area: Rect, row: u16, text: String, style: Style) {
    put(
        frame,
        area,
        row,
        Line::styled(text, style),
        Alignment::Center,
    );
}

fn sprite(
    frame: &mut Frame<'_>,
    mascot: Mascot,
    (size, posture): (SpriteSize, Posture),
    coat: Coat,
    (x, y): (u16, u16),
    elapsed: Duration,
) {
    let columns = match size {
        SpriteSize::Main => MAIN_COLUMNS,
        SpriteSize::Companion => COMPANION_COLUMNS,
    };
    let area = Rect::new(x, y, columns, SPRITE_ROWS).intersection(frame.area());
    frame.render_widget(
        mascot.widget(&Armadillo::new(size, posture), coat, elapsed),
        area,
    );
}

fn main_coat() -> Coat {
    Coat::for_connected(&[toly_core::ProviderKind::Claude])[0]
}

/// The moment before an agent takes the terminal.
pub(in crate::tui) struct HandoffFrame<'a> {
    pub(in crate::tui) theme: &'a Theme,
    pub(in crate::tui) mascot: Mascot,
    pub(in crate::tui) asked: &'a str,
    pub(in crate::tui) account: &'a AccountId,
    pub(in crate::tui) elapsed: Duration,
}

impl HandoffFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>) {
        let body = framed(frame, "toly", &[], self.theme);
        let middle = body.x + body.width.saturating_sub(MAIN_COLUMNS) / 2;
        sprite(
            frame,
            self.mascot,
            (SpriteSize::Main, Posture::Rolling),
            main_coat(),
            (middle, body.y + 5),
            self.elapsed,
        );
        let ink = self.theme.heading();
        centered(
            frame,
            body,
            11,
            format!("Handing over to {}", self.asked),
            ink,
        );
        centered(
            frame,
            body,
            13,
            format!("account {}", self.account),
            self.theme.muted(),
        );
        centered(
            frame,
            body,
            16,
            "toly returns when the agent exits.".to_owned(),
            self.theme.muted(),
        );
    }
}

/// The wait before a rate-limited run starts again elsewhere.
pub(in crate::tui) struct FailoverFrame<'a> {
    pub(in crate::tui) theme: &'a Theme,
    pub(in crate::tui) mascot: Mascot,
    pub(in crate::tui) from: &'a Limit,
    pub(in crate::tui) to: &'a AccountConfig,
    pub(in crate::tui) now: DateTime<Utc>,
    pub(in crate::tui) elapsed: Duration,
    pub(in crate::tui) seconds: u64,
}

impl FailoverFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>) {
        let body = framed(
            frame,
            "toly > Failover",
            &[("esc", "stop and go back")],
            self.theme,
        );
        centered(
            frame,
            body,
            1,
            format!("{} hit its usage limit and exited", self.from.account),
            self.theme.warn(),
        );
        let (left, right) = (
            body.x + 12,
            body.x + body.width.saturating_sub(12 + COMPANION_COLUMNS),
        );
        let provider = self.to.provider;
        let coats = [Coat::companion(provider, 0), Coat::companion(provider, 1)];
        for ((x, posture), coat) in [(left, Posture::Ball), (right, Posture::Open)]
            .into_iter()
            .zip(coats)
        {
            sprite(
                frame,
                self.mascot,
                (SpriteSize::Companion, posture),
                coat,
                (x, body.y + 3),
                self.elapsed,
            );
        }
        let reset = format!(
            "resets in {}",
            span(self.from.resets_at.signed_duration_since(self.now))
        );
        for (row, from, to) in [
            (7, self.from.account.to_string(), self.to.id.to_string()),
            (8, reset, "ready".to_owned()),
        ] {
            put(
                frame,
                Rect::new(left, body.y, body.right().saturating_sub(left), body.height),
                row,
                Line::raw(from),
                Alignment::Left,
            );
            put(
                frame,
                Rect::new(
                    right,
                    body.y,
                    body.right().saturating_sub(right),
                    body.height,
                ),
                row,
                Line::raw(to),
                Alignment::Left,
            );
        }
        centered(frame, body, 5, "----->".to_owned(), self.theme.muted());
        centered(
            frame,
            body,
            11,
            format!(
                "Starting {provider} again on {}, same arguments.",
                self.to.id
            ),
            self.theme.ink(),
        );
        centered(
            frame,
            body,
            12,
            "This is a new run of the agent.".to_owned(),
            self.theme.muted(),
        );
        centered(
            frame,
            body,
            15,
            format!("Launching in {}s", self.seconds),
            self.theme.heading(),
        );
        let left_part = FAILOVER_DELAY.saturating_sub(self.elapsed).as_millis();
        let filled = (left_part * u128::from(BAR_WIDTH)).div_ceil(FAILOVER_DELAY.as_millis());
        let filled = usize::try_from(filled).unwrap_or_default();
        let bar = format!(
            "[{}{}]",
            "#".repeat(filled),
            " ".repeat(usize::from(BAR_WIDTH).saturating_sub(filled))
        );
        centered(frame, body, 16, bar, self.theme.accent());
    }
}

/// A duration as a session length: `8s`, `42m 10s` or `1h 02m`.
fn length(took: Duration) -> String {
    let seconds = took.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

/// What became of a run.
pub(in crate::tui) struct SummaryFrame<'a> {
    pub(in crate::tui) state: &'a SummaryState,
    pub(in crate::tui) end: &'a SessionEnd,
    pub(in crate::tui) theme: &'a Theme,
    pub(in crate::tui) mascot: Mascot,
    /// The status of the last account that ran.
    pub(in crate::tui) status: Option<&'a AccountStatus>,
    /// Whether its quota is being read now.
    pub(in crate::tui) checking: bool,
    pub(in crate::tui) now: DateTime<Utc>,
    pub(in crate::tui) elapsed: Duration,
}

impl SummaryFrame<'_> {
    fn quota(&self) -> String {
        if self.checking {
            return "checking...".to_owned();
        }
        match self.status {
            Some(status) if status.last_probe_error.is_some() => "could not be checked".to_owned(),
            status => status
                .and_then(|status| windows_left(status, &ModelBucket::default_bucket(), self.now))
                .unwrap_or_else(|| "unmeasured".to_owned()),
        }
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        let record = &self.end.record;
        let mut facts = Vec::new();
        if !record.launches.is_empty() {
            let used: Vec<_> = record
                .launches
                .iter()
                .map(|(account, _)| account.to_string())
                .collect();
            let failovers = match used.len() - 1 {
                0 => String::new(),
                count => format!("   ({count} failover)"),
            };
            facts.push(("ACCOUNTS USED", format!("{}{failovers}", used.join(" -> "))));
        }
        if let Some(account) = record.last_account() {
            facts.push(("QUOTA NOW", format!("{account}  {}", self.quota())));
        }
        facts.extend(record.limits.iter().map(|limit| {
            let reset = span(limit.resets_at.signed_duration_since(self.now));
            ("COOLDOWN", format!("{}  resets in {reset}", limit.account))
        }));
        facts
    }

    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>) {
        let body = framed(
            frame,
            "toly > Session ended",
            &[("up/down", "choose"), ("enter", "confirm"), ("esc", "home")],
            self.theme,
        );
        let outcome = self.end.outcome();
        let (posture, style) = match outcome {
            Outcome::Completed => (Posture::Open, self.theme.leaf()),
            Outcome::RateLimited => (Posture::Ball, self.theme.warn()),
            Outcome::Failed(_) | Outcome::Error(_) => (Posture::Peeking, self.theme.danger()),
        };
        sprite(
            frame,
            self.mascot,
            (SpriteSize::Main, posture),
            main_coat(),
            (
                body.right().saturating_sub(MAIN_COLUMNS + MARGIN),
                body.y + 1,
            ),
            self.elapsed,
        );
        let text = Rect::new(
            body.x + MARGIN,
            body.y,
            body.width.saturating_sub(MARGIN * 2),
            body.height,
        );
        put(
            frame,
            text,
            1,
            Line::styled(self.end.headline(), style),
            Alignment::Left,
        );
        let took = Line::styled(length(self.end.took), self.theme.muted());
        put(frame, text, 2, took, Alignment::Left);

        let mut lines: Vec<Line<'_>> = self
            .facts()
            .into_iter()
            .map(|(name, value)| {
                Line::from(vec![
                    Span::styled(format!("{name:<FACT_WIDTH$}"), self.theme.muted()),
                    Span::raw(value),
                ])
            })
            .collect();
        lines.push(Line::default());
        lines.extend(self.end.explanation().into_iter().map(Line::raw));
        let actions = SummaryState::actions(self.end);
        let action_rows = u16::try_from(actions.len()).unwrap_or_default();
        let top = 6;
        let menu = body.height.saturating_sub(action_rows + 1);
        let details = Rect::new(
            text.x,
            text.y + top,
            text.width,
            menu.saturating_sub(top + 1),
        );
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), details);
        for (index, ((label, _), row)) in actions.iter().zip(menu..).enumerate() {
            let selected = index == self.state.selected();
            let marker = if selected { "> " } else { "  " };
            let line = Line::raw(format!("{marker}{label:<30}"));
            let line = if selected {
                line.style(self.theme.selected())
            } else {
                line
            };
            put(frame, text, row, line, Alignment::Left);
        }
    }
}
