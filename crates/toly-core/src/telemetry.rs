//! Normalized token, cache, context-occupancy, and latency telemetry types.

use crate::{AccountId, ProviderKind};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Percentage multiplier for cache hit ratio and context occupancy calculations.
const PERCENT_SCALE: f64 = 100.0;
/// Relative API pricing weights for equivalent-cost estimation (Equation 2).
const WEIGHT_UNCACHED_INPUT: f64 = 1.0;
const WEIGHT_CACHE_READ: f64 = 0.1;
const WEIGHT_CACHE_WRITE_5M: f64 = 1.25;
const WEIGHT_CACHE_WRITE_1H: f64 = 2.0;
const WEIGHT_OUTPUT: f64 = 5.0;
/// Minimum prior context tokens before a drop is classified as a compaction event.
const COMPACTION_MIN_PRIOR_TOKENS: u64 = 10_000;
/// Percentage threshold (`70%` of prior context) below which a drop marks compaction.
const COMPACTION_DROP_NUMERATOR: u64 = 7;
const COMPACTION_DROP_DENOMINATOR: u64 = 10;
/// Rebound recovery ratio (`85%` of prior context) within `COMPACTION_REBOUND_LOOKAHEAD` turns
/// that invalidates a heuristic compaction drop as a transient branch/subagent switch.
const COMPACTION_REBOUND_NUMERATOR: u64 = 85;
const COMPACTION_REBOUND_DENOMINATOR: u64 = 100;
/// Number of subsequent turns checked for a context rebound after a heuristic drop.
const COMPACTION_REBOUND_LOOKAHEAD: usize = 2;
/// Cache-hit threshold (`85%`) above which a non-native context drop is treated as a rewind/branch
/// rather than a compaction.
const COMPACTION_HIGH_HIT_REWIND_PCT: f64 = 85.0;
/// Empirical implicit cache TTL for `agy` (Gemini), in seconds (~6 minutes).
const AGY_EMPIRICAL_CACHE_TTL_SECS: u64 = 360;
/// Empirical prompt-cache TTL for Claude Code (`ephemeral_1h`), in seconds.
const CLAUDE_ONE_HOUR_CACHE_TTL_SECS: u64 = 3_600;
/// Gemini 4 implicit cache read multiplier (95% discount).
const GEMINI_4_CACHE_READ_WEIGHT: f64 = 0.05;
/// Gemini 4 Pro/Hydrogen/Neon output-to-input price ratio (`$10.0 / $1.25`).
const GEMINI_4_OUTPUT_WEIGHT: f64 = 8.0;
/// Gemini Flash output-to-input price ratio (`$0.60 / $0.15`).
const GEMINI_FLASH_OUTPUT_WEIGHT: f64 = 4.0;
/// Gemini long-context pricing cliff in tokens.
const GEMINI_LONG_CONTEXT_CLIFF: u64 = 200_000;
/// Default minimum live context tokens before BRT considers compacting.
const BRT_MIN_CONTEXT_TOKENS: u64 = 20_000;
/// Default post-compaction target context floor.
const BRT_MIN_POST_COMPACT_TOKENS: u64 = 8_000;
/// Default payback horizon in post-compaction turns for BRT evaluation.
pub const DEFAULT_BRT_PAYBACK_TURNS: u64 = 8;
/// One million tokens, used for USD/MTok conversion.
const TOKENS_PER_MTOK: f64 = 1_000_000.0;
/// Minimum observed turns before user-facing compaction advice can fire.
pub const ADVICE_MIN_TURNS: u64 = 3;
/// Minimum removable context tokens above the observed fixed floor for compaction advice.
pub const ADVICE_MIN_REMOVABLE_TOKENS: u64 = 24_000;
/// Minimum removable share (`25%`) of live context above the observed fixed floor.
pub const ADVICE_MIN_REMOVABLE_PCT: u64 = 25;
/// Minimum observed cache-hit percentage (`50%`) required to trust warm-cache payback assumptions.
pub const ADVICE_MIN_WARM_CACHE_HIT_PCT: f64 = 50.0;
/// Minimum payback horizon in turns required before recommending compaction.
pub const ADVICE_MIN_PAYBACK_HORIZON_TURNS: u64 = 2;
/// Maximum break-even turns allowed for non-speculative user-facing compaction advice.
pub const ADVICE_MAX_BREAK_EVEN_TURNS: f64 = 12.0;
/// Maximum share of `payback_turns` spent merely breaking even (`65%`).
pub const ADVICE_MAX_BREAK_EVEN_HORIZON_RATIO: f64 = 0.65;
/// Safety multiplier over the raw BRT margin to filter marginal recommendations.
pub const ADVICE_MARGIN_MULTIPLIER: f64 = 1.5;
/// Floor on net equivalent-token savings for warm-cache compaction advice.
pub const ADVICE_WARM_MIN_SAVINGS_EQ: f64 = 15_000.0;
/// Floor on net equivalent-token savings for cold-cache compaction advice.
pub const ADVICE_COLD_MIN_SAVINGS_EQ: f64 = 8_000.0;
/// Minimum net savings ratio (`10%`) relative to the baseline horizon cost.
pub const ADVICE_MIN_SAVINGS_RATIO: f64 = 0.10;
/// Percentage denominator used for integer percentage comparisons.
const PERCENT_DENOMINATOR: u64 = 100;

/// Compaction policy mode for interactive and staged sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutocompactMode {
    /// Existing provider-native behavior; no external telemetry or compaction triggers.
    #[default]
    Native,
    /// Collect passive per-turn telemetry and evaluate decisions without triggering compaction.
    Observe,
    /// Collect telemetry and configure a calibrated native threshold when supported.
    Adaptive,
}

impl AutocompactMode {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Observe => "observe",
            Self::Adaptive => "adaptive",
        }
    }

    /// Returns the less permissive of `self` and `cap` so project config can only downgrade.
    #[must_use]
    pub fn capped_by(self, cap: Self) -> Self {
        self.min(cap)
    }

    /// Whether passive telemetry collection is active in this mode.
    #[must_use]
    pub const fn collects_telemetry(self) -> bool {
        !matches!(self, Self::Native)
    }
}

impl fmt::Display for AutocompactMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for AutocompactMode {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "native" => Ok(Self::Native),
            "observe" => Ok(Self::Observe),
            "adaptive" => Ok(Self::Adaptive),
            _ => Err(format!(
                "invalid autocompact mode '{raw}'; expected native, observe or adaptive"
            )),
        }
    }
}

/// How cost was obtained for a turn or session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CostBasis {
    /// Direct billed USD reported by the provider.
    Billed,
    /// Covered by a subscription; quota windows are the primary constraint.
    SubscriptionQuota,
    /// Estimated from token counts and public reference rates.
    Estimated,
    /// No cost signal available.
    #[default]
    Unknown,
}

/// Disjoint token accounting categories for a turn or aggregated summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Fresh input tokens not served from or written to cache.
    pub uncached_input: u64,
    /// Input tokens served from prefix/prompt cache.
    pub cache_read: u64,
    /// Input tokens written to cache with a 5-minute TTL.
    pub cache_write_5m: u64,
    /// Input tokens written to cache with a 1-hour TTL.
    pub cache_write_1h: u64,
    /// Input tokens written to cache when the provider does not report the TTL tier.
    pub cache_write_unknown: u64,
    /// Generated output tokens (excluding reasoning when broken out, or total output).
    pub output: u64,
    /// Reasoning/thinking output tokens reported separately or as part of output details.
    pub reasoning_output: u64,
}

impl TokenUsage {
    /// Total tokens written to prompt cache across all TTL tiers.
    #[must_use]
    pub const fn cache_write_total(&self) -> u64 {
        self.cache_write_5m
            .saturating_add(self.cache_write_1h)
            .saturating_add(self.cache_write_unknown)
    }

    /// Total input tokens processed (`uncached + cache_read + cache_write`).
    #[must_use]
    pub const fn total_input(&self) -> u64 {
        self.uncached_input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write_total())
    }

    /// Total input and output tokens.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.total_input().saturating_add(self.output)
    }

    /// Share of input tokens served from cache, in `0.0..=100.0`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn cache_hit_percent(&self) -> Option<f64> {
        let total = self.total_input();
        if total == 0 {
            return None;
        }
        Some((self.cache_read as f64 / total as f64) * PERCENT_SCALE)
    }

    /// Adds another turn's disjoint token counts into `self`.
    pub const fn add_assign(&mut self, other: &Self) {
        self.uncached_input = self.uncached_input.saturating_add(other.uncached_input);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write_5m = self.cache_write_5m.saturating_add(other.cache_write_5m);
        self.cache_write_1h = self.cache_write_1h.saturating_add(other.cache_write_1h);
        self.cache_write_unknown = self
            .cache_write_unknown
            .saturating_add(other.cache_write_unknown);
        self.output = self.output.saturating_add(other.output);
        self.reasoning_output = self.reasoning_output.saturating_add(other.reasoning_output);
    }

    /// Returns the saturating per-category delta `self - earlier`.
    #[must_use]
    pub const fn saturating_sub(&self, earlier: &Self) -> Self {
        Self {
            uncached_input: self.uncached_input.saturating_sub(earlier.uncached_input),
            cache_read: self.cache_read.saturating_sub(earlier.cache_read),
            cache_write_5m: self.cache_write_5m.saturating_sub(earlier.cache_write_5m),
            cache_write_1h: self.cache_write_1h.saturating_sub(earlier.cache_write_1h),
            cache_write_unknown: self
                .cache_write_unknown
                .saturating_sub(earlier.cache_write_unknown),
            output: self.output.saturating_sub(earlier.output),
            reasoning_output: self
                .reasoning_output
                .saturating_sub(earlier.reasoning_output),
        }
    }

    /// Equivalent input-token units weighted by standard asymmetric API pricing.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn equivalent_cost_units(&self) -> f64 {
        let write_5m_or_unknown = self.cache_write_5m.saturating_add(self.cache_write_unknown);
        (self.uncached_input as f64) * WEIGHT_UNCACHED_INPUT
            + (self.cache_read as f64) * WEIGHT_CACHE_READ
            + (write_5m_or_unknown as f64) * WEIGHT_CACHE_WRITE_5M
            + (self.cache_write_1h as f64) * WEIGHT_CACHE_WRITE_1H
            + (self.output as f64) * WEIGHT_OUTPUT
    }
}

/// Live context window occupancy at the end of a turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextOccupancy {
    /// Tokens currently occupying the active context window.
    pub context_tokens: u64,
    /// Maximum context window size when reported by the provider.
    pub context_window: Option<u64>,
}

