//! Rendering captured grouped telemetry metrics, savings summaries, and charts.

use super::TelemetryState;
use super::view::{compact_tokens, format_hit, truncate};
use crate::tui::theme::Theme;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, Borders, Chart, Dataset, GraphType, Padding, Paragraph};
use toly_store::{TelemetryAggregateReport, TelemetryGroupBy, TelemetryGroupStats};

/// Minimum terminal width to draw grouped table and charts side-by-side.
const ANALYTICS_SPLIT_WIDTH: u16 = 88;
/// Minimum content width to render expanded captured summary wording on single lines.
const WIDE_SUMMARY_WIDTH: u16 = 96;
/// Number of blocks in the proportional savings comparison bar.
const BAR_SLOTS: usize = 12;

/// Renders the `Captured` grouped analytics view inside the telemetry panel inner area.
pub(super) fn render_captured_body(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TelemetryState,
    theme: &Theme,
) {
    let report = state.grouped_report();
    let [summary_area, _, main_area] = Layout::vertical([
        Constraint::Length(3),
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
    let wide = area.width >= WIDE_SUMMARY_WIDTH;
    let lines = if wide {
        vec![
            Line::from(vec![
                Span::styled("CAPTURED ", theme.accent()),
                Span::raw(format!(
                    "sessions {}  turns {}  cache hit {}  compacts {} (auto {} / advised {})",
                    tot.sessions,
                    tot.turns,
                    format_hit(&tot.usage),
                    tot.compactions,
                    tot.brt_triggered_count,
                    tot.brt_advised_count,
                )),
            ]),
            Line::from(vec![
                Span::styled("SAVED    ", theme.leaf()),
                Span::raw(format!(
                    "est. {} ({} wt)  cache {} ({})  compacts {} ({})",
                    format_signed_usd(tot.total_saved_usd()),
                    compact_units(tot.total_saved_eq_tokens()),
                    format_signed_usd(tot.cache_saved_usd),
                    compact_units(tot.cache_saved_eq_tokens),
                    format_signed_usd(tot.brt_triggered_saved_usd),
                    compact_units(tot.brt_triggered_saved_eq_tokens),
                )),
            ]),
            Line::styled(
                format!(
                    "SPEND    total ${:.2} (reported ${:.2} from CLI + est. ${:.2} from tokens)  advised +${:.2}",
                    tot.effective_cost_usd(),
                    tot.reported_cost_usd,
                    tot.estimated_cost_usd,
                    tot.brt_advised_saved_usd.max(0.0),
                ),
                theme.muted(),
            ),
        ]
    } else {
        vec![
            Line::from(vec![
                Span::styled("CAPTURED ", theme.accent()),
                Span::raw(format!(
                    "ses {}  turns {}  hit {}  compacts {} (auto {} / adv {})",
                    tot.sessions,
                    tot.turns,
                    format_hit(&tot.usage),
                    tot.compactions,
                    tot.brt_triggered_count,
                    tot.brt_advised_count,
                )),
            ]),
            Line::from(vec![
                Span::styled("SAVED    ", theme.leaf()),
                Span::raw(format!(
                    "est. {} ({} wt)  cache {}  cmp {}",
                    format_signed_usd(tot.total_saved_usd()),
                    compact_units(tot.total_saved_eq_tokens()),
                    format_signed_usd(tot.cache_saved_usd),
                    format_signed_usd(tot.brt_triggered_saved_usd),
                )),
            ]),
            Line::styled(
                format!(
                    "SPEND    ${:.2} (reported ${:.2} + est. ${:.2})  adv +${:.2}",
                    tot.effective_cost_usd(),
                    tot.reported_cost_usd,
                    tot.estimated_cost_usd,
                    tot.brt_advised_saved_usd.max(0.0),
                ),
                theme.muted(),
            ),
        ]
    };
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
    let show_cost = width >= 66;
    let fixed = if show_cost { 42 } else { 34 };
    let key_w = width.saturating_sub(fixed).clamp(12, 26);
    let header = if show_cost {
        format!(
            "  {:<key_w$} {:>3} {:>5} {:>4} {:>7} {:>7} {:>7}",
            "Group", "Ses", "Turn", "Hit%", "EstWt", "Est$", "Spend$"
        )
    } else {
        format!(
            "  {:<key_w$} {:>3} {:>5} {:>4} {:>7} {:>7}",
            "Group", "Ses", "Turn", "Hit%", "EstWt", "Est$"
        )
    };
    let mut lines = vec![Line::styled(header, theme.heading())];
    if report.groups.is_empty() {
        lines.push(Line::styled(
            "  No captured history in telemetry.json yet.",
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
            let save_ctx = compact_units(row.total_saved_eq_tokens());
            let save_usd = format_signed_usd(row.total_saved_usd());
            let spend_cell = if row.reported_cost_usd == 0.0 && row.estimated_cost_usd > 0.0 {
                format!("~${:.2}", row.effective_cost_usd())
            } else {
                format!("${:.2}", row.effective_cost_usd())
            };
            let mut text = if show_cost {
                format!(
                    "{marker}{:<key_w$} {:>3} {:>5} {:>4} {:>7} {:>7} {:>7}",
                    truncate(&row.key, key_w),
                    row.sessions,
                    row.turns,
                    format_hit(&row.usage),
                    save_ctx,
                    save_usd,
                    spend_cell,
                )
            } else {
                format!(
                    "{marker}{:<key_w$} {:>3} {:>5} {:>4} {:>7} {:>7}",
                    truncate(&row.key, key_w),
                    row.sessions,
                    row.turns,
                    format_hit(&row.usage),
                    save_ctx,
                    save_usd,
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
    let [
        bars_label_area,
        bars_area,
        trend_label_area,
        trend_chart_area,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Percentage(46),
        Constraint::Length(1),
        Constraint::Min(4),
    ])
    .areas(area);

    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("Est. savings & spend  ", theme.ink()),
            Span::styled("█ est. saved$  ", theme.leaf()),
            Span::styled("spend$ (+est. saved wt)", theme.muted()),
        ])),
        bars_label_area,
    );
    render_savings_bars(frame, bars_area, state, report, theme);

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
            Span::styled(format!("Daily trend [{trend_scope}]  "), theme.ink()),
            Span::styled("━ est. saved$  ", theme.leaf()),
            Span::styled("━ spend$", theme.warn()),
        ])),
        trend_label_area,
    );
    render_daily_trend_chart(frame, trend_chart_area, &series, theme);
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
fn render_savings_bars(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &TelemetryState,
    report: &TelemetryAggregateReport,
    theme: &Theme,
) {
    if report.groups.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("No grouped data to plot yet.", theme.muted())),
            area,
        );
        return;
    }
    let max_usd = report
        .groups
        .iter()
        .map(|row| row.total_saved_usd().max(row.effective_cost_usd()))
        .fold(0.01_f64, f64::max);
    let max_rows = usize::from(area.height).max(1);
    let selected = state
        .selected_group
        .min(report.groups.len().saturating_sub(1));
    let start = selected.saturating_sub(max_rows.saturating_sub(1));
    let lines: Vec<Line<'static>> = report
        .groups
        .iter()
        .enumerate()
        .skip(start)
        .take(max_rows)
        .map(|(idx, row)| {
            let ratio = (row.total_saved_usd() / max_usd).clamp(0.0, 1.0);
            let filled = ((ratio * BAR_SLOTS as f64).round() as usize).min(BAR_SLOTS);
            let empty = BAR_SLOTS.saturating_sub(filled);
            let label = truncate(&row.key, 14);
            let bar_style = if idx == selected {
                theme.accent()
            } else {
                theme.leaf()
            };
            Line::from(vec![
                Span::styled(format!("{label:<14} "), theme.ink()),
                Span::styled("█".repeat(filled), bar_style),
                Span::styled("░".repeat(empty), theme.muted()),
                Span::raw(format!(
                    " {} / ${:.2} ({})",
                    format_signed_usd(row.total_saved_usd()),
                    row.effective_cost_usd(),
                    compact_units(row.total_saved_eq_tokens()),
                )),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

#[allow(clippy::cast_precision_loss)]
fn render_daily_trend_chart(
    frame: &mut Frame<'_>,
    area: Rect,
    series: &TelemetryAggregateReport,
    theme: &Theme,
) {
    if series.groups.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled("No dated points yet.", theme.muted())),
            area,
        );
        return;
    }
    let mut saved_pts = Vec::with_capacity(series.groups.len().max(2));
    let mut cost_pts = Vec::with_capacity(series.groups.len().max(2));
    let mut max_y = 0.10_f64;

    for (idx, row) in series.groups.iter().enumerate() {
        let x = idx as f64;
        let saved = row.total_saved_usd().max(0.0);
        let cost = row.effective_cost_usd();
        max_y = max_y.max(saved).max(cost);
        saved_pts.push((x, saved));
        cost_pts.push((x, cost));
    }
    let single = series.groups.len() == 1;
    if single {
        saved_pts.push((1.0, saved_pts[0].1));
        cost_pts.push((1.0, cost_pts[0].1));
    }

    let bound_y = (max_y * 1.15).max(0.10);
    let max_x = ((series.groups.len().saturating_sub(1)) as f64).max(1.0);
    let first_label = series
        .groups
        .first()
        .map_or_else(String::new, |r| r.key.clone());
    let last_label = series
        .groups
        .last()
        .map_or_else(String::new, |r| r.key.clone());

    let datasets = vec![
        Dataset::default()
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(theme.leaf())
            .data(&saved_pts),
        Dataset::default()
            .marker(Marker::Braille)
            .graph_type(GraphType::Line)
            .style(theme.warn())
            .data(&cost_pts),
    ];

    let chart = Chart::new(datasets)
        .legend_position(None)
        .x_axis(
            Axis::default()
                .style(theme.line())
                .bounds([0.0, max_x])
                .labels([Span::raw(first_label), Span::raw(last_label)]),
        )
        .y_axis(
            Axis::default()
                .style(theme.line())
                .bounds([0.0, bound_y])
                .labels([
                    Span::raw("$0"),
                    Span::raw(format!("${:.2}", bound_y / 2.0)),
                    Span::raw(format!("${bound_y:.2}")),
                ]),
        );
    frame.render_widget(chart, area);
}
