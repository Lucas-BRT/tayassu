use super::*;
use crate::testing::{HIGH_QUOTA_PCT, TEST_COOLDOWN_HOURS};
use crate::*;
use chrono::{TimeDelta, Utc};

/// Priority assigned to the preferred student account in routing tests.
const STUDENT_PRIORITY: u8 = 10;

/// Priority assigned to the secondary pro account in routing tests.
const PRO_PRIORITY: u8 = 20;

/// Low remaining quota percentage fixture.
const LOW_QUOTA_PCT: u8 = 25;

#[test]
fn router_skips_cooling_down_account_and_picks_next() {
    let now = Utc::now();
    let mut student = AccountConfig::new(
        "agy-student".parse().expect("id"),
        ProviderKind::Agy,
        "Student plan".parse().expect("label"),
    );
    student.priority = Priority::new(STUDENT_PRIORITY);

    let mut pro = AccountConfig::new(
        "agy-pro".parse().expect("id"),
        ProviderKind::Agy,
        "Personal Pro".parse().expect("label"),
    );
    pro.priority = Priority::new(PRO_PRIORITY);

    let mut student_status = AccountStatus::empty(student.id.clone());
    student_status.set_cooldown(CooldownEntry {
        bucket: ModelBucket::default_bucket(),
        resets_at: now + TimeDelta::hours(TEST_COOLDOWN_HOURS),
        reason: "probe".to_owned(),
        ran_model: None,
    });

    let accounts = [student, pro.clone()];
    let router = AccountRouter::new(SelectionPolicy::Priority);
    let picked = router
        .select(
            &accounts,
            &[student_status],
            ProviderKind::Agy,
            &ModelBucket::default_bucket(),
            now,
        )
        .expect("pro account should be selected");

    assert_eq!(picked.id, pro.id);
}

#[test]
fn router_most_quota_prefers_higher_remaining_percent() {
    let now = Utc::now();
    let mut first = AccountConfig::new(
        "claude-work".parse().expect("id"),
        ProviderKind::Claude,
        "Work".parse().expect("label"),
    );
    first.priority = Priority::new(STUDENT_PRIORITY);

    let mut second = AccountConfig::new(
        "claude-personal".parse().expect("id"),
        ProviderKind::Claude,
        "Personal".parse().expect("label"),
    );
    second.priority = Priority::new(PRO_PRIORITY);

    let mut first_status = AccountStatus::empty(first.id.clone());
    first_status.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: Some(RemainingPercent::try_from(LOW_QUOTA_PCT).expect("pct")),
        resets_at: Some(now + TimeDelta::hours(TEST_COOLDOWN_HOURS)),
    });

    let mut second_status = AccountStatus::empty(second.id.clone());
    second_status.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: Some(RemainingPercent::try_from(HIGH_QUOTA_PCT).expect("pct")),
        resets_at: Some(now + TimeDelta::hours(TEST_COOLDOWN_HOURS)),
    });

    let accounts = [first, second.clone()];
    let router = AccountRouter::new(SelectionPolicy::MostQuota);
    let picked = router
        .select(
            &accounts,
            &[first_status, second_status],
            ProviderKind::Claude,
            &ModelBucket::default_bucket(),
            now,
        )
        .expect("higher quota account should be selected");

    assert_eq!(picked.id, second.id);
}

#[test]
fn router_soonest_reset_and_expired_cooldown_handling() {
    let now = Utc::now();
    let mut soon = AccountConfig::new(
        "copilot-a".parse().expect("id"),
        ProviderKind::Copilot,
        "Copilot A".parse().expect("label"),
    );
    soon.priority = Priority::new(PRO_PRIORITY);

    let mut later = AccountConfig::new(
        "copilot-b".parse().expect("id"),
        ProviderKind::Copilot,
        "Copilot B".parse().expect("label"),
    );
    later.priority = Priority::new(STUDENT_PRIORITY);

    let mut soon_status = AccountStatus::empty(soon.id.clone());
    soon_status.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: Some(RemainingPercent::try_from(LOW_QUOTA_PCT).expect("pct")),
        resets_at: Some(now + TimeDelta::hours(1)),
    });
    // Expired cooldown must not block selection.
    soon_status.set_cooldown(CooldownEntry {
        bucket: ModelBucket::default_bucket(),
        resets_at: now - TimeDelta::minutes(1),
        reason: "expired".to_owned(),
        ran_model: None,
    });

    let mut later_status = AccountStatus::empty(later.id.clone());
    later_status.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: Some(RemainingPercent::try_from(HIGH_QUOTA_PCT).expect("pct")),
        resets_at: Some(now + TimeDelta::hours(TEST_COOLDOWN_HOURS)),
    });

    let accounts = [soon.clone(), later];
    let router = AccountRouter::new(SelectionPolicy::SoonestReset);
    let picked = router
        .select(
            &accounts,
            &[soon_status, later_status],
            ProviderKind::Copilot,
            &ModelBucket::default_bucket(),
            now,
        )
        .expect("soonest resetting account should be selected");

    assert_eq!(picked.id, soon.id);
}

