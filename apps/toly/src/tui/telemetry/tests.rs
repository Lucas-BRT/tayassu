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
