//! Unified status line formatting across ANSI hooks, Codex MCP, `OpenCode` and TUI preview.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};
use std::fmt::Write as _;
use toly_core::{
    AccountConfig, AccountId, CompactionAdvice, MAX_REMAINING_PERCENT, ModelBucket,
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
/// Cache-hit percentage at or above which cache health is highlighted as healthy.
const CACHE_HEALTHY_PERCENT: u8 = 60;
/// Cache-hit percentage at or above which cache health is highlighted as low rather than critical.
const CACHE_LOW_PERCENT: u8 = 25;
/// Context occupancy percentage at or above which occupancy is highlighted as critical.
const CONTEXT_CRITICAL_PERCENT: u8 = 85;
/// Context occupancy percentage at or above which occupancy is highlighted as low.
const CONTEXT_LOW_PERCENT: u8 = 60;
/// Minimum estimated USD saving shown in dollars before falling back to equivalent tokens.
const MIN_DISPLAY_SAVINGS_USD: f64 = 0.01;
/// Token count threshold for `M` compact formatting.
const MILLION_TOKENS: u64 = 1_000_000;
/// Token count threshold for `k` compact formatting.
const THOUSAND_TOKENS: u64 = 1_000;
/// Number of cells in ASCII and block progress bars.
const BAR_CELLS: usize = 5;
/// Sub-cell eighth-block glyphs (`1/8` through `8/8`) for pixel-sharp block bars.
const EIGHTH_BLOCKS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
/// Deep warm espresso foreground RGB for text inside the gold metallic compaction badge.
const SHIMMER_FG_RGB: (u8, u8, u8) = (42, 26, 4);
/// Base dark-mode muted amber background RGB for badge edges.
const SHIMMER_BASE_RGB: (f64, f64, f64) = (184.0, 132.0, 46.0);
/// Specular highlight dark-mode amber background RGB peak for badge center.
const SHIMMER_PEAK_RGB: (f64, f64, f64) = (244.0, 202.0, 102.0);
/// Dark-mode calm steel-blue RGB for account identity accent.
const TRUECOLOR_ACCENT_RGB: (u8, u8, u8) = (126, 174, 224);
/// Dark-mode calm sage green RGB for healthy quota/telemetry segments.
const TRUECOLOR_HEALTHY_RGB: (u8, u8, u8) = (92, 184, 132);
/// Dark-mode calm amber RGB for low quota/telemetry segments.
const TRUECOLOR_LOW_RGB: (u8, u8, u8) = (218, 165, 78);
/// Dark-mode calm coral red RGB for critical quota/telemetry segments.
const TRUECOLOR_CRITICAL_RGB: (u8, u8, u8) = (216, 102, 102);
/// Blue-tinted cool gray RGB for muted labels and secondary telemetry.
const TRUECOLOR_MUTED_RGB: (u8, u8, u8) = (138, 148, 166);
/// Darker blue-tinted cool gray RGB for hairline group separators (`│`, `·`).
const TRUECOLOR_SEPARATOR_RGB: (u8, u8, u8) = (82, 91, 107);
/// Maximum percentage shown on the pre-compaction loading bar before advice triggers.
const COMPACT_LOADING_MAX_PERCENT: u8 = 99;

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
    Shimmer,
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

        let group_sep = if settings.style == StatuslineStyle::Blocks {
            "│"
        } else {
            "|"
        };
        let item_sep = if settings.style == StatuslineStyle::Blocks {
            "·"
        } else {
            "|"
        };

        let mut lowest: Option<(u8, String, Severity)> = None;
        let mut window_idx = 0usize;
        for window in windows {
            let Some(left) = window.remaining else {
                continue;
            };
            let remaining = left.value();
            let severity = Severity::from_remaining(remaining);
            let tone = window_tone(settings.color, coat, severity);
            let label = format_window_text(window, remaining, settings, now);

            segments.push(StyledSegment::new(
                if window_idx == 0 { group_sep } else { item_sep },
                sep_tone,
            ));
            window_idx += 1;
            segments.push(StyledSegment::new(label.clone(), tone));
            sidebar_lines.push(vec![StyledSegment::new(label, tone)]);

            let should_replace = lowest.as_ref().is_none_or(|(best, _, _)| remaining < *best);
            if should_replace {
                let short = format_compact_chip(window, remaining, settings, now);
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
                for (idx, seg) in telemetry_segs.into_iter().enumerate() {
                    segments.push(StyledSegment::new(
                        if idx == 0 { group_sep } else { item_sep },
                        sep_tone,
                    ));
                    segments.push(seg.clone());
                    sidebar_lines.push(vec![seg]);
                }
            }
        }

        if effective_metrics.compact_warning.enabled
            && let Some(session) = telemetry
            && let Some((warn_seg, compact_warn_seg)) = Self::compact_warning_segments(
                session,
                profile,
                settings,
                effective_metrics.compact_warning.style,
                now,
            )
        {
            compact_segments.push(StyledSegment::new("·", sep_tone));
            compact_segments.push(compact_warn_seg);
            segments.push(StyledSegment::new(group_sep, sep_tone));
            segments.push(warn_seg.clone());
            sidebar_lines.push(vec![warn_seg]);
        }

        Self {
            segments,
            compact_segments,
            sidebar_lines,
        }
    }

    /// Emits conservative plain compaction advice (or opted-in diagnostics/details).
    ///
    /// Returns `(full_segment, compact_segment)` so narrow footers stay readable too.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn compact_warning_segments(
        session: &SessionTelemetrySummary,
        profile: &ModelTelemetryProfile,
        settings: StatuslineSettings,
        metric_style: toly_store::StatuslineTelemetryStyle,
        now: DateTime<Utc>,
    ) -> Option<(StyledSegment, StyledSegment)> {
        let advice = session.evaluate_compaction_advice(now, profile)?;
        let style = metric_style.resolve(settings.telemetry_style.resolve(settings.style));
        match advice {
            CompactionAdvice::Compact {
                expected_delta_units,
                estimated_savings_usd,
                break_even_turns,
                cache_cold,
                ..
            } => {
                let tone = if settings.color == StatuslineColor::None {
                    SegmentTone::Plain
                } else {
                    SegmentTone::Shimmer
                };
                let mut details = Vec::new();
                if settings.show_compact_savings {
                    let save = estimated_savings_usd
                        .filter(|usd| usd.is_finite() && *usd >= MIN_DISPLAY_SAVINGS_USD)
                        .map_or_else(
                            || {
                                format!(
                                    "est. ~{} eq",
                                    Self::compact_count(expected_delta_units.max(0.0) as u64)
                                )
                            },
                            |usd| format!("est. ~${usd:.2}"),
                        );
                    details.push(save);
                }
                if settings.show_compact_break_even {
                    details.push(format!("break-even ~{break_even_turns:.1} turns"));
                }
                if settings.show_compact_diagnostics {
                    details.push(
                        if cache_cold {
                            "cache cold"
                        } else {
                            "cache warm"
                        }
                        .to_owned(),
                    );
                }
                let base = if matches!(style, StatuslineStyle::Compact | StatuslineStyle::Blocks) {
                    "compact advised"
                } else {
                    "consider compacting"
                };
                let label = if details.is_empty() {
                    base.to_owned()
                } else {
                    format!("{base} ({})", details.join(", "))
                };
                let compact_label = if details.is_empty() {
                    "compact advised".to_owned()
                } else {
                    format!("compact advised ({})", details.join(", "))
                };
                Some((
                    StyledSegment::new(label, tone),
                    StyledSegment::new(compact_label, tone),
                ))
            }
            CompactionAdvice::Suppress {
                reason,
                raw_decision,
            } => {
                if !settings.show_compact_diagnostics {
                    return Self::compact_loading_segments(session, profile, settings, style);
                }
                let tone = separator_tone(settings.color);
                let mut label = format!("compact skipped: {}", reason.label());
                if settings.show_compact_break_even
                    && let Some(turns) = raw_decision
                        .break_even_turns()
                        .filter(|turns| turns.is_finite() && *turns > 0.0)
                {
                    let _ = write!(label, " (break-even ~{turns:.1} turns)");
                }
                let compact_label = format!("compact skipped: {}", reason.label());
                Some((
                    StyledSegment::new(label, tone),
                    StyledSegment::new(compact_label, tone),
                ))
            }
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn compact_loading_segments(
        session: &SessionTelemetrySummary,
        profile: &ModelTelemetryProfile,
        settings: StatuslineSettings,
        style: StatuslineStyle,
    ) -> Option<(StyledSegment, StyledSegment)> {
        if style != StatuslineStyle::Blocks {
            return None;
        }
        let ctx = session.latest_context?;
        let trigger = profile.warm_trigger_tokens().filter(|&t| t > 0)?;
        let floor = session
            .observed_fixed_floor_tokens()
            .filter(|&f| f < trigger)
            .unwrap_or(0);
        let span = trigger.saturating_sub(floor);
        let progressed = ctx.context_tokens.saturating_sub(floor);
        let pct = progressed
            .saturating_mul(u64::from(MAX_REMAINING_PERCENT))
            .checked_div(span)
            .unwrap_or(0)
            .min(u64::from(COMPACT_LOADING_MAX_PERCENT)) as u8;
        let bar = render_bar(pct, '\0', '█', '░', '\0');
        let label = format!("compact {bar} {pct}%");
        let tone = separator_tone(settings.color);
        Some((
            StyledSegment::new(label.clone(), tone),
            StyledSegment::new(label, tone),
        ))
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
            let pct = hit.round().clamp(0.0, f64::from(MAX_REMAINING_PERCENT)) as u8;
            let severity = if pct >= CACHE_HEALTHY_PERCENT {
                Severity::Healthy
            } else if pct >= CACHE_LOW_PERCENT {
                Severity::Low
            } else {
                Severity::Critical
            };
            let style = metrics.hit.style.resolve(base_style);
            let label = match style {
                StatuslineStyle::Percent | StatuslineStyle::Compact => format!("cache {pct}%"),
                StatuslineStyle::Ascii => {
                    let bar = render_bar(pct, '[', '#', '-', ']');
                    format!("cache {bar} {pct}%")
                }
                StatuslineStyle::Blocks => {
                    let bar = render_bar(pct, '\0', '█', '░', '\0');
                    format!("cache {bar} {pct}%")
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
                    "tokens r:{} w:{} n:{} o:{}",
                    Self::compact_count(session.usage.cache_read),
                    Self::compact_count(session.usage.cache_write_total()),
                    Self::compact_count(session.usage.uncached_input),
                    Self::compact_count(session.usage.output),
                )
            } else {
                format!(
                    "tokens read {} write {} new {} out {}",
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
            meta.push(format_turn_count(session.turns));
            let compactions = session.compaction_count();
            if compactions > 0 {
                meta.push(format_compaction_count(compactions));
            }
        }
        if metrics.ttft.enabled
            && let Some(ttft) = session.avg_ttft_ms
        {
            meta.push(format!("ttft {ttft}ms"));
        }
        if metrics.cost.enabled
            && let Some(cost) = session.reported_cost_usd
        {
            meta.push(format!("cost ${cost:.3}"));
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
            Some(pct) if pct >= CONTEXT_CRITICAL_PERCENT => Severity::Critical,
            Some(pct) if pct >= CONTEXT_LOW_PERCENT => Severity::Low,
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
                    StatuslineStyle::Percent | StatuslineStyle::Compact => {
                        format!("context {base}")
                    }
                    StatuslineStyle::Ascii => {
                        let bar = render_bar(pct, '[', '#', '-', ']');
                        format!("context {bar} {base}")
                    }
                    StatuslineStyle::Blocks => {
                        let bar = render_bar(pct, '\0', '█', '░', '\0');
                        format!("context {bar} {base}")
                    }
                }
            }
            _ => format!("context {used}"),
        };
        StyledSegment::new(ctx_text, window_tone(settings.color, coat, severity))
    }

    #[allow(clippy::cast_precision_loss)]
    fn compact_count(value: u64) -> String {
        if value >= MILLION_TOKENS {
            format!("{:.1}M", value as f64 / MILLION_TOKENS as f64)
        } else if value >= THOUSAND_TOKENS {
            format!("{:.0}k", value as f64 / THOUSAND_TOKENS as f64)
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

fn format_turn_count(turns: u64) -> String {
    if turns == 1 {
        "1 turn".to_owned()
    } else {
        format!("{turns} turns")
    }
}

fn format_compaction_count(compactions: usize) -> String {
    if compactions == 1 {
        "1 compaction".to_owned()
    } else {
        format!("{compactions} compactions")
    }
}

fn direction_label(direction: StatuslineDirection) -> &'static str {
    match direction {
        StatuslineDirection::Remaining => "left",
        StatuslineDirection::Used => "used",
    }
}

fn append_reset_label(
    text: &mut String,
    window: &QuotaWindow,
    show_reset: bool,
    now: DateTime<Utc>,
) {
    if show_reset && let Some(reset_at) = window.resets_at {
        let left = reset_at.signed_duration_since(now);
        if left > TimeDelta::zero() {
            let _ = write!(text, " (resets in {})", toly_core::format_countdown(left));
        }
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
    let suffix = direction_label(settings.direction);

    let mut text = match settings.style {
        StatuslineStyle::Percent | StatuslineStyle::Compact => {
            format!("{group}{short_period} {pct}% {suffix}")
        }
        StatuslineStyle::Ascii => {
            let bar = render_bar(pct, '[', '#', '-', ']');
            format!("{group}{short_period} {bar} {pct}% {suffix}")
        }
        StatuslineStyle::Blocks => {
            let bar = render_bar(pct, '\0', '█', '░', '\0');
            format!("{group}{short_period} {bar} {pct}% {suffix}")
        }
    };

    append_reset_label(&mut text, window, settings.show_reset, now);
    text
}

fn format_compact_chip(
    window: &QuotaWindow,
    remaining: u8,
    settings: StatuslineSettings,
    now: DateTime<Utc>,
) -> String {
    let pct = displayed_percent(remaining, settings.direction);
    let period = window.period().map_or("quota", |period| period.label());
    let short = if period == "week" { "wk" } else { period };
    let suffix = direction_label(settings.direction);
    let mut text = if window.bucket == ModelBucket::default_bucket() {
        format!("{short} {pct}% {suffix}")
    } else {
        format!("{} {short} {pct}% {suffix}", window.bucket)
    };
    append_reset_label(&mut text, window, settings.show_reset, now);
    text
}

const fn displayed_percent(remaining: u8, direction: StatuslineDirection) -> u8 {
    match direction {
        StatuslineDirection::Remaining => remaining,
        StatuslineDirection::Used => MAX_REMAINING_PERCENT.saturating_sub(remaining),
    }
}

fn render_bar(percent: u8, open: char, filled_ch: char, empty_ch: char, close: char) -> String {
    if filled_ch == '█' && open == '\0' && close == '\0' {
        let total_eighths = BAR_CELLS * EIGHTH_BLOCKS.len();
        let filled_eighths = ((usize::from(percent) * total_eighths
            + usize::from(MAX_REMAINING_PERCENT) / 2)
            / usize::from(MAX_REMAINING_PERCENT))
        .min(total_eighths);
        let full_cells = filled_eighths / EIGHTH_BLOCKS.len();
        let rem_eighth = filled_eighths % EIGHTH_BLOCKS.len();
        let mut bar = String::with_capacity(BAR_CELLS * 4);
        for idx in 0..BAR_CELLS {
            if idx < full_cells {
                bar.push(EIGHTH_BLOCKS[EIGHTH_BLOCKS.len() - 1]);
            } else if idx == full_cells && rem_eighth > 0 {
                bar.push(EIGHTH_BLOCKS[rem_eighth - 1]);
            } else {
                bar.push(empty_ch);
            }
        }
        return bar;
    }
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

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn push_shimmer_ansi(out: &mut String, text: &str) {
    let padded = format!(" {text} ");
    let (fg_r, fg_g, fg_b) = SHIMMER_FG_RGB;
    let len = padded.chars().count().max(1) as f64;
    let center = (len - 1.0) / 2.0;
    let sigma = (len / 3.5).max(2.0);
    for (idx, ch) in padded.chars().enumerate() {
        let dist = ((idx as f64) - center).abs();
        let glow = (-0.5 * (dist / sigma).powi(2)).exp();
        let r =
            (SHIMMER_BASE_RGB.0 + (SHIMMER_PEAK_RGB.0 - SHIMMER_BASE_RGB.0) * glow).round() as u8;
        let g =
            (SHIMMER_BASE_RGB.1 + (SHIMMER_PEAK_RGB.1 - SHIMMER_BASE_RGB.1) * glow).round() as u8;
        let b =
            (SHIMMER_BASE_RGB.2 + (SHIMMER_PEAK_RGB.2 - SHIMMER_BASE_RGB.2) * glow).round() as u8;
        let _ = write!(
            out,
            "\x1b[1;38;2;{fg_r};{fg_g};{fg_b};48;2;{r};{g};{b}m{ch}"
        );
    }
    out.push_str("\x1b[0m");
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
        SegmentTone::Accent => match mode {
            ColorMode::TrueColor => {
                let (r, g, b) = TRUECOLOR_ACCENT_RGB;
                let _ = write!(out, "\x1b[1;38;2;{r};{g};{b}m{}\x1b[0m", seg.text);
            }
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[1;36m{}\x1b[0m", seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Healthy => match mode {
            ColorMode::TrueColor => {
                let (r, g, b) = TRUECOLOR_HEALTHY_RGB;
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m{}\x1b[0m", seg.text);
            }
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[32m{}\x1b[0m", seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Low => match mode {
            ColorMode::TrueColor => {
                let (r, g, b) = TRUECOLOR_LOW_RGB;
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m{}\x1b[0m", seg.text);
            }
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[33m{}\x1b[0m", seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Shimmer => match mode {
            ColorMode::TrueColor => push_shimmer_ansi(out, &seg.text),
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[1;33m{}\x1b[0m", seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Critical => match mode {
            ColorMode::TrueColor => {
                let (r, g, b) = TRUECOLOR_CRITICAL_RGB;
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m{}\x1b[0m", seg.text);
            }
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[31m{}\x1b[0m", seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Muted => match mode {
            ColorMode::TrueColor => {
                let (r, g, b) = if matches!(seg.text.as_str(), "|" | "│" | "·") {
                    TRUECOLOR_SEPARATOR_RGB
                } else {
                    TRUECOLOR_MUTED_RGB
                };
                let _ = write!(out, "\x1b[38;2;{r};{g};{b}m{}\x1b[0m", seg.text);
            }
            ColorMode::Ansi256 => {
                let _ = write!(out, "\x1b[2m{}\x1b[0m", seg.text);
            }
            ColorMode::Monochrome => out.push_str(&seg.text),
        },
        SegmentTone::Plain => out.push_str(&seg.text),
    }
}

fn codex_color(tone: SegmentTone) -> Option<String> {
    match tone {
        SegmentTone::Coat(rgb) => Some(rgb.to_string()),
        SegmentTone::Accent => Some("accent".to_owned()),
        SegmentTone::Healthy => Some("green".to_owned()),
        SegmentTone::Low | SegmentTone::Shimmer => Some("yellow".to_owned()),
        SegmentTone::Critical => Some("red".to_owned()),
        SegmentTone::Muted => Some("status-metadata".to_owned()),
        SegmentTone::Plain => None,
    }
}

fn json_color(tone: SegmentTone) -> Option<String> {
    match tone {
        SegmentTone::Coat(rgb) => Some(rgb.to_string()),
        SegmentTone::Accent => Some("accent".to_owned()),
        SegmentTone::Healthy => Some("healthy".to_owned()),
        SegmentTone::Low | SegmentTone::Shimmer => Some("low".to_owned()),
        SegmentTone::Critical => Some("critical".to_owned()),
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
        assert!(
            ansi.contains("5h [#----] 20% used (resets in 1h30m)"),
            "{ansi}"
        );
        assert!(ansi.contains("claude week [#####] 95% used"), "{ansi}");
        // Coat RGB for account + healthy, dark-mode coral red override for critical (5% left).
        assert!(ansi.contains("\x1b[38;2;63;174;148m"), "{ansi}");
        assert!(ansi.contains("\x1b[38;2;216;102;102mclaude week"), "{ansi}");

        // ColorMode::Monochrome strips all ANSI escapes.
        let mono = model.render_ansi(ColorMode::Monochrome);
        assert!(!mono.contains('\x1b'), "{mono}");
        assert_eq!(
            mono,
            "codex-host | 5h [#----] 20% used (resets in 1h30m) | claude week [#####] 95% used"
        );

        let blocks = StatusLineModel::build(
            &account,
            coat,
            &windows,
            StatuslineSettings {
                style: StatuslineStyle::Blocks,
                show_reset: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        assert!(
            blocks
                .render_ansi(ColorMode::Monochrome)
                .contains("5h ████░ 80% left (resets in 1h30m)"),
            "{blocks:?}"
        );

        let compact = StatusLineModel::build(
            &account,
            coat,
            &windows,
            StatuslineSettings {
                style: StatuslineStyle::Compact,
                show_reset: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        assert_eq!(
            compact.render_ansi(ColorMode::Monochrome),
            "codex-host | 5h 80% left (resets in 1h30m) | claude wk 5% left"
        );
        assert_eq!(compact.compact_segments[2].text, "claude wk 5% left");
    }

    #[test]
    fn telemetry_segments_respect_style_and_detail() {
        use toly_core::{ContextOccupancy, TokenUsage};
        use toly_store::{StatuslineTelemetryMetrics, StatuslineTelemetryStyle};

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

        // `Full` shows readable cache, context, turns, and cost, keeping tokens & ttft opt-in.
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
        assert!(mono.contains("cache ████░ 80%"), "{mono}");
        assert!(mono.contains("context ██▌░░ 100k/200k (50%)"), "{mono}");
        assert!(mono.contains("1 turn · cost $0.145"), "{mono}");
        assert!(!mono.contains("tokens "), "{mono}");
        assert!(!mono.contains("ttft "), "{mono}");

        // Explicit opt-in enables readable token breakdown and TTFT latency.
        let mut opt_in = StatuslineTelemetryMetrics::default();
        opt_in.tokens.enabled = Some(true);
        opt_in.ttft.enabled = Some(true);
        let detailed = StatusLineModel::build_with_telemetry(
            &account,
            coat,
            &[],
            Some(&session),
            StatuslineSettings {
                enabled: true,
                show_telemetry: true,
                telemetry_detail: StatuslineTelemetryDetail::Full,
                telemetry_style: StatuslineTelemetryStyle::Blocks,
                telemetry_metrics: opt_in,
                ..StatuslineSettings::default()
            },
            now,
        );
        let detailed_mono = detailed.render_ansi(ColorMode::Monochrome);
        assert!(
            detailed_mono.contains("tokens read 80k write 10k new 10k out 2k"),
            "{detailed_mono}"
        );
        assert!(
            detailed_mono.contains("1 turn · ttft 320ms · cost $0.145"),
            "{detailed_mono}"
        );
    }

    fn conservative_actionable_session(
        now: DateTime<Utc>,
        idle_secs: i64,
    ) -> SessionTelemetrySummary {
        use toly_core::{ContextOccupancy, TokenUsage};

        let mut session = SessionTelemetrySummary {
            session_id: "ses-actionable".to_owned(),
            avg_ttft_ms: Some(280),
            reported_cost_usd: Some(0.35),
            ..SessionTelemetrySummary::default()
        };
        let contexts = [20_000u64, 60_000, 100_000, 140_000, 180_000, 190_000];
        let total = contexts.len();
        for (idx, ctx) in contexts.into_iter().enumerate() {
            let delta = i64::try_from(total - 1 - idx).unwrap_or(i64::MAX);
            let offset = idle_secs + delta * 30;
            session.record_turn(
                Some(now - TimeDelta::seconds(offset)),
                TokenUsage {
                    uncached_input: 5_000,
                    cache_read: ctx.saturating_sub(5_000),
                    output: 500,
                    ..TokenUsage::default()
                },
                Some(ContextOccupancy {
                    context_tokens: ctx,
                    context_window: Some(200_000),
                }),
            );
        }
        session
    }

    fn conservative_profile() -> ModelTelemetryProfile {
        ModelTelemetryProfile {
            context_window: 200_000,
            cache_ttl_secs: 300,
            read_weight: 0.10,
            write_weight: 1.00,
            output_weight: 5.0,
            input_usd_per_mtok: 2.0,
            warm_min_savings_eq: 10_000.0,
            cold_min_savings_eq: 2_000.0,
            payback_turns: 10,
            ..ModelTelemetryProfile::default()
        }
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn compact_advice_defaults_to_plain_actionable_and_suppresses_weak_evidence() {
        use toly_core::{ContextOccupancy, TokenUsage};

        let account: AccountId = "claude-main".parse().expect("valid account");
        let coat = Rgb::new(63, 174, 148);
        let now = Utc::now();
        let profile = conservative_profile();

        // 1. Single-turn cold session lacks conservative history -> suppressed by default.
        let mut one_turn = SessionTelemetrySummary {
            session_id: "ses-one-turn".to_owned(),
            ..SessionTelemetrySummary::default()
        };
        one_turn.record_turn(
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
        let suppressed_default = StatusLineModel::build_with_profile(
            &account,
            coat,
            &[],
            Some(&one_turn),
            &profile,
            StatuslineSettings {
                enabled: true,
                show_compact_warning: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        let suppressed_mono = suppressed_default.render_ansi(ColorMode::Monochrome);
        assert!(!suppressed_mono.contains("compact"), "{suppressed_mono}");

        // Opting into diagnostics explains why compaction advice was skipped.
        let suppressed_diag = StatusLineModel::build_with_profile(
            &account,
            coat,
            &[],
            Some(&one_turn),
            &profile,
            StatuslineSettings {
                enabled: true,
                show_compact_warning: true,
                show_compact_diagnostics: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        let diag_mono = suppressed_diag.render_ansi(ColorMode::Monochrome);
        assert!(
            diag_mono.contains("compact skipped: insufficient history"),
            "{diag_mono}"
        );

        // 2. Strong conservative multi-turn session emits plain advice by default (never `+$` or `N*=`).
        let strong = conservative_actionable_session(now, 30);
        let plain = StatusLineModel::build_with_profile(
            &account,
            coat,
            &[],
            Some(&strong),
            &profile,
            StatuslineSettings {
                enabled: true,
                show_compact_warning: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        let plain_mono = plain.render_ansi(ColorMode::Monochrome);
        assert!(plain_mono.contains("consider compacting"), "{plain_mono}");
        assert!(!plain_mono.contains("+$"), "{plain_mono}");
        assert!(!plain_mono.contains("N*="), "{plain_mono}");
        assert!(!plain_mono.contains("est."), "{plain_mono}");
        assert!(!plain_mono.contains("break-even"), "{plain_mono}");
        assert!(!plain_mono.contains("cache warm"), "{plain_mono}");
        assert!(!plain_mono.contains("! cmp"), "{plain_mono}");
        assert_eq!(
            plain.compact_segments.last().expect("compact").text,
            "compact advised"
        );

        // 3. Explicit opt-in reveals qualified savings, break-even, and cache-state diagnostics.
        let opted_in = StatusLineModel::build_with_profile(
            &account,
            coat,
            &[],
            Some(&strong),
            &profile,
            StatuslineSettings {
                enabled: true,
                show_compact_warning: true,
                show_compact_diagnostics: true,
                show_compact_savings: true,
                show_compact_break_even: true,
                ..StatuslineSettings::default()
            },
            now,
        );
        let opted_mono = opted_in.render_ansi(ColorMode::Monochrome);
        assert!(
            opted_mono.contains("consider compacting (est. ~$"),
            "{opted_mono}"
        );
        assert!(opted_mono.contains("break-even ~"), "{opted_mono}");
        assert!(opted_mono.contains("cache warm)"), "{opted_mono}");
        assert!(!opted_mono.contains("+$"), "{opted_mono}");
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
        metrics.ttft.enabled = Some(true);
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
        assert!(mono.contains("cache 90%"), "{mono}");
        assert!(mono.contains("context 40k/200k"), "{mono}");
        assert!(mono.contains("cost $0.120"), "{mono}");
        assert!(mono.contains("ttft 450ms"), "{mono}");
        assert!(!mono.contains("tokens "), "{mono}");
        assert!(!mono.contains("1 turn"), "{mono}");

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
        assert!(forced_mono.contains("cost $0.120"), "{forced_mono}");
        assert!(!forced_mono.contains("cache "), "{forced_mono}");
        assert!(!forced_mono.contains("context "), "{forced_mono}");
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(96))]

        #[test]
        fn status_bar_invariants_hold_for_all_setting_and_session_combinations(
            direction_idx in 0usize..2,
            style_idx in 0usize..4,
            color_idx in 0usize..4,
            show_reset in proptest::bool::ANY,
            show_telemetry in proptest::bool::ANY,
            detail_idx in 0usize..3,
            tel_style_idx in 0usize..5,
            show_compact_warning in proptest::bool::ANY,
            show_compact_diagnostics in proptest::bool::ANY,
            show_compact_savings in proptest::bool::ANY,
            show_compact_break_even in proptest::bool::ANY,
            hit_override in proptest::option::of(proptest::bool::ANY),
            ctx_override in proptest::option::of(proptest::bool::ANY),
            tokens_override in proptest::option::of(proptest::bool::ANY),
            cost_override in proptest::option::of(proptest::bool::ANY),
            ttft_override in proptest::option::of(proptest::bool::ANY),
            turns_override in proptest::option::of(proptest::bool::ANY),
            compact_override in proptest::option::of(proptest::bool::ANY),
            remaining_a in 0u8..=100,
            remaining_b in 0u8..=100,
            has_reset in proptest::bool::ANY,
            session_kind in 0u8..5,
        ) {
            use toly_core::{ContextOccupancy, TokenUsage};
            use toly_store::{StatuslineTelemetryMetrics, StatuslineTelemetryStyle};

            let direction = [StatuslineDirection::Remaining, StatuslineDirection::Used][direction_idx];
            let style = [
                StatuslineStyle::Percent,
                StatuslineStyle::Ascii,
                StatuslineStyle::Blocks,
                StatuslineStyle::Compact,
            ][style_idx];
            let color = [
                StatuslineColor::Mascot,
                StatuslineColor::Theme,
                StatuslineColor::Fixed,
                StatuslineColor::None,
            ][color_idx];
            let telemetry_detail = [
                StatuslineTelemetryDetail::Compact,
                StatuslineTelemetryDetail::Standard,
                StatuslineTelemetryDetail::Full,
            ][detail_idx];
            let telemetry_style = [
                StatuslineTelemetryStyle::Inherit,
                StatuslineTelemetryStyle::Percent,
                StatuslineTelemetryStyle::Ascii,
                StatuslineTelemetryStyle::Blocks,
                StatuslineTelemetryStyle::Compact,
            ][tel_style_idx];

            let mut metrics = StatuslineTelemetryMetrics::default();
            metrics.hit.enabled = hit_override;
            metrics.ctx.enabled = ctx_override;
            metrics.tokens.enabled = tokens_override;
            metrics.cost.enabled = cost_override;
            metrics.ttft.enabled = ttft_override;
            metrics.turns.enabled = turns_override;
            metrics.compact_warning.enabled = compact_override;

            let settings = StatuslineSettings {
                enabled: true,
                direction,
                style,
                color,
                show_reset,
                show_telemetry,
                show_compact_warning,
                show_compact_diagnostics,
                show_compact_savings,
                show_compact_break_even,
                telemetry_detail,
                telemetry_style,
                telemetry_metrics: metrics,
                ..StatuslineSettings::default()
            };

            let now = Utc::now();
            let account: AccountId = "acc-prop".parse().expect("id");
            let coat = Rgb::new(0x3f, 0xae, 0x94);
            let windows = vec![
                QuotaWindow {
                    window_name: "5h".to_owned(),
                    bucket: ModelBucket::default_bucket(),
                    remaining: Some(RemainingPercent::try_from(remaining_a).expect("pct")),
                    resets_at: has_reset.then(|| now + TimeDelta::minutes(75)),
                },
                QuotaWindow {
                    window_name: "weekly".to_owned(),
                    bucket: "claude".parse().expect("bucket"),
                    remaining: Some(RemainingPercent::try_from(remaining_b).expect("pct")),
                    resets_at: None,
                },
            ];

            let profile = conservative_profile();
            let session_storage = match session_kind {
                0 => None,
                1 => {
                    // Insufficient history (single turn).
                    let mut ses = SessionTelemetrySummary {
                        session_id: "s-short".to_owned(),
                        avg_ttft_ms: Some(180),
                        reported_cost_usd: Some(0.05),
                        ..SessionTelemetrySummary::default()
                    };
                    ses.record_turn(
                        Some(now - TimeDelta::minutes(10)),
                        TokenUsage {
                            uncached_input: 5_000,
                            cache_read: 75_000,
                            output: 400,
                            ..TokenUsage::default()
                        },
                        Some(ContextOccupancy {
                            context_tokens: 80_000,
                            context_window: Some(200_000),
                        }),
                    );
                    Some(ses)
                }
                2 => {
                    // Speculative payback (3 turns, warm).
                    let mut ses = SessionTelemetrySummary {
                        session_id: "s-spec".to_owned(),
                        avg_ttft_ms: Some(210),
                        reported_cost_usd: Some(0.11),
                        ..SessionTelemetrySummary::default()
                    };
                    for (idx, ctx) in [20_000u64, 100_000, 180_000].into_iter().enumerate() {
                        let delta = i64::try_from(2usize.saturating_sub(idx)).unwrap_or(0);
                        ses.record_turn(
                            Some(now - TimeDelta::seconds(30 + delta * 20)),
                            TokenUsage {
                                uncached_input: 4_000,
                                cache_read: ctx - 4_000,
                                output: 400,
                                ..TokenUsage::default()
                            },
                            Some(ContextOccupancy {
                                context_tokens: ctx,
                                context_window: Some(200_000),
                            }),
                        );
                    }
                    Some(ses)
                }
                3 => Some(conservative_actionable_session(now, 30)),
                _ => Some(conservative_actionable_session(now, 600)),
            };

            let model = StatusLineModel::build_with_profile(
                &account,
                coat,
                &windows,
                session_storage.as_ref(),
                &profile,
                settings,
                now,
            );
            let mono = model.render_ansi(ColorMode::Monochrome);
            let codex_nodes = model.render_codex_nodes();
            let json_payload = model.render_json_payload();
            let effective = settings.effective_telemetry_metrics();

            // 1. Monochrome has no ANSI escapes; Codex and JSON render all segments cleanly.
            proptest::prop_assert!(!mono.contains('\x1b'));
            proptest::prop_assert_eq!(codex_nodes.len(), model.segments.len());
            proptest::prop_assert_eq!(
                json_payload["segments"].as_array().expect("segments").len(),
                model.segments.len()
            );
            for seg in json_payload["segments"].as_array().expect("segments") {
                if let Some(tok) = seg["color"].as_str() {
                    let valid = tok.starts_with('#')
                        || matches!(tok, "accent" | "healthy" | "low" | "critical" | "muted");
                    proptest::prop_assert!(valid, "invalid json color token: {tok}");
                }
            }

            // 2. Every quota style labels remaining (`left`) or used (`used`) and reset time.
            let dir_word = match direction {
                StatuslineDirection::Remaining => "left",
                StatuslineDirection::Used => "used",
            };
            proptest::prop_assert!(model.segments[2].text.contains(dir_word), "{}", model.segments[2].text);
            proptest::prop_assert!(model.segments[4].text.contains(dir_word), "{}", model.segments[4].text);
            proptest::prop_assert!(
                model.compact_segments[2].text.contains(dir_word),
                "{}",
                model.compact_segments[2].text
            );
            if show_reset && has_reset {
                proptest::prop_assert!(
                    model.segments[2].text.contains("(resets in "),
                    "{}",
                    model.segments[2].text
                );
            } else {
                proptest::prop_assert!(!mono.contains("resets in "), "{mono}");
            }

            // 3. Never emit cryptic legacy abbreviations or certain-profit `+$` claims.
            for forbidden in ["+$", "N*=", "! cmp", "hit ", "ctx ", "t=", "cmp="] {
                proptest::prop_assert!(!mono.contains(forbidden), "found `{forbidden}` in `{mono}`");
            }
            for seg in &model.compact_segments {
                proptest::prop_assert!(!seg.text.contains("! cmp"), "{}", seg.text);
                proptest::prop_assert!(!seg.text.contains("+$"), "{}", seg.text);
            }

            // 4. Per-metric visibility & explicit opt-in invariants.
            let has_session = session_storage.is_some();
            proptest::prop_assert_eq!(mono.contains("cache "), has_session && effective.hit.enabled || (has_session && effective.compact_warning.enabled && show_compact_diagnostics && session_storage.as_ref().and_then(|s| s.evaluate_compaction_advice(now, &profile)).is_some_and(|a| matches!(a, CompactionAdvice::Compact { .. }))));
            proptest::prop_assert_eq!(mono.contains("context "), has_session && effective.ctx.enabled);
            proptest::prop_assert_eq!(mono.contains("tokens "), has_session && effective.tokens.enabled);
            proptest::prop_assert_eq!(mono.contains("ttft "), has_session && effective.ttft.enabled);
            proptest::prop_assert_eq!(mono.contains("cost $"), has_session && effective.cost.enabled);
            let turns_seg_present = model.segments.iter().any(|seg| {
                seg.text.starts_with("1 turn")
                    || seg.text.contains(" turns")
                        && !seg.text.starts_with("consider compacting")
                        && !seg.text.starts_with("compact advised")
                        && !seg.text.starts_with("compact skipped")
            });
            proptest::prop_assert_eq!(turns_seg_present, has_session && effective.turns.enabled);
            // Tokens and TTFT never turn on unless explicitly opted in.
            if tokens_override != Some(true) {
                proptest::prop_assert!(!mono.contains("tokens "), "{mono}");
            }
            if ttft_override != Some(true) {
                proptest::prop_assert!(!mono.contains("ttft "), "{mono}");
            }

            // 5. Compaction advice & advanced opt-in invariants.
            let advice = session_storage
                .as_ref()
                .and_then(|ses| ses.evaluate_compaction_advice(now, &profile));
            let is_actionable = matches!(advice, Some(CompactionAdvice::Compact { .. }));
            let is_suppressed = matches!(advice, Some(CompactionAdvice::Suppress { .. }));
            let has_plain_advice =
                mono.contains("consider compacting") || mono.contains("compact advised");

            proptest::prop_assert_eq!(
                has_plain_advice,
                effective.compact_warning.enabled && is_actionable
            );
            proptest::prop_assert_eq!(
                mono.contains("compact skipped:"),
                effective.compact_warning.enabled && is_suppressed && show_compact_diagnostics
            );
            proptest::prop_assert_eq!(
                mono.contains("est. ~"),
                effective.compact_warning.enabled && is_actionable && show_compact_savings
            );
            if !effective.compact_warning.enabled {
                proptest::prop_assert!(!mono.contains("break-even ~"), "{mono}");
                proptest::prop_assert!(!mono.contains("cache warm"), "{mono}");
                proptest::prop_assert!(!mono.contains("cache cold"), "{mono}");
            }
            if !show_compact_break_even {
                proptest::prop_assert!(!mono.contains("break-even ~"), "{mono}");
            }
            if !show_compact_diagnostics {
                proptest::prop_assert!(!mono.contains("cache warm"), "{mono}");
                proptest::prop_assert!(!mono.contains("cache cold"), "{mono}");
                proptest::prop_assert!(!mono.contains("compact skipped:"), "{mono}");
            }
        }
    }
}
