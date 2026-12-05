//! Rendering the telemetry observer and compact side-by-side telemetry summary.

use super::{TelemetryFocus, TelemetryState, TelemetryViewMode, analytics};
use crate::tui::theme::Theme;
use crate::tui::view::{panel, render_footer};
use chrono::Utc;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Axis, Block, Borders, Chart, Clear, Dataset, GraphType, Padding, Paragraph, Wrap,
};
use toly_core::{
    AccountTelemetrySummary, CompactionDecision, ContextOccupancy, SessionTurnPoint, TokenUsage,
};

/// Rows of the footer rule and key hint bar.
const BOTTOM_ROWS: u16 = 2;
/// Minimum terminal width to show the side-by-side chart next to accounts/sessions.
const SPLIT_MIN_WIDTH: u16 = 88;
/// Minimum content width to show expanded top summary labels on a single row.
const WIDE_TOTALS_WIDTH: u16 = 96;
/// Minimum timeline pane width to keep compaction advice on the same row as the scope header.
const SINGLE_ROW_TIMELINE_HEADER_WIDTH: u16 = 110;
/// Thousands threshold for compact `k` token formatting.
const KILO: u64 = 1_000;
/// Millions threshold for compact `M` token formatting.
const MEGA: u64 = 1_000_000;
/// Percentage scale for chart Y-axis.
const PERCENT_MAX: f64 = 100.0;

/// Key hints shown in the telemetry observer help overlay.
const KEYS: &[(&str, &str)] = &[
    ("v", "switch Live logs vs Captured history"),
    ("tab, g, h/l", "switch panes (Live) or grouping (Captured)"),
    ("j k, up/down", "select account, session, or group"),
    ("Home / End", "first or last row"),
    ("r", "refresh local telemetry"),
    ("? / q / esc", "close help or return home"),
];

/// Concise terminology explanations shown in the telemetry help overlay.
const GLOSSARY: &[(&str, &str)] = &[
    (
        "Reported vs Est.",
        "Reported = USD from CLI logs; Est. = calculated from tokens & model rates.",
    ),
    (
        "Cache hit %",
        "Cached prompt tokens reused divided by total input tokens.",
    ),
    (
        "Weighted (wt)",
        "Input-equivalent token cost (read/write/output scaled by model weights).",
    ),
    (
        "Payback (t)",
        "Turns needed for compaction savings to recover cache rebuild cost.",
    ),
    (
        "Compacts (auto/adv)",
        "auto = triggered automatically; adv = advised by status bar; kept = deferred.",
    ),
];