impl ContextOccupancy {
    /// Context occupancy percentage in `0..=100` when `context_window` is known and positive.
    #[must_use]
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        clippy::cast_precision_loss
    )]
    pub fn percent(&self) -> Option<u8> {
        let window = self.context_window.filter(|&w| w > 0)?;
        let pct = ((self.context_tokens as f64 / window as f64) * PERCENT_SCALE)
            .round()
            .clamp(0.0, PERCENT_SCALE);
        Some(pct as u8)
    }
}

/// Latency measurements for a single turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnTiming {
    /// Time to first token in milliseconds.
    pub ttft_ms: Option<u64>,
    /// Total turn duration in milliseconds.
    pub duration_ms: Option<u64>,
}

/// Single observed turn record (contains identifiers and numbers only, never prompt text).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TurnRecord {
    pub timestamp: DateTime<Utc>,
    pub account_id: AccountId,
    pub provider: ProviderKind,
    pub session_id: Option<String>,
    pub model: Option<String>,
    pub usage: TokenUsage,
    pub context: Option<ContextOccupancy>,
    pub timing: Option<TurnTiming>,
    pub reported_cost_usd: Option<f64>,
    pub cost_basis: CostBasis,
}

/// One turn's telemetry snapshot in a session timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTurnPoint {
    /// 1-based turn index in the session.
    pub turn: u64,
    pub timestamp: Option<DateTime<Utc>>,
    pub usage: TokenUsage,
    pub context: Option<ContextOccupancy>,
    /// True when live context dropped sharply from the previous turn (compaction).
    pub compacted: bool,
    /// True when the provider explicitly marked this turn as a compaction/summarization call
    /// rather than a normal post-compaction assistant turn (e.g. `OpenCode` `summary: true`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_summary_turn: bool,
}

/// First valid context reading after a confirmed native compaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeCompactionObservation {
    pub model: String,
    pub cli_version: String,
    pub context_window: u64,
    pub residual_tokens: u64,
    /// Largest subsequent increase between readings for this model and window.
    pub turn_growth_tokens: u64,
}

/// Minimum number of confirmed compacted windows needed before overriding native defaults.
const MIN_NATIVE_COMPACTION_OBSERVATIONS: usize = 2;
/// Number of observed growth steps to leave above the post-compaction context.
const POST_COMPACTION_GROWTH_STEPS: u64 = 3;
/// Minimum headroom above compacted context, as a percentage of the effective window.
const POST_COMPACTION_HEADROOM_PCT: u64 = 5;
/// Minimum space reserved above the trigger for input and output.
const NATIVE_WINDOW_RESERVE_PCT: u64 = 8;
/// Percentage denominator for native threshold arithmetic.
const WINDOW_PERCENT: u64 = 100;

impl ModelTelemetryProfile {
    /// Bounds the BRT threshold using observed residual context and subsequent growth.
    #[must_use]
    pub fn calibrated_native_limit<'a>(
        &self,
        observations: impl IntoIterator<Item = &'a NativeCompactionObservation>,
    ) -> Option<u64> {
        let window = self.context_window;
        let mut residual = 0;
        let mut growth = 0;
        let mut count = 0;
        for sample in observations {
            if sample.context_window != window || !(1..window).contains(&sample.residual_tokens) {
                continue;
            }
            count += 1;
            residual = residual.max(sample.residual_tokens);
            growth = growth.max(sample.turn_growth_tokens);
        }
        if count < MIN_NATIVE_COMPACTION_OBSERVATIONS {
            return None;
        }
        let headroom = growth.saturating_mul(POST_COMPACTION_GROWTH_STEPS).max(
            window
                .saturating_mul(POST_COMPACTION_HEADROOM_PCT)
                .div_ceil(WINDOW_PERCENT),
        );
        let reserve = growth.max(
            window
                .saturating_mul(NATIVE_WINDOW_RESERVE_PCT)
                .div_ceil(WINDOW_PERCENT),
        );
        let floor = residual.saturating_add(headroom);
        let ceiling = window.saturating_sub(reserve);
        if floor > ceiling {
            return None;
        }
        Some(self.warm_trigger_tokens()?.clamp(floor, ceiling))
    }
}

/// Aggregated telemetry for one provider session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTelemetrySummary {
    pub session_id: String,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_version: Option<String>,
    #[serde(default)]
    pub parser_revision: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
    pub last_activity: Option<DateTime<Utc>>,
    pub turns: u64,
    pub usage: TokenUsage,
    pub latest_context: Option<ContextOccupancy>,
    pub avg_ttft_ms: Option<u64>,
    pub reported_cost_usd: Option<f64>,
    #[serde(default)]
    pub turn_history: Vec<SessionTurnPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_compactions: Vec<NativeCompactionObservation>,
    /// Numeric tool, MCP server, and skill token attribution observed in this session.
    #[serde(
        default,
        skip_serializing_if = "crate::telemetry_overhead::DynamicContextAttribution::is_empty"
    )]
    pub attribution: crate::telemetry_overhead::DynamicContextAttribution,
}

impl SessionTelemetrySummary {
    /// Appends one observed turn, updating totals, latest context, and compaction markers.
    pub fn record_turn(
        &mut self,
        timestamp: Option<DateTime<Utc>>,
        usage: TokenUsage,
        context: Option<ContextOccupancy>,
    ) {
        self.record_turn_with_kind(timestamp, usage, context, false);
    }

    /// Appends one observed turn, optionally marking it as a provider summarization call.
    pub fn record_turn_with_kind(
        &mut self,
        timestamp: Option<DateTime<Utc>>,
        usage: TokenUsage,
        context: Option<ContextOccupancy>,
        is_summary_turn: bool,
    ) {
        let compacted = match (self.latest_context, context) {
            (Some(prev), Some(cur)) if prev.context_tokens >= COMPACTION_MIN_PRIOR_TOKENS => {
                cur.context_tokens
                    .saturating_mul(COMPACTION_DROP_DENOMINATOR)
                    <= prev
                        .context_tokens
                        .saturating_mul(COMPACTION_DROP_NUMERATOR)
            }
            _ => false,
        };
        self.usage.add_assign(&usage);
        self.turns = self.turns.saturating_add(1);
        if context.is_some_and(|ctx| ctx.context_tokens > 0) {
            self.latest_context = context;
        }
        if let Some(ts) = timestamp {
            if self.started_at.is_none() {
                self.started_at = Some(ts);
            }
            self.last_activity = Some(ts);
        }
        self.turn_history.push(SessionTurnPoint {
            turn: self.turns,
            timestamp,
            usage,
            context,
            compacted,
            is_summary_turn,
        });
    }

    /// Cleans heuristic compaction flags in [`Self::turn_history`] after parsing completes:
    ///
    /// - Moves compaction markers off `is_summary_turn` calls onto the next real turn so the
    ///   post-compaction floor reflects the conversation rather than the summarizer prompt.
    /// - Clears transient rebound drops where context returns to `>= 85%` of the pre-drop size
    ///   within two turns (e.g. parallel subagent or branch switches).
    /// - Clears high-hit (`>= 85%`) drops when no native compaction was confirmed (rewinds).
    pub fn sanitize_compactions(&mut self) {
        let len = self.turn_history.len();
        if len < 2 {
            return;
        }
        let has_native = !self.native_compactions.is_empty();
        // 1. Shift compaction flag off explicit summary calls onto the first non-summary turn.
        let mut idx = 0;
        while idx < len {
            if self.turn_history[idx].is_summary_turn && self.turn_history[idx].compacted {
                self.turn_history[idx].compacted = false;
                if let Some(next_real) = ((idx + 1)..len).find(|&j| {
                    !self.turn_history[j].is_summary_turn
                        && self.turn_history[j]
                            .context
                            .is_some_and(|c| c.context_tokens > 0)
                }) {
                    self.turn_history[next_real].compacted = true;
                }
            }
            idx += 1;
        }
        // 2. Clear rebound false positives and high-hit non-native rewind drops.
        for i in 1..len {
            if !self.turn_history[i].compacted {
                continue;
            }
            let pre_ctx = self.turn_history[..i]
                .iter()
                .rev()
                .find(|p| !p.is_summary_turn && p.context.is_some_and(|c| c.context_tokens > 0))
                .and_then(|p| p.context.map(|c| c.context_tokens))
                .unwrap_or(0);
            if pre_ctx == 0 {
                continue;
            }
            let rebounded = ((i + 1)..len.min(i + 1 + COMPACTION_REBOUND_LOOKAHEAD)).any(|j| {
                self.turn_history[j].context.is_some_and(|c| {
                    c.context_tokens
                        .saturating_mul(COMPACTION_REBOUND_DENOMINATOR)
                        >= pre_ctx.saturating_mul(COMPACTION_REBOUND_NUMERATOR)
                })
            });
            let high_hit_rewind = !has_native
                && self.turn_history[i]
                    .usage
                    .cache_hit_percent()
                    .is_some_and(|hit| hit >= COMPACTION_HIGH_HIT_REWIND_PCT);
            if rebounded || high_hit_rewind {
                self.turn_history[i].compacted = false;
            }
        }
    }

    /// Counts `(idle_ttl_misses, spontaneous_evictions)` across [`Self::turn_history`].
    #[must_use]
    pub fn cache_miss_counts(&self, provider_ttl_secs: u64) -> (u64, u64) {
        use crate::telemetry_provenance::CacheMissKind;
        let mut idle_misses = 0u64;
        let mut spontaneous = 0u64;
        for (i, turn) in self.turn_history.iter().enumerate() {
            let prev = i.checked_sub(1).and_then(|idx| self.turn_history.get(idx));
            match CacheMissKind::classify(turn, prev, provider_ttl_secs) {
                CacheMissKind::IdleTtlExpiry => idle_misses = idle_misses.saturating_add(1),
                CacheMissKind::SpontaneousEviction => spontaneous = spontaneous.saturating_add(1),
                CacheMissKind::None
                | CacheMissKind::ColdSessionStart
                | CacheMissKind::PostCompaction => {}
            }
        }
        (idle_misses, spontaneous)
    }

    /// Partitions all input tokens in [`Self::turn_history`] across empirical context bands.
    #[must_use]
    pub fn context_band_tokens(&self) -> crate::telemetry_provenance::ContextBandTokens {
        let mut bands = crate::telemetry_provenance::ContextBandTokens::default();
        for turn in &self.turn_history {
            let input = turn.usage.total_input();
            let ctx = turn.context.map_or(input, |c| c.context_tokens);
            if input > 0 {
                bands.record(ctx, input);
            }
        }
        bands
    }

