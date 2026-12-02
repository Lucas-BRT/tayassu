//! Unified status line formatting across ANSI hooks, Codex MCP, `OpenCode` and TUI preview.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use std::fmt::Write as _;
use toly_core::{
    AccountConfig, AccountId, CompactionDecision, MAX_REMAINING_PERCENT, ModelBucket,
    ModelTelemetryProfile, ProviderKind, QuotaWindow, SessionTelemetrySummary,
};
use toly_mascot::{Coat, ColorMode, Pigment, Rgb};
use toly_store::{
    AppConfig, StatuslineColor, StatuslineDirection, StatuslineSettings, StatuslineStyle,
    StatuslineTelemetryDetail,
};

/// Quota percentage at or below which a window is highlighted as critical.
pub(crate) const QUOTA_CRITICAL_PERCENT: u8 = 10;
/// Quota percentage below which a window is highlighted as low.
pub(crate) const QUOTA_LOW_PERCENT: u8 = 25;
/// Number of cells in ASCII and block progress bars.
const BAR_CELLS: usize = 5;

/// Semantic severity of a quota window, always derived from remaining percentage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Severity {
    Healthy,
    Low,
    Critical,
}

impl Severity {
    const fn from_remaining(remaining: u8) -> Self {
        if remaining <= QUOTA_CRITICAL_PERCENT {
            Self::Critical
        } else if remaining < QUOTA_LOW_PERCENT {
            Self::Low
        } else {
            Self::Healthy
        }
    }
}

/// Semantic color token resolved by each renderer (`ANSI`, Codex `UiTree`, `OpenCode`, TUI).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SegmentTone {
    Coat(Rgb),
    Accent,
    Healthy,
    Low,
    Critical,
    Muted,
    Plain,
}

/// A styled piece of text in the status line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StyledSegment {
    pub(crate) text: String,
    pub(crate) tone: SegmentTone,
}

impl StyledSegment {
    fn new(text: impl Into<String>, tone: SegmentTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

/// Pre-rendered status line model shared across all providers and the TUI preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatusLineModel {
    pub(crate) segments: Vec<StyledSegment>,
    pub(crate) compact_segments: Vec<StyledSegment>,
    pub(crate) sidebar_lines: Vec<Vec<StyledSegment>>,
}

/// Returns the carapace shell color of `account_id` in `config` (matching the TUI herd).
#[must_use]
pub(crate) fn account_coat_rgb(
    config: &AppConfig,
    account_id: &AccountId,
    provider: ProviderKind,
) -> Rgb {
    let mut enabled: Vec<&AccountConfig> = config
        .accounts
        .iter()
        .filter(|account| account.enabled)
        .collect();
    enabled.sort_by_key(|account| account.connected_at);
    let providers: Vec<ProviderKind> = enabled.iter().map(|account| account.provider).collect();
    let coat = enabled
        .iter()
        .zip(Coat::for_connected(&providers))
        .enumerate()
        .find(|(_, (account, _))| &account.id == account_id)
        .map_or_else(
            || Coat::companion(provider, 0),
            |(position, (account, by_position))| match account.shade {
                Some(shade) if position > 0 => {
                    Coat::companion(account.provider, usize::from(shade.index()))
                }
                _ => by_position,
            },
        );
    coat.color_of(Pigment::Shell)
}

impl StatusLineModel {
    /// Builds the full, compact, and vertical sidebar representations for `account`.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn build(
        account: &AccountId,
        coat: Rgb,
        windows: &[QuotaWindow],
        settings: StatuslineSettings,
        now: DateTime<Utc>,
    ) -> Self {
        Self::build_with_telemetry(account, coat, windows, None, settings, now)
    }

    /// Builds the full, compact, and vertical sidebar representations including optional
    /// live session telemetry (cache hit ratio and context occupancy).
    #[cfg(test)]
    #[must_use]
    pub(crate) fn build_with_telemetry(
        account: &AccountId,
        coat: Rgb,
        windows: &[QuotaWindow],
        telemetry: Option<&SessionTelemetrySummary>,
        settings: StatuslineSettings,
        now: DateTime<Utc>,
    ) -> Self {
        Self::build_with_profile(
            account,
            coat,
            windows,
            telemetry,
            &ModelTelemetryProfile::default(),
            settings,
            now,
        )
    }

