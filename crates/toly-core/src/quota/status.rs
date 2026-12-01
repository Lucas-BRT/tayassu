//! Everything recorded about one account.

mod availability;
mod readings;
mod sessions;
mod updates;

use crate::account::{AccountConfig, AccountId, DEFAULT_MODEL_BUCKET, ModelBucket};
use crate::quota::budget::KeyBudget;
use crate::quota::cooldown::CooldownEntry;
use crate::quota::failure::ProbeFailure;
use crate::quota::health::AccountHealth;
use crate::quota::window::QuotaWindow;
use crate::usage::Metric;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Lookup abstraction over account runtime statuses.
pub trait StatusLookup {
    /// Looks up the runtime status for `account_id`, if recorded.
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus>;
}

impl StatusLookup for [AccountStatus] {
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus> {
        self.iter().find(|status| &status.account_id == account_id)
    }
}

impl StatusLookup for Vec<AccountStatus> {
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus> {
        self.as_slice().status_for(account_id)
    }
}

/// Mutable runtime state tracked locally for one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStatus {
    /// Account this status belongs to.
    pub account_id: AccountId,
    /// Last time an active probe refreshed this account.
    pub last_probed_at: Option<DateTime<Utc>>,
    /// Latest quota windows observed from probes.
    #[serde(default)]
    pub windows: Vec<QuotaWindow>,
    /// Discovered model IDs and the integration quota bucket that applies to each.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_buckets: BTreeMap<ModelBucket, ModelBucket>,
    /// `OpenRouter` key budget, when provided by the current probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_budget: Option<KeyBudget>,
    /// What the current probe reported beyond [`Self::windows`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<Metric>,
    /// Recorded cooldown entries per model bucket.
    #[serde(default)]
    pub cooldowns: Vec<CooldownEntry>,
    /// Most recent failed probe, cleared on the next successful probe.
    #[serde(default)]
    pub last_probe_error: Option<ProbeFailure>,
    /// Number of concurrent `toly run` sessions currently using this account.
    #[serde(default)]
    pub active_sessions: u32,
    /// Process ids of the sessions counted in [`Self::active_sessions`], used to drop sessions
    /// whose `toly` process was killed without running its destructors.
    #[serde(default)]
    pub session_pids: Vec<u32>,
    /// Optional OS process start-time ticks keyed by PID to detect PID recycling.
    #[serde(
        rename = "session_start_ticks",
        alias = "session_tokens",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub session_tokens: BTreeMap<u32, u64>,
}

pub(in crate::quota) fn bucket_covers(
    model_buckets: &BTreeMap<ModelBucket, ModelBucket>,
    scope: &ModelBucket,
    target: &ModelBucket,
) -> bool {
    scope == target
        || scope.as_str() == DEFAULT_MODEL_BUCKET
        || model_buckets.get(target) == Some(scope)
}

impl AccountStatus {
    /// Creates an empty runtime status for `account_id`.
    #[must_use]
    pub fn empty(account_id: AccountId) -> Self {
        Self {
            account_id,
            last_probed_at: None,
            windows: Vec::new(),
            model_buckets: BTreeMap::new(),
            key_budget: None,
            metrics: Vec::new(),
            cooldowns: Vec::new(),
            last_probe_error: None,
            active_sessions: 0,
            session_pids: Vec::new(),
            session_tokens: BTreeMap::new(),
        }
    }

    /// Classifies overall account health for `bucket` at `now`.
    #[must_use]
    pub fn classify(
        account: &AccountConfig,
        status: Option<&Self>,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> AccountHealth {
        if !account.enabled {
            return AccountHealth::Disabled;
        }
        if let Some(failure) = status.and_then(|st| st.last_probe_error.as_ref()) {
            return if failure.is_authentication() {
                AccountHealth::AuthRequired
            } else {
                AccountHealth::ProbeError
            };
        }
        if let Some(cd) = status.and_then(|st| st.active_cooldown(bucket, now)) {
            return AccountHealth::Cooling(cd.remaining(now));
        }
        if status.is_some_and(|st| {
            !st.is_available(bucket, now)
                || (account.provider == crate::ProviderKind::Agy
                    && bucket == &ModelBucket::default_bucket()
                    && ["claude", "gemini"].into_iter().all(|family| {
                        family
                            .parse::<ModelBucket>()
                            .is_ok_and(|family| !st.is_available(&family, now))
                    }))
        }) {
            return AccountHealth::Exhausted;
        }
        let has_sub_cooldown = status.is_some_and(|st| {
            st.cooldowns.iter().any(|cd| cd.is_active(now))
                || st.windows.iter().any(|window| window.is_exhausted_at(now))
        });
        if has_sub_cooldown {
            return AccountHealth::Partial;
        }
        if status.is_none_or(|st| {
            st.key_budget.is_none()
                && !st.has_unlimited_quota(bucket)
                && st.windows.iter().all(|window| {
                    window.remaining.is_none() || window.resets_at.is_some_and(|reset| reset <= now)
                })
        }) {
            return AccountHealth::Unknown;
        }
        AccountHealth::Ready
    }

    /// Returns the compact login verification label (`required`, `ok`, `unverified`).
    #[must_use]
    pub fn login_label(status: Option<&Self>) -> &'static str {
        match status {
            Some(st) if st.needs_login() => "required",
            Some(st) if st.last_probe_error.is_none() && st.last_probed_at.is_some() => "ok",
            _ => "unverified",
        }
    }

    /// Returns whether `model` belongs to an authenticated integration or is a free-tier model.
    #[must_use]
    pub fn is_model_visible(&self, model: &ModelBucket) -> bool {
        if model.is_free_variant() {
            return true;
        }
        model.as_str().split_once('/').is_none_or(|(provider, _)| {
            self.windows
                .iter()
                .any(|window| window.window_name == "auth" && window.bucket.as_str() == provider)
        })
    }
}