    /// Number of compaction drops observed in [`Self::turn_history`].
    #[must_use]
    pub fn compaction_count(&self) -> usize {
        self.turn_history
            .iter()
            .filter(|point| point.compacted)
            .count()
    }

    /// Context token count recorded at the latest observed compaction drop.
    ///
    /// When the compaction marker itself is a summary-only turn (such as `agy`'s
    /// `CHECKPOINT` entry, which records only the compacted summary without the
    /// fixed system prompt / tool definitions), prefer the first subsequent real
    /// turn so the fixed non-compactable floor reflects the actual post-compaction
    /// prompt size.
    #[must_use]
    pub fn latest_post_compact_tokens(&self) -> Option<u64> {
        let idx = self
            .turn_history
            .iter()
            .rposition(|point| point.compacted)?;
        let compacted = &self.turn_history[idx];
        if compacted.is_summary_turn
            && let Some(first_real) = self.turn_history[idx + 1..]
                .iter()
                .find(|point| !point.is_summary_turn)
                .and_then(|point| point.context.map(|ctx| ctx.context_tokens))
                .filter(|&tokens| tokens > 0)
        {
            return Some(first_real);
        }
        compacted
            .context
            .map(|ctx| ctx.context_tokens)
            .filter(|&tokens| tokens > 0)
    }

    /// Fixed non-compactable context floor observed in this session (post-compaction
    /// floor if compacted, otherwise the initial passive floor once >= 2 turns exist).
    #[must_use]
    pub fn observed_fixed_floor_tokens(&self) -> Option<u64> {
        if let Some(post) = self.latest_post_compact_tokens() {
            return Some(post);
        }
        if self.turn_history.len() < 2 {
            return None;
        }
        self.turn_history
            .iter()
            .filter_map(|point| point.context.map(|ctx| ctx.context_tokens))
            .filter(|&tokens| tokens > 0)
            .min()
    }

    fn observed_growth_and_last_spike(&self) -> (u64, u64) {
        let mut positive_deltas = Vec::new();
        let mut last_spike = 0_u64;
        for pair in self.turn_history.windows(2) {
            if pair[1].compacted {
                last_spike = 0;
                continue;
            }
            let (Some(prev), Some(cur)) = (pair[0].context, pair[1].context) else {
                continue;
            };
            let delta = cur.context_tokens.saturating_sub(prev.context_tokens);
            last_spike = delta;
            if delta > 0 {
                positive_deltas.push(delta);
            }
        }
        if positive_deltas.is_empty() {
            return (0, last_spike);
        }
        positive_deltas.sort_unstable();
        let median = positive_deltas[positive_deltas.len() / 2];
        (median, last_spike)
    }

    /// Evaluates the analytical BRT compaction criterion against the latest turn of this session.
    #[must_use]
    pub fn evaluate_brt(
        &self,
        now: DateTime<Utc>,
        payback_turns: u64,
        cfg: &BrtConfig,
    ) -> Option<CompactionDecision> {
        let ctx = self.latest_context?;
        let idle_secs = self
            .last_activity
            .and_then(|ts| now.signed_duration_since(ts).to_std().ok())
            .map_or(0, |dur| dur.as_secs());
        let input = BrtInput {
            live_context_tokens: ctx.context_tokens,
            idle_secs,
            payback_turns,
            at_safe_boundary: true,
            in_repair_loop: false,
            has_cache_metrics: self.usage.cache_hit_percent().is_some(),
            has_lossless_fallback: true,
        };
        let (observed_growth, last_spike) = self.observed_growth_and_last_spike();
        Some(evaluate_compaction_with_floor(
            &input,
            cfg,
            self.observed_fixed_floor_tokens(),
            observed_growth,
            last_spike,
            ctx.context_window,
        ))
    }

    /// Evaluates BRT using a resolved per-provider/per-model [`ModelTelemetryProfile`],
    /// applying long-context cliff scaling and minimum cacheable-token guards.
    #[must_use]
    pub fn evaluate_brt_with_profile(
        &self,
        now: DateTime<Utc>,
        profile: &ModelTelemetryProfile,
    ) -> Option<CompactionDecision> {
        let ctx = self.latest_context?;
        if ctx.context_tokens < profile.min_cache_tokens {
            return Some(CompactionDecision::Defer {
                reason: DeferReason::ContextTooSmall,
                expected_delta_units: 0.0,
                break_even_turns: None,
                cache_cold: false,
            });
        }
        let cfg = BrtConfig::from_profile(profile, ctx.context_tokens);
        self.evaluate_brt(now, profile.payback_turns, &cfg)
    }

    /// Evaluates conservative user-facing compaction advice for status bars and summaries.
    ///
    /// Suppresses marginal, insufficient-evidence, and speculative-payback cases so default
    /// status bars only surface clearly actionable advice.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn evaluate_compaction_advice(
        &self,
        now: DateTime<Utc>,
        profile: &ModelTelemetryProfile,
    ) -> Option<CompactionAdvice> {
        let ctx = self.latest_context?;
        let raw_decision = self.evaluate_brt_with_profile(now, profile)?;
        let CompactionDecision::Compact {
            expected_delta_units,
            break_even_turns,
            cache_cold,
        } = raw_decision
        else {
            let reason = match raw_decision {
                CompactionDecision::Defer { reason, .. } => {
                    CompactionAdviceSuppression::Deferred(reason)
                }
                CompactionDecision::Compact { .. } => unreachable!(),
            };
            return Some(CompactionAdvice::Suppress {
                reason,
                raw_decision,
            });
        };

        let suppress = |reason| {
            Some(CompactionAdvice::Suppress {
                reason,
                raw_decision,
            })
        };

        if self.turns < ADVICE_MIN_TURNS {
            return suppress(CompactionAdviceSuppression::InsufficientHistory);
        }
        let Some(observed_floor) = self.observed_fixed_floor_tokens() else {
            return suppress(CompactionAdviceSuppression::InsufficientHistory);
        };

        let live = ctx.context_tokens;
        let removable_tokens = live.saturating_sub(observed_floor);
        if removable_tokens < ADVICE_MIN_REMOVABLE_TOKENS
            || removable_tokens.saturating_mul(PERCENT_DENOMINATOR)
                < live.saturating_mul(ADVICE_MIN_REMOVABLE_PCT)
        {
            return suppress(CompactionAdviceSuppression::InsufficientRemovableContext);
        }

        let calibrated_trigger = if cache_cold {
            profile.cold_trigger_tokens
        } else {
            profile.warm_trigger_tokens
        };
        if calibrated_trigger.is_some_and(|trigger| live < trigger) {
            return suppress(CompactionAdviceSuppression::BelowCalibratedTrigger);
        }

        if !cache_cold
            && self
                .usage
                .cache_hit_percent()
                .is_none_or(|hit| hit < ADVICE_MIN_WARM_CACHE_HIT_PCT)
        {
            return suppress(CompactionAdviceSuppression::UnreliableCacheHitRate);
        }

        let horizon_turns = profile.payback_turns as f64;
        if !break_even_turns.is_finite()
            || break_even_turns <= 0.0
            || profile.payback_turns < ADVICE_MIN_PAYBACK_HORIZON_TURNS
            || break_even_turns > ADVICE_MAX_BREAK_EVEN_TURNS
            || break_even_turns > horizon_turns * ADVICE_MAX_BREAK_EVEN_HORIZON_RATIO
            || break_even_turns > (self.turns as f64)
        {
            return suppress(CompactionAdviceSuppression::SpeculativePayback);
        }

        let cfg = BrtConfig::from_profile(profile, live);
        let min_eq = if cache_cold {
            (cfg.cold_min_savings_eq * ADVICE_MARGIN_MULTIPLIER).max(ADVICE_COLD_MIN_SAVINGS_EQ)
        } else {
            (cfg.warm_min_savings_eq * ADVICE_MARGIN_MULTIPLIER).max(ADVICE_WARM_MIN_SAVINGS_EQ)
        };
        let baseline_horizon_eq = (live as f64) * horizon_turns;
        let savings_ratio = if baseline_horizon_eq > 0.0 {
            expected_delta_units / baseline_horizon_eq
        } else {
            0.0
        };
        if !expected_delta_units.is_finite()
            || expected_delta_units < min_eq
            || savings_ratio < ADVICE_MIN_SAVINGS_RATIO
        {
            return suppress(CompactionAdviceSuppression::MarginalSavings);
        }

        Some(CompactionAdvice::Compact {
            expected_delta_units,
            estimated_savings_usd: raw_decision.estimated_savings_usd(profile),
            break_even_turns,
            cache_cold,
            removable_tokens,
        })
    }
}

/// Canonical provider/model telemetry, cache, and pricing profile.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ModelTelemetryProfile {
    pub context_window: u64,
    pub long_context_cliff: Option<u64>,
    pub long_context_input_mult: f64,
    pub long_context_output_mult: f64,
    pub cache_ttl_secs: u64,
    pub min_cache_tokens: u64,
    pub read_weight: f64,
    pub write_weight: f64,
    pub output_weight: f64,
    pub input_usd_per_mtok: f64,
    pub output_usd_per_mtok: f64,
    pub warm_min_savings_eq: f64,
    pub cold_min_savings_eq: f64,
    pub payback_turns: u64,
    /// Optional empirically calibrated warm-cache compaction trigger in tokens.
    /// When set, takes precedence over the analytical BRT scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_trigger_tokens: Option<u64>,
    /// Optional empirically calibrated cold-cache compaction trigger in tokens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cold_trigger_tokens: Option<u64>,
}

impl Default for ModelTelemetryProfile {
    fn default() -> Self {
        Self {
            context_window: 200_000,
            long_context_cliff: None,
            long_context_input_mult: 1.0,
            long_context_output_mult: 1.0,
            cache_ttl_secs: 300,
            min_cache_tokens: 1_024,
            read_weight: WEIGHT_CACHE_READ,
            write_weight: WEIGHT_CACHE_WRITE_5M,
            output_weight: WEIGHT_OUTPUT,
            input_usd_per_mtok: 2.0,
            output_usd_per_mtok: 10.0,
            warm_min_savings_eq: 10_000.0,
            cold_min_savings_eq: 2_000.0,
            payback_turns: DEFAULT_BRT_PAYBACK_TURNS,
            warm_trigger_tokens: None,
            cold_trigger_tokens: None,
        }
    }
}