    /// Builds the status line using the resolved per-provider/per-model [`ModelTelemetryProfile`].
    #[must_use]
    pub(crate) fn build_with_profile(
        account: &AccountId,
        coat: Rgb,
        windows: &[QuotaWindow],
        telemetry: Option<&SessionTelemetrySummary>,
        profile: &ModelTelemetryProfile,
        settings: StatuslineSettings,
        now: DateTime<Utc>,
    ) -> Self {
        let account_tone = account_tone(settings.color, coat);
        let sep_tone = separator_tone(settings.color);

        let mut segments = vec![StyledSegment::new(account.as_str(), account_tone)];
        let mut sidebar_lines = vec![vec![StyledSegment::new(account.as_str(), account_tone)]];

        let mut lowest: Option<(u8, String, Severity)> = None;
        for window in windows {
            let Some(left) = window.remaining else {
                continue;
            };
            let remaining = left.value();
            let severity = Severity::from_remaining(remaining);
            let tone = window_tone(settings.color, coat, severity);
            let label = format_window_text(window, remaining, settings, now);

            segments.push(StyledSegment::new("|", sep_tone));
            segments.push(StyledSegment::new(label.clone(), tone));
            sidebar_lines.push(vec![StyledSegment::new(label, tone)]);

            let should_replace = lowest.as_ref().is_none_or(|(best, _, _)| remaining < *best);
            if should_replace {
                let short = format_compact_chip(window, remaining, settings.direction);
                lowest = Some((remaining, short, severity));
            }
        }

        let mut compact_segments = vec![StyledSegment::new(account.as_str(), account_tone)];
        if let Some((_, short, severity)) = lowest {
            compact_segments.push(StyledSegment::new("·", sep_tone));
            compact_segments.push(StyledSegment::new(
                short,
                window_tone(settings.color, coat, severity),
            ));
        }

        let effective_metrics = settings.effective_telemetry_metrics();

        if effective_metrics.any_session_metric_enabled()
            && let Some(session) = telemetry
            && session.turns > 0
        {
            let telemetry_segs =
                Self::telemetry_segments(session, profile, settings, effective_metrics, coat);
            if !telemetry_segs.is_empty() {
                if let Some(first) = telemetry_segs.first() {
                    compact_segments.push(StyledSegment::new("·", sep_tone));
                    compact_segments.push(first.clone());
                }
                for seg in telemetry_segs {
                    segments.push(StyledSegment::new("|", sep_tone));
                    segments.push(seg.clone());
                    sidebar_lines.push(vec![seg]);
                }
            }
        }

        if effective_metrics.compact_warning.enabled
            && let Some(session) = telemetry
            && let Some(warn_seg) = Self::compact_warning_segment(
                session,
                profile,
                settings,
                effective_metrics.compact_warning.style,
                now,
            )
        {
            compact_segments.push(StyledSegment::new("·", sep_tone));
            compact_segments.push(StyledSegment::new("! cmp", warn_seg.tone));
            segments.push(StyledSegment::new("|", sep_tone));
            segments.push(warn_seg.clone());
            sidebar_lines.push(vec![warn_seg]);
        }

        Self {
            segments,
            compact_segments,
            sidebar_lines,
        }
    }

