use super::*;
use crate::tui::testing::{rows_drawn, with_single_spaces};
use crate::tui::theme::Theme;
use toly_core::{AccountId, ContextOccupancy, ProviderKind, SessionTelemetrySummary, TokenUsage};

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
}
