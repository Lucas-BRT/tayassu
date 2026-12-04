//! Provenance, cache-miss classification, context-band accounting, and paired quota-burn samples.

use crate::account::ModelBucket;
use crate::telemetry::{ModelTelemetryProfile, SessionTurnPoint, TokenUsage};
use crate::{AccountId, ProviderKind};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Current parser hygiene revision stamped on newly extracted telemetry.
///
/// - `0`/`1`: legacy captures before Claude `message.id` streaming deduplication and
///   compaction rebound/rewind hygiene.
/// - `2`: deduplicated Claude streaming turns, rebound/rewind compaction sanitization,
///   `OpenCode` summary-turn tagging, and harness version capture.
pub const CURRENT_PARSER_REVISION: u16 = 2;

/// Upper bound of the `<100k` context band.
pub const CONTEXT_BAND_100K: u64 = 100_000;
/// Upper bound of the `100k..200k` context band (matches Gemini / Claude long-context tier).
pub const CONTEXT_BAND_200K: u64 = 200_000;
/// Upper bound of the `200k..272k` context band (matches Codex long-context cliff).
pub const CONTEXT_BAND_272K: u64 = 272_000;
/// Upper bound of the `272k..500k` context band.
pub const CONTEXT_BAND_500K: u64 = 500_000;

/// Minimum total input tokens before classifying a turn as a meaningful cache miss.
const CACHE_MISS_MIN_INPUT_TOKENS: u64 = 4_000;
/// Cache hit percentage below which a turn is classified as a cold miss (`50%`).
const CACHE_MISS_HIT_THRESHOLD_PCT: f64 = 50.0;
/// Idle gap ceiling (seconds) below which a cache miss is classified as a spontaneous eviction.
const SPONTANEOUS_EVICTION_MAX_IDLE_SECS: i64 = 60;
/// One million tokens, used for `quota_pct_per_mtok_eq` conversion.
const TOKENS_PER_MTOK: f64 = 1_000_000.0;
/// 64-bit FNV-1a offset basis for anonymous machine fingerprinting.
const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
/// 64-bit FNV-1a prime for anonymous machine fingerprinting.
const FNV1A_PRIME: u64 = 0x0100_0000_01b3;

/// Billing / quota plan class for an account, used to decide whether optimization targets
/// subscription quota windows or direct API USD.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlanKind {
    /// Fixed subscription with rolling or weekly quota windows.
    Subscription,
    /// Pay-as-you-go API billing in USD.
    ApiBilled,
    /// Free tier / local model with no monetary cost.
    Free,
    /// Plan type not yet identified.
    #[default]
    Unknown,
}

impl PlanKind {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Subscription => "subscription",
            Self::ApiBilled => "api-billed",
            Self::Free => "free",
            Self::Unknown => "unknown",
        }
    }

    /// Infers a reasonable default plan class from the provider and whether billed USD was seen.
    #[must_use]
    pub const fn infer(provider: ProviderKind, has_reported_cost: bool) -> Self {
        if has_reported_cost {
            return Self::ApiBilled;
        }
        match provider {
            ProviderKind::Agy
            | ProviderKind::Claude
            | ProviderKind::Codex
            | ProviderKind::Copilot => Self::Subscription,
            ProviderKind::Opencode => Self::Unknown,
        }
    }
}

impl fmt::Display for PlanKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for PlanKind {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "subscription" => Ok(Self::Subscription),
            "api-billed" => Ok(Self::ApiBilled),
            "free" => Ok(Self::Free),
            "unknown" => Ok(Self::Unknown),
            _ => Err(format!(
                "invalid plan kind '{raw}'; expected subscription, api-billed, free or unknown"
            )),
        }
    }
}

/// Empirical classification of why a turn experienced a prompt-cache miss.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CacheMissKind {
    /// Cache hit was healthy or input was too small to classify.
    #[default]
    None,
    /// First turn of a session (cold cache by definition).
    ColdSessionStart,
    /// First turn after a compaction event.
    PostCompaction,
    /// Miss occurred after an idle pause longer than the spontaneous-eviction window.
    IdleTtlExpiry,
    /// Miss occurred despite a short inter-turn gap (`< 60s`), indicating server eviction or prefix shift.
    SpontaneousEviction,
}

impl CacheMissKind {
    /// Classifies a turn's cache behavior relative to the previous turn in the same session.
    #[must_use]
    pub fn classify(
        turn: &SessionTurnPoint,
        previous: Option<&SessionTurnPoint>,
        provider_ttl_secs: u64,
    ) -> Self {
        let total_input = turn.usage.total_input();
        if total_input < CACHE_MISS_MIN_INPUT_TOKENS {
            return Self::None;
        }
        if turn.compacted {
            return Self::PostCompaction;
        }
        let Some(prev) = previous else {
            return Self::ColdSessionStart;
        };
        let Some(hit_pct) = turn.usage.cache_hit_percent() else {
            return Self::None;
        };
        if hit_pct >= CACHE_MISS_HIT_THRESHOLD_PCT {
            return Self::None;
        }
        let idle_secs = match (prev.timestamp, turn.timestamp) {
            (Some(t0), Some(t1)) => (t1 - t0).num_seconds().max(0),
            _ => return Self::IdleTtlExpiry,
        };
        let ttl = i64::try_from(provider_ttl_secs).unwrap_or(i64::MAX);
        if idle_secs < SPONTANEOUS_EVICTION_MAX_IDLE_SECS && idle_secs <= ttl {
            Self::SpontaneousEviction
        } else {
            Self::IdleTtlExpiry
        }
    }
}

