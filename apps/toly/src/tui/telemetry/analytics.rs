//! Rendering captured grouped telemetry metrics, savings summaries, and charts.

use super::TelemetryState;
use super::view::{compact_tokens, format_hit, truncate};
use crate::tui::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Padding, Paragraph};
use toly_store::{TelemetryAggregateReport, TelemetryGroupBy, TelemetryGroupStats};

/// Minimum terminal width to draw grouped table and charts side-by-side.
const ANALYTICS_SPLIT_WIDTH: u16 = 88;
/// Left gutter width for Y-axis labels in the daily activity chart.
const Y_AXIS_WIDTH: u16 = 7;

/// Renders the `Captured` grouped analytics view inside the telemetry panel inner area.
pub(super) fn render_captured_body(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TelemetryState,
    theme: &Theme,
) {
    let report = state.grouped_report();
    let [summary_area, _, main_area] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(1),
        Constraint::Min(8),
    ])
    .areas(area);

    render_captured_totals(frame, summary_area, &report, theme);

    if main_area.width >= ANALYTICS_SPLIT_WIDTH {
        let [left_area, _, right_area] = Layout::horizontal([
            Constraint::Percentage(48),
            Constraint::Length(1),
            Constraint::Min(30),
        ])
        .areas(main_area);
        render_group_pane(frame, left_area, state, &report, theme);
        let divider = Block::default()
            .borders(Borders::LEFT)
            .border_style(theme.line())
            .padding(Padding::left(1));
        let chart_inner = divider.inner(right_area);
        frame.render_widget(divider, right_area);
        render_charts_pane(frame, chart_inner, state, &report, theme);
    } else {
        let [top_area, bottom_area] =
            Layout::vertical([Constraint::Percentage(45), Constraint::Min(7)]).areas(main_area);
        render_group_pane(frame, top_area, state, &report, theme);
        render_charts_pane(frame, bottom_area, state, &report, theme);
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn compact_units(units: f64) -> String {
    let prefix = if units < 0.0 { "-" } else { "+" };
    format!("{prefix}{}", compact_tokens(units.abs().round() as u64))
}

fn format_signed_usd(usd: f64) -> String {
    if usd < 0.0 {
        format!("-${:.2}", usd.abs())
    } else {
        format!("+${usd:.2}")
    }
}

fn render_captured_totals(
    frame: &mut Frame<'_>,
    area: Rect,
    report: &TelemetryAggregateReport,
    theme: &Theme,
) {
    let tot = &report.totals;
    let total_tokens = tot.usage.cache_read
        + tot.usage.cache_write_total()
        + tot.usage.uncached_input
        + tot.usage.output;
    let lines = vec![
        Line::from(vec![
            Span::styled("CAPTURED ", theme.accent()),
            Span::raw(format!(
                "sessions {}  turns {}  cache hit {}  compacts {}",
                tot.sessions,
                tot.turns,
                format_hit(&tot.usage),
                tot.compactions,
            )),
        ]),
        Line::from(vec![
            Span::styled("SPEND    ", theme.leaf()),
            Span::raw(format!(
                "${:.2}  tokens {} (read {}, new {}, out {})  est. saved {}",
                tot.effective_cost_usd(),
                compact_tokens(total_tokens),
                compact_tokens(tot.usage.cache_read),
                compact_tokens(tot.usage.uncached_input),
                compact_tokens(tot.usage.output),
                format_signed_usd(tot.total_saved_usd()),
            )),
        ]),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_group_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TelemetryState,
    report: &TelemetryAggregateReport,
    theme: &Theme,
) {
    let show_detail = area.height >= 8;
    let [tabs_area, table_area, detail_area] = if show_detail {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(3),
        ])
        .areas(area)
    } else {
        Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(2),
            Constraint::Length(0),
        ])
        .areas(area)
    };

    let tab_spans: Vec<Span<'static>> = TelemetryGroupBy::ALL
        .into_iter()
        .flat_map(|dim| {
            let span = if dim == state.group_by {
                Span::styled(format!("[{dim}]"), theme.heading())
            } else {
                Span::styled(format!(" {dim} "), theme.muted())
            };
            [span, Span::raw(" ")]
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(tab_spans)), tabs_area);

    render_group_table(frame, table_area, state, report, theme);

    if show_detail && let Some(row) = report.groups.get(state.selected_group) {
        render_selected_detail(frame, detail_area, row, theme);
    }
}

