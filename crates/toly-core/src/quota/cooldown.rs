//! Time during which an account is not used.

use crate::account::{ModelBucket, ProviderKind};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Default fallback cooldown duration (5 hours) when a CLI omits an explicit reset timestamp.
pub const DEFAULT_FALLBACK_COOLDOWN_SECS: i64 = 5 * 60 * 60;

/// Reason prefix marking cooldowns inferred from CLI output rather than reported by a provider.
pub const PASSIVE_COOLDOWN_REASON_PREFIX: &str = "detected-rate-limit";

/// Reason prefix for cooldowns derived from AGY quota probes.
pub const AGY_PROBE_COOLDOWN_REASON_PREFIX: &str = "agy-probe:";

/// Active or historical cooldown recorded for an `(account, bucket)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CooldownEntry {
    /// Model bucket affected by the cooldown.
    pub bucket: ModelBucket,
    /// Instant when the cooldown expires.
    pub resets_at: DateTime<Utc>,
    /// Source or reason for the cooldown (e.g. `manual`, `probe`, `stderr-429`).
    pub reason: String,
    /// The model the CLI was asked for when it hit a detected limit, where that is
    /// known. A reading of the quota that serves it can lift the cooldown, even when
    /// no window covers `bucket`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ran_model: Option<ModelBucket>,
}

impl CooldownEntry {
    /// Whether this was read from what a CLI printed, so that a reading may undo it.
    pub(in crate::quota) fn is_detected(&self) -> bool {
        self.reason.starts_with(PASSIVE_COOLDOWN_REASON_PREFIX)
    }

    /// For a limit on the default bucket, the bucket whose quota served the model that
    /// ran, as the catalog of the account lists it.
    pub(in crate::quota) fn serving_default_bucket<'a>(
        &self,
        model_buckets: &'a BTreeMap<ModelBucket, ModelBucket>,
    ) -> Option<&'a ModelBucket> {
        if self.bucket != ModelBucket::default_bucket() {
            return None;
        }
        model_buckets.get(self.ran_model.as_ref()?)
    }

    /// Whether this is a limit `agy` printed while it ran on its default model.
    pub(in crate::quota) fn is_on_agy_default_model(&self) -> bool {
        self.bucket == ModelBucket::default_bucket()
            && self
                .reason
                .strip_prefix(PASSIVE_COOLDOWN_REASON_PREFIX)
                .and_then(|rest| rest.strip_prefix(':'))
                .and_then(|provider| provider.parse().ok())
                == Some(ProviderKind::Agy)
    }

    /// Returns `true` if the cooldown is still active at `now`.
    #[must_use]
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.resets_at > now
    }

    /// Returns the remaining duration until reset, or `None` if already expired.
    #[must_use]
    pub fn remaining(&self, now: DateTime<Utc>) -> Option<TimeDelta> {
        let delta = self.resets_at.signed_duration_since(now);
        if delta > TimeDelta::zero() {
            Some(delta)
        } else {
            None
        }
    }
}
