use super::*;
use crate::testing::{HIGH_QUOTA_PCT, TEST_COOLDOWN_HOURS};
use crate::*;
use chrono::{TimeDelta, Utc};

#[test]
fn passive_cooldown_on_mapped_model_clears_when_scope_has_quota() {
    let now = Utc::now();
    let model: ModelBucket = "openrouter/meta:free".parse().expect("model");
    let scope: ModelBucket = "openrouter-free".parse().expect("scope");
    let mut status = AccountStatus::empty("open".parse().expect("id"));
    status.model_buckets.insert(model.clone(), scope.clone());
    status.set_cooldown(CooldownEntry {
        bucket: model,
        resets_at: now + TimeDelta::hours(TEST_COOLDOWN_HOURS),
        reason: "detected-rate-limit:opencode".to_owned(),
    });
    status.refresh_probe_windows(
        vec![QuotaWindow {
            window_name: "free-requests-daily".to_owned(),
            bucket: scope,
            remaining: Some(RemainingPercent::try_from(HIGH_QUOTA_PCT).expect("pct")),
            resets_at: None,
        }],
        Vec::new(),
        now,
    );
    assert_eq!(status.cooldowns, []);
}

#[test]
fn adopting_passive_cooldowns_ignores_probe_cooldowns_and_keeps_the_later_reset() {
    let now = Utc::now();
    let sooner = now + TimeDelta::hours(1);
    let later = now + TimeDelta::hours(TEST_COOLDOWN_HOURS);
    let cooldown = |bucket: &str, resets_at, prefix: &str| CooldownEntry {
        bucket: bucket.parse().expect("bucket"),
        resets_at,
        reason: format!("{prefix}fixture"),
    };
    let id: AccountId = "work".parse().expect("id");
    let mut measured = AccountStatus::empty(id.clone());
    measured.set_cooldown(cooldown(
        "kept",
        later,
        quota::PASSIVE_COOLDOWN_REASON_PREFIX,
    ));
    let mut latest = AccountStatus::empty(id);
    for entry in [
        cooldown("kept", sooner, quota::PASSIVE_COOLDOWN_REASON_PREFIX),
        cooldown("hit", sooner, quota::PASSIVE_COOLDOWN_REASON_PREFIX),
        cooldown("probed", later, AGY_PROBE_COOLDOWN_REASON_PREFIX),
    ] {
        latest.set_cooldown(entry);
    }

    measured.adopt_passive_cooldowns(&latest);

    let adopted: Vec<_> = measured
        .cooldowns
        .iter()
        .map(|entry| (entry.bucket.as_str(), entry.resets_at))
        .collect();
    assert_eq!(adopted, [("kept", later), ("hit", sooner)]);
}
