//! Rendering the telemetry observer and compact side-by-side telemetry summary.

use super::TelemetryState;
use crate::tui::theme::Theme;
use crate::tui::view::{panel, render_footer, render_keys};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use toly_core::{AccountTelemetrySummary, ContextOccupancy, TokenUsage};

/// Rows of the footer rule and key hint bar.
const BOTTOM_ROWS: u16 = 2;
/// Maximum recent sessions shown in the bottom detail section.
const MAX_RECENT_SESSIONS: usize = 5;
/// Thousands threshold for compact `k` token formatting.
const KILO: u64 = 1_000;
/// Millions threshold for compact `M` token formatting.
const MEGA: u64 = 1_000_000;

/// Key hints shown in the telemetry observer help overlay.
const KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "select an account"),
    ("Home End", "first or last account"),
    ("r", "refresh local telemetry"),
    ("? or esc", "close this help"),
    ("q or esc", "back to home"),
    ("ctrl+c", "quit"),
];

/// Formats a token count concisely (`950`, `14.2k`, `1.8M`).
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub(in crate::tui) fn compact_tokens(tokens: u64) -> String {
    if tokens >= MEGA {
        format!("{:.1}M", tokens as f64 / MEGA as f64)
    } else if tokens >= KILO {
        format!("{:.1}k", tokens as f64 / KILO as f64)
    } else {
        tokens.to_string()
    }
}

/// Formats cache hit ratio as `72%` or `-`.
#[must_use]
pub(in crate::tui) fn format_hit(usage: &TokenUsage) -> String {
    usage
        .cache_hit_percent()
        .map_or_else(|| "-".to_owned(), |pct| format!("{pct:.0}%"))
}

/// Formats latest context occupancy as `60k/475k (13%)` or `60k`.
#[must_use]
pub(in crate::tui) fn format_context(ctx: Option<ContextOccupancy>) -> String {
    let Some(ctx) = ctx else {
        return "-".to_owned();
    };
    let used = compact_tokens(ctx.context_tokens);
    match (ctx.context_window, ctx.percent()) {
        (Some(win), Some(pct)) => format!("{used}/{} ({pct}%)", compact_tokens(win)),
        (Some(win), None) => format!("{used}/{}", compact_tokens(win)),
        _ => used,
    }
}

/// Builds compact lines for the optional side-by-side telemetry panel next to quota.
#[must_use]
pub(in crate::tui) fn side_panel_lines(
    summary: Option<&AccountTelemetrySummary>,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let Some(summary) = summary else {
        return vec![Line::styled(
            "No local telemetry (press t to hide)",
            theme.muted(),
        )];
    };
    if summary.turns == 0 {
        return vec![
            Line::styled("No recorded turns in local logs", theme.muted()),
            Line::styled("Press T for full telemetry view", theme.muted()),
        ];
    }
    let hit = format_hit(&summary.usage);
    let hit_style = hit_style(&summary.usage, theme);
    let mut lines = vec![
        Line::from(vec![
            Span::raw(format!("turns {}  cache ", summary.turns)),
            Span::styled(hit, hit_style),
        ]),
        Line::raw(format!(
            "read {}  new {}  wr {}",
            compact_tokens(summary.usage.cache_read),
            compact_tokens(summary.usage.uncached_input),
            compact_tokens(summary.usage.cache_write_total()),
        )),
        Line::raw(format!(
            "out {}  ctx {}",
            compact_tokens(summary.usage.output),
            format_context(summary.latest_context),
        )),
    ];
    let mut extras = Vec::new();
    if let Some(ttft) = summary.avg_ttft_ms {
        extras.push(format!("ttft {ttft}ms"));
    }
    if let Some(cost) = summary.reported_cost_usd {
        extras.push(format!("cost ${cost:.3}"));
    }
    if !extras.is_empty() {
        lines.push(Line::styled(extras.join("  "), theme.muted()));
    }
    lines
}

fn hit_style(usage: &TokenUsage, theme: &Theme) -> Style {
    match usage.cache_hit_percent() {
        Some(pct) if pct >= 60.0 => theme.leaf(),
        Some(pct) if pct >= 25.0 => theme.warn(),
        Some(_) => theme.danger(),
        None => theme.muted(),
    }
}

/// Frame for rendering the full telemetry observer screen.
pub(in crate::tui) struct TelemetryFrame<'a> {
    pub(in crate::tui) state: &'a TelemetryState,
    pub(in crate::tui) theme: &'a Theme,
}