/// Maximum width of the telemetry help & glossary popup.
const HELP_MODAL_MAX_WIDTH: u16 = 74;
/// Maximum height of the telemetry help & glossary popup.
const HELP_MODAL_MAX_HEIGHT: u16 = 20;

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
        extras.push(format!("reported ${cost:.3}"));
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
        let (title, count) = match self.state.view {
            TelemetryViewMode::Live => (
                " Telemetry · [Live] Captured (v) ".to_owned(),
                format!(" {} accounts ", self.state.summaries.len()),
            ),
            TelemetryViewMode::Captured => (
                " Telemetry · Live [Captured] (v) ".to_owned(),
                format!(" {} sessions ", self.state.store.sessions.len()),
            ),
        };
        let block = panel(title, true, self.theme)
            .title(Line::raw(count).alignment(Alignment::Right))
            .border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);

        let [body, bottom] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(BOTTOM_ROWS)]).areas(inner);
        let padded = Rect::new(
            body.x + 1,
            body.y,
            body.width.saturating_sub(2),
            body.height,
        );

        let footer: &[(&str, &str)] = match self.state.view {
            TelemetryViewMode::Live => {
                let [summary_area, _, main_area] = Layout::vertical([
                    Constraint::Length(2),
                    Constraint::Length(1),
                    Constraint::Min(8),
                ])
                .areas(padded);

                self.render_totals(frame, summary_area);

                if main_area.width >= SPLIT_MIN_WIDTH {
                    let [left_area, _, right_area] = Layout::horizontal([
                        Constraint::Percentage(48),
                        Constraint::Length(1),
                        Constraint::Min(30),
                    ])
                    .areas(main_area);
                    self.render_left_pane(frame, left_area);
                    let divider = Block::default()
                        .borders(Borders::LEFT)
                        .border_style(self.theme.line())
                        .padding(Padding::left(1));
                    let chart_inner = divider.inner(right_area);
                    frame.render_widget(divider, right_area);
                    self.render_timeline_pane(frame, chart_inner);
                } else {
                    let [top_area, bottom_area] =
                        Layout::vertical([Constraint::Percentage(45), Constraint::Min(6)])
                            .areas(main_area);
                    self.render_left_pane(frame, top_area);
                    self.render_timeline_pane(frame, bottom_area);
                }
                &[
                    ("v", "captured"),
                    ("tab", "pane"),
                    ("j/k", "select"),
                    ("r", "refresh"),
                    ("?", "help"),
                    ("esc", "back"),
                ]
            }
            TelemetryViewMode::Captured => {
                analytics::render_captured_body(frame, padded, self.state, self.theme);
                &[
                    ("v", "live"),
                    ("tab/g", "group"),
                    ("j/k", "select"),
                    ("r", "refresh"),
                    ("?", "help"),
                    ("esc", "back"),
                ]
            }
        };

        render_footer(frame, bottom, footer, self.theme);
        if self.state.help {
            self.render_help_overlay(frame, area);
        }
    }

    fn render_help_overlay(&self, frame: &mut Frame<'_>, area: Rect) {
        let popup_w = area.width.saturating_sub(4).min(HELP_MODAL_MAX_WIDTH);
        let popup_h = area.height.saturating_sub(2).min(HELP_MODAL_MAX_HEIGHT);
        let popup = Rect::new(
            area.x + area.width.saturating_sub(popup_w) / 2,
            area.y + area.height.saturating_sub(popup_h) / 2,
            popup_w,
            popup_h,
        );
        frame.render_widget(Clear, popup);
        let block =
            panel(" Telemetry help & terms ".to_owned(), true, self.theme).style(self.theme.base());
        let inner = block.inner(popup);
        frame.render_widget(block, popup);

        let mut lines = vec![Line::styled("Keys", self.theme.heading())];
        for (key, desc) in KEYS {
            lines.push(Line::from(vec![
                Span::styled(format!(" {key:<14}"), self.theme.accent()),
                Span::raw((*desc).to_owned()),
            ]));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled("Terms", self.theme.heading()));
        for (term, desc) in GLOSSARY {
            lines.push(Line::from(vec![
                Span::styled(format!(" {term}: "), self.theme.accent()),
                Span::raw((*desc).to_owned()),
            ]));
        }
        let padded = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), padded);
    }

    fn render_left_pane(&self, frame: &mut Frame<'_>, area: Rect) {
        let accounts_rows = u16::try_from(self.state.summaries.len())
            .unwrap_or(8)
            .saturating_add(1)
            .clamp(3, 9);
        let [accounts_area, _, sessions_area] = Layout::vertical([
            Constraint::Length(accounts_rows),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .areas(area);
        self.render_accounts(frame, accounts_area);
        self.render_sessions(frame, sessions_area);
    }

    fn render_totals(&self, frame: &mut Frame<'_>, area: Rect) {
        let (turns, usage, cost) = self.state.totals();
        let wide = area.width >= WIDE_TOTALS_WIDTH;
        let cost_text = match (cost, wide) {
            (Some(c), _) => format!("  reported ${c:.3}"),
            (None, true) => "  reported - (CLI omits cost; press v for est.)".to_owned(),
            (None, false) => "  rep - (v: est.)".to_owned(),
        };
        let summary_row = if wide {
            format!(
                "turns {turns}  cache hit {}  read {}  write {}  new {}  out {}{cost_text}",
                format_hit(&usage),
                compact_tokens(usage.cache_read),
                compact_tokens(usage.cache_write_total()),
                compact_tokens(usage.uncached_input),
                compact_tokens(usage.output),
            )
        } else {
            format!(
                "t {turns}  hit {}  rd {}  wr {}  new {}  out {}{cost_text}",
                format_hit(&usage),
                compact_tokens(usage.cache_read),
                compact_tokens(usage.cache_write_total()),
                compact_tokens(usage.uncached_input),
                compact_tokens(usage.output),
            )
        };
        let tier_row = format!(
            "cache TTL: 5m {}  1h {}  other {}  reasoning {}  (? terms)",
            compact_tokens(usage.cache_write_5m),
            compact_tokens(usage.cache_write_1h),
            compact_tokens(usage.cache_write_unknown),
            compact_tokens(usage.reasoning_output),
        );
        let lines = vec![
            Line::from(vec![
                Span::styled("TOTAL  ", self.theme.accent()),
                Span::raw(summary_row),
            ]),
            Line::styled(tier_row, self.theme.muted()),
        ];
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_accounts(&self, frame: &mut Frame<'_>, area: Rect) {
        let focused = self.state.focus == TelemetryFocus::Accounts;
        let header_style = if focused {
            self.theme.heading()
        } else {
            self.theme.muted()
        };
        let total_width = usize::from(area.width);
        let show_io = total_width >= 74;
        let fixed_cols = if show_io { 57 } else { 42 };
        let acct_w = total_width.saturating_sub(fixed_cols).clamp(12, 22);
        let header = if show_io {
            format!(
                "  {:<acct_w$} {:<8} {:>4} {:>4} {:>6} {:>6} {:>6} {:>6} {:>6}",
                "Account", "Prov", "Turn", "Hit%", "Read", "Write", "New", "Out", "Ctx"
            )
        } else {
            format!(
                "  {:<acct_w$} {:<8} {:>4} {:>4} {:>6} {:>6} {:>6}",
                "Account", "Prov", "Turn", "Hit%", "Read", "Write", "Ctx"
            )
        };
        let mut lines = vec![Line::styled(header, header_style)];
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
                let marker = if selected && focused {
                    "> "
                } else if selected {
                    "· "
                } else {
                    "  "
                };
                let ctx_short = item
                    .latest_context
                    .map_or_else(|| "-".to_owned(), |c| compact_tokens(c.context_tokens));
                let mut row = if show_io {
                    format!(
                        "{marker}{:<acct_w$} {:<8} {:>4} {:>4} {:>6} {:>6} {:>6} {:>6} {:>6}",
                        truncate(item.account_id.as_str(), acct_w),
                        item.provider.as_str(),
                        item.turns,
                        format_hit(&item.usage),
                        compact_tokens(item.usage.cache_read),
                        compact_tokens(item.usage.cache_write_total()),
                        compact_tokens(item.usage.uncached_input),
                        compact_tokens(item.usage.output),
                        ctx_short,
                    )
                } else {
                    format!(
                        "{marker}{:<acct_w$} {:<8} {:>4} {:>4} {:>6} {:>6} {:>6}",
                        truncate(item.account_id.as_str(), acct_w),
                        item.provider.as_str(),
                        item.turns,
                        format_hit(&item.usage),
                        compact_tokens(item.usage.cache_read),
                        compact_tokens(item.usage.cache_write_total()),
                        ctx_short,
                    )
                };
                if row.len() < total_width {
                    row.push_str(&" ".repeat(total_width - row.len()));
                }
                let line = Line::raw(row);
                lines.push(if selected && focused {
                    line.style(self.theme.selected())
                } else if selected {
                    line.style(self.theme.ink())
                } else {
                    line
                });
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    fn render_sessions(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(item) = self.state.selected_account() else {
            return;
        };
        let focused = self.state.focus == TelemetryFocus::Sessions;
        let header_style = if focused {
            self.theme.heading()
        } else {
            self.theme.muted()
        };
        let total_width = usize::from(area.width);
        let show_write_out = total_width >= 72;
        let fixed_cols = if show_write_out { 43 } else { 29 };
        let flex = total_width.saturating_sub(fixed_cols);
        let id_w = (flex / 2).clamp(12, 20);
        let model_w = flex.saturating_sub(id_w).clamp(14, 24);
        let col_header = if show_write_out {
            format!(
                "    {:<id_w$} {:<model_w$} {:>4} {:>4} {:>6} {:>6} {:>6} {:>6}",
                "Session", "Model", "Turn", "Hit%", "Read", "Write", "Out", "Ctx"
            )
        } else {
            format!(
                "    {:<id_w$} {:<model_w$} {:>4} {:>4} {:>6} {:>6}",
                "Session", "Model", "Turn", "Hit%", "Read", "Ctx"
            )
        };
        let mut lines = vec![
            Line::styled(
                format!(
                    "  Sessions ({}) [{}]",
                    item.account_id,
                    item.recent_sessions.len()
                ),
                header_style,
            ),
            Line::styled(col_header, self.theme.muted()),
        ];
        if item.recent_sessions.is_empty() {
            lines.push(Line::styled(
                "  No local turn logs found for this account.",
                self.theme.muted(),
            ));
        } else {
            let max_rows = usize::from(area.height).saturating_sub(2).max(1);
            let start = self
                .state
                .selected_session
                .saturating_sub(max_rows.saturating_sub(1));
            for (idx, session) in item
                .recent_sessions
                .iter()
                .enumerate()
                .skip(start)
                .take(max_rows)
            {
                let selected = idx == self.state.selected_session;
                let marker = if selected && focused {
                    "> "
                } else if selected {
                    "· "
                } else {
                    "  "
                };
                let activity = self
                    .state
                    .session_state_for(&item.account_id, &session.session_id);
                let (badge, badge_style) = match activity {
                    toly_providers::SessionState::Active => ("● ", self.theme.leaf()),
                    toly_providers::SessionState::LikelyActive => ("◐ ", self.theme.warn()),
                    toly_providers::SessionState::Saved => ("  ", self.theme.muted()),
                };
                let rest = format_session_row(
                    session,
                    id_w,
                    model_w,
                    show_write_out,
                    total_width.saturating_sub(4),
                );
                let line = if selected && focused {
                    Line::styled(format!("{marker}{badge}{rest}"), self.theme.selected())
                } else {
                    let row_style = if selected {
                        self.theme.ink()
                    } else {
                        ratatui::style::Style::default()
                    };
                    Line::from(vec![
                        Span::styled(marker, row_style),
                        Span::styled(badge, badge_style),
                        Span::styled(rest, row_style),
                    ])
                };
                lines.push(line);
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn render_timeline_pane(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(account) = self.state.selected_account() else {
            return;
        };
        let (scope_label, summary_usage, summary_ctx, avg_ttft, cost_usd) = match self.state.focus {
            TelemetryFocus::Sessions => {
                if let Some(session) = self.state.selected_session_summary() {
                    (
                        format!("SESSION {}", truncate(&session.session_id, 18)),
                        session.usage,
                        session.latest_context,
                        session.avg_ttft_ms,
                        session.reported_cost_usd,
                    )
                } else {
                    (
                        format!("ACCOUNT {}", account.account_id),
                        account.usage,
                        account.latest_context,
                        account.avg_ttft_ms,
                        account.reported_cost_usd,
                    )
                }
            }
            TelemetryFocus::Accounts => (
                format!("ACCOUNT {}", account.account_id),
                account.usage,
                account.latest_context,
                account.avg_ttft_ms,
                account.reported_cost_usd,
            ),
        };

        let timelines = self.state.active_timelines();
        let brt_span = self.brt_header_span(account);
        let two_row_header = brt_span.is_some() && area.width < SINGLE_ROW_TIMELINE_HEADER_WIDTH;
        let header_rows = if two_row_header { 2 } else { 1 };
        let [header_area, charts_area, breakdown_area] = Layout::vertical([
            Constraint::Length(header_rows),
            Constraint::Min(6),
            Constraint::Length(2),
        ])
        .areas(area);

        let compactions: usize = timelines
            .iter()
            .flat_map(|seg| seg.iter())
            .filter(|p| p.compacted)
            .count();
        let eq_cost = summary_usage.equivalent_cost_units();
        let mut header_spans = vec![
            Span::styled(format!("[{scope_label}]  "), self.theme.accent()),
            Span::raw(format!(
                "hit {}  ctx {}  compacts {compactions}  wt {}",
                format_hit(&summary_usage),
                format_context(summary_ctx),
                compact_tokens(eq_cost as u64),
            )),
        ];
        let header_lines = if two_row_header {
            let mut lines = vec![Line::from(header_spans)];
            if let Some(span) = brt_span {
                lines.push(Line::from(vec![span]));
            }
            lines
        } else {
            if let Some(span) = brt_span {
                header_spans.push(span);
            }
            vec![Line::from(header_spans)]
        };
        frame.render_widget(Paragraph::new(header_lines), header_area);

        if timelines.is_empty() {
            let empty_lines = vec![
                Line::raw(""),
                Line::styled(
                    format!(
                        "No local turn logs indexed for {} ({}) yet.",
                        account.account_id, account.provider
                    ),
                    self.theme.ink(),
                ),
                Line::styled(
                    "Claude, Codex, and agy sessions appear automatically after recorded turns.",
                    self.theme.muted(),
                ),
            ];
            frame.render_widget(
                Paragraph::new(empty_lines).wrap(Wrap { trim: true }),
                charts_area,
            );
        } else {
            self.render_timeline_charts(frame, charts_area, &timelines);
        }

        self.render_timeline_breakdown(frame, breakdown_area, &summary_usage, avg_ttft, cost_usd);
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn brt_header_span(&self, account: &AccountTelemetrySummary) -> Option<Span<'static>> {
        let mode = self
            .state
            .autocompact
            .mode_for(account.provider, &account.account_id);
        if !mode.collects_telemetry() {
            return None;
        }
        let session = match self.state.focus {
            TelemetryFocus::Sessions => self.state.selected_session_summary(),
            TelemetryFocus::Accounts => account.recent_sessions.first(),
        }?;
        let profile = self
            .state
            .autocompact
            .resolve_model_profile(account.provider, session.model.as_deref());
        let decision = session.evaluate_brt_with_profile(Utc::now(), &profile)?;
        match decision {
            CompactionDecision::Compact {
                expected_delta_units,
                break_even_turns,
                cache_cold,
            } => {
                let save = decision.estimated_savings_usd(&profile).map_or_else(
                    || format!("+{}", compact_tokens(expected_delta_units.max(0.0) as u64)),
                    |usd| format!("+${usd:.2}"),
                );
                let tag = if cache_cold { "cold" } else { "warm" };
                Some(Span::styled(
                    format!(
                        "  ! compact now (est. {save}, payback {break_even_turns:.1}t, {tag} cache)"
                    ),
                    self.theme.warn(),
                ))
            }
            CompactionDecision::Defer {
                break_even_turns, ..
            } => {
                if self.state.autocompact.hide_defer_advice {
                    return None;
                }
                let be = break_even_turns.map_or_else(|| "-".to_owned(), |n| format!("{n:.1}"));
                Some(Span::styled(
                    format!("  keep going (payback {be}t)"),
                    self.theme.muted(),
                ))
            }
        }
    }

    fn render_timeline_charts(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        timelines: &[Vec<SessionTurnPoint>],
    ) {
        let [
            ctx_label_area,
            ctx_chart_area,
            hit_label_area,
            hit_chart_area,
        ] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Percentage(52),
            Constraint::Length(1),
            Constraint::Min(4),
        ])
        .areas(area);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Context size per turn  ", self.theme.ink()),
                Span::styled("━ context  ", self.theme.accent()),
                Span::styled("• compacted", self.theme.danger()),
            ])),
            ctx_label_area,
        );
        self.render_context_chart(frame, ctx_chart_area, timelines);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Cache hit % & cum. weighted cost %  ", self.theme.ink()),
                Span::styled("━ cache hit%  ", self.theme.leaf()),
                Span::styled("━ cum. cost%", self.theme.warn()),
            ])),
            hit_label_area,
        );
        self.render_hit_cost_chart(frame, hit_chart_area, timelines);
    }

    fn render_timeline_breakdown(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        summary_usage: &TokenUsage,
        avg_ttft: Option<u64>,
        cost_usd: Option<f64>,
    ) {
        let ttft_text = avg_ttft.map_or_else(|| "-".to_owned(), |ms| format!("{ms}ms"));
        let cost_text = cost_usd.map_or_else(
            || "  reported - (see v for est.)".to_owned(),
            |c| format!("  reported ${c:.3}"),
        );
        let breakdown = vec![
            Line::styled(
                format!(
                    "read {}  write {}  new {}  out {}",
                    compact_tokens(summary_usage.cache_read),
                    compact_tokens(summary_usage.cache_write_total()),
                    compact_tokens(summary_usage.uncached_input),
                    compact_tokens(summary_usage.output),
                ),
                self.theme.muted(),
            ),
            Line::styled(
                format!(
                    "TTL 5m {}  1h {}  other {}  ttft {ttft_text}{cost_text}",
                    compact_tokens(summary_usage.cache_write_5m),
                    compact_tokens(summary_usage.cache_write_1h),
                    compact_tokens(summary_usage.cache_write_unknown),
                ),
                self.theme.muted(),
            ),
        ];
        frame.render_widget(Paragraph::new(breakdown), area);
    }

    #[allow(clippy::cast_precision_loss)]
    fn render_context_chart(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        timelines: &[Vec<SessionTurnPoint>],
    ) {
        let mut segment_series: Vec<Vec<(f64, f64)>> = Vec::with_capacity(timelines.len());
        let mut compact_points = Vec::new();
        let mut max_k = 10.0_f64;
        let mut total_turns = 0u64;

        for seg in timelines {
            let mut pts = Vec::with_capacity(seg.len().max(2));
            for point in seg {
                let x = point.turn as f64;
                total_turns = total_turns.max(point.turn);
                let k = point
                    .context
                    .map_or_else(|| point.usage.total_input(), |c| c.context_tokens)
                    as f64
                    / KILO as f64;
                if k > max_k {
                    max_k = k;
                }
                pts.push((x, k));
                if point.compacted {
                    compact_points.push((x, k));
                }
            }
            if pts.len() == 1 && timelines.len() == 1 {
                pts.push((2.0, pts[0].1));
            }
            segment_series.push(pts);
        }

        let max_y = (max_k * 1.15).ceil().max(10.0);
        let max_x = (total_turns as f64).max(2.0);
        let mid_y = max_y / 2.0;

        let mut datasets: Vec<Dataset<'_>> = segment_series
            .iter()
            .map(|pts| {
                Dataset::default()
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(self.theme.accent())
                    .data(pts)
            })
            .collect();
        if !compact_points.is_empty() {
            datasets.push(
                Dataset::default()
                    .marker(Marker::Dot)
                    .graph_type(GraphType::Scatter)
                    .style(self.theme.danger())
                    .data(&compact_points),
            );
        }

        let chart = Chart::new(datasets)
            .legend_position(None)
            .x_axis(
                Axis::default()
                    .style(self.theme.line())
                    .bounds([1.0, max_x])
                    .labels([Span::raw("t=1"), Span::raw(format!("t={total_turns}"))]),
            )
            .y_axis(
                Axis::default()
                    .style(self.theme.line())
                    .bounds([0.0, max_y])
                    .labels([
                        Span::raw("0k"),
                        Span::raw(format!("{mid_y:.0}k")),
                        Span::raw(format!("{max_y:.0}k")),
                    ]),
            );
        frame.render_widget(chart, area);
    }

    #[allow(clippy::cast_precision_loss)]
    fn render_hit_cost_chart(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        timelines: &[Vec<SessionTurnPoint>],
    ) {
        let total_eq: f64 = timelines
            .iter()
            .flat_map(|seg| seg.iter())
            .map(|p| p.usage.equivalent_cost_units())
            .sum::<f64>()
            .max(1.0);
        let mut running_eq = 0.0;
        let mut total_turns = 0u64;
        let mut hit_series: Vec<Vec<(f64, f64)>> = Vec::with_capacity(timelines.len());
        let mut eq_points = Vec::new();

        for seg in timelines {
            let mut seg_hits = Vec::with_capacity(seg.len().max(2));
            for point in seg {
                let x = point.turn as f64;
                total_turns = total_turns.max(point.turn);
                let hit = point.usage.cache_hit_percent().unwrap_or(0.0);
                running_eq += point.usage.equivalent_cost_units();
                let eq_pct = (running_eq / total_eq) * PERCENT_MAX;
                seg_hits.push((x, hit));
                eq_points.push((x, eq_pct));
            }
            if seg_hits.len() == 1 && timelines.len() == 1 {
                seg_hits.push((2.0, seg_hits[0].1));
            }
            hit_series.push(seg_hits);
        }
        if eq_points.len() == 1 {
            eq_points.push((2.0, eq_points[0].1));
        }

        let max_x = (total_turns as f64).max(2.0);
        let mut datasets: Vec<Dataset<'_>> = hit_series
            .iter()
            .map(|pts| {
                Dataset::default()
                    .marker(Marker::Braille)
                    .graph_type(GraphType::Line)
                    .style(self.theme.leaf())
                    .data(pts)
            })
            .collect();
        datasets.push(
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(self.theme.warn())
                .data(&eq_points),
        );

        let chart = Chart::new(datasets)
            .legend_position(None)
            .x_axis(
                Axis::default()
                    .style(self.theme.line())
                    .bounds([1.0, max_x])
                    .labels([Span::raw("t=1"), Span::raw(format!("t={total_turns}"))]),
            )
            .y_axis(
                Axis::default()
                    .style(self.theme.line())
                    .bounds([0.0, PERCENT_MAX])
                    .labels([Span::raw("0%"), Span::raw("50%"), Span::raw("100%")]),
            );
        frame.render_widget(chart, area);
    }
}