    /// Emits a manual-compaction warning chip when BRT recommends compacting this session.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn compact_warning_segment(
        session: &SessionTelemetrySummary,
        profile: &ModelTelemetryProfile,
        settings: StatuslineSettings,
        metric_style: toly_store::StatuslineTelemetryStyle,
        now: DateTime<Utc>,
    ) -> Option<StyledSegment> {
        let decision = session.evaluate_brt_with_profile(now, profile)?;
        let CompactionDecision::Compact {
            expected_delta_units,
            break_even_turns,
            cache_cold,
        } = decision
        else {
            return None;
        };
        let tone = if settings.color == StatuslineColor::None {
            SegmentTone::Plain
        } else {
            SegmentTone::Low
        };
        let style = metric_style.resolve(settings.telemetry_style.resolve(settings.style));
        let label = if style == StatuslineStyle::Compact {
            "! cmp".to_owned()
        } else {
            let save = decision.estimated_savings_usd(profile).map_or_else(
                || {
                    format!(
                        "+{}",
                        Self::compact_count(expected_delta_units.max(0.0) as u64)
                    )
                },
                |usd| format!("+${usd:.2}"),
            );
            let tag = if cache_cold { ", cold" } else { "" };
            format!("! compact ({save}, N*={break_even_turns:.1}{tag})")
        };
        Some(StyledSegment::new(label, tone))
    }

    /// Formats session telemetry segments according to each metric's toggle and style.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    fn telemetry_segments(
        session: &SessionTelemetrySummary,
        profile: &ModelTelemetryProfile,
        settings: StatuslineSettings,
        metrics: toly_store::ResolvedTelemetryMetrics,
        coat: Rgb,
    ) -> Vec<StyledSegment> {
        let base_style = settings.telemetry_style.resolve(settings.style);
        let detail_tone = separator_tone(settings.color);
        let mut out = Vec::new();

        if metrics.hit.enabled
            && let Some(hit) = session.usage.cache_hit_percent()
        {
            let pct = hit.round().clamp(0.0, 100.0) as u8;
            let severity = if pct >= 60 {
                Severity::Healthy
            } else if pct >= 25 {
                Severity::Low
            } else {
                Severity::Critical
            };
            let style = metrics.hit.style.resolve(base_style);
            let label = match style {
                StatuslineStyle::Percent | StatuslineStyle::Compact => format!("hit {pct}%"),
                StatuslineStyle::Ascii => {
                    let bar = render_bar(pct, '[', '#', '-', ']');
                    format!("hit {bar} {pct}%")
                }
                StatuslineStyle::Blocks => {
                    let bar = render_bar(pct, '\0', '█', '░', '\0');
                    format!("hit {bar} {pct}%")
                }
            };
            out.push(StyledSegment::new(
                label,
                window_tone(settings.color, coat, severity),
            ));
        }

        if metrics.ctx.enabled
            && let Some(ctx) = session.latest_context
        {
            out.push(Self::ctx_segment(
                ctx,
                profile,
                settings,
                metrics.ctx.style.resolve(base_style),
                coat,
            ));
        }

        if metrics.tokens.enabled {
            let style = metrics.tokens.style.resolve(base_style);
            let tokens = if style == StatuslineStyle::Compact {
                format!(
                    "{}/{}/{}/{}",
                    Self::compact_count(session.usage.cache_read),
                    Self::compact_count(session.usage.cache_write_total()),
                    Self::compact_count(session.usage.uncached_input),
                    Self::compact_count(session.usage.output),
                )
            } else {
                format!(
                    "r {} w {} n {} o {}",
                    Self::compact_count(session.usage.cache_read),
                    Self::compact_count(session.usage.cache_write_total()),
                    Self::compact_count(session.usage.uncached_input),
                    Self::compact_count(session.usage.output),
                )
            };
            out.push(StyledSegment::new(tokens, detail_tone));
        }

        let mut meta = Vec::new();
        if metrics.turns.enabled {
            meta.push(format!("t={}", session.turns));
            let compactions = session.compaction_count();
            if compactions > 0 {
                meta.push(format!("cmp={compactions}"));
            }
        }
        if metrics.ttft.enabled
            && let Some(ttft) = session.avg_ttft_ms
        {
            let style = metrics.ttft.style.resolve(base_style);
            if style == StatuslineStyle::Compact {
                meta.push(format!("{ttft}ms"));
            } else {
                meta.push(format!("ttft {ttft}ms"));
            }
        }
        if metrics.cost.enabled
            && let Some(cost) = session.reported_cost_usd
        {
            meta.push(format!("${cost:.3}"));
        }
        if !meta.is_empty() {
            out.push(StyledSegment::new(meta.join(" · "), detail_tone));
        }

        out
    }

    fn ctx_segment(
        mut ctx: toly_core::ContextOccupancy,
        profile: &ModelTelemetryProfile,
        settings: StatuslineSettings,
        style: StatuslineStyle,
        coat: Rgb,
    ) -> StyledSegment {
        if ctx.context_window.is_none() && profile.context_window > 0 {
            ctx.context_window = Some(profile.context_window);
        }
        let used = Self::compact_count(ctx.context_tokens);
        let pct_opt = ctx.percent();
        let severity = match pct_opt {
            Some(pct) if pct >= 85 => Severity::Critical,
            Some(pct) if pct >= 60 => Severity::Low,
            _ => Severity::Healthy,
        };
        let ctx_text = match (ctx.context_window, pct_opt) {
            (Some(win), Some(pct)) => {
                let win_str = Self::compact_count(win);
                let base = match settings.telemetry_detail {
                    StatuslineTelemetryDetail::Compact => format!("{used} ({pct}%)"),
                    StatuslineTelemetryDetail::Standard | StatuslineTelemetryDetail::Full => {
                        format!("{used}/{win_str} ({pct}%)")
                    }
                };
                match style {
                    StatuslineStyle::Percent | StatuslineStyle::Compact => format!("ctx {base}"),
                    StatuslineStyle::Ascii => {
                        let bar = render_bar(pct, '[', '#', '-', ']');
                        format!("ctx {bar} {base}")
                    }
                    StatuslineStyle::Blocks => {
                        let bar = render_bar(pct, '\0', '█', '░', '\0');
                        format!("ctx {bar} {base}")
                    }
                }
            }
            _ => format!("ctx {used}"),
        };
        StyledSegment::new(ctx_text, window_tone(settings.color, coat, severity))
    }

    #[allow(clippy::cast_precision_loss)]
    fn compact_count(value: u64) -> String {
        if value >= 1_000_000 {
            format!("{:.1}M", value as f64 / 1_000_000.0)
        } else if value >= 1_000 {
            format!("{:.0}k", value as f64 / 1_000.0)
        } else {
            value.to_string()
        }
    }

    /// Renders `self.segments` into a single ANSI-colored terminal line.
    #[must_use]
    pub(crate) fn render_ansi(&self, mode: ColorMode) -> String {
        let mut out = String::new();
        for (idx, seg) in self.segments.iter().enumerate() {
            if idx > 0 {
                out.push(' ');
            }
            push_ansi_segment(&mut out, seg, mode);
        }
        out
    }

    /// Renders `self.segments` as Codex `UiTree` `text` nodes (joined by `row` gap `1`).
    #[must_use]
    pub(crate) fn render_codex_nodes(&self) -> Vec<Value> {
        self.segments
            .iter()
            .map(|seg| match codex_color(seg.tone) {
                Some(color) => json!({
                    "type": "text",
                    "props": { "color": color },
                    "children": [seg.text]
                }),
                None => json!({
                    "type": "text",
                    "children": [seg.text]
                }),
            })
            .collect()
    }

    /// Renders full, compact, and sidebar views as JSON for the `OpenCode` TUI plugin.
    #[must_use]
    pub(crate) fn render_json_payload(&self) -> Value {
        let encode_row = |items: &[StyledSegment]| -> Vec<Value> {
            items
                .iter()
                .map(|seg| {
                    json!({
                        "text": seg.text,
                        "color": json_color(seg.tone),
                    })
                })
                .collect()
        };
        json!({
            "segments": encode_row(&self.segments),
            "compact_segments": encode_row(&self.compact_segments),
            "sidebar_lines": self.sidebar_lines.iter().map(|line| encode_row(line)).collect::<Vec<_>>(),
        })
    }
}

