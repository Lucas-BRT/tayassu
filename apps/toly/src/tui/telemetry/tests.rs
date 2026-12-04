use super::*;
use crate::tui::testing::{rows_drawn, with_single_spaces};
use crate::tui::theme::Theme;
use toly_core::{
    AccountId, AutocompactMode, ContextOccupancy, ProviderKind, SessionTelemetrySummary,
    SessionTurnPoint, TokenUsage,
};

fn sample_summaries() -> Vec<AccountTelemetrySummary> {
    vec![AccountTelemetrySummary {
        account_id: "claude-work".parse::<AccountId>().expect("id"),
        provider: ProviderKind::Claude,
        sessions_scanned: 1,
        turns: 4,
        usage: TokenUsage {
            uncached_input: 1_000,
            cache_read: 9_000,
            cache_write_5m: 500,
            cache_write_1h: 1_500,
            cache_write_unknown: 0,
            output: 600,
            reasoning_output: 120,
        },
        latest_context: Some(ContextOccupancy {
            context_tokens: 45_000,
            context_window: Some(200_000),
        }),
        avg_ttft_ms: Some(1_150),
        reported_cost_usd: Some(0.042),
        last_activity: None,
        recent_sessions: vec![SessionTelemetrySummary {
            session_id: "ses_abc123".to_owned(),
            model: Some("claude-sonnet-5-5".to_owned()),
            last_activity: None,
            turns: 4,
            usage: TokenUsage {
                uncached_input: 1_000,
                cache_read: 9_000,
                cache_write_5m: 500,
                cache_write_1h: 1_500,
                cache_write_unknown: 0,
                output: 600,
                reasoning_output: 120,
            },
            latest_context: Some(ContextOccupancy {
                context_tokens: 45_000,
                context_window: Some(200_000),
            }),
            avg_ttft_ms: Some(1_150),
            reported_cost_usd: Some(0.042),
            native_compactions: Vec::new(),
            turn_history: vec![
                SessionTurnPoint {
                    turn: 1,
                    timestamp: None,
                    usage: TokenUsage {
                        uncached_input: 500,
                        cache_read: 2_000,
                        cache_write_5m: 500,
                        output: 200,
                        ..TokenUsage::default()
                    },
                    context: Some(ContextOccupancy {
                        context_tokens: 30_000,
                        context_window: Some(200_000),
                    }),
                    compacted: false,
                    is_summary_turn: false,
                },
                SessionTurnPoint {
                    turn: 2,
                    timestamp: None,
                    usage: TokenUsage {
                        uncached_input: 200,
                        cache_read: 4_000,
                        output: 200,
                        ..TokenUsage::default()
                    },
                    context: Some(ContextOccupancy {
                        context_tokens: 60_000,
                        context_window: Some(200_000),
                    }),
                    compacted: false,
                    is_summary_turn: false,
                },
                SessionTurnPoint {
                    turn: 3,
                    timestamp: None,
                    usage: TokenUsage {
                        uncached_input: 300,
                        cache_read: 3_000,
                        cache_write_1h: 1_500,
                        output: 200,
                        ..TokenUsage::default()
                    },
                    context: Some(ContextOccupancy {
                        context_tokens: 18_000,
                        context_window: Some(200_000),
                    }),
                    compacted: true,
                    is_summary_turn: false,
                },
            ],
            ..SessionTelemetrySummary::default()
        }],
        static_overhead: toly_core::StaticContextOverhead::default(),
    }]
}

#[test]
fn telemetry_observer_renders_totals_and_recent_sessions() {
    let mut state = TelemetryState::default();
    state.set_summaries(sample_summaries(), None);
    let theme = Theme::default();
    let rows = rows_drawn(|frame| {
        TelemetryFrame {
            state: &state,
            theme: &theme,
        }
        .render(frame, frame.area());
    });
    let text = with_single_spaces(&rows);
    assert!(text.contains("Telemetry"), "{text}");
    assert!(text.contains("claude-work"), "{text}");
    assert!(text.contains("75%"), "{text}");
    assert!(text.contains("ses_abc123"), "{text}");
    assert!(text.contains("Context size per turn"), "{text}");
    assert!(text.contains("reported $0.042"), "{text}");
    assert!(text.contains("compacted"), "{text}");

    // Switch focus to Sessions pane and verify session-scoped header + legend.
    state.set_autocompact(toly_store::AutocompactSettings {
        mode: AutocompactMode::Observe,
        hide_defer_advice: false,
        ..toly_store::AutocompactSettings::default()
    });
    state.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(state.focus, TelemetryFocus::Sessions);
    let session_rows = rows_drawn(|frame| {
        TelemetryFrame {
            state: &state,
            theme: &theme,
        }
        .render(frame, frame.area());
    });
    let session_text = with_single_spaces(&session_rows);
    assert!(
        session_text.contains("[SESSION ses_abc123]"),
        "{session_text}"
    );
    assert!(session_text.contains("compacts 1"), "{session_text}");
    assert!(
        session_text.contains("compact now") || session_text.contains("keep going"),
        "{session_text}"
    );

    // Help overlay explains reported vs estimated cost and terminology.
    state.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
    let help_text = with_single_spaces(&rows_drawn(|frame| {
        TelemetryFrame {
            state: &state,
            theme: &theme,
        }
        .render(frame, frame.area());
    }));
    assert!(help_text.contains("Reported vs Est."), "{help_text}");
    assert!(help_text.contains("Cache hit %"), "{help_text}");
}

