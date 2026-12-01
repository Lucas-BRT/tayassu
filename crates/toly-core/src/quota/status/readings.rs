//! What the recorded quota says.

use crate::account::ModelBucket;
use crate::quota::percent::RemainingPercent;
use crate::quota::status::AccountStatus;
use crate::quota::window::{RESET_LABEL, WindowState};
use chrono::{DateTime, Utc};

impl AccountStatus {
    /// Returns `true` when `bucket` is covered by an unlimited entitlement window.
    #[must_use]
    pub fn has_unlimited_quota(&self, bucket: &ModelBucket) -> bool {
        self.windows
            .iter()
            .any(|window| self.covers(&window.bucket, bucket) && window.is_unlimited())
    }

    /// Returns `true` when authentication was confirmed without a probe failure.
    #[must_use]
    pub fn has_confirmed_auth(&self) -> bool {
        self.last_probe_error.is_none()
            && (self.last_probed_at.is_some()
                || self
                    .windows
                    .iter()
                    .any(|window| window.window_name == "auth"))
    }

    /// Returns the sortable quota rank for `bucket`, ranking unlimited entitlements above `100%`.
    #[must_use]
    pub fn quota_rank(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> Option<u8> {
        if self.has_unlimited_quota(bucket) {
            Some(u8::MAX)
        } else {
            self.lowest_remaining_percent(bucket, now)
                .map(RemainingPercent::value)
        }
    }

    /// Returns the minimum known remaining percentage across windows covering `bucket`.
    #[must_use]
    pub fn lowest_remaining_percent(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<RemainingPercent> {
        self.windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket))
            .filter(|window| window.resets_at.is_none_or(|reset| reset > now))
            .filter_map(|window| window.remaining)
            .min()
    }

    /// Worst reading state across windows covering `bucket` (`Reset` > `Stale` > `Unknown` > `Fresh`).
    #[must_use]
    pub fn bucket_state(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> Option<WindowState> {
        let probed_at = self.last_probed_at;
        let states: Vec<_> = self
            .windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket))
            .map(|window| window.state(probed_at, now))
            .collect();
        [
            WindowState::Reset,
            WindowState::Stale,
            WindowState::Unknown,
            WindowState::Fresh,
        ]
        .into_iter()
        .find(|candidate| states.contains(candidate))
    }

    /// Compact quota text for `bucket`: `43%`, `~43%` (stale), `reset`, `unlimited`, or `unknown`.
    #[must_use]
    pub fn quota_label(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> String {
        match self.bucket_state(bucket, now) {
            Some(WindowState::Reset) => RESET_LABEL.to_owned(),
            state => self.lowest_remaining_percent(bucket, now).map_or_else(
                || {
                    if self.has_unlimited_quota(bucket) {
                        "unlimited".to_owned()
                    } else {
                        "unknown".to_owned()
                    }
                },
                |pct| match state {
                    Some(WindowState::Fresh) => pct.to_string(),
                    _ => format!("~{pct}"),
                },
            ),
        }
    }

    /// Returns the earliest known reset timestamp among windows covering `bucket`.
    #[must_use]
    pub fn soonest_reset(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket))
            .filter(|window| window.remaining.is_some())
            .filter_map(|window| window.resets_at)
            .filter(|reset| *reset > now)
            .min()
    }
}