/// Input tokens partitioned by live context occupancy band, used to empirically detect
/// whether a provider's subscription quota applies long-context cliff multipliers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBandTokens {
    /// Input tokens processed while `context_tokens < 100k`.
    pub under_100k: u64,
    /// Input tokens processed while `100k <= context_tokens < 200k`.
    pub band_100k_200k: u64,
    /// Input tokens processed while `200k <= context_tokens < 272k`.
    pub band_200k_272k: u64,
    /// Input tokens processed while `272k <= context_tokens < 500k`.
    pub band_272k_500k: u64,
    /// Input tokens processed while `context_tokens >= 500k`.
    pub over_500k: u64,
}

impl ContextBandTokens {
    /// Adds `input_tokens` into the band corresponding to `context_tokens`.
    pub const fn record(&mut self, context_tokens: u64, input_tokens: u64) {
        if context_tokens < CONTEXT_BAND_100K {
            self.under_100k = self.under_100k.saturating_add(input_tokens);
        } else if context_tokens < CONTEXT_BAND_200K {
            self.band_100k_200k = self.band_100k_200k.saturating_add(input_tokens);
        } else if context_tokens < CONTEXT_BAND_272K {
            self.band_200k_272k = self.band_200k_272k.saturating_add(input_tokens);
        } else if context_tokens < CONTEXT_BAND_500K {
            self.band_272k_500k = self.band_272k_500k.saturating_add(input_tokens);
        } else {
            self.over_500k = self.over_500k.saturating_add(input_tokens);
        }
    }

    /// Accumulates another band breakdown into `self`.
    pub const fn add_assign(&mut self, other: &Self) {
        self.under_100k = self.under_100k.saturating_add(other.under_100k);
        self.band_100k_200k = self.band_100k_200k.saturating_add(other.band_100k_200k);
        self.band_200k_272k = self.band_200k_272k.saturating_add(other.band_200k_272k);
        self.band_272k_500k = self.band_272k_500k.saturating_add(other.band_272k_500k);
        self.over_500k = self.over_500k.saturating_add(other.over_500k);
    }

    /// Returns the saturating per-band difference `self - earlier`.
    #[must_use]
    pub const fn saturating_sub(&self, earlier: &Self) -> Self {
        Self {
            under_100k: self.under_100k.saturating_sub(earlier.under_100k),
            band_100k_200k: self.band_100k_200k.saturating_sub(earlier.band_100k_200k),
            band_200k_272k: self.band_200k_272k.saturating_sub(earlier.band_200k_272k),
            band_272k_500k: self.band_272k_500k.saturating_sub(earlier.band_272k_500k),
            over_500k: self.over_500k.saturating_sub(earlier.over_500k),
        }
    }

    /// Sum of input tokens across all context bands.
    #[must_use]
    pub const fn total(&self) -> u64 {
        self.under_100k
            .saturating_add(self.band_100k_200k)
            .saturating_add(self.band_200k_272k)
            .saturating_add(self.band_272k_500k)
            .saturating_add(self.over_500k)
    }
}

/// Version and environment provenance stamped on persisted telemetry records for long-term trust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryProvenance {
    /// Version of the `toly` binary that captured this record (e.g. `0.7.0`).
    pub toly_version: String,
    /// Version of the underlying provider CLI harness when reported (e.g. `2.1.332`, `0.172.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_version: Option<String>,
    /// Parser hygiene revision (`CURRENT_PARSER_REVISION`) so calibrators can filter legacy rows.
    #[serde(default)]
    pub parser_revision: u16,
    /// Short anonymous host fingerprint so multi-machine datasets can be merged cleanly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    /// Billing / quota plan class of the account.
    #[serde(default)]
    pub plan_kind: PlanKind,
    /// Exact UTC timestamp when `toly` captured this record.
    pub captured_at: DateTime<Utc>,
}

impl TelemetryProvenance {
    /// Produces a deterministic, non-identifying 16-hex-char fingerprint for a machine hostname.
    #[must_use]
    pub fn machine_fingerprint(hostname: &str) -> Option<String> {
        let trimmed = hostname.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut hash = FNV1A_OFFSET_BASIS;
        for byte in trimmed.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(FNV1A_PRIME);
        }
        Some(format!("{hash:016x}"))
    }
}