#[test]
fn unavailability_is_unconfirmed_only_when_quota_is_required() {
    let now = Utc::now();
    let account = AccountConfig::new(
        "work".parse().expect("id"),
        ProviderKind::Codex,
        "Codex".parse().expect("label"),
    );
    let unmeasured = AccountStatus::empty(account.id.clone());
    let bucket = ModelBucket::default_bucket();
    let relaxed = AccountRouter::new(SelectionPolicy::Priority);
    for status in [None, Some(&unmeasured)] {
        assert_eq!(relaxed.unavailability(&account, status, &bucket, now), None);
        assert_eq!(
            relaxed
                .require_quota(true)
                .unavailability(&account, status, &bucket, now),
            Some(Unavailability::QuotaUnconfirmed)
        );
    }
}

#[test]
fn router_selects_idle_account_on_priority_tie_and_supports_fallback_chain() {
    let now = Utc::now();
    let mut agy = AccountConfig::new(
        "agy-a".parse().expect("id"),
        ProviderKind::Agy,
        "Agy".parse().expect("label"),
    );
    agy.priority = Priority::new(STUDENT_PRIORITY);
    let mut claude_busy = AccountConfig::new(
        "claude-a".parse().expect("id"),
        ProviderKind::Claude,
        "Claude A".parse().expect("label"),
    );
    claude_busy.priority = Priority::new(STUDENT_PRIORITY);
    let mut claude_idle = AccountConfig::new(
        "claude-b".parse().expect("id"),
        ProviderKind::Claude,
        "Claude B".parse().expect("label"),
    );
    claude_idle.priority = Priority::new(STUDENT_PRIORITY);

    let mut agy_st = AccountStatus::empty(agy.id.clone());
    agy_st.set_cooldown(CooldownEntry {
        bucket: "claude".parse().expect("bucket"),
        resets_at: now + TimeDelta::hours(TEST_COOLDOWN_HOURS),
        reason: "probe".to_owned(),
        ran_model: None,
    });
    let mut busy_st = AccountStatus::empty(claude_busy.id.clone());
    busy_st.sessions.add(1, None);

    let accounts = [agy, claude_busy, claude_idle.clone()];
    let statuses = [agy_st, busy_st];
    let chain: Vec<FallbackTarget> = vec![
        "agy:claude".parse().expect("target"),
        "claude".parse().expect("target"),
    ];

    let router = AccountRouter::new(SelectionPolicy::Priority);
    let (picked, bucket) = router
        .select_from_chain(&accounts, &statuses, &chain, now)
        .expect("chain should fall back to idle claude-b");
    assert_eq!(picked.id, claude_idle.id);
    assert_eq!(bucket.as_str(), "default");
}

#[test]
fn an_agy_family_whose_reset_passed_is_routed_while_the_other_is_spent() {
    let now = Utc::now();
    let spent = |bucket: &str, resets_at| QuotaWindow {
        window_name: "weekly".to_owned(),
        bucket: bucket.parse().expect("bucket"),
        remaining: Some(RemainingPercent::try_from(MIN_REMAINING_PERCENT).expect("pct")),
        resets_at: Some(resets_at),
    };
    let mut st = AccountStatus::empty("agy-a".parse().expect("id"));
    st.windows = vec![
        spent("gemini", now - TimeDelta::hours(TEST_COOLDOWN_HOURS)),
        spent("claude", now + TimeDelta::hours(TEST_COOLDOWN_HOURS)),
    ];

    let resolved = AccountRouter::new(SelectionPolicy::MostQuota).resolve_bucket(
        ProviderKind::Agy,
        Some(&st),
        &ModelBucket::default_bucket(),
        now,
    );

    assert_eq!(resolved.as_ref().map(ModelBucket::as_str), Some("gemini"));
}

#[test]
fn claude_require_quota_routes_default_or_measured_family() {
    let now = Utc::now();
    let claude = AccountConfig::new(
        "claude-a".parse().expect("id"),
        ProviderKind::Claude,
        "C".parse().expect("label"),
    );
    let mut st = AccountStatus::empty(claude.id.clone());
    st.last_probed_at = Some(now);
    st.windows.push(QuotaWindow {
        window_name: "current session".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: Some(RemainingPercent::try_from(HIGH_QUOTA_PCT).expect("pct")),
        resets_at: None,
    });
    st.windows.push(QuotaWindow {
        window_name: "current week (opus)".to_owned(),
        bucket: "opus".parse().expect("opus"),
        remaining: Some(RemainingPercent::try_from(LOW_QUOTA_PCT).expect("pct")),
        resets_at: None,
    });

    let router = AccountRouter::new(SelectionPolicy::MostQuota).require_quota(true);
    let default_bucket = ModelBucket::default_bucket();
    assert_eq!(
        router.resolve_bucket(ProviderKind::Claude, Some(&st), &default_bucket, now),
        Some(default_bucket.clone())
    );

    // Exhaust Opus, measure Sonnet > 0% => routes explicitly to `sonnet`.
    st.windows[1].remaining = Some(RemainingPercent::try_from(0).expect("zero"));
    st.windows.push(QuotaWindow {
        window_name: "current week (sonnet)".to_owned(),
        bucket: "sonnet".parse().expect("sonnet"),
        remaining: Some(RemainingPercent::try_from(HIGH_QUOTA_PCT).expect("pct")),
        resets_at: None,
    });
    assert_eq!(
        router
            .resolve_bucket(ProviderKind::Claude, Some(&st), &default_bucket, now)
            .as_ref()
            .map(ModelBucket::as_str),
        Some("sonnet")
    );
}