/// Optional user overrides for a specific `<provider>/<model>` profile in `config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelProfileOverride {
    /// Optional per-model autocompact mode override (`native`, `observe`, or `adaptive`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<AutocompactMode>,
    /// True when this entry was written by auto-calibration rather than manual user edits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_calibrated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_context_cliff: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_context_input_mult: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_context_output_mult: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_ttl_secs: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_cache_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_weight: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub write_weight: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_weight: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_usd_per_mtok: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_usd_per_mtok: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warm_min_savings_eq: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cold_min_savings_eq: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payback_turns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warm_trigger_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cold_trigger_tokens: Option<u64>,
}

impl ModelProfileOverride {
    /// Applies any overridden fields on top of `base`.
    #[must_use]
    pub fn apply_to(&self, base: &ModelTelemetryProfile) -> ModelTelemetryProfile {
        ModelTelemetryProfile {
            context_window: self.context_window.unwrap_or(base.context_window),
            long_context_cliff: self.long_context_cliff.or(base.long_context_cliff),
            long_context_input_mult: self
                .long_context_input_mult
                .unwrap_or(base.long_context_input_mult),
            long_context_output_mult: self
                .long_context_output_mult
                .unwrap_or(base.long_context_output_mult),
            cache_ttl_secs: self.cache_ttl_secs.unwrap_or(base.cache_ttl_secs),
            min_cache_tokens: self.min_cache_tokens.unwrap_or(base.min_cache_tokens),
            read_weight: self.read_weight.unwrap_or(base.read_weight),
            write_weight: self.write_weight.unwrap_or(base.write_weight),
            output_weight: self.output_weight.unwrap_or(base.output_weight),
            input_usd_per_mtok: self.input_usd_per_mtok.unwrap_or(base.input_usd_per_mtok),
            output_usd_per_mtok: self.output_usd_per_mtok.unwrap_or(base.output_usd_per_mtok),
            warm_min_savings_eq: self.warm_min_savings_eq.unwrap_or(base.warm_min_savings_eq),
            cold_min_savings_eq: self.cold_min_savings_eq.unwrap_or(base.cold_min_savings_eq),
            payback_turns: self.payback_turns.unwrap_or(base.payback_turns),
            warm_trigger_tokens: self.warm_trigger_tokens.or(base.warm_trigger_tokens),
            cold_trigger_tokens: self.cold_trigger_tokens.or(base.cold_trigger_tokens),
        }
    }

    /// True when no field has been overridden.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.mode.is_none()
            && self.context_window.is_none()
            && self.long_context_cliff.is_none()
            && self.long_context_input_mult.is_none()
            && self.long_context_output_mult.is_none()
            && self.cache_ttl_secs.is_none()
            && self.min_cache_tokens.is_none()
            && self.read_weight.is_none()
            && self.write_weight.is_none()
            && self.output_weight.is_none()
            && self.input_usd_per_mtok.is_none()
            && self.output_usd_per_mtok.is_none()
            && self.warm_min_savings_eq.is_none()
            && self.cold_min_savings_eq.is_none()
            && self.payback_turns.is_none()
            && self.warm_trigger_tokens.is_none()
            && self.cold_trigger_tokens.is_none()
    }
}

/// Canonical `provider/model` key for per-model overrides.
#[must_use]
pub fn model_profile_key(provider: ProviderKind, model: &str) -> String {
    format!("{provider}/{}", model.trim())
}

/// Built-in researched defaults (2026) per provider and model tier.
#[must_use]
pub fn default_model_profile(provider: ProviderKind, model: Option<&str>) -> ModelTelemetryProfile {
    let lower = model.unwrap_or_default().to_ascii_lowercase();
    match provider {
        ProviderKind::Claude => claude_model_profile(&lower),
        ProviderKind::Codex => codex_model_profile(&lower),
        ProviderKind::Agy => agy_model_profile(&lower),
        ProviderKind::Opencode | ProviderKind::Copilot => ModelTelemetryProfile::default(),
    }
}

fn claude_model_profile(lower: &str) -> ModelTelemetryProfile {
    let base = ModelTelemetryProfile {
        context_window: 1_000_000,
        cache_ttl_secs: CLAUDE_ONE_HOUR_CACHE_TTL_SECS,
        min_cache_tokens: 1_024,
        read_weight: 0.05,
        write_weight: WEIGHT_CACHE_WRITE_1H,
        output_weight: 5.0,
        input_usd_per_mtok: 2.0,
        output_usd_per_mtok: 10.0,
        ..ModelTelemetryProfile::default()
    };
    if lower.contains("opus") {
        ModelTelemetryProfile {
            input_usd_per_mtok: 4.0,
            output_usd_per_mtok: 20.0,
            ..base
        }
    } else if lower.contains("haiku") {
        ModelTelemetryProfile {
            context_window: 200_000,
            long_context_cliff: Some(100_000),
            long_context_input_mult: 5.0,
            long_context_output_mult: 5.0,
            min_cache_tokens: 2_048,
            read_weight: 0.10,
            input_usd_per_mtok: 0.10,
            output_usd_per_mtok: 0.50,
            ..base
        }
    } else {
        base
    }
}

fn codex_model_profile(lower: &str) -> ModelTelemetryProfile {
    let base = ModelTelemetryProfile {
        context_window: 400_000,
        long_context_cliff: Some(272_000),
        long_context_input_mult: 2.0,
        long_context_output_mult: 1.5,
        cache_ttl_secs: 1_800,
        min_cache_tokens: 1_024,
        read_weight: 0.10,
        write_weight: WEIGHT_UNCACHED_INPUT,
        output_weight: 5.0,
        input_usd_per_mtok: 2.0,
        output_usd_per_mtok: 10.0,
        ..ModelTelemetryProfile::default()
    };
    if lower.contains("gpt-6-luna")
        || lower.contains("gpt-6-sol")
        || lower.contains("gpt-6.2-astra")
    {
        ModelTelemetryProfile {
            context_window: 258_400,
            long_context_cliff: None,
            ..base
        }
    } else if lower.contains("gpt-6.2-sol") {
        ModelTelemetryProfile {
            context_window: 475_000,
            ..base
        }
    } else {
        base
    }
}

fn agy_model_profile(lower: &str) -> ModelTelemetryProfile {
    let is_gemini_3 = lower.contains("gemini-3") || lower.contains("gemini-2");
    let base = ModelTelemetryProfile {
        context_window: 1_000_000,
        long_context_cliff: Some(GEMINI_LONG_CONTEXT_CLIFF),
        long_context_input_mult: 2.0,
        long_context_output_mult: 1.5,
        cache_ttl_secs: AGY_EMPIRICAL_CACHE_TTL_SECS,
        min_cache_tokens: 4_096,
        read_weight: if is_gemini_3 {
            WEIGHT_CACHE_READ
        } else {
            GEMINI_4_CACHE_READ_WEIGHT
        },
        write_weight: WEIGHT_UNCACHED_INPUT,
        output_weight: GEMINI_4_OUTPUT_WEIGHT,
        input_usd_per_mtok: 1.25,
        output_usd_per_mtok: 10.0,
        ..ModelTelemetryProfile::default()
    };
    if lower.contains("flash") {
        ModelTelemetryProfile {
            long_context_cliff: None,
            long_context_input_mult: 1.0,
            long_context_output_mult: 1.0,
            output_weight: GEMINI_FLASH_OUTPUT_WEIGHT,
            input_usd_per_mtok: 0.15,
            output_usd_per_mtok: 0.60,
            ..base
        }
    } else {
        base
    }
}

impl BrtConfig {
    /// Builds a [`BrtConfig`] from `profile`, scaling weights when `live_context_tokens`
    /// exceeds `profile.long_context_cliff`.
    #[must_use]
    pub fn from_profile(profile: &ModelTelemetryProfile, live_context_tokens: u64) -> Self {
        let over_cliff = profile
            .long_context_cliff
            .is_some_and(|cliff| live_context_tokens > cliff);
        let in_mult = if over_cliff {
            profile.long_context_input_mult
        } else {
            1.0
        };
        let out_mult = if over_cliff {
            profile.long_context_output_mult
        } else {
            1.0
        };
        Self {
            read_weight: profile.read_weight * in_mult,
            write_weight: profile.write_weight * in_mult,
            output_weight: profile.output_weight * out_mult,
            provider_ttl_secs: profile.cache_ttl_secs,
            warm_min_savings_eq: profile.warm_min_savings_eq,
            cold_min_savings_eq: profile.cold_min_savings_eq,
            ..Self::default()
        }
    }
}

impl CompactionDecision {
    /// Estimated net USD saving when BRT recommends compacting, using `profile.input_usd_per_mtok`.
    #[must_use]
    pub fn estimated_savings_usd(&self, profile: &ModelTelemetryProfile) -> Option<f64> {
        match self {
            Self::Compact {
                expected_delta_units,
                ..
            } if profile.input_usd_per_mtok > 0.0 => {
                Some((*expected_delta_units * profile.input_usd_per_mtok) / TOKENS_PER_MTOK)
            }
            _ => None,
        }
    }

    /// Break-even turns estimated by BRT, if computed.
    #[must_use]
    pub const fn break_even_turns(&self) -> Option<f64> {
        match self {
            Self::Compact {
                break_even_turns, ..
            } => Some(*break_even_turns),
            Self::Defer {
                break_even_turns, ..
            } => *break_even_turns,
        }
    }
}

/// One context-occupancy sample on the BRT preview curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrtCurvePoint {
    pub pct: u64,
    pub live_tokens: u64,
    pub warm: CompactionDecision,
    pub cold: CompactionDecision,
}

/// Analytical BRT preview across context occupancy levels for a [`ModelTelemetryProfile`].
#[derive(Debug, Clone, PartialEq)]
pub struct BrtPreviewSummary {
    pub points: Vec<BrtCurvePoint>,
    pub warm_trigger_pct: Option<u64>,
    pub cold_trigger_pct: Option<u64>,
    pub estimated_turns_per_cycle: Option<u64>,
}

/// One turn in the 40-turn synchronized context and cumulative-cost simulation (Figura 5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BrtSimulationTurn {
    pub turn: usize,
    pub base_ctx_k: f64,
    pub compact_ctx_k: f64,
    pub base_cum_k_eq: f64,
    pub compact_cum_k_eq: f64,
    pub compacted: bool,
    pub brt_warning: bool,
}

/// Synchronized 40-turn BRT simulation comparing `Compact` vs `No compact` for one model profile.
#[derive(Debug, Clone, PartialEq)]
pub struct BrtSimulation {
    pub mode: AutocompactMode,
    pub turns: Vec<BrtSimulationTurn>,
    pub crossover_turn: Option<f64>,
    pub crossover_base_ctx_k: Option<f64>,
    pub crossover_cost_k_eq: Option<f64>,
    pub savings_pct_at_end: f64,
    pub savings_usd_at_end: Option<f64>,
    pub compaction_count: usize,
    pub warning_count: usize,
    pub cliff_k: Option<f64>,
}

