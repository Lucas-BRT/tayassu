//! Core domain model, quota/cooldown state, and account routing for `toly`.

pub mod account;
mod account_values;
mod chain_name;
pub mod error;
mod model_name;
pub mod quota;
mod relative_link;
pub mod router;
pub mod usage;

pub use account::{
    AccountConfig, AccountId, DEFAULT_MODEL_BUCKET, MAX_ACCOUNT_ID_LEN, MAX_MODEL_BUCKET_LEN,
    ModelBucket, ProviderKind, Sharing,
};
pub use account_values::{AccountLabel, DEFAULT_ACCOUNT_PRIORITY, Priority, Shade};
pub use chain_name::ChainName;
pub use error::CoreError;
pub use model_name::ModelName;
pub use quota::{
    AGY_PROBE_COOLDOWN_REASON_PREFIX, AccountHealth, AccountStatus, CooldownEntry,
    DEFAULT_FALLBACK_COOLDOWN_SECS, FRESH_WINDOW_MINUTES, KeyBudget, MAX_REMAINING_PERCENT,
    MIN_REMAINING_PERCENT, ProbeFailure, ProbeFailureKind, QuotaWindow, RemainingPercent, Sessions,
    StatusLookup, WindowPeriod, WindowState, format_countdown,
};
pub use relative_link::RelativeLink;
pub use router::{AccountRouter, FallbackTarget, SelectionPolicy, Unavailability};
pub use usage::{
    Metric, MetricPeriod, MetricReading, MetricRole, MetricScope, Money, PaidUsageOffer,
};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, Utc};

    /// Priority assigned to the preferred student account in routing tests.
    const STUDENT_PRIORITY: u8 = 10;

    /// Priority assigned to the secondary pro account in routing tests.
    const PRO_PRIORITY: u8 = 20;

    /// Cooldown duration in hours used in routing tests.
    const TEST_COOLDOWN_HOURS: i64 = 5;

    /// High remaining quota percentage fixture.
    const HIGH_QUOTA_PCT: u8 = 85;

    /// Low remaining quota percentage fixture.
    const LOW_QUOTA_PCT: u8 = 25;

    #[test]
    fn account_id_normalizes_and_rejects_invalid_chars() {
        let valid: AccountId = "Agy_Student-1".parse().expect("valid account id");
        assert_eq!(valid.as_str(), "agy_student-1");

        let invalid = "bad/id".parse::<AccountId>();
        assert!(matches!(invalid, Err(CoreError::InvalidAccountId { .. })));
    }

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
    fn provider_kind_parses_all_supported_agents_and_display_pads() {
        assert_eq!(
            "copilot".parse::<ProviderKind>().expect("copilot"),
            ProviderKind::Copilot
        );
        assert_eq!(
            "github-copilot".parse::<ProviderKind>().expect("alias"),
            ProviderKind::Copilot
        );
        assert_eq!(
            "opencode".parse::<ProviderKind>().expect("opencode"),
            ProviderKind::Opencode
        );

        let id: AccountId = "agy-pro".parse().expect("id");
        assert_eq!(format!("{id:<12}"), "agy-pro     ");
        assert_eq!(format!("{:<10}", ProviderKind::Agy), "agy       ");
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
    fn dead_session_pids_are_pruned() {
        const LIVE_PID: u32 = 10;
        const DEAD_PID: u32 = 20;
        let mut status = AccountStatus::empty("a".parse().expect("id"));
        status.sessions.add(LIVE_PID, None);
        status.sessions.add(DEAD_PID, None);
        assert_eq!(status.sessions.count(), 2);

        let alive = |pid: u32| pid == LIVE_PID;
        assert!(status.sessions.any_dead(alive));
        status.sessions.prune_dead(alive);
        assert_eq!(status.sessions.count(), 1);
        assert!(!status.sessions.any_dead(alive));

        status.sessions.remove(LIVE_PID);
        assert_eq!(status.sessions.count(), 0);
    }

    #[test]
    fn recycled_pid_session_is_detected_and_pruned() {
        const REUSED_PID: u32 = 42;
        const OLD_START_TOKEN: u64 = 1000;
        const NEW_START_TOKEN: u64 = 2000;

        let mut status = AccountStatus::empty("a".parse().expect("id"));
        status.sessions.add(REUSED_PID, Some(OLD_START_TOKEN));
        assert_eq!(status.sessions.count(), 1);

        let token_lookup = |pid: u32| (pid == REUSED_PID).then_some(NEW_START_TOKEN);
        assert!(status.sessions.any_gone(token_lookup));
        status.sessions.prune_gone(token_lookup);
        assert_eq!(status.sessions.count(), 0);
        assert!(
            !serde_json::to_string(&status)
                .expect("json")
                .contains("session_start_ticks")
        );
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
}