impl TelemetryFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let count = format!(" {} accounts ", self.state.summaries.len());
        let block = panel(" Telemetry ".to_owned(), true, self.theme)
            .title(Line::raw(count).alignment(Alignment::Right))
            .border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let [body, bottom] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(BOTTOM_ROWS)]).areas(inner);
        let padded = Rect::new(
            body.x + 2,
            body.y,
            body.width.saturating_sub(3),
            body.height,
        );
        let [summary_area, _, list_area, _, detail_area] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Length(1),
            Constraint::Min(4),
            Constraint::Length(1),
            Constraint::Length(7),
        ])
        .areas(padded);

        self.render_totals(frame, summary_area);
        self.render_accounts(frame, list_area);
        self.render_selected_detail(frame, detail_area);

        render_footer(
            frame,
            bottom,
            &[
                ("j/k", "select"),
                ("r", "refresh"),
                ("?", "help"),
                ("esc", "back"),
            ],
            self.theme,
        );
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn render_totals(&self, frame: &mut Frame<'_>, area: Rect) {
        let (turns, usage, cost) = self.state.totals();
        let cost_text = cost.map_or_else(String::new, |c| format!("  cost ${c:.3}"));
        let lines = vec![
            Line::from(vec![
                Span::styled("TOTAL  ", self.theme.accent()),
                Span::raw(format!(
                    "turns {turns}  cache hit {}  read {}  write {}  new {}  out {}{cost_text}",
                    format_hit(&usage),
                    compact_tokens(usage.cache_read),
                    compact_tokens(usage.cache_write_total()),
                    compact_tokens(usage.uncached_input),
                    compact_tokens(usage.output),
                )),
            ]),
            Line::styled(
                format!(
                    "cache write tiers: 5m {}  1h {}  other {}  reasoning {}",
                    compact_tokens(usage.cache_write_5m),
                    compact_tokens(usage.cache_write_1h),
                    compact_tokens(usage.cache_write_unknown),
                    compact_tokens(usage.reasoning_output),
                ),
                self.theme.muted(),
            ),
        ];
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }

    fn render_accounts(&self, frame: &mut Frame<'_>, area: Rect) {
        let mut lines = vec![Line::styled(
            format!(
                "  {:<15} {:<9} {:>5} {:>5} {:>7} {:>7} {:>7} {:>7}",
                "ACCOUNT", "PROVIDER", "TURNS", "HIT%", "READ", "WRITE", "NEW", "OUT"
            ),
            self.theme.accent(),
        )];
        if self.state.summaries.is_empty() {
            lines.push(Line::styled(
                "  No accounts configured.",
                self.theme.muted(),
            ));
        } else {
            let max_rows = usize::from(area.height).saturating_sub(1).max(1);
            let start = self
                .state
                .selected
                .saturating_sub(max_rows.saturating_sub(1));
            for (idx, item) in self
                .state
                .summaries
                .iter()
                .enumerate()
                .skip(start)
                .take(max_rows)
            {
                let selected = idx == self.state.selected;
                let marker = if selected { "> " } else { "  " };
                let row = format!(
                    "{marker}{:<15} {:<9} {:>5} {:>5} {:>7} {:>7} {:>7} {:>7}",
                    item.account_id.as_str(),
                    item.provider.as_str(),
                    item.turns,
                    format_hit(&item.usage),
                    compact_tokens(item.usage.cache_read),
                    compact_tokens(item.usage.cache_write_total()),
                    compact_tokens(item.usage.uncached_input),
                    compact_tokens(item.usage.output),
                );
                let line = Line::raw(row);
                lines.push(if selected {
                    line.style(self.theme.selected())
                } else {
                    line
                });
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_selected_detail(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(item) = self.state.selected_account() else {
            return;
        };
        let mut lines = vec![Line::styled(
            format!(
                "RECENT SESSIONS ({})  ctx {}  avg ttft {}",
                item.account_id,
                format_context(item.latest_context),
                item.avg_ttft_ms
                    .map_or_else(|| "-".to_owned(), |ms| format!("{ms}ms"))
            ),
            self.theme.accent(),
        )];
        if item.recent_sessions.is_empty() {
            lines.push(Line::styled(
                "No local turn logs found for this account yet.",
                self.theme.muted(),
            ));
        } else {
            for session in item.recent_sessions.iter().take(MAX_RECENT_SESSIONS) {
                let id_short: String = session.session_id.chars().take(16).collect();
                let model = session.model.as_deref().unwrap_or("-");
                lines.push(Line::raw(format!(
                    "{id_short:<16}  {model:<22}  t={:<3}  hit={:<4}  read={}  ctx={}",
                    session.turns,
                    format_hit(&session.usage),
                    compact_tokens(session.usage.cache_read),
                    format_context(session.latest_context),
                )));
            }
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
    }
}