const fn account_tone(color: StatuslineColor, coat: Rgb) -> SegmentTone {
    match color {
        StatuslineColor::Mascot => SegmentTone::Coat(coat),
        StatuslineColor::Theme | StatuslineColor::Fixed => SegmentTone::Accent,
        StatuslineColor::None => SegmentTone::Plain,
    }
}

const fn window_tone(color: StatuslineColor, coat: Rgb, severity: Severity) -> SegmentTone {
    match color {
        StatuslineColor::None => SegmentTone::Plain,
        StatuslineColor::Mascot => match severity {
            Severity::Healthy => SegmentTone::Coat(coat),
            Severity::Low => SegmentTone::Low,
            Severity::Critical => SegmentTone::Critical,
        },
        StatuslineColor::Theme => match severity {
            Severity::Healthy => SegmentTone::Plain,
            Severity::Low => SegmentTone::Low,
            Severity::Critical => SegmentTone::Critical,
        },
        StatuslineColor::Fixed => match severity {
            Severity::Healthy => SegmentTone::Healthy,
            Severity::Low => SegmentTone::Low,
            Severity::Critical => SegmentTone::Critical,
        },
    }
}

const fn separator_tone(color: StatuslineColor) -> SegmentTone {
    match color {
        StatuslineColor::None => SegmentTone::Plain,
        _ => SegmentTone::Muted,
    }
}