/// Typical context growth per turn used for frequency intuition in the settings preview.
const PREVIEW_TOKENS_PER_TURN: u64 = 8_000;
/// Step size (in percent) when scanning for the minimum warm/cold BRT trigger percentage.
const PREVIEW_SCAN_STEP_PCT: usize = 2;
/// Fine scan step divisor (200 steps = 0.5% resolution) for exact trigger token estimation.
const TRIGGER_SCAN_STEPS: u64 = 200;
/// Post-compaction retention divisor (`1 / 4` = `0.25`) for preview cycle estimation.
const PREVIEW_POST_COMPACT_DIVISOR: u64 = 4;
/// Fixed prompt floor (CLI + rules + MCP + skills) used in the synchronized 40-turn simulation.
const SIM_FLOOR_TOKENS: u64 = 18_000;
/// Conversation context growth per turn in the synchronized simulation (`7.5k` tokens/turn).
const SIM_GROWTH_PER_TURN: u64 = 7_500;
/// Mid-session pause in seconds (`10 min`) at `total_turns / 2` so `cache_ttl_secs` and `cold_margin_units` take effect.
const SIM_MID_SESSION_IDLE_SECS: u64 = 600;
/// Native compaction threshold percentage (`92%` of `context_window`).
const SIM_NATIVE_CAP_PCT: u64 = 92;
/// Average generated output tokens per turn in the synchronized simulation.
const SIM_OUTPUT_PER_TURN: f64 = 1_000.0;

impl ModelTelemetryProfile {
    /// Evaluates BRT analytically at explicit `live_tokens` and `idle_secs`.
    fn evaluate_at(&self, live_tokens: u64, idle_secs: u64) -> CompactionDecision {
        let cfg = BrtConfig::from_profile(self, live_tokens);
        evaluate_compaction(
            &BrtInput {
                live_context_tokens: live_tokens,
                idle_secs,
                payback_turns: self.payback_turns,
                at_safe_boundary: true,
                in_repair_loop: false,
                has_cache_metrics: true,
                has_lossless_fallback: true,
            },
            &cfg,
        )
    }

    /// Smallest live context token count where warm-cache compaction is recommended.
    ///
    /// Returns the calibrated [`Self::warm_trigger_tokens`] override when configured;
    /// otherwise scans the analytical BRT curve.
    #[must_use]
    pub fn warm_trigger_tokens(&self) -> Option<u64> {
        if let Some(calibrated) = self.warm_trigger_tokens.filter(|&t| t > 0) {
            return Some(calibrated);
        }
        let window = self.context_window.max(BRT_MIN_CONTEXT_TOKENS);
        (1..=TRIGGER_SCAN_STEPS).find_map(|step| {
            let live_tokens = window
                .saturating_mul(step)
                .div_ceil(TRIGGER_SCAN_STEPS)
                .max(BRT_MIN_CONTEXT_TOKENS);
            matches!(
                self.evaluate_at(live_tokens, 0),
                CompactionDecision::Compact { .. }
            )
            .then_some(live_tokens)
        })
    }

    /// Evaluates warm and cold BRT decisions at each `sample_pcts` level plus trigger points.
    #[must_use]
    pub fn preview_brt(&self, sample_pcts: &[u64]) -> BrtPreviewSummary {
        let window = self.context_window.max(BRT_MIN_CONTEXT_TOKENS);
        let cold_idle = self.cache_ttl_secs.saturating_add(1);
        let points = sample_pcts
            .iter()
            .map(|&pct| {
                let live_tokens = window.saturating_mul(pct) / 100;
                BrtCurvePoint {
                    pct,
                    live_tokens,
                    warm: self.evaluate_at(live_tokens, 0),
                    cold: self.evaluate_at(live_tokens, cold_idle),
                }
            })
            .collect();

        let mut warm_trigger_pct = None;
        let mut cold_trigger_pct = None;
        for pct in (PREVIEW_SCAN_STEP_PCT..=100).step_by(PREVIEW_SCAN_STEP_PCT) {
            let pct_u64 = pct as u64;
            let live_tokens = window.saturating_mul(pct_u64) / 100;
            if warm_trigger_pct.is_none()
                && matches!(
                    self.evaluate_at(live_tokens, 0),
                    CompactionDecision::Compact { .. }
                )
            {
                warm_trigger_pct = Some(pct_u64);
            }
            if cold_trigger_pct.is_none()
                && matches!(
                    self.evaluate_at(live_tokens, cold_idle),
                    CompactionDecision::Compact { .. }
                )
            {
                cold_trigger_pct = Some(pct_u64);
            }
        }

        let estimated_turns_per_cycle = warm_trigger_pct.map(|pct| {
            let trigger_tokens = window.saturating_mul(pct) / 100;
            let retained = trigger_tokens / PREVIEW_POST_COMPACT_DIVISOR;
            let growth = trigger_tokens.saturating_sub(retained.max(BRT_MIN_POST_COMPACT_TOKENS));
            growth.div_ceil(PREVIEW_TOKENS_PER_TURN).max(1)
        });

        BrtPreviewSummary {
            points,
            warm_trigger_pct,
            cold_trigger_pct,
            estimated_turns_per_cycle,
        }
    }

    /// Runs a synchronized `total_turns` simulation (Figura 5) comparing `mode` vs `No compact`.
    #[must_use]
    pub fn simulate_brt(&self, total_turns: usize, mode: AutocompactMode) -> BrtSimulation {
        self.simulate_brt_with(total_turns, mode, SIM_FLOOR_TOKENS, SIM_GROWTH_PER_TURN)
    }

    /// Runs a synchronized `total_turns` simulation using custom floor and per-turn growth tokens.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn simulate_brt_with(
        &self,
        total_turns: usize,
        mode: AutocompactMode,
        floor_tokens: u64,
        growth_per_turn: u64,
    ) -> BrtSimulation {
        let window = self.context_window.max(SIM_FLOOR_TOKENS);
        let floor = floor_tokens.max(1).min(window);
        let growth = growth_per_turn.max(1);
        let native_cap = (window * SIM_NATIVE_CAP_PCT) / 100;
        let pause_turn = total_turns / 2;
        let mut base_ctx = floor;
        let mut compact_ctx = floor;
        let mut base_cum_eq = 0.0_f64;
        let mut compact_cum_eq = 0.0_f64;
        let mut compaction_count = 0usize;
        let mut warning_count = 0usize;
        let mut turns = Vec::with_capacity(total_turns + 1);
        let mut crossover_turn = None;
        let mut crossover_base_ctx_k = None;
        let mut crossover_cost_k_eq = None;

        turns.push(BrtSimulationTurn {
            turn: 0,
            base_ctx_k: base_ctx as f64 / 1_000.0,
            compact_ctx_k: compact_ctx as f64 / 1_000.0,
            base_cum_k_eq: 0.0,
            compact_cum_k_eq: 0.0,
            compacted: false,
            brt_warning: false,
        });

        for t in 1..=total_turns {
            let idle_secs = if t == pause_turn {
                SIM_MID_SESSION_IDLE_SECS
            } else {
                0
            };
            base_ctx = base_ctx.saturating_add(growth).min(window);
            let prev_base_cum = base_cum_eq;
            base_cum_eq += Self::simulate_turn_cost_k(base_ctx, growth);

            compact_ctx = compact_ctx.saturating_add(growth).min(window);
            let prev_compact_cum = compact_cum_eq;
            let (next_ctx, step_cost_k, compacted, brt_warning) =
                self.simulate_compact_step(compact_ctx, floor, growth, native_cap, idle_secs, mode);
            if compacted {
                compaction_count += 1;
            }
            if brt_warning {
                warning_count += 1;
            }
            compact_ctx = next_ctx;
            compact_cum_eq += step_cost_k;

            if compaction_count > 0
                && crossover_turn.is_none()
                && compact_cum_eq < base_cum_eq
                && prev_compact_cum >= prev_base_cum
            {
                let d0 = prev_compact_cum - prev_base_cum;
                let d1 = base_cum_eq - compact_cum_eq;
                let frac = if (d0 + d1) > 0.0 {
                    (d0 / (d0 + d1)).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                crossover_turn = Some((t - 1) as f64 + frac);
                let prev_base_k = base_ctx.saturating_sub(growth) as f64 / 1_000.0;
                let cur_base_k = base_ctx as f64 / 1_000.0;
                crossover_base_ctx_k = Some(prev_base_k + frac * (cur_base_k - prev_base_k));
                crossover_cost_k_eq = Some(prev_base_cum + frac * (base_cum_eq - prev_base_cum));
            }

            turns.push(BrtSimulationTurn {
                turn: t,
                base_ctx_k: base_ctx as f64 / 1_000.0,
                compact_ctx_k: compact_ctx as f64 / 1_000.0,
                base_cum_k_eq: base_cum_eq,
                compact_cum_k_eq: compact_cum_eq,
                compacted,
                brt_warning,
            });
        }

        let savings_pct_at_end = if base_cum_eq > 0.0 {
            ((base_cum_eq - compact_cum_eq) / base_cum_eq) * 100.0
        } else {
            0.0
        };
        let savings_usd_at_end = if self.input_usd_per_mtok > 0.0 {
            Some(
                ((base_cum_eq - compact_cum_eq) * 1_000.0 * self.input_usd_per_mtok)
                    / TOKENS_PER_MTOK,
            )
        } else {
            None
        };

        BrtSimulation {
            mode,
            turns,
            crossover_turn,
            crossover_base_ctx_k,
            crossover_cost_k_eq,
            savings_pct_at_end,
            savings_usd_at_end,
            compaction_count,
            warning_count,
            cliff_k: self.long_context_cliff.map(|c| c as f64 / 1_000.0),
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn simulate_compact_step(
        &self,
        live_ctx: u64,
        floor: u64,
        growth_per_turn: u64,
        native_cap: u64,
        idle_secs: u64,
        mode: AutocompactMode,
    ) -> (u64, f64, bool, bool) {
        let mut cfg = BrtConfig::from_profile(self, live_ctx);
        // Ensure evaluate_compaction sees the real post-compaction floor so it never assumes
        // context can shrink below `floor` (which would cause a compaction loop every turn).
        if live_ctx > 0 {
            let effective_post = ((live_ctx as f64) * cfg.target_post_compact_ratio)
                .max(floor as f64)
                .min(live_ctx as f64);
            cfg.target_post_compact_ratio = effective_post / (live_ctx as f64);
        }
        let brt_recommends = mode != AutocompactMode::Native
            && live_ctx > floor
            && matches!(
                evaluate_compaction(
                    &BrtInput {
                        live_context_tokens: live_ctx,
                        idle_secs,
                        payback_turns: self.payback_turns,
                        at_safe_boundary: true,
                        in_repair_loop: false,
                        has_cache_metrics: true,
                        has_lossless_fallback: true,
                    },
                    &cfg,
                ),
                CompactionDecision::Compact { .. }
            );
        let at_native_cap = live_ctx >= native_cap;
        let should_compact = match mode {
            AutocompactMode::Adaptive => brt_recommends || at_native_cap,
            AutocompactMode::Observe | AutocompactMode::Native => at_native_cap,
        };
        let brt_warning = mode == AutocompactMode::Observe && brt_recommends && !at_native_cap;
        if should_compact {
            let post = ((live_ctx as f64) * cfg.target_post_compact_ratio)
                .round()
                .max(floor as f64) as u64;
            let cost_k = ((live_ctx as f64)
                + (cfg.summary_output_tokens as f64)
                + cfg.reread_penalty_units
                + (post as f64)
                + SIM_OUTPUT_PER_TURN)
                / 1_000.0;
            (post, cost_k, true, brt_warning)
        } else {
            (
                live_ctx,
                Self::simulate_turn_cost_k(live_ctx, growth_per_turn),
                false,
                brt_warning,
            )
        }
    }

    #[allow(clippy::cast_precision_loss)]
    fn simulate_turn_cost_k(live_ctx: u64, growth_per_turn: u64) -> f64 {
        ((live_ctx as f64) + (growth_per_turn as f64) + SIM_OUTPUT_PER_TURN) / 1_000.0
    }

    #[allow(clippy::cast_precision_loss)]
    fn weighted_input_eq(&self, usage: &TokenUsage) -> f64 {
        let write_1h_weight = WEIGHT_CACHE_WRITE_1H.max(self.write_weight);
        (usage.uncached_input as f64)
            + (usage.cache_read as f64) * self.read_weight
            + (usage.cache_write_5m as f64) * WEIGHT_CACHE_WRITE_5M
            + (usage.cache_write_unknown as f64) * self.write_weight
            + (usage.cache_write_1h as f64) * write_1h_weight
    }

    /// Total profile-weighted equivalent input tokens including generated output.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn weighted_total_eq(&self, usage: &TokenUsage) -> f64 {
        self.weighted_input_eq(usage) + (usage.output as f64) * self.output_weight
    }

    /// Net equivalent input tokens saved by prompt caching relative to uncached `1.0x` input.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn cache_saved_eq_tokens(&self, usage: &TokenUsage) -> f64 {
        (usage.total_input() as f64) - self.weighted_input_eq(usage)
    }

    /// Net USD saved by prompt caching using this profile's `input_usd_per_mtok`.
    #[must_use]
    pub fn cache_saved_usd(&self, usage: &TokenUsage) -> f64 {
        (self.cache_saved_eq_tokens(usage) * self.input_usd_per_mtok) / TOKENS_PER_MTOK
    }

    /// Theoretical USD spend estimated from `usage` and this profile's weights/prices.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn estimated_usd(&self, usage: &TokenUsage) -> f64 {
        let input_usd = (self.weighted_input_eq(usage) * self.input_usd_per_mtok) / TOKENS_PER_MTOK;
        let output_usd = ((usage.output as f64) * self.output_usd_per_mtok) / TOKENS_PER_MTOK;
        input_usd + output_usd
    }
}