fn render_group_table(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TelemetryState,
    report: &TelemetryAggregateReport,
    theme: &Theme,
) {
    let width = usize::from(area.width);
    let show_cost = width >= 58;
    let fixed = if show_cost { 34 } else { 26 };
    let key_w = width.saturating_sub(fixed).clamp(12, 26);
    let header = if show_cost {
        format!(
            "  {:<key_w$} {:>3} {:>5} {:>4} {:>7} {:>7}",
            "Group", "Ses", "Turn", "Hit%", "Tokens", "Spend$"
        )
    } else {
        format!(
            "  {:<key_w$} {:>3} {:>5} {:>4} {:>7}",
            "Group", "Ses", "Turn", "Hit%", "Tokens"
        )
    };
    let mut lines = vec![Line::styled(header, theme.heading())];
    if report.groups.is_empty() {
        lines.push(Line::styled(
            "  No captured sessions yet — run a CLI session through toly.",
            theme.muted(),
        ));
    } else {
        let max_rows = usize::from(area.height).saturating_sub(1).max(1);
        let selected_idx = state
            .selected_group
            .min(report.groups.len().saturating_sub(1));
        let start = selected_idx.saturating_sub(max_rows.saturating_sub(1));
        for (idx, row) in report.groups.iter().enumerate().skip(start).take(max_rows) {
            let selected = idx == selected_idx;
            let marker = if selected { "> " } else { "  " };
            let total_tokens = row.usage.cache_read
                + row.usage.cache_write_total()
                + row.usage.uncached_input
                + row.usage.output;
            let tok_cell = compact_tokens(total_tokens);
            let spend_cell = if row.reported_cost_usd == 0.0 && row.estimated_cost_usd > 0.0 {
                format!("~${:.2}", row.effective_cost_usd())
            } else {
                format!("${:.2}", row.effective_cost_usd())
            };
            let mut text = if show_cost {
                format!(
                    "{marker}{:<key_w$} {:>3} {:>5} {:>4} {:>7} {:>7}",
                    truncate(&row.key, key_w),
                    row.sessions,
                    row.turns,
                    format_hit(&row.usage),
                    tok_cell,
                    spend_cell,
                )
            } else {
                format!(
                    "{marker}{:<key_w$} {:>3} {:>5} {:>4} {:>7}",
                    truncate(&row.key, key_w),
                    row.sessions,
                    row.turns,
                    format_hit(&row.usage),
                    tok_cell,
                )
            };
            if text.len() < width {
                text.push_str(&" ".repeat(width - text.len()));
            }
            let line = Line::raw(text);
            lines.push(if selected {
                line.style(theme.selected())
            } else {
                line
            });
        }
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_selected_detail(
    frame: &mut Frame<'_>,
    area: Rect,
    row: &TelemetryGroupStats,
    theme: &Theme,
) {
    let lines = vec![
        Line::from(vec![
            Span::styled(format!("[{}] ", truncate(&row.key, 18)), theme.accent()),
            Span::raw(format!(
                "read {}  write {}  new {}  out {}  peak ctx {}",
                compact_tokens(row.usage.cache_read),
                compact_tokens(row.usage.cache_write_total()),
                compact_tokens(row.usage.uncached_input),
                compact_tokens(row.usage.output),
                compact_tokens(row.peak_context_tokens),
            )),
        ]),
        Line::styled(
            format!(
                "est. saved: cache {} wt ({})  compacts {} wt ({})  advised +${:.2}",
                compact_units(row.cache_saved_eq_tokens),
                format_signed_usd(row.cache_saved_usd),
                compact_units(row.brt_triggered_saved_eq_tokens),
                format_signed_usd(row.brt_triggered_saved_usd),
                row.brt_advised_saved_usd.max(0.0),
            ),
            theme.muted(),
        ),
        Line::styled(
            format!(
                "spend ${:.2} (reported ${:.2}, est. ${:.2})  compacts {} (auto {} / adv {} / kept {})",
                row.effective_cost_usd(),
                row.reported_cost_usd,
                row.estimated_cost_usd,
                row.compactions,
                row.brt_triggered_count,
                row.brt_advised_count,
                row.brt_defer_count,
            ),
            theme.muted(),
        ),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_charts_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TelemetryState,
    report: &TelemetryAggregateReport,
    theme: &Theme,
) {
    let [trend_label_area, trend_chart_area] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(4)]).areas(area);

    let series = state.selected_group_series(report);
    let trend_scope = if state.group_by.is_chronological() {
        format!("all ({})", state.group_by)
    } else {
        report
            .groups
            .get(state.selected_group)
            .map_or_else(|| "-".to_owned(), |row| truncate(&row.key, 18))
    };
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!("Daily spend [{trend_scope}]  "), theme.ink()),
            Span::styled("█ spend$  ", theme.accent()),
            Span::styled("█ est. saved$", theme.leaf()),
        ])),
        trend_label_area,
    );
    render_daily_spend_bars(frame, trend_chart_area, &series, theme);
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_lines
)]
fn render_daily_spend_bars(
    frame: &mut Frame<'_>,
    area: Rect,
    series: &TelemetryAggregateReport,
    theme: &Theme,
) {
    if series.groups.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "No daily activity recorded yet.",
                theme.muted(),
            )),
            area,
        );
        return;
    }
    if area.height < 3 || area.width <= Y_AXIS_WIDTH + 4 {
        return;
    }
    let plot_h = area.height.saturating_sub(1);
    let plot_w = area.width.saturating_sub(Y_AXIS_WIDTH);
    let plot = Rect::new(area.x + Y_AXIS_WIDTH, area.y, plot_w, plot_h);
    let max_y = series
        .groups
        .iter()
        .map(|row| row.effective_cost_usd().max(row.total_saved_usd()))
        .fold(0.10_f64, f64::max)
        * 1.1;

    let buf = frame.buffer_mut();
    buf.set_stringn(
        area.x,
        plot.y,
        format!("${max_y:.2}"),
        usize::from(Y_AXIS_WIDTH),
        theme.muted(),
    );
    buf.set_stringn(
        area.x,
        plot.y + plot.height / 2,
        format!("${:.2}", max_y / 2.0),
        usize::from(Y_AXIS_WIDTH),
        theme.muted(),
    );
    buf.set_stringn(
        area.x,
        plot.y + plot.height.saturating_sub(1),
        "$0",
        usize::from(Y_AXIS_WIDTH),
        theme.muted(),
    );

    let rows = usize::from(plot.height);
    let n = series.groups.len();
    let slot_w = (usize::from(plot.width) / n.max(1)).max(1);
    for (idx, row) in series.groups.iter().enumerate() {
        let base_x = plot.x + u16::try_from(idx * slot_w).unwrap_or(u16::MAX);
        if base_x >= plot.x + plot.width {
            break;
        }
        let spend = row.effective_cost_usd();
        let saved = row.total_saved_usd().max(0.0);
        let draw_bar = |buf: &mut ratatui::buffer::Buffer, x: u16, val: f64, style| {
            if x >= plot.x + plot.width || val <= 0.0 {
                return;
            }
            let half_cells = ((val / max_y) * (rows as f64 * 2.0)).round() as usize;
            let full = half_cells / 2;
            let rem = half_cells % 2;
            for r in 0..full.min(rows) {
                let y = plot.y + plot.height - 1 - r as u16;
                buf.set_stringn(x, y, "█", 1, style);
            }
            if rem == 1 && full < rows {
                let y = plot.y + plot.height - 1 - full as u16;
                buf.set_stringn(x, y, "▄", 1, style);
            }
        };
        draw_bar(buf, base_x, spend, theme.accent());
        if slot_w >= 3 {
            draw_bar(buf, base_x + 1, saved, theme.leaf());
        }
    }
    let first_label = series
        .groups
        .first()
        .map_or_else(String::new, |r| r.key.clone());
    let last_label = series
        .groups
        .last()
        .map_or_else(String::new, |r| r.key.clone());
    let x_y = area.y + plot_h;
    buf.set_stringn(
        plot.x,
        x_y,
        &first_label,
        usize::from(plot.width),
        theme.muted(),
    );
    if last_label != first_label && plot.width > u16::try_from(last_label.len()).unwrap_or(u16::MAX)
    {
        let end_x = plot.x
            + plot
                .width
                .saturating_sub(u16::try_from(last_label.len()).unwrap_or(0));
        buf.set_stringn(
            end_x,
            x_y,
            &last_label,
            usize::from(plot.width),
            theme.muted(),
        );
    }
}
