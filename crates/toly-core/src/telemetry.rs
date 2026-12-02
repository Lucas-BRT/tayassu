//! Normalized token, cache, context-occupancy, and latency telemetry types.

use crate::{AccountId, ProviderKind};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Percentage multiplier for cache hit ratio and context occupancy calculations.
const PERCENT_SCALE: f64 = 100.0;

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
}