/// Paired empirical observation linking quota window burn (`Δquota%`) to exact tokens consumed
/// in the same account and quota window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaBurnSample {
    pub provenance: TelemetryProvenance,
    pub timestamp_start: DateTime<Utc>,
    pub timestamp_end: DateTime<Utc>,
    pub account_id: AccountId,
    pub provider: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Name of the quota window (e.g. `5h`, `weekly`, `current session`).
    pub window_name: String,
    /// Model bucket associated with this quota window.
    pub bucket: ModelBucket,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_resets_at: Option<DateTime<Utc>>,
    /// Remaining quota percentage at the start of the interval (`0..=100`).
    pub quota_before_pct: u8,
    /// Remaining quota percentage at the end of the interval (`0..=100`).
    pub quota_after_pct: u8,
    /// Positive percentage points burned (`quota_before_pct - quota_after_pct`).
    pub quota_delta_pct: u8,
    /// Disjoint token deltas consumed during `[timestamp_start, timestamp_end]`.
    pub tokens_delta: TokenUsage,
    /// Turns observed during the interval.
    pub turns_delta: u64,
    /// Input tokens partitioned by live context band during the interval.
    #[serde(default)]
    pub context_bands: ContextBandTokens,
    /// Peak live context observed during the interval.
    pub peak_context_tokens: u64,
    /// Cold cache misses (`hit < 50%` after idle) observed during the interval.
    #[serde(default)]
    pub cold_miss_turns: u64,
    /// Spontaneous cache evictions (`hit < 50%` with `idle < 60s`) observed during the interval.
    #[serde(default)]
    pub spontaneous_eviction_turns: u64,
    /// Compactions observed during the interval.
    #[serde(default)]
    pub compactions_in_interval: u64,
    /// Provider-reported billed USD delta when available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd_delta: Option<f64>,
}

impl QuotaBurnSample {
    /// Observed quota percentage points burned per 1M profile-weighted equivalent tokens.
    #[must_use]
    pub fn quota_pct_per_mtok_eq(&self, profile: &ModelTelemetryProfile) -> Option<f64> {
        let eq_tokens = profile.weighted_total_eq(&self.tokens_delta);
        if self.quota_delta_pct == 0 || eq_tokens <= 0.0 {
            return None;
        }
        Some((f64::from(self.quota_delta_pct) * TOKENS_PER_MTOK) / eq_tokens)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn machine_fingerprint_is_deterministic_and_ignores_empty() {
        assert_eq!(TelemetryProvenance::machine_fingerprint("   "), None);
        let a = TelemetryProvenance::machine_fingerprint("workstation-a");
        let b = TelemetryProvenance::machine_fingerprint("workstation-a");
        let c = TelemetryProvenance::machine_fingerprint("workstation-b");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.as_deref().map(str::len), Some(16));
    }

    #[test]
    fn context_band_tokens_records_and_diffs_bands() {
        let mut bands = ContextBandTokens::default();
        bands.record(50_000, 1_000);
        bands.record(150_000, 2_000);
        bands.record(250_000, 3_000);
        bands.record(350_000, 4_000);
        bands.record(600_000, 5_000);
        assert_eq!(bands.total(), 15_000);

        let earlier = ContextBandTokens {
            under_100k: 400,
            band_100k_200k: 2_000,
            band_200k_272k: 0,
            band_272k_500k: 5_000,
            over_500k: 1_000,
        };
        let delta = bands.saturating_sub(&earlier);
        assert_eq!(delta.under_100k, 600);
        assert_eq!(delta.band_100k_200k, 0);
        assert_eq!(delta.band_200k_272k, 3_000);
        assert_eq!(delta.band_272k_500k, 0);
        assert_eq!(delta.over_500k, 4_000);
    }

    #[test]
    fn cache_miss_kind_distinguishes_eviction_vs_ttl_expiry() {
        let t0 = Utc::now();
        let prev = SessionTurnPoint {
            turn: 1,
            timestamp: Some(t0),
            usage: TokenUsage {
                uncached_input: 20_000,
                ..TokenUsage::default()
            },
            context: None,
            compacted: false,
            is_summary_turn: false,
        };
        let miss_fast = SessionTurnPoint {
            turn: 2,
            timestamp: Some(t0 + TimeDelta::seconds(15)),
            usage: TokenUsage {
                uncached_input: 20_000,
                cache_read: 2_000,
                ..TokenUsage::default()
            },
            context: None,
            compacted: false,
            is_summary_turn: false,
        };
        assert_eq!(
            CacheMissKind::classify(&miss_fast, Some(&prev), 360),
            CacheMissKind::SpontaneousEviction
        );

        let miss_idle = SessionTurnPoint {
            timestamp: Some(t0 + TimeDelta::seconds(400)),
            ..miss_fast.clone()
        };
        assert_eq!(
            CacheMissKind::classify(&miss_idle, Some(&prev), 360),
            CacheMissKind::IdleTtlExpiry
        );
    }
}