fn format_window_text(
    window: &QuotaWindow,
    remaining: u8,
    settings: StatuslineSettings,
    now: DateTime<Utc>,
) -> String {
    let pct = displayed_percent(remaining, settings.direction);
    let period = window.period().map_or("quota", |period| period.label());
    let short_period = if settings.style == StatuslineStyle::Compact && period == "week" {
        "wk"
    } else {
        period
    };
    let group = if window.bucket == ModelBucket::default_bucket() {
        String::new()
    } else {
        format!("{} ", window.bucket)
    };
    let suffix = match settings.direction {
        StatuslineDirection::Remaining => "left",
        StatuslineDirection::Used => "used",
    };

    let mut text = match settings.style {
        StatuslineStyle::Percent => format!("{group}{short_period} {pct}% {suffix}"),
        StatuslineStyle::Compact => format!("{group}{short_period} {pct}%"),
        StatuslineStyle::Ascii => {
            let bar = render_bar(pct, '[', '#', '-', ']');
            format!("{group}{short_period} {bar} {pct}%")
        }
        StatuslineStyle::Blocks => {
            let bar = render_bar(pct, '\0', '█', '░', '\0');
            format!("{group}{short_period} {bar} {pct}%")
        }
    };

    if settings.show_reset
        && let Some(reset_at) = window.resets_at
    {
        let left = reset_at.signed_duration_since(now);
        if left > TimeDelta::zero() {
            let _ = write!(text, " ({})", toly_core::format_countdown(left));
        }
    }
    text
}

fn format_compact_chip(
    window: &QuotaWindow,
    remaining: u8,
    direction: StatuslineDirection,
) -> String {
    let pct = displayed_percent(remaining, direction);
    let period = window.period().map_or("quota", |period| period.label());
    let short = if period == "week" { "wk" } else { period };
    if window.bucket == ModelBucket::default_bucket() {
        format!("{short} {pct}%")
    } else {
        format!("{} {short} {pct}%", window.bucket)
    }
}

const fn displayed_percent(remaining: u8, direction: StatuslineDirection) -> u8 {
    match direction {
        StatuslineDirection::Remaining => remaining,
        StatuslineDirection::Used => MAX_REMAINING_PERCENT.saturating_sub(remaining),
    }
}

fn render_bar(percent: u8, open: char, filled_ch: char, empty_ch: char, close: char) -> String {
    let filled = (usize::from(percent) * BAR_CELLS + usize::from(MAX_REMAINING_PERCENT) / 2)
        / usize::from(MAX_REMAINING_PERCENT);
    let filled = filled.min(BAR_CELLS);
    let mut bar = String::with_capacity(BAR_CELLS + 2);
    if open != '\0' {
        bar.push(open);
    }
    for idx in 0..BAR_CELLS {
        bar.push(if idx < filled { filled_ch } else { empty_ch });
    }
    if close != '\0' {
        bar.push(close);
    }
    bar
}