/// Analytical BRT configuration parameters (Equations 1–3).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BrtConfig {
    /// Cached input price multiplier relative to uncached input (e.g. `0.10`).
    pub read_weight: f64,
    /// Cache write price multiplier relative to uncached input (e.g. `1.25`).
    pub write_weight: f64,
    /// Output token price multiplier relative to uncached input (e.g. `5.0`).
    pub output_weight: f64,
    /// Provider prompt-cache TTL in seconds (e.g. `300` for 5 minutes).
    pub provider_ttl_secs: u64,
    /// Required net saving (in equivalent input tokens) when cache is warm.
    pub warm_min_savings_eq: f64,
    /// Required net saving (in equivalent input tokens) when cache TTL has expired.
    pub cold_min_savings_eq: f64,
    /// Fraction of live context retained after compaction (`L' = ratio * L`).
    pub target_post_compact_ratio: f64,
    /// Estimated summary output tokens generated during compaction.
    pub summary_output_tokens: u64,
    /// Fraction of post-compaction context rebuilt as cache writes when warm.
    pub rebuild_fraction: f64,
    /// Estimated file-reread penalty in equivalent input tokens.
    pub reread_penalty_units: f64,
}

impl Default for BrtConfig {
    fn default() -> Self {
        Self {
            read_weight: WEIGHT_CACHE_READ,
            write_weight: WEIGHT_CACHE_WRITE_5M,
            output_weight: WEIGHT_OUTPUT,
            provider_ttl_secs: 300,
            warm_min_savings_eq: 10_000.0,
            cold_min_savings_eq: 2_000.0,
            target_post_compact_ratio: 0.25,
            summary_output_tokens: 2_000,
            rebuild_fraction: 0.45,
            reread_penalty_units: 4_000.0,
        }
    }
}

/// Per-turn state fed to [`evaluate_compaction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct BrtInput {
    pub live_context_tokens: u64,
    pub idle_secs: u64,
    pub payback_turns: u64,
    pub at_safe_boundary: bool,
    pub in_repair_loop: bool,
    pub has_cache_metrics: bool,
    pub has_lossless_fallback: bool,
}

/// Why [`evaluate_compaction`] deferred compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeferReason {
    UnsafeOrMissingMetrics,
    ContextTooSmall,
    MissingLosslessFallback,
    BelowMargin,
}

/// Analytical BRT compaction decision with expected net equivalent-token delta and break-even turns.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum CompactionDecision {
    Compact {
        expected_delta_units: f64,
        break_even_turns: f64,
        cache_cold: bool,
    },
    Defer {
        reason: DeferReason,
        expected_delta_units: f64,
        break_even_turns: Option<f64>,
        cache_cold: bool,
    },
}

/// Why conservative status-bar compaction advice was suppressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompactionAdviceSuppression {
    /// Raw BRT itself deferred compaction.
    Deferred(DeferReason),
    /// Too few turns or missing turn history to establish session floor and continuation trend.
    InsufficientHistory,
    /// Not enough removable context above the observed fixed prompt floor.
    InsufficientRemovableContext,
    /// Live context is still below the calibrated trigger threshold for this model.
    BelowCalibratedTrigger,
    /// Observed warm cache hit ratio is too low to trust warm-cache payback assumptions.
    UnreliableCacheHitRate,
    /// Estimated savings are marginal relative to conservative absolute or relative floors.
    MarginalSavings,
    /// Required break-even turns are non-finite, too high, or speculative for this session.
    SpeculativePayback,
}

impl CompactionAdviceSuppression {
    /// Plain-language diagnostic label explaining why advice was suppressed.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Deferred(DeferReason::ContextTooSmall) => "context too small",
            Self::Deferred(DeferReason::BelowMargin) => "below margin",
            Self::Deferred(DeferReason::UnsafeOrMissingMetrics) => "missing cache metrics",
            Self::Deferred(DeferReason::MissingLosslessFallback) => "no lossless fallback",
            Self::InsufficientHistory => "insufficient history",
            Self::InsufficientRemovableContext => "low removable context",
            Self::BelowCalibratedTrigger => "below calibrated trigger",
            Self::UnreliableCacheHitRate => "low cache hit rate",
            Self::MarginalSavings => "marginal savings",
            Self::SpeculativePayback => "speculative payback",
        }
    }
}

/// Conservative compaction advice evaluated for user-facing status bars.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum CompactionAdvice {
    /// Actionable advice backed by conservative evidence.
    Compact {
        expected_delta_units: f64,
        estimated_savings_usd: Option<f64>,
        break_even_turns: f64,
        cache_cold: bool,
        removable_tokens: u64,
    },
    /// Suppressed so default status bars stay quiet unless diagnostics are explicitly opted in.
    Suppress {
        reason: CompactionAdviceSuppression,
        raw_decision: CompactionDecision,
    },
}

/// Evaluates the closed-form BRT stopping rule with three deterministic safety locks.
#[must_use]
pub fn evaluate_compaction(input: &BrtInput, cfg: &BrtConfig) -> CompactionDecision {
    evaluate_compaction_with_floor(input, cfg, None, 0, 0, None)
}

#[allow(clippy::cast_precision_loss)]
fn evaluate_compaction_with_floor(
    input: &BrtInput,
    cfg: &BrtConfig,
    observed_post_compact_floor: Option<u64>,
    observed_growth_per_turn: u64,
    last_turn_spike: u64,
    context_window_tokens: Option<u64>,
) -> CompactionDecision {
    let cache_cold = input.idle_secs > cfg.provider_ttl_secs;
    // Lock 1: never intervene without complete metrics or outside a clean boundary.
    if !input.at_safe_boundary || input.in_repair_loop || !input.has_cache_metrics {
        return CompactionDecision::Defer {
            reason: DeferReason::UnsafeOrMissingMetrics,
            expected_delta_units: 0.0,
            break_even_turns: None,
            cache_cold,
        };
    }
    if input.live_context_tokens < BRT_MIN_CONTEXT_TOKENS
        || observed_post_compact_floor.is_some_and(|floor| input.live_context_tokens <= floor)
    {
        return CompactionDecision::Defer {
            reason: DeferReason::ContextTooSmall,
            expected_delta_units: 0.0,
            break_even_turns: None,
            cache_cold,
        };
    }
    // Lock 3: require lossless disk pointers before summarizing.
    if !input.has_lossless_fallback {
        return CompactionDecision::Defer {
            reason: DeferReason::MissingLosslessFallback,
            expected_delta_units: 0.0,
            break_even_turns: None,
            cache_cold,
        };
    }

    let token_input = crate::compaction_breakeven::CompactionTokenInput {
        live_context_tokens: input.live_context_tokens,
        fixed_floor_tokens: observed_post_compact_floor.unwrap_or(0),
        retention_ratio: cfg.target_post_compact_ratio,
        summary_output_tokens: cfg.summary_output_tokens,
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        persistent_reread_tokens: cfg.reread_penalty_units.max(0.0).round() as u64,
        ephemeral_reread_tokens: 0,
        growth_per_turn_tokens: observed_growth_per_turn,
        context_window_tokens,
    };
    let eval = token_input.evaluate();
    let Some(break_even_turns) = eval.break_even_turns else {
        return CompactionDecision::Defer {
            reason: DeferReason::ContextTooSmall,
            expected_delta_units: 0.0,
            break_even_turns: None,
            cache_cold,
        };
    };
    let expected_delta_units = eval.net_saved_tokens(input.payback_turns) as f64;

    // Gate 1 (HybridOptimal EOQ + Spike Override): when per-turn growth is observed, wait until
    // live context reaches the dual hot/cold EOQ trigger L* unless a large spike justifies
    // compacting immediately.
    if let Some(sched) = token_input.optimal_hybrid_schedule(
        crate::compaction_breakeven::DEFAULT_BOUNDED_SUMMARY_TOKENS,
        cache_cold,
        cfg.read_weight,
    ) {
        let spike_override =
            crate::compaction_breakeven::CompactionTokenInput::should_trigger_after_spike(
                input.live_context_tokens,
                eval.effective_post_tokens,
                last_turn_spike,
                input.payback_turns,
            );
        if input.live_context_tokens < sched.optimal_trigger_tokens && !spike_override {
            return CompactionDecision::Defer {
                reason: DeferReason::BelowMargin,
                expected_delta_units,
                break_even_turns: Some(break_even_turns),
                cache_cold,
            };
        }
    }

    // Lock 2: conservative margin when cache is warm; lower when TTL already expired.
    let required_margin = if cache_cold {
        cfg.cold_min_savings_eq
    } else {
        cfg.warm_min_savings_eq
    };
    if expected_delta_units > required_margin {
        CompactionDecision::Compact {
            expected_delta_units,
            break_even_turns,
            cache_cold,
        }
    } else {
        CompactionDecision::Defer {
            reason: DeferReason::BelowMargin,
            expected_delta_units,
            break_even_turns: Some(break_even_turns),
            cache_cold,
        }
    }
}

