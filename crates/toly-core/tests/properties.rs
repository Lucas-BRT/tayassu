use chrono::{TimeDelta, Utc};
use proptest::prelude::*;
use toly_core::{
    ADVICE_MAX_BREAK_EVEN_HORIZON_RATIO, ADVICE_MAX_BREAK_EVEN_TURNS,
    ADVICE_MIN_PAYBACK_HORIZON_TURNS, ADVICE_MIN_REMOVABLE_PCT, ADVICE_MIN_REMOVABLE_TOKENS,
    ADVICE_MIN_TURNS, ADVICE_MIN_WARM_CACHE_HIT_PCT, AccountId, CompactionAdvice, ContextOccupancy,
    CooldownEntry, MAX_ACCOUNT_ID_LEN, MAX_REMAINING_PERCENT, ModelBucket, ModelTelemetryProfile,
    RemainingPercent, SessionTelemetrySummary, TokenUsage,
};

/// Range of reset offsets exercised around the current instant.
const MAX_RESET_OFFSET_SECONDS: i64 = 86_400;

proptest! {
    #[test]
    fn accepted_account_ids_are_normalized_safe_and_round_trip(raw in ".*") {
        if let Ok(id) = raw.parse::<AccountId>() {
            let normalized = id.as_str();
            prop_assert!(!normalized.is_empty());
            prop_assert!(normalized.len() <= MAX_ACCOUNT_ID_LEN);
            prop_assert!(normalized.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'));
            prop_assert_eq!(normalized.parse::<AccountId>().expect("normalized id"), id);
        }
    }

    #[test]
    fn valid_account_ids_ignore_case_and_surrounding_whitespace(raw in "[A-Za-z0-9_-]{1,64}") {
        let padded = format!("  {raw}  ");
        let id = padded.parse::<AccountId>().expect("valid id");
        prop_assert_eq!(id.as_str(), raw.to_ascii_lowercase());
    }

    #[test]
    fn remaining_percent_accepts_only_the_documented_range(value in any::<u8>()) {
        match RemainingPercent::try_from(value) {
            Ok(percent) => {
                prop_assert!(value <= MAX_REMAINING_PERCENT);
                prop_assert_eq!(percent.value(), value);
                prop_assert_eq!(percent.is_exhausted(), value == 0);
            }
            Err(_) => prop_assert!(value > MAX_REMAINING_PERCENT),
        }
    }

    #[test]
    fn cooldown_is_active_exactly_until_its_reset(offset in -MAX_RESET_OFFSET_SECONDS..=MAX_RESET_OFFSET_SECONDS) {
        let now = Utc::now();
        let cooldown = CooldownEntry {
            bucket: ModelBucket::default(),
            resets_at: now + TimeDelta::seconds(offset),
            reason: "test".to_owned(),
 ran_model: None,
        };
        prop_assert_eq!(cooldown.is_active(now), offset > 0);
        prop_assert_eq!(cooldown.remaining(now), (offset > 0).then(|| TimeDelta::seconds(offset)));
    }

    #[test]
    fn conservative_compaction_advice_always_enforces_evidence_invariants(
        turns in 1usize..18,
        floor in 10_000u64..150_000,
        growth in 0u64..35_000,
        hit_pct in 0u64..=100,
        idle_secs in 0i64..1_200,
        payback_turns in 0u64..24,
        warm_trigger in proptest::option::of(20_000u64..400_000),
        cold_trigger in proptest::option::of(20_000u64..400_000),
    ) {
        let now = Utc::now();
        let mut session = SessionTelemetrySummary {
            session_id: "prop-ses".to_owned(),
            ..SessionTelemetrySummary::default()
        };
        let window = 500_000;
        for idx in 0..turns {
            let ctx = (floor + growth.saturating_mul(idx as u64)).min(window);
            let cache_read = ctx.saturating_mul(hit_pct) / 100;
            let uncached = ctx.saturating_sub(cache_read).max(500);
            let delta = i64::try_from(turns - 1 - idx).unwrap_or(i64::MAX);
            let ts = now - TimeDelta::seconds(idle_secs + delta * 20);
            session.record_turn(
                Some(ts),
                TokenUsage {
                    uncached_input: uncached,
                    cache_read,
                    output: 400,
                    ..TokenUsage::default()
                },
                Some(ContextOccupancy {
                    context_tokens: ctx,
                    context_window: Some(window),
                }),
            );
        }
        let profile = ModelTelemetryProfile {
            context_window: window,
            payback_turns,
            warm_trigger_tokens: warm_trigger,
            cold_trigger_tokens: cold_trigger,
            ..ModelTelemetryProfile::default()
        };

        let advice = session.evaluate_compaction_advice(now, &profile);
        let is_compact = matches!(advice, Some(CompactionAdvice::Compact { .. }));
        if turns < usize::try_from(ADVICE_MIN_TURNS).expect("min turns") {
            prop_assert!(!is_compact);
        }
        if let Some(CompactionAdvice::Compact {
            expected_delta_units,
            break_even_turns,
            cache_cold,
            removable_tokens,
            ..
        }) = advice
        {
            let live = session.latest_context.expect("ctx").context_tokens;
            prop_assert!(session.turns >= ADVICE_MIN_TURNS);
            prop_assert!(session.observed_fixed_floor_tokens().is_some());
            prop_assert!(removable_tokens >= ADVICE_MIN_REMOVABLE_TOKENS);
            prop_assert!(removable_tokens.saturating_mul(100) >= live.saturating_mul(ADVICE_MIN_REMOVABLE_PCT));
            prop_assert!(payback_turns >= ADVICE_MIN_PAYBACK_HORIZON_TURNS);
            prop_assert!(break_even_turns.is_finite() && break_even_turns > 0.0);
            prop_assert!(break_even_turns <= ADVICE_MAX_BREAK_EVEN_TURNS);
            let payback_f64 = f64::from(u32::try_from(payback_turns).unwrap_or(u32::MAX));
            let turns_f64 = f64::from(u32::try_from(session.turns).unwrap_or(u32::MAX));
            prop_assert!(break_even_turns <= payback_f64 * ADVICE_MAX_BREAK_EVEN_HORIZON_RATIO);
            prop_assert!(break_even_turns <= turns_f64);
            prop_assert!(expected_delta_units.is_finite() && expected_delta_units > 0.0);
            if !cache_cold {
                prop_assert!(
                    session
                        .usage
                        .cache_hit_percent()
                        .is_some_and(|hit| hit >= ADVICE_MIN_WARM_CACHE_HIT_PCT)
                );
                if let Some(trigger) = warm_trigger {
                    prop_assert!(live >= trigger);
                }
            } else if let Some(trigger) = cold_trigger {
                prop_assert!(live >= trigger);
            }
        }
    }
}

#[test]
fn identifier_length_boundaries_are_enforced() {
    assert!("".parse::<AccountId>().is_err());
    assert!(
        "a".repeat(MAX_ACCOUNT_ID_LEN - 1)
            .parse::<AccountId>()
            .is_ok()
    );
    assert!("a".repeat(MAX_ACCOUNT_ID_LEN).parse::<AccountId>().is_ok());
    assert!(
        "a".repeat(MAX_ACCOUNT_ID_LEN + 1)
            .parse::<AccountId>()
            .is_err()
    );
    assert!("../profile".parse::<AccountId>().is_err());
}

#[test]
fn an_alias_of_a_model_catalog_is_a_bucket() {
    // `OpenRouter` names its "latest" aliases with a tilde, as `opencode models` lists them.
    let alias = "openrouter/~moonshotai/kimi-pro-latest";

    let bucket: ModelBucket = alias.parse().expect("alias");

    assert_eq!(bucket.as_str(), alias);
}

#[test]
fn cooldown_expires_at_the_reset_instant() {
    let now = Utc::now();
    let cooldown = CooldownEntry {
        bucket: ModelBucket::default(),
        resets_at: now,
        reason: "test".to_owned(),
        ran_model: None,
    };
    assert!(!cooldown.is_active(now));
    assert_eq!(cooldown.remaining(now), None);
    assert!(cooldown.is_active(now - TimeDelta::seconds(1)));
}