fn push_ansi_segment(out: &mut String, seg: &StyledSegment, mode: ColorMode) {
    if mode == ColorMode::Monochrome || seg.tone == SegmentTone::Plain {
        out.push_str(&seg.text);
        return;
    }
    match seg.tone {
        SegmentTone::Coat(rgb) => match mode {
            ColorMode::TrueColor => {
                let _ = write!(
                    out,
                    "\x1b[38;2;{};{};{}m{}\x1b[0m",
                    rgb.red(),
                    rgb.green(),
                    rgb.blue(),
                    seg.text
                );
            }
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[38;5;{}m{}\x1b[0m", rgb.to_ansi256(), seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Accent => {
            let _ = write!(out, "\x1b[1;36m{}\x1b[0m", seg.text);
        }
        SegmentTone::Healthy => {
            let _ = write!(out, "\x1b[32m{}\x1b[0m", seg.text);
        }
        SegmentTone::Low => {
            let _ = write!(out, "\x1b[33m{}\x1b[0m", seg.text);
        }
        SegmentTone::Critical => {
            let _ = write!(out, "\x1b[31m{}\x1b[0m", seg.text);
        }
        SegmentTone::Muted => {
            let _ = write!(out, "\x1b[2m{}\x1b[0m", seg.text);
        }
        SegmentTone::Plain => out.push_str(&seg.text),
    }
}

fn codex_color(tone: SegmentTone) -> Option<String> {
    match tone {
        SegmentTone::Coat(rgb) => Some(rgb.to_string()),
        SegmentTone::Accent => Some("accent".to_owned()),
        SegmentTone::Healthy => Some("green".to_owned()),
        SegmentTone::Low => Some("yellow".to_owned()),
        SegmentTone::Critical => Some("red".to_owned()),
        SegmentTone::Muted => Some("status-metadata".to_owned()),
        SegmentTone::Plain => None,
    }
}

fn json_color(tone: SegmentTone) -> Option<String> {
    match tone {
        SegmentTone::Coat(rgb) => Some(rgb.to_string()),
        SegmentTone::Accent => Some("cyan".to_owned()),
        SegmentTone::Healthy => Some("green".to_owned()),
        SegmentTone::Low => Some("yellow".to_owned()),
        SegmentTone::Critical => Some("red".to_owned()),
        SegmentTone::Muted => Some("muted".to_owned()),
        SegmentTone::Plain => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_core::RemainingPercent;

    fn sample_windows(now: DateTime<Utc>) -> Vec<QuotaWindow> {
        vec![
            QuotaWindow {
                window_name: "5h".to_owned(),
                bucket: ModelBucket::default_bucket(),
                remaining: Some(RemainingPercent::try_from(80).expect("pct")),
                resets_at: Some(now + TimeDelta::minutes(90)),
            },
            QuotaWindow {
                window_name: "weekly".to_owned(),
                bucket: "claude".parse().expect("bucket"),
                remaining: Some(RemainingPercent::try_from(5).expect("pct")),
                resets_at: None,
            },
        ]
    }

    #[test]
    fn renders_all_styles_directions_and_mascot_danger_override() {
        let now = Utc::now();
        let account: AccountId = "codex-host".parse().expect("id");
        let coat = Rgb::new(0x3f, 0xae, 0x94);
        let windows = sample_windows(now);

        let settings = StatuslineSettings {
            enabled: true,
            direction: StatuslineDirection::Used,
            style: StatuslineStyle::Ascii,
            color: StatuslineColor::Mascot,
            show_reset: true,
            ..StatuslineSettings::default()
        };
        let model = StatusLineModel::build(&account, coat, &windows, settings, now);
        let ansi = model.render_ansi(ColorMode::TrueColor);
        assert!(ansi.contains("5h [#----] 20% (1h30m)"), "{ansi}");
        assert!(ansi.contains("claude week [#####] 95%"), "{ansi}");
        // Coat RGB for account + healthy, red override for critical (5% left).
        assert!(ansi.contains("\x1b[38;2;63;174;148m"), "{ansi}");
        assert!(ansi.contains("\x1b[31mclaude week"), "{ansi}");

        // ColorMode::Monochrome strips all ANSI escapes.
        let mono = model.render_ansi(ColorMode::Monochrome);
        assert!(!mono.contains('\x1b'), "{mono}");
        assert_eq!(
            mono,
            "codex-host | 5h [#----] 20% (1h30m) | claude week [#####] 95%"
        );

        let blocks = StatusLineModel::build(
            &account,
            coat,
            &windows,
            StatuslineSettings {
                style: StatuslineStyle::Blocks,
                ..StatuslineSettings::default()
            },
            now,
        );
        assert!(
            blocks
                .render_ansi(ColorMode::Monochrome)
                .contains("5h ████░ 80%"),
            "{blocks:?}"
        );

        let compact = StatusLineModel::build(
            &account,
            coat,
            &windows,
            StatuslineSettings {
                style: StatuslineStyle::Compact,
                ..StatuslineSettings::default()
            },
            now,
        );
        assert_eq!(
            compact.render_ansi(ColorMode::Monochrome),
            "codex-host | 5h 80% | claude wk 5%"
        );
        assert_eq!(compact.compact_segments[2].text, "claude wk 5%");
    }

    #[test]
    fn telemetry_segments_respect_style_and_detail() {
        use toly_core::{ContextOccupancy, TokenUsage};
        use toly_store::StatuslineTelemetryStyle;

        let account: AccountId = "claude-main".parse().expect("valid account");
        let coat = Rgb::new(63, 174, 148);
        let now = Utc::now();
        let mut session = SessionTelemetrySummary {
            session_id: "ses-1".to_owned(),
            avg_ttft_ms: Some(320),
            reported_cost_usd: Some(0.145),
            ..SessionTelemetrySummary::default()
        };
        session.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 10_000,
                cache_read: 80_000,
                cache_write_5m: 10_000,
                output: 2_000,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 100_000,
                context_window: Some(200_000),
            }),
        );

        let full = StatusLineModel::build_with_telemetry(
            &account,
            coat,
            &[],
            Some(&session),
            StatuslineSettings {
                enabled: true,
                show_telemetry: true,
                telemetry_detail: StatuslineTelemetryDetail::Full,
                telemetry_style: StatuslineTelemetryStyle::Blocks,
                ..StatuslineSettings::default()
            },
            now,
        );
        let mono = full.render_ansi(ColorMode::Monochrome);
        assert!(mono.contains("hit ████░ 80%"), "{mono}");
        assert!(mono.contains("ctx ███░░ 100k/200k (50%)"), "{mono}");
        assert!(mono.contains("r 80k w 10k n 10k o 2k"), "{mono}");
        assert!(mono.contains("t=1 · ttft 320ms · $0.145"), "{mono}");
    }

    #[test]
    fn compact_warning_chip_appears_when_brt_recommends_compacting() {
        use toly_core::{ContextOccupancy, TokenUsage};

        let account: AccountId = "claude-main".parse().expect("valid account");
        let coat = Rgb::new(63, 174, 148);
        let now = Utc::now();
        let mut session = SessionTelemetrySummary {
            session_id: "ses-cold".to_owned(),
            ..SessionTelemetrySummary::default()
        };
        // Cold TTL (10 min idle) on 80k context triggers BRT Compact recommendation.
        session.record_turn(
            Some(now - TimeDelta::minutes(10)),
            TokenUsage {
                uncached_input: 5_000,
                cache_read: 75_000,
                output: 500,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 80_000,
                context_window: Some(200_000),
            }),
        );

        let model = StatusLineModel::build_with_telemetry(
            &account,
            coat,
            &[],
            Some(&session),
            StatuslineSettings {
                enabled: true,
                show_compact_warning: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        let mono = model.render_ansi(ColorMode::Monochrome);
        assert!(mono.contains("! compact (+$"), "{mono}");
        assert!(mono.contains(", N*="), "{mono}");
        assert!(mono.contains(", cold)"), "{mono}");
    }

    #[test]
    fn per_metric_overrides_can_hide_or_force_individual_metrics() {
        use toly_core::{ContextOccupancy, TokenUsage};
        use toly_store::{StatuslineTelemetryDetail, StatuslineTelemetryMetrics};

        let account: AccountId = "claude-main".parse().expect("valid account");
        let coat = Rgb::new(63, 174, 148);
        let now = Utc::now();
        let mut session = SessionTelemetrySummary {
            session_id: "ses-granular".to_owned(),
            reported_cost_usd: Some(0.12),
            avg_ttft_ms: Some(450),
            ..SessionTelemetrySummary::default()
        };
        session.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 1_000,
                cache_read: 9_000,
                output: 200,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 40_000,
                context_window: Some(200_000),
            }),
        );

        let mut metrics = StatuslineTelemetryMetrics::default();
        metrics.tokens.enabled = Some(false);
        metrics.turns.enabled = Some(false);
        let model = StatusLineModel::build_with_telemetry(
            &account,
            coat,
            &[],
            Some(&session),
            StatuslineSettings {
                enabled: true,
                show_telemetry: true,
                telemetry_detail: StatuslineTelemetryDetail::Full,
                telemetry_metrics: metrics,
                ..StatuslineSettings::default()
            },
            now,
        );
        let mono = model.render_ansi(ColorMode::Monochrome);
        assert!(mono.contains("hit 90%"), "{mono}");
        assert!(mono.contains("ctx 40k/200k"), "{mono}");
        assert!(mono.contains("$0.12"), "{mono}");
        assert!(mono.contains("ttft 450ms"), "{mono}");
        assert!(!mono.contains("tok "), "{mono}");
        assert!(!mono.contains("1t"), "{mono}");

        let mut only_cost = StatuslineTelemetryMetrics::default();
        only_cost.cost.enabled = Some(true);
        let forced = StatusLineModel::build_with_telemetry(
            &account,
            coat,
            &[],
            Some(&session),
            StatuslineSettings {
                enabled: true,
                show_telemetry: false,
                telemetry_metrics: only_cost,
                ..StatuslineSettings::default()
            },
            now,
        );
        let forced_mono = forced.render_ansi(ColorMode::Monochrome);
        assert!(forced_mono.contains("$0.12"), "{forced_mono}");
        assert!(!forced_mono.contains("hit "), "{forced_mono}");
        assert!(!forced_mono.contains("ctx "), "{forced_mono}");
    }
}