#[test]
fn telemetry_observer_shows_active_and_recent_session_badges() {
    use crate::ops::sessions::ListedSession;
    use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};
    use chrono::Utc;
    use toly_providers::{ProviderSession, SessionState};

    let mut summaries = sample_summaries();
    let account_id = summaries[0].account_id.clone();
    let mut rollout_session = summaries[0].recent_sessions[0].clone();
    rollout_session.session_id =
        "rollout-2026-12-02-01a23442-f554-7b30-a605-bd5f8417fe6d".to_owned();
    summaries[0].recent_sessions.push(rollout_session);

    let mut state = TelemetryState::default();
    state.set_summaries(summaries, None);
    state.set_session_states(&[
        ListedSession {
            account_id: account_id.clone(),
            provider: ProviderKind::Claude,
            session: ProviderSession {
                id: "ses_abc123".parse().expect("id"),
                title: None,
                directory: None,
                updated_at: Utc::now(),
                state: SessionState::Active,
            },
            account_active_pids: 1,
        },
        ListedSession {
            account_id,
            provider: ProviderKind::Codex,
            session: ProviderSession {
                id: "01a23442-f554-7b30-a605-bd5f8417fe6d".parse().expect("id"),
                title: None,
                directory: None,
                updated_at: Utc::now(),
                state: SessionState::LikelyActive,
            },
            account_active_pids: 1,
        },
    ]);

    let theme = Theme::default();
    for &(w, h) in &VIEWPORTS {
        let text = assert_frame_invariants(w, h, &["Telemetry", "●", "◐"], |frame| {
            TelemetryFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        });
        assert!(text.contains("● ses_abc123"), "{text}");
    }
}

