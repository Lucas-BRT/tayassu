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
                },
            ],
        }],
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
    assert!(text.contains("Context L(t)"), "{text}");
    assert!(text.contains("compact"), "{text}");

    // Switch focus to Sessions pane and verify session-scoped header + legend.
    state.set_autocompact(toly_store::AutocompactSettings {
        mode: AutocompactMode::Observe,
        intuitive_warning: false,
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
    assert!(session_text.contains("cmp 1"), "{session_text}");
    assert!(session_text.contains("brt:"), "{session_text}");
}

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
    assert!(by_provider.contains("Savings & Cost"), "{by_provider}");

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
