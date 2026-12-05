use proptest::prelude::*;
use toly_core::compaction_breakeven::CompactionTokenInput;

fn valid_input_strategy() -> impl Strategy<Value = CompactionTokenInput> {
    (
        1_u64..=1_000_000,
        0_u64..=500_000,
        0.0_f64..=1.0,
        0_u64..=50_000,
        0_u64..=100_000,
        0_u64..=100_000,
        0_u64..=50_000,
    )
        .prop_map(
            |(live, floor, ratio, summary, reread_p, reread_e, growth)| CompactionTokenInput {
                live_context_tokens: live,
                fixed_floor_tokens: floor,
                retention_ratio: ratio,
                summary_output_tokens: summary,
                persistent_reread_tokens: reread_p,
                ephemeral_reread_tokens: reread_e,
                growth_per_turn_tokens: growth,
                context_window_tokens: None,
            },
        )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Closed-form net_saved_tokens(N) must exactly equal step-by-step discrete simulation
    /// whenever neither path is clamped by a context window cap.
    #[test]
    fn closed_form_matches_discrete_simulation_exactly(
        input in valid_input_strategy(),
        turns in 0_u64..=200,
    ) {
        let eval = input.evaluate();
        let closed = eval.net_saved_tokens(turns);
        let simulated = input.simulate_cumulative_delta(turns);
        // Only exact when compaction actually shrinks context (effective_post <= live),
        // because simulation tracks effective_post > live as an extra per-turn loss while
        // saving_per_turn_tokens saturates at 0.
        if eval.effective_post_tokens <= input.live_context_tokens {
            prop_assert_eq!(closed, simulated);
        } else {
            // When effective_post > live, compaction loses tokens every turn on top of upfront.
            prop_assert!(simulated <= closed);
            prop_assert!(eval.break_even_turns.is_none());
        }
    }

    /// Per-turn context growth cancels out identically between Path A and Path B when uncapped.
    #[test]
    fn growth_invariance_when_uncapped(
        mut input in valid_input_strategy(),
        g1 in 0_u64..=100_000,
        g2 in 0_u64..=100_000,
        turns in 1_u64..=100,
    ) {
        input.context_window_tokens = None;
        input.growth_per_turn_tokens = g1;
        let eval1 = input.evaluate();
        let sim1 = input.simulate_cumulative_delta(turns);

        input.growth_per_turn_tokens = g2;
        let eval2 = input.evaluate();
        let sim2 = input.simulate_cumulative_delta(turns);

        prop_assert_eq!(eval1, eval2);
        prop_assert_eq!(sim1, sim2);
    }

    /// Zero-crossing / sign-change theorem at ceil_break_even_turns and first_profitable_turn.
    #[test]
    fn sign_change_at_break_even_boundaries(input in valid_input_strategy()) {
        let eval = input.evaluate();
        if let Some(be) = eval.break_even_turns {
            prop_assert!(be.is_finite());
            let ceil_t = eval.ceil_break_even_turns().unwrap();
            let prof_t = eval.first_profitable_turn().unwrap();

            prop_assert!(eval.net_saved_tokens(ceil_t) >= 0);
            if ceil_t > 0 {
                prop_assert!(eval.net_saved_tokens(ceil_t - 1) < 0);
            }
            prop_assert!(eval.is_profitable_at(prof_t));
            prop_assert!(!eval.is_profitable_at(prof_t - 1));
            prop_assert!(prof_t == ceil_t || prof_t == ceil_t + 1);
        } else {
            prop_assert!(eval.ceil_break_even_turns().is_none());
            prop_assert!(eval.first_profitable_turn().is_none());
            prop_assert!(!eval.is_profitable_at(1_000_000));
        }
    }

    /// Lower-bound theorem: pure-token break-even can never be less than 1.0 turn.
    #[test]
    fn break_even_never_below_one_turn(input in valid_input_strategy()) {
        let eval = input.evaluate();
        if let Some(be) = eval.break_even_turns {
            prop_assert!(be >= 1.0, "break-even {be} < 1.0 for {input:?}");
            let has_overhead = input.summary_output_tokens > 0
                || input.ephemeral_reread_tokens > 0
                || eval.effective_post_tokens > 0;
            if has_overhead {
                prop_assert!(be > 1.0, "expected strict > 1.0, got {be}");
            }
        }
    }

    /// Monotonicity: increasing summary_output_tokens or ephemeral_reread_tokens never decreases break-even.
    #[test]
    fn monotonic_in_upfront_overhead(
        input in valid_input_strategy(),
        extra_summary in 0_u64..=50_000,
        extra_ephemeral in 0_u64..=50_000,
    ) {
        let base = input.evaluate();
        let mut higher = input;
        higher.summary_output_tokens += extra_summary;
        higher.ephemeral_reread_tokens += extra_ephemeral;
        let next = higher.evaluate();

        match (base.break_even_turns, next.break_even_turns) {
            (Some(b), Some(n)) => prop_assert!(n >= b),
            (None, None) => {}
            _ => prop_assert!(false, "upfront overhead must not change whether saving_per_turn > 0"),
        }
    }

    /// Monotonicity: increasing persistent_reread_tokens, retention_ratio, or fixed_floor_tokens
    /// never decreases break-even (or makes it None).
    #[test]
    fn monotonic_in_post_compact_size(
        input in valid_input_strategy(),
        extra_reread_p in 0_u64..=50_000,
        extra_floor in 0_u64..=50_000,
        extra_ratio in 0.0_f64..=0.5,
    ) {
        let base = input.evaluate();
        let mut worse = input;
        worse.persistent_reread_tokens += extra_reread_p;
        worse.fixed_floor_tokens += extra_floor;
        worse.retention_ratio = (worse.retention_ratio + extra_ratio).min(1.0);
        let next = worse.evaluate();

        prop_assert!(next.effective_post_tokens >= base.effective_post_tokens);
        prop_assert!(next.saving_per_turn_tokens <= base.saving_per_turn_tokens);
        match (base.break_even_turns, next.break_even_turns) {
            (Some(b), Some(n)) => prop_assert!(n >= b),
            (Some(_) | None, None) => {}
            (None, Some(n)) => prop_assert!(false, "worse input became finite: {n}"),
        }
    }

    /// Scale invariance (homogeneity of degree 0) for exact quarter retention ratios.
    #[test]
    fn scale_invariance_degree_zero(
        live in 4_u64..=50_000,
        floor_pct in 0_u64..=4,
        ratio_quarters in 0_u8..=3,
        summary in 0_u64..=10_000,
        reread_p in 0_u64..=10_000,
        reread_e in 0_u64..=10_000,
        scale in 1_u64..=100,
    ) {
        // Choose multiples of 4 for both live and floor so removable = live - floor
        // is divisible by 4 and retention_ratio = ratio_quarters / 4.0 has zero rounding error.
        let live4 = live * 16;
        let floor4 = (live * 4 * floor_pct).min(live4);
        let r = f64::from(ratio_quarters) / 4.0;
        let a = CompactionTokenInput {
            live_context_tokens: live4,
            fixed_floor_tokens: floor4,
            retention_ratio: r,
            summary_output_tokens: summary,
            persistent_reread_tokens: reread_p,
            ephemeral_reread_tokens: reread_e,
            growth_per_turn_tokens: 0,
            context_window_tokens: None,
        };
        let b = CompactionTokenInput {
            live_context_tokens: live4 * scale,
            fixed_floor_tokens: floor4 * scale,
            retention_ratio: r,
            summary_output_tokens: summary * scale,
            persistent_reread_tokens: reread_p * scale,
            ephemeral_reread_tokens: reread_e * scale,
            growth_per_turn_tokens: 0,
            context_window_tokens: None,
        };

        let ea = a.evaluate();
        let eb = b.evaluate();
        match (ea.break_even_turns, eb.break_even_turns) {
            (Some(ba), Some(bb)) => prop_assert!((ba - bb).abs() < 1e-12, "{ba} vs {bb}"),
            (None, None) => {}
            other => prop_assert!(false, "scale changed finiteness: {other:?}"),
        }
    }

    /// When Path A hits context_window_tokens before Path B, the uncapped closed-form
    /// overestimates savings relative to the capped simulation.
    #[test]
    fn context_window_cap_bounds_closed_form(
        mut input in valid_input_strategy(),
        turns in 2_u64..=50,
    ) {
        let eval = input.evaluate();
        prop_assume!(eval.saving_per_turn_tokens > 0);
        input.growth_per_turn_tokens = input.growth_per_turn_tokens.max(1_000);
        // Place window cap above live_context_tokens so Path A hits it during `turns`.
        input.context_window_tokens = Some(input.live_context_tokens.saturating_add(500));

        let uncapped = eval.net_saved_tokens(turns);
        let capped = input.simulate_cumulative_delta(turns);
        prop_assert!(
            capped <= uncapped,
            "capped simulation ({capped}) exceeded uncapped closed-form ({uncapped})"
        );
    }

    /// Optimal period T* from optimal_schedule() globally minimizes steady-state average tokens/turn.
    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn optimal_schedule_minimizes_steady_state_tokens_per_turn(
        floor in 0_u64..=100_000,
        summary in 0_u64..=20_000,
        reread_p in 0_u64..=20_000,
        reread_e in 0_u64..=20_000,
        growth in 100_u64..=50_000,
        ratio_pct in 0_u8..=80,
        alt_t in 1_u64..=500,
    ) {
        let r = f64::from(ratio_pct) / 100.0;
        let input = CompactionTokenInput {
            live_context_tokens: floor.saturating_add(growth),
            fixed_floor_tokens: floor,
            retention_ratio: r,
            summary_output_tokens: summary,
            persistent_reread_tokens: reread_p,
            ephemeral_reread_tokens: reread_e,
            growth_per_turn_tokens: growth,
            context_window_tokens: None,
        };
        let sched = input.optimal_schedule().expect("growth > 0 and r < 1");
        let base_floor = (floor + reread_p) as f64;
        let k0 = (floor + reread_p + summary + reread_e) as f64;
        let g_eff = sched.effective_growth_per_turn;

        let avg_cost = |t: u64| -> f64 {
            let tf = t as f64;
            base_floor + 0.5 * g_eff * (tf + 1.0) + k0 / tf
        };

        let opt_cost = avg_cost(sched.optimal_period_turns);
        let alt_cost = avg_cost(alt_t);
        prop_assert!(
            opt_cost <= alt_cost + 1e-6,
            "T*={} (cost {opt_cost}) beat by alt_t={alt_t} (cost {alt_cost})",
            sched.optimal_period_turns
        );
    }
}