#[allow(clippy::too_many_lines)]
#[test]
fn captured_view_groups_by_dimension_and_renders_savings_and_charts() {
    use chrono::{TimeZone, Utc};
    use toly_store::{CompactionEventRecord, TelemetryGroupBy, TelemetryStore};

    let mut store = TelemetryStore::default();
    let claude_acc: AccountId = "claude-work".parse().expect("id");
    let codex_acc: AccountId = "codex-main".parse().expect("id");
    let day1 = Utc.with_ymd_and_hms(2026, 11, 30, 15, 0, 0).unwrap();
    let day2 = Utc.with_ymd_and_hms(2026, 12, 2, 18, 0, 0).unwrap();

    let mut s1 = SessionTelemetrySummary {
        session_id: "ses-1".to_owned(),
        model: Some("claude-opus-5-5".to_owned()),
        reported_cost_usd: Some(0.50),
        ..SessionTelemetrySummary::default()
    };
    s1.record_turn(
        Some(day1),
        TokenUsage {
            uncached_input: 10_000,
            cache_read: 500_000,
            cache_write_5m: 50_000,
            output: 5_000,
            ..TokenUsage::default()
        },
        Some(ContextOccupancy {
            context_tokens: 140_000,
            context_window: Some(1_000_000),
        }),
    );
    store.record_session_snapshot(&claude_acc, ProviderKind::Claude, &s1, day1);

    let mut s2 = SessionTelemetrySummary {
        session_id: "ses-2".to_owned(),
        model: Some("gpt-5.3-codex".to_owned()),
        ..SessionTelemetrySummary::default()
    };
    s2.record_turn(
        Some(day2),
        TokenUsage {
            uncached_input: 20_000,
            cache_read: 400_000,
            cache_write_5m: 20_000,
            output: 4_000,
            ..TokenUsage::default()
        },
        Some(ContextOccupancy {
            context_tokens: 180_000,
            context_window: Some(400_000),
        }),
    );
    store.record_session_snapshot(&codex_acc, ProviderKind::Codex, &s2, day2);
    store.record_compaction_event(CompactionEventRecord {
        timestamp: day1,
        account_id: claude_acc,
        provider: ProviderKind::Claude,
        model: Some("claude-opus-5-5".to_owned()),
        session_id: "ses-1".to_owned(),
        mode: AutocompactMode::Adaptive,
        context_tokens: 140_000,
        context_window: Some(1_000_000),
        decision: "triggered".to_owned(),
        expected_delta_units: 60_000.0,
        estimated_savings_usd: Some(0.24),
        break_even_turns: Some(4.0),
        cache_cold: false,
        external_triggered: true,
    });

    let mut state = TelemetryState::default();
    state.set_store(store);
    state.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
    assert_eq!(state.view, TelemetryViewMode::Captured);

    let theme = Theme::default();
    let render = |st: &TelemetryState| {
        with_single_spaces(&rows_drawn(|frame| {
            TelemetryFrame {
                state: st,
                theme: &theme,
            }
            .render(frame, frame.area());
        }))
    };

    let by_provider = render(&state);
    assert!(by_provider.contains("CAPTURED"), "{by_provider}");
    assert!(by_provider.contains("[provider]"), "{by_provider}");
    assert!(by_provider.contains("claude"), "{by_provider}");
    assert!(
        by_provider.contains("Est. savings & spend"),
        "{by_provider}"
    );
    assert!(by_provider.contains("reported $0.50"), "{by_provider}");

    state.handle_key(KeyCode::Char('g'), KeyModifiers::NONE);
    assert_eq!(state.group_by, TelemetryGroupBy::Account);
    let by_account = render(&state);
    assert!(by_account.contains("claude-work"), "{by_account}");

    state.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(state.group_by, TelemetryGroupBy::Model);
    state.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(state.group_by, TelemetryGroupBy::Day);
    let by_day = render(&state);
    assert!(by_day.contains("2026-11-30"), "{by_day}");
    assert!(by_day.contains("2026-12-02"), "{by_day}");

    state.handle_key(KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(state.selected_group, 1);
    state.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
    assert_eq!(state.view, TelemetryViewMode::Live);
}

#[test]
fn captured_view_handles_empty_single_day_and_negative_savings_in_memory() {
    use crate::tui::testing::{
        VIEWPORTS, assert_frame_invariants, count_braille_cells, rows_drawn_at,
    };
    use chrono::{TimeZone, Utc};
    use toly_store::{TelemetryGroupBy, TelemetryStore};

    let theme = Theme::default();

    // 1. Empty store across minimum and wide viewports.
    let mut empty = TelemetryState::default();
    empty.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);
    for &(w, h) in &VIEWPORTS {
        assert_frame_invariants(w, h, &["CAPTURED", "No captured history"], |frame| {
            TelemetryFrame {
                state: &empty,
                theme: &theme,
            }
            .render(frame, frame.area());
        });
    }

    // 2. Single-day negative cache net savings (cold writes, zero cache reads) formats cleanly (`-$...`, never `+$-`).
    let mut store = TelemetryStore::default();
    let acc: AccountId = "claude-cold".parse().expect("id");
    let day = Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap();
    let mut ses = SessionTelemetrySummary {
        session_id: "ses-cold".to_owned(),
        model: Some("claude-opus-5-5".to_owned()),
        ..SessionTelemetrySummary::default()
    };
    ses.record_turn(
        Some(day),
        TokenUsage {
            uncached_input: 1_000,
            cache_read: 0,
            cache_write_5m: 100_000,
            output: 200,
            ..TokenUsage::default()
        },
        None,
    );
    store.record_session_snapshot(&acc, ProviderKind::Claude, &ses, day);

    let mut state = TelemetryState::default();
    state.set_store(store);
    state.handle_key(KeyCode::Char('v'), KeyModifiers::NONE);

    for _ in TelemetryGroupBy::ALL {
        for &(w, h) in &VIEWPORTS {
            let pill = format!("[{}]", state.group_by);
            let rendered = assert_frame_invariants(w, h, &["SAVED", "SPEND", &pill], |frame| {
                TelemetryFrame {
                    state: &state,
                    theme: &theme,
                }
                .render(frame, frame.area());
            });
            assert!(
                !rendered.contains("+$-"),
                "malformed signed usd:\n{rendered}"
            );
            let cells = rows_drawn_at(w, h, |frame| {
                TelemetryFrame {
                    state: &state,
                    theme: &theme,
                }
                .render(frame, frame.area());
            });
            assert!(
                count_braille_cells(&cells) > 0,
                "expected Braille chart at {w}x{h}"
            );
        }
        state.handle_key(KeyCode::Tab, KeyModifiers::NONE);
    }
}

proptest::proptest! {
    #[test]
    fn telemetry_screen_invariants_hold_for_arbitrary_keys_and_sizes(
        actions in proptest::collection::vec(0u8..12, 1..40),
        width in 80u16..140,
        height in 24u16..42,
    ) {
        use crate::tui::testing::assert_frame_invariants;

        let mut state = TelemetryState::default();
        state.set_summaries(sample_summaries(), None);

        for op in actions {
            let key = match op {
                0 => KeyCode::Char('v'),
                1 => KeyCode::Char('g'),
                2 => KeyCode::Tab,
                3 => KeyCode::BackTab,
                4 => KeyCode::Down,
                5 => KeyCode::Up,
                6 => KeyCode::Home,
                7 => KeyCode::End,
                8 => KeyCode::Char('?'),
                9 => KeyCode::Char('h'),
                10 => KeyCode::Char('l'),
                _ => KeyCode::Esc,
            };
            let effect = state.handle_key(key, KeyModifiers::NONE);
            if matches!(effect, TelemetryEffect::Back) && state.help {
                state.help = false;
            }
        }

        let theme = Theme::default();
        let required: &[&str] = match state.view {
            TelemetryViewMode::Live => &["Telemetry", "TOTAL"],
            TelemetryViewMode::Captured => &["Telemetry", "CAPTURED"],
        };
        assert_frame_invariants(width, height, required, |frame| {
            TelemetryFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        });
    }
}
