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
        ran_model: None,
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

/// A reading of one window of `bucket` with `remaining` percent left.
fn weekly(bucket: &str, remaining: u8) -> QuotaWindow {
    QuotaWindow {
        window_name: "weekly".to_owned(),
        bucket: bucket.parse().expect("bucket"),
        remaining: Some(RemainingPercent::try_from(remaining).expect("pct")),
        resets_at: None,
    }
}

/// Whether a limit `provider` printed on the default model survives a reading of
/// `windows`.
fn default_limit_survives(provider: &str, windows: Vec<QuotaWindow>) -> bool {
    let now = Utc::now();
    let mut status = AccountStatus::empty("work".parse().expect("id"));
    status.set_cooldown(CooldownEntry {
        bucket: ModelBucket::default_bucket(),
        resets_at: now + TimeDelta::hours(TEST_COOLDOWN_HOURS),
        reason: format!("detected-rate-limit:{provider}"),
        ran_model: None,
    });
    status.refresh_probe_windows(windows, Vec::new(), now);
    !status.cooldowns.is_empty()
}

#[test]
fn an_agy_limit_on_the_default_model_clears_when_one_family_has_quota() {
    let spent = MIN_REMAINING_PERCENT;
    let left = HIGH_QUOTA_PCT;

    assert!(!default_limit_survives(
        "agy",
        vec![weekly("gemini", left), weekly("claude", spent)]
    ));
    assert!(default_limit_survives(
        "agy",
        vec![weekly("gemini", spent), weekly("claude", spent)]
    ));
    // One spent window is enough to hold its family back.
    assert!(default_limit_survives(
        "agy",
        vec![
            weekly("gemini", left),
            weekly("gemini", spent),
            weekly("claude", spent)
        ]
    ));
    assert!(default_limit_survives("agy", Vec::new()));
    // The families are agy's: quota elsewhere says nothing about another CLI's default.
    assert!(default_limit_survives(
        "opencode",
        vec![weekly("gemini", left)]
    ));
}

/// Hours of a hold that outlasts any limit of these tests.
const LONG_HOLD_HOURS: i64 = 100;
/// How much the later of two readings of a window has less left.
const USED_SINCE_PCT: u8 = 1;

/// A reading of `bucket` that can be ordered against a later one by what is left.
fn dated(bucket: &str, remaining: u8) -> QuotaWindow {
    QuotaWindow {
        resets_at: Some(Utc::now() + TimeDelta::days(3)),
        ..weekly(bucket, remaining)
    }
}

fn held(bucket: &str, hours: i64, reason: &str) -> CooldownEntry {
    CooldownEntry {
        bucket: bucket.parse().expect("bucket"),
        resets_at: Utc::now() + TimeDelta::hours(hours),
        reason: reason.to_owned(),
        ran_model: None,
    }
}

#[test]
fn a_partial_reading_only_clears_limits_on_what_it_read() {
    let claude = dated("claude", HIGH_QUOTA_PCT);
    let gemini = dated("gemini", HIGH_QUOTA_PCT);
    let used = |window: &QuotaWindow| QuotaWindow {
        remaining: Some(RemainingPercent::try_from(HIGH_QUOTA_PCT - USED_SINCE_PCT).expect("pct")),
        ..window.clone()
    };
    let mut status = AccountStatus::empty("work".parse().expect("id"));
    status.windows = vec![claude.clone(), gemini.clone()];
    status.set_cooldown(held(
        "claude",
        TEST_COOLDOWN_HOURS,
        "detected-rate-limit:agy",
    ));

    assert!(status.advance_windows(vec![used(&gemini)], Utc::now()));
    assert_eq!(status.cooldowns.len(), 1, "claude was not read again");

    assert!(status.advance_windows(vec![used(&claude)], Utc::now()));
    assert_eq!(status.cooldowns, []);
}

#[test]
fn a_detected_limit_leaves_a_hold_set_by_hand() {
    let mut status = AccountStatus::empty("work".parse().expect("id"));
    status.set_cooldown(held("default", LONG_HOLD_HOURS, "keep for tomorrow"));
    for hours in [1, TEST_COOLDOWN_HOURS] {
        status.set_cooldown(held("default", hours, "detected-rate-limit:claude"));
    }
    assert_eq!(status.cooldowns.len(), 2, "one detected limit and the hold");

    status.refresh_probe_windows(
        vec![weekly("default", HIGH_QUOTA_PCT)],
        Vec::new(),
        Utc::now(),
    );
    let left: Vec<_> = status.cooldowns.iter().map(|entry| &entry.reason).collect();
    assert_eq!(left, ["keep for tomorrow"]);

    // A hold set by hand still replaces everything on its bucket.
    status.set_cooldown(held("default", 1, "detected-rate-limit:claude"));
    status.set_cooldown(held("default", 1, "manual"));
    assert_eq!(status.cooldowns.len(), 1);
}

/// Whether a limit hit while `ran_model` was asked for on the default bucket survives a
/// reading of `windows`, in an account whose catalog serves that model from `go`.
fn limit_of_a_model_survives(ran_model: Option<&str>, windows: Vec<QuotaWindow>) -> bool {
    let mut status = AccountStatus::empty("open".parse().expect("id"));
    status.model_buckets.insert(
        "opencode-go/kimi".parse().expect("model"),
        "opencode-go".parse().expect("scope"),
    );
    status.set_cooldown(CooldownEntry {
        ran_model: ran_model.map(|model| model.parse().expect("model")),
        ..held(
            "default",
            TEST_COOLDOWN_HOURS,
            "detected-rate-limit:opencode",
        )
    });
    status.refresh_probe_windows(windows, Vec::new(), Utc::now());
    !status.cooldowns.is_empty()
}

#[test]
fn a_limit_of_a_known_model_clears_only_on_quota_of_the_integration_serving_it() {
    let ran = Some("opencode-go/kimi");
    let own = |left| weekly("opencode-go", left);
    let other = || weekly("openrouter", HIGH_QUOTA_PCT);
    let unmeasured = || QuotaWindow {
        remaining: None,
        ..own(HIGH_QUOTA_PCT)
    };

    assert!(!limit_of_a_model_survives(
        ran,
        vec![own(HIGH_QUOTA_PCT), unmeasured()]
    ));
    assert!(limit_of_a_model_survives(
        ran,
        vec![own(HIGH_QUOTA_PCT), own(MIN_REMAINING_PERCENT)]
    ));
    assert!(limit_of_a_model_survives(ran, vec![unmeasured(), other()]));
    assert!(limit_of_a_model_survives(ran, vec![other()]));
    // Without the model, or with one the catalog does not list, nothing is known.
    assert!(limit_of_a_model_survives(None, vec![own(HIGH_QUOTA_PCT)]));
    assert!(limit_of_a_model_survives(
        Some("openrouter/unlisted"),
        vec![own(HIGH_QUOTA_PCT), other()]
    ));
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
        ran_model: None,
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