/// Aggregated telemetry across local sessions of one account.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountTelemetrySummary {
    pub account_id: AccountId,
    pub provider: ProviderKind,
    pub sessions_scanned: usize,
    pub turns: u64,
    pub usage: TokenUsage,
    pub latest_context: Option<ContextOccupancy>,
    pub avg_ttft_ms: Option<u64>,
    pub reported_cost_usd: Option<f64>,
    pub last_activity: Option<DateTime<Utc>>,
    pub recent_sessions: Vec<SessionTelemetrySummary>,
    /// Static prompt floor breakdown (rules, MCP schemas, skill catalog) measured from the profile.
    #[serde(
        default,
        skip_serializing_if = "crate::telemetry_overhead::StaticContextOverhead::is_empty"
    )]
    pub static_overhead: crate::telemetry_overhead::StaticContextOverhead,
}

impl AccountTelemetrySummary {
    /// Empty summary for an account with no observed telemetry.
    #[must_use]
    pub const fn empty(account_id: AccountId, provider: ProviderKind) -> Self {
        Self {
            account_id,
            provider,
            sessions_scanned: 0,
            turns: 0,
            usage: TokenUsage {
                uncached_input: 0,
                cache_read: 0,
                cache_write_5m: 0,
                cache_write_1h: 0,
                cache_write_unknown: 0,
                output: 0,
                reasoning_output: 0,
            },
            latest_context: None,
            avg_ttft_ms: None,
            reported_cost_usd: None,
            last_activity: None,
            recent_sessions: Vec::new(),
            static_overhead: crate::telemetry_overhead::StaticContextOverhead {
                rules_tokens_by_file: std::collections::BTreeMap::new(),
                mcp_servers: std::collections::BTreeMap::new(),
                skills: crate::telemetry_overhead::SkillCatalogOverhead {
                    installed_count: 0,
                    catalog_tokens_est: 0,
                    total_body_tokens_est: 0,
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autocompact_mode_downgrades_but_never_escalates() {
        assert_eq!(
            AutocompactMode::Adaptive.capped_by(AutocompactMode::Observe),
            AutocompactMode::Observe
        );
        assert_eq!(
            AutocompactMode::Observe.capped_by(AutocompactMode::Adaptive),
            AutocompactMode::Observe
        );
        assert_eq!(
            AutocompactMode::Native.capped_by(AutocompactMode::Adaptive),
            AutocompactMode::Native
        );
    }

    #[test]
    fn token_usage_computes_totals_and_cache_hit_ratio() {
        let mut usage = TokenUsage {
            uncached_input: 200,
            cache_read: 600,
            cache_write_5m: 100,
            cache_write_1h: 100,
            cache_write_unknown: 0,
            output: 50,
            reasoning_output: 10,
        };
        assert_eq!(usage.cache_write_total(), 200);
        assert_eq!(usage.total_input(), 1_000);
        assert_eq!(usage.total_tokens(), 1_050);
        let hit = usage.cache_hit_percent().expect("hit ratio");
        assert!((hit - 60.0).abs() < f64::EPSILON);

        usage.add_assign(&TokenUsage {
            uncached_input: 50,
            cache_read: 50,
            ..TokenUsage::default()
        });
        assert_eq!(usage.total_input(), 1_100);
    }

    #[test]
    fn context_occupancy_percent_handles_zero_and_caps() {
        let zero = ContextOccupancy {
            context_tokens: 100,
            context_window: Some(0),
        };
        assert_eq!(zero.percent(), None);

        let half = ContextOccupancy {
            context_tokens: 100_000,
            context_window: Some(200_000),
        };
        assert_eq!(half.percent(), Some(50));
    }

    #[test]
    fn record_turn_tracks_history_and_compaction_drops() {
        let mut session = SessionTelemetrySummary {
            session_id: "ses-1".to_owned(),
            ..SessionTelemetrySummary::default()
        };
        session.record_turn(
            None,
            TokenUsage {
                uncached_input: 12_000,
                cache_read: 48_000,
                output: 500,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 60_000,
                context_window: Some(200_000),
            }),
        );
        session.record_turn(
            None,
            TokenUsage {
                uncached_input: 2_000,
                cache_read: 13_000,
                cache_write_5m: 5_000,
                output: 400,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 20_000,
                context_window: Some(200_000),
            }),
        );
        assert_eq!(session.turns, 2);
        assert_eq!(session.turn_history.len(), 2);
        assert!(!session.turn_history[0].compacted);
        assert!(session.turn_history[1].compacted);
        assert_eq!(session.compaction_count(), 1);
        assert!(session.usage.equivalent_cost_units() > 0.0);
    }

    #[test]
    fn brt_evaluator_enforces_locks_and_rewards_expired_ttl() {
        let cfg = BrtConfig::default();
        let unsafe_input = BrtInput {
            live_context_tokens: 100_000,
            idle_secs: 0,
            payback_turns: 10,
            at_safe_boundary: false,
            in_repair_loop: false,
            has_cache_metrics: true,
            has_lossless_fallback: true,
        };
        assert!(matches!(
            evaluate_compaction(&unsafe_input, &cfg),
            CompactionDecision::Defer {
                reason: DeferReason::UnsafeOrMissingMetrics,
                ..
            }
        ));

        // Under pure-token accounting, break-even is ~1.5 turns at 60k live context,
        // so a 1-turn horizon defers with BelowMargin while a 6-turn horizon compacts.
        let warm_short = BrtInput {
            at_safe_boundary: true,
            live_context_tokens: 60_000,
            idle_secs: 30,
            payback_turns: 1,
            ..unsafe_input
        };
        assert!(matches!(
            evaluate_compaction(&warm_short, &cfg),
            CompactionDecision::Defer {
                reason: DeferReason::BelowMargin,
                cache_cold: false,
                ..
            }
        ));

        let cold_ttl = BrtInput {
            idle_secs: 600,
            payback_turns: 6,
            ..warm_short
        };
        assert!(matches!(
            evaluate_compaction(&cold_ttl, &cfg),
            CompactionDecision::Compact {
                cache_cold: true,
                ..
            }
        ));
    }

    #[test]
    fn default_model_profile_differentiates_codex_and_agy_tiers_and_warm_trigger() {
        let luna = default_model_profile(ProviderKind::Codex, Some("gpt-6-luna"));
        assert_eq!(luna.context_window, 258_400);
        assert_eq!(luna.long_context_cliff, None);

        let astra = default_model_profile(ProviderKind::Codex, Some("gpt-6.2-astra"));
        assert_eq!(astra.context_window, 258_400);

        let gpt62_sol = default_model_profile(ProviderKind::Codex, Some("gpt-6.2-sol"));
        assert_eq!(gpt62_sol.context_window, 475_000);
        assert_eq!(gpt62_sol.long_context_cliff, Some(272_000));

        let flash = default_model_profile(ProviderKind::Agy, Some("gemini-3.8-flash-low"));
        let hydrogen = default_model_profile(ProviderKind::Agy, Some("gemini-4-hydrogen-medium"));
        assert!(flash.input_usd_per_mtok < 0.50);
        assert!(hydrogen.input_usd_per_mtok >= 1.0);

        let mut sonnet = default_model_profile(ProviderKind::Claude, Some("claude-sonnet-5-5"));
        assert_eq!(sonnet.cache_ttl_secs, CLAUDE_ONE_HOUR_CACHE_TTL_SECS);
        assert!((sonnet.write_weight - WEIGHT_CACHE_WRITE_1H).abs() < f64::EPSILON);
        let trigger_8 = sonnet.warm_trigger_tokens().expect("8-turn trigger");
        sonnet.payback_turns = 16;
        let trigger_16 = sonnet.warm_trigger_tokens().expect("16-turn trigger");
        assert!(
            trigger_16 <= trigger_8,
            "longer horizon must trigger no later: trigger_16={trigger_16} vs trigger_8={trigger_8}"
        );
        assert!(
            (BRT_MIN_CONTEXT_TOKENS..=150_000).contains(&trigger_16),
            "trigger_16={trigger_16}"
        );
    }

    #[test]
    fn model_profile_computes_cache_savings_and_estimated_usd() {
        let profile = default_model_profile(ProviderKind::Claude, Some("claude-opus-5-5"));
        let usage = TokenUsage {
            uncached_input: 100_000,
            cache_read: 1_000_000,
            cache_write_5m: 200_000,
            cache_write_1h: 100_000,
            cache_write_unknown: 0,
            output: 50_000,
            reasoning_output: 0,
        };
        // Net saved eq = 1_000_000 * (1 - 0.05) - 200_000 * (1.25 - 1) - 100_000 * (2.0 - 1)
        //              = 950_000 - 50_000 - 100_000 = 800_000
        let saved_eq = profile.cache_saved_eq_tokens(&usage);
        assert!((saved_eq - 800_000.0).abs() < 1e-6, "saved_eq={saved_eq}");
        // 800k * $4.00/M = $3.20
        let saved_usd = profile.cache_saved_usd(&usage);
        assert!((saved_usd - 3.20).abs() < 1e-6, "saved_usd={saved_usd}");
        // Actual input eq = 100k + 1M*0.05 + 200k*1.25 + 100k*2.0 = 600k -> $2.40
        // Output = 50k * $20/M = $1.00 -> total $3.40
        let est_usd = profile.estimated_usd(&usage);
        assert!((est_usd - 3.40).abs() < 1e-6, "est_usd={est_usd}");
    }

    #[test]
    fn brt_config_applies_long_context_multipliers_strictly_above_cliff() {
        let profile = default_model_profile(ProviderKind::Codex, Some("gpt-6.2-sol"));
        let at_cliff = BrtConfig::from_profile(&profile, 272_000);
        assert!((at_cliff.read_weight - profile.read_weight).abs() < 1e-9);
        assert!((at_cliff.write_weight - profile.write_weight).abs() < 1e-9);
        assert!((at_cliff.output_weight - profile.output_weight).abs() < 1e-9);

        let over_cliff = BrtConfig::from_profile(&profile, 272_001);
        assert!(
            (over_cliff.read_weight - profile.read_weight * profile.long_context_input_mult).abs()
                < 1e-9
        );
        assert!(
            (over_cliff.write_weight - profile.write_weight * profile.long_context_input_mult)
                .abs()
                < 1e-9
        );
        assert!(
            (over_cliff.output_weight - profile.output_weight * profile.long_context_output_mult)
                .abs()
                < 1e-9
        );
    }

    #[test]
    fn evaluate_brt_defers_immediately_after_compaction_drop() {
        let now = Utc::now();
        let mut profile = default_model_profile(ProviderKind::Agy, Some("gemini-4-hydrogen"));
        profile.payback_turns = 16;

        let mut summary = SessionTelemetrySummary::default();
        let usage = TokenUsage {
            uncached_input: 3_000,
            cache_read: 141_000,
            output: 500,
            ..TokenUsage::default()
        };
        summary.record_turn(
            Some(now),
            usage,
            Some(ContextOccupancy {
                context_tokens: 144_000,
                context_window: Some(profile.context_window),
            }),
        );
        // Compaction drops context to ~33k; compacting again right away would loop.
        summary.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 3_000,
                cache_read: 30_000,
                output: 300,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 33_000,
                context_window: Some(profile.context_window),
            }),
        );
        assert_eq!(summary.latest_post_compact_tokens(), Some(33_000));
        assert!(matches!(
            summary.evaluate_brt_with_profile(now, &profile),
            Some(CompactionDecision::Defer { .. })
        ));