#[test]
fn degenerate_and_extreme_boundaries_never_panic_or_nan() {
    let cases = [
        CompactionTokenInput {
            live_context_tokens: 0,
            fixed_floor_tokens: 0,
            retention_ratio: 0.25,
            summary_output_tokens: 2_000,
            persistent_reread_tokens: 0,
            ephemeral_reread_tokens: 0,
            growth_per_turn_tokens: 0,
            context_window_tokens: None,
        },
        CompactionTokenInput {
            live_context_tokens: 50_000,
            fixed_floor_tokens: 60_000,
            retention_ratio: 0.25,
            summary_output_tokens: 2_000,
            persistent_reread_tokens: 0,
            ephemeral_reread_tokens: 0,
            growth_per_turn_tokens: 0,
            context_window_tokens: None,
        },
        CompactionTokenInput {
            live_context_tokens: 100_000,
            fixed_floor_tokens: 10_000,
            retention_ratio: f64::NAN,
            summary_output_tokens: 2_000,
            persistent_reread_tokens: 0,
            ephemeral_reread_tokens: 0,
            growth_per_turn_tokens: 0,
            context_window_tokens: None,
        },
        CompactionTokenInput {
            live_context_tokens: u64::MAX,
            fixed_floor_tokens: 0,
            retention_ratio: 0.5,
            summary_output_tokens: u64::MAX,
            persistent_reread_tokens: 0,
            ephemeral_reread_tokens: u64::MAX,
            growth_per_turn_tokens: u64::MAX,
            context_window_tokens: Some(u64::MAX),
        },
    ];

    for input in cases {
        let eval = input.evaluate();
        if let Some(be) = eval.break_even_turns {
            assert!(be.is_finite() && be >= 1.0);
        }
        let _ = eval.net_saved_tokens(10);
        let _ = input.simulate_cumulative_delta(10);
    }
}