fn format_session_row(
    session: &toly_core::SessionTelemetrySummary,
    id_w: usize,
    model_w: usize,
    show_write_out: bool,
    rest_width: usize,
) -> String {
    let id_short = truncate(&session.session_id, id_w);
    let model = truncate(session.model.as_deref().unwrap_or("-"), model_w);
    let cmp = session.compaction_count();
    let cmp_badge = if cmp > 0 {
        format!(" c{cmp}")
    } else {
        String::new()
    };
    let ctx_short = session
        .latest_context
        .map_or_else(|| "-".to_owned(), |c| compact_tokens(c.context_tokens));
    let mut row = if show_write_out {
        format!(
            "{id_short:<id_w$} {model:<model_w$} {:>4} {:>4} {:>6} {:>6} {:>6} {:>6}{cmp_badge}",
            session.turns,
            format_hit(&session.usage),
            compact_tokens(session.usage.cache_read),
            compact_tokens(session.usage.cache_write_total()),
            compact_tokens(session.usage.output),
            ctx_short,
        )
    } else {
        format!(
            "{id_short:<id_w$} {model:<model_w$} {:>4} {:>4} {:>6} {:>6}{cmp_badge}",
            session.turns,
            format_hit(&session.usage),
            compact_tokens(session.usage.cache_read),
            ctx_short,
        )
    };
    let cols = row.chars().count();
    if cols < rest_width {
        row.push_str(&" ".repeat(rest_width - cols));
    }
    row
}

pub(super) fn truncate(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}
