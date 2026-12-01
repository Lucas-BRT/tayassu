//! Whether an account can be used, and from when.

use crate::account::ModelBucket;
use crate::quota::cooldown::{CooldownEntry, PASSIVE_COOLDOWN_REASON_PREFIX};
use crate::quota::failure::ProbeFailure;
use crate::quota::status::{AccountStatus, bucket_covers};
use crate::usage::{MetricRole, PaidUsageOffer};
use chrono::{DateTime, Utc};

impl AccountStatus {
    /// Returns whether the last probe explicitly reported missing or expired credentials.
    #[must_use]
    pub fn needs_login(&self) -> bool {
        self.last_probe_error
            .as_ref()
            .is_some_and(ProbeFailure::is_authentication)
    }

    /// Returns whether automatic routing can use this account and model.
    #[must_use]
    pub fn can_route(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> bool {
        !self.needs_login() && self.is_available(bucket, now)
    }

    pub(in crate::quota) fn covers(&self, scope: &ModelBucket, target: &ModelBucket) -> bool {
        bucket_covers(&self.model_buckets, scope, target)
    }

    /// Returns the active cooldown blocking `bucket` (or the default bucket) at `now`.
    #[must_use]
    pub fn active_cooldown(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<&CooldownEntry> {
        self.cooldowns
            .iter()
            .filter(|entry| entry.is_active(now))
            .filter(|entry| self.covers(&entry.bucket, bucket))
            .max_by_key(|entry| entry.resets_at)
    }

    /// Returns `true` if no active cooldown or exhausted window blocks `bucket` at `now`.
    #[must_use]
    pub fn is_available(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> bool {
        if self.active_cooldown(bucket, now).is_some() {
            return false;
        }
        !self
            .windows
            .iter()
            .any(|window| self.covers(&window.bucket, bucket) && window.is_exhausted_at(now))
    }

    /// The paid usage that could serve `bucket` now: only when an included limit is
    /// used up, never for an account that needs a login or that something other than a
    /// detected rate limit has put on hold.
    #[must_use]
    pub fn paid_usage_offer(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<PaidUsageOffer> {
        let used_up = self
            .windows
            .iter()
            .any(|window| self.covers(&window.bucket, bucket) && window.is_exhausted_at(now));
        let held = self.cooldowns.iter().any(|entry| {
            entry.is_active(now)
                && self.covers(&entry.bucket, bucket)
                && !entry.reason.starts_with(PASSIVE_COOLDOWN_REASON_PREFIX)
        });
        if !used_up || held || self.needs_login() {
            return None;
        }
        self.metrics.iter().find_map(|metric| {
            let MetricRole::Reserve { usable: true } = metric.role else {
                return None;
            };
            Some(PaidUsageOffer {
                reading: metric.reading.clone(),
                resets_at: self.next_available_at(bucket, now),
            })
        })
    }

    /// Returns the time at which all currently blocking limits will have lifted, if known.
    #[must_use]
    pub fn next_available_at(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let mut latest = self
            .active_cooldown(bucket, now)
            .map(|entry| entry.resets_at);
        for window in self
            .windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket) && window.is_exhausted_at(now))
        {
            let reset = window.resets_at?;
            latest = Some(latest.map_or(reset, |known| known.max(reset)));
        }
        latest
    }
}

#[cfg(test)]
mod paid_usage_tests {
    use super::*;
    use crate::usage::{MetricPeriod, MetricReading, MetricScope, Money};
    use crate::{Metric, QuotaWindow, RemainingPercent};
    use chrono::TimeDelta;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).expect("time")
    }

    /// An account with `percent` of its plan left and paid usage `usable` or not.
    fn account(percent: u8, usable: bool) -> AccountStatus {
        let mut status = AccountStatus::empty("work".parse().expect("id"));
        status.windows = vec![QuotaWindow {
            window_name: "current session".to_owned(),
            bucket: ModelBucket::default_bucket(),
            remaining: Some(RemainingPercent::try_from(percent).expect("percent")),
            resets_at: Some(now() + TimeDelta::hours(1)),
        }];
        status.metrics = vec![Metric {
            scope: MetricScope::Account,
            period: Some(MetricPeriod::Month),
            reading: MetricReading::Spend {
                used: Money {
                    minor: 205,
                    currency: "USD".to_owned(),
                    exponent: 2,
                },
                limit: None,
            },
            role: MetricRole::Reserve { usable },
        }];
        status
    }

    fn offered(status: &AccountStatus) -> bool {
        status
            .paid_usage_offer(&ModelBucket::default_bucket(), now())
            .is_some()
    }

    fn cooldown(reason: &str) -> CooldownEntry {
        CooldownEntry {
            bucket: ModelBucket::default_bucket(),
            resets_at: now() + TimeDelta::hours(2),
            reason: reason.to_owned(),
            ran_model: None,
        }
    }

    #[test]
    fn paid_usage_is_offered_only_once_the_included_limit_is_used_up() {
        let offer = account(0, true)
            .paid_usage_offer(&ModelBucket::default_bucket(), now())
            .expect("offer");
        let MetricReading::Spend { used, .. } = offer.reading else {
            panic!("not a spend reading");
        };
        assert_eq!(used.to_string(), "USD 2.05");
        assert_eq!(offer.resets_at, Some(now() + TimeDelta::hours(1)));
        assert!(!offered(&account(1, true)));
        assert!(!offered(&account(0, false)));
    }

    #[test]
    fn a_login_or_a_hold_of_the_users_rules_it_out() {
        let mut limited = account(0, true);
        limited.cooldowns = vec![cooldown("detected-rate-limit:claude")];
        assert!(offered(&limited));

        limited.cooldowns.push(cooldown("saving it for later"));
        assert!(!offered(&limited));

        let mut signed_out = account(0, true);
        signed_out.set_probe_failure(ProbeFailure::authentication("expired"));
        assert!(!offered(&signed_out));
    }
}