        // Slight growth above the post-compact floor still defers.
        summary.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 3_000,
                cache_read: 37_000,
                output: 300,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 40_000,
                context_window: Some(profile.context_window),
            }),
        );
        assert!(matches!(
            summary.evaluate_brt_with_profile(now, &profile),
            Some(CompactionDecision::Defer {
                reason: DeferReason::BelowMargin,
                ..
            })
        ));

        // Once context grows substantially above the floor, BRT recommends compacting again.
        summary.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 3_000,
                cache_read: 117_000,
                output: 300,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 120_000,
                context_window: Some(profile.context_window),
            }),
        );
        assert!(matches!(
            summary.evaluate_brt_with_profile(now, &profile),
            Some(CompactionDecision::Compact { .. })
        ));
    }

    #[test]
    fn evaluate_brt_excludes_initial_passive_context_floor() {
        let now = Utc::now();
        let mut profile = default_model_profile(ProviderKind::Agy, Some("gemini-4-hydrogen"));
        profile.payback_turns = 16;

        let mut summary = SessionTelemetrySummary::default();
        // Turn 1 starts with 60k passive context (system prompt + MCP + skills).
        summary.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 5_000,
                cache_read: 55_000,
                output: 400,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 60_000,
                context_window: Some(profile.context_window),
            }),
        );
        // Turn 2 adds only 4k of conversation -> fixed 60k cannot be compacted away.
        summary.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 4_000,
                cache_read: 60_000,
                output: 300,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 64_000,
                context_window: Some(profile.context_window),
            }),
        );
        assert_eq!(summary.observed_fixed_floor_tokens(), Some(60_000));
        assert!(matches!(
            summary.evaluate_brt_with_profile(now, &profile),
            Some(CompactionDecision::Defer { .. })
        ));

        // Once conversation grows substantially above the 60k floor, BRT recommends compacting.
        summary.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 4_000,
                cache_read: 176_000,
                output: 300,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 180_000,
                context_window: Some(profile.context_window),
            }),
        );
        assert!(matches!(
            summary.evaluate_brt_with_profile(now, &profile),
            Some(CompactionDecision::Compact { .. })
        ));
    }

    #[test]
    fn simulate_brt_with_high_floor_does_not_loop_every_turn() {
        let mut profile = default_model_profile(ProviderKind::Claude, Some("claude-opus-5-5"));
        profile.context_window = 200_000;
        let sim = profile.simulate_brt_with(40, AutocompactMode::Adaptive, 83_000, 3_500);
        assert!(
            sim.compaction_count <= 10,
            "high floor must not trigger compaction every turn: got {} compactions",
            sim.compaction_count
        );
        assert!(
            sim.savings_pct_at_end >= -5.0,
            "must not blow up cumulative cost: savings_pct={:.1}%",
            sim.savings_pct_at_end
        );
    }

    fn build_session_with_turns(
        now: DateTime<Utc>,
        idle_secs: i64,
        contexts: &[u64],
        cache_hit_pct: u64,
        context_window: u64,
    ) -> SessionTelemetrySummary {
        let mut summary = SessionTelemetrySummary {
            session_id: "ses-advice".to_owned(),
            ..SessionTelemetrySummary::default()
        };
        let total_turns = contexts.len();
        for (idx, &ctx) in contexts.iter().enumerate() {
            let delta = i64::try_from(total_turns - 1 - idx).unwrap_or(i64::MAX);
            let offset = idle_secs + delta * 30;
            let cache_read = ctx.saturating_mul(cache_hit_pct) / 100;
            let uncached_input = ctx.saturating_sub(cache_read).max(1_000);
            summary.record_turn(
                Some(now - chrono::TimeDelta::seconds(offset)),
                TokenUsage {
                    uncached_input,
                    cache_read,
                    output: 500,
                    ..TokenUsage::default()
                },
                Some(ContextOccupancy {
                    context_tokens: ctx,
                    context_window: Some(context_window),
                }),
            );
        }
        summary
    }

    #[test]
    #[allow(clippy::too_many_lines)]
    fn compaction_advice_suppresses_insufficient_marginal_and_speculative_cases() {
        let now = Utc::now();
        let profile = ModelTelemetryProfile {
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
        };

        // 1. Single-turn session has insufficient history even when cold and large.
        let one_turn = build_session_with_turns(now, 600, &[140_000], 90, 200_000);
        assert!(matches!(
            one_turn.evaluate_compaction_advice(now, &profile),
            Some(CompactionAdvice::Suppress {
                reason: CompactionAdviceSuppression::InsufficientHistory,
                ..
            })
        ));

        // 2. Low removable context above observed floor is suppressed.
        let low_removable =
            build_session_with_turns(now, 600, &[120_000, 125_000, 130_000, 135_000], 90, 200_000);
        assert!(matches!(
            low_removable.evaluate_compaction_advice(now, &profile),
            Some(CompactionAdvice::Suppress {
                reason: CompactionAdviceSuppression::InsufficientRemovableContext
                    | CompactionAdviceSuppression::Deferred(_),
                ..
            })
        ));

        // 3. Unreliable warm cache hit rate is suppressed.
        let low_hit = build_session_with_turns(
            now,
            30,
            &[20_000, 70_000, 120_000, 170_000, 190_000],
            30,
            200_000,
        );
        assert!(matches!(
            low_hit.evaluate_compaction_advice(now, &profile),
            Some(CompactionAdvice::Suppress {
                reason: CompactionAdviceSuppression::UnreliableCacheHitRate,
                ..
            })
        ));

        // 4. Below calibrated trigger is suppressed.
        let calibrated = ModelTelemetryProfile {
            warm_trigger_tokens: Some(195_000),
            ..profile
        };
        let below_trigger = build_session_with_turns(
            now,
            30,
            &[20_000, 70_000, 120_000, 150_000, 180_000],
            90,
            200_000,
        );
        assert!(matches!(
            below_trigger.evaluate_compaction_advice(now, &calibrated),
            Some(CompactionAdvice::Suppress {
                reason: CompactionAdviceSuppression::BelowCalibratedTrigger,
                ..
            })
        ));

        // 5. Speculative payback: break-even exceeds observed turns (3 turns < ~4.2 break-even
        // when floor is high relative to live context).
        let short_session =
            build_session_with_turns(now, 30, &[120_000, 150_000, 180_000], 90, 200_000);
        assert!(matches!(
            short_session.evaluate_compaction_advice(now, &profile),
            Some(CompactionAdvice::Suppress {
                reason: CompactionAdviceSuppression::SpeculativePayback,
                ..
            })
        ));

        // 6. Marginal savings: warm margin barely cleared above raw BRT but below conservative 1.5x floor.
        let marginal_profile = ModelTelemetryProfile {
            warm_min_savings_eq: 700_000.0,
            ..profile
        };
        let marginal_session = build_session_with_turns(
            now,
            30,
            &[20_000, 60_000, 100_000, 140_000, 180_000, 190_000],
            90,
            200_000,
        );
        let marginal_advice = marginal_session.evaluate_compaction_advice(now, &marginal_profile);
        assert!(
            matches!(
                marginal_advice,
                Some(CompactionAdvice::Suppress {
                    reason: CompactionAdviceSuppression::MarginalSavings
                        | CompactionAdviceSuppression::Deferred(_),
                    ..
                })
            ),
            "expected MarginalSavings or Deferred, got {marginal_advice:?}"
        );

        // 7. Strong conservative evidence emits actionable Compact advice.
        let strong = build_session_with_turns(
            now,
            30,
            &[20_000, 60_000, 100_000, 140_000, 180_000, 190_000],
            90,
            200_000,
        );
        let advice = strong
            .evaluate_compaction_advice(now, &profile)
            .expect("advice");
        assert!(
            matches!(
                advice,
                CompactionAdvice::Compact {
                    cache_cold: false,
                    ..
                }
            ),
            "expected conservative Compact, got {advice:?}"
        );
    }
}
