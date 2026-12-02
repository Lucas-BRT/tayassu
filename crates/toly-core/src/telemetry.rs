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
/// Default minimum live context tokens before BRT considers compacting.
const BRT_MIN_CONTEXT_TOKENS: u64 = 20_000;
/// Default post-compaction target context floor.
const BRT_MIN_POST_COMPACT_TOKENS: u64 = 8_000;
/// Default horizon of remaining turns used when evaluating passive observations.
pub const DEFAULT_BRT_REMAINING_TURNS: u64 = 8;

/// Compaction policy mode for interactive and staged sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutocompactMode {
    /// Existing provider-native behavior; no external telemetry or compaction triggers.
    #[default]
    Native,
    /// Collect passive per-turn telemetry and evaluate decisions without triggering compaction.
    Observe,
    /// Collect telemetry and trigger early compaction when the analytical criterion holds.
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
}

/// Aggregated telemetry for one provider session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTelemetrySummary {
    pub session_id: String,
    pub model: Option<String>,
    pub last_activity: Option<DateTime<Utc>>,
    pub turns: u64,
    pub usage: TokenUsage,
    pub latest_context: Option<ContextOccupancy>,
    pub avg_ttft_ms: Option<u64>,
    pub reported_cost_usd: Option<f64>,
    #[serde(default)]
    pub turn_history: Vec<SessionTurnPoint>,
}

impl SessionTelemetrySummary {
    /// Appends one observed turn, updating totals, latest context, and compaction markers.
    pub fn record_turn(
        &mut self,
        timestamp: Option<DateTime<Utc>>,
        usage: TokenUsage,
        context: Option<ContextOccupancy>,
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
            self.last_activity = Some(ts);
        }
        self.turn_history.push(SessionTurnPoint {
            turn: self.turns,
            timestamp,
            usage,
            context,
            compacted,
        });
    }

    /// Number of compaction drops observed in [`Self::turn_history`].
    #[must_use]
    pub fn compaction_count(&self) -> usize {
        self.turn_history
            .iter()
            .filter(|point| point.compacted)
            .count()
    }

    /// Evaluates the analytical BRT compaction criterion against the latest turn of this session.
    #[must_use]
    pub fn evaluate_brt(
        &self,
        now: DateTime<Utc>,
        estimated_remaining_turns: u64,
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
            estimated_remaining_turns,
            at_safe_boundary: true,
            in_repair_loop: false,
            has_cache_metrics: self.usage.cache_hit_percent().is_some(),
            has_lossless_fallback: true,
        };
        Some(evaluate_compaction(&input, cfg))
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
    pub warm_margin_units: f64,
    /// Required net saving (in equivalent input tokens) when cache TTL has expired.
    pub cold_margin_units: f64,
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
            warm_margin_units: 10_000.0,
            cold_margin_units: 2_000.0,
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
    pub estimated_remaining_turns: u64,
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

/// Evaluates the closed-form BRT stopping rule with three deterministic safety locks.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn evaluate_compaction(input: &BrtInput, cfg: &BrtConfig) -> CompactionDecision {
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
    if input.live_context_tokens < BRT_MIN_CONTEXT_TOKENS {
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

    let live = input.live_context_tokens as f64;
    let post = (live * cfg.target_post_compact_ratio)
        .max(BRT_MIN_POST_COMPACT_TOKENS as f64)
        .min(live * 0.8);
    let delta_ctx = (live - post).max(1.0);

    let sum_read_mult = if cache_cold {
        cfg.write_weight
    } else {
        cfg.read_weight
    };
    let summary_cost =
        live * sum_read_mult + (cfg.summary_output_tokens as f64) * cfg.output_weight;
    let upfront = if cache_cold {
        // TTL already expired: next turn would pay write_weight on full `live` anyway.
        (summary_cost - delta_ctx * cfg.write_weight + cfg.reread_penalty_units).max(4_000.0)
    } else {
        let rebuild = post * cfg.rebuild_fraction * cfg.write_weight;
        summary_cost + rebuild + cfg.reread_penalty_units
    };

    let saving_per_turn = if cache_cold {
        delta_ctx * cfg.read_weight + 2_000.0
    } else {
        (delta_ctx * cfg.read_weight).max(500.0)
    };
    let break_even_turns = upfront / saving_per_turn;
    let expected_delta_units = saving_per_turn * (input.estimated_remaining_turns as f64) - upfront;

    // Lock 2: conservative margin when cache is warm; lower when TTL already expired.
    let required_margin = if cache_cold {
        cfg.cold_margin_units
    } else {
        cfg.warm_margin_units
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
            estimated_remaining_turns: 10,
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

        let warm_short = BrtInput {
            at_safe_boundary: true,
            live_context_tokens: 60_000,
            idle_secs: 30,
            estimated_remaining_turns: 6,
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
            estimated_remaining_turns: 6,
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
}
