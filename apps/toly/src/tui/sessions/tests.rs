use super::*;
use crate::tui::testing::{rows_drawn, with_single_spaces};
use crate::tui::theme::Theme;
use chrono::{Duration, Utc};
use std::path::Path;
use toly_core::{ProviderKind, ResumeMode};
use toly_providers::{ProviderSession, SessionState};

fn sample_report() -> SessionScanReport {
    let now = Utc::now();
    SessionScanReport {
        sessions: vec![
            ListedSession {
                account_id: "codex-work".parse().expect("id"),
                provider: ProviderKind::Codex,
                session: ProviderSession {
                    id: "01a2343b-7a3b-7bf0-a1cc-4d02cf6075e5".parse().expect("sid"),
                    title: Some("Fix MCP auth".to_owned()),
                    directory: Some(PathBuf::from("/repo/toly")),
                    updated_at: now - Duration::minutes(5),
                    state: SessionState::Active,
                },
                account_active_pids: 1,
            },
            ListedSession {
                account_id: "agy-work".parse().expect("id"),
                provider: ProviderKind::Agy,
                session: ProviderSession {
                    id: "fadf08ab-de3a-4f14-bb6f-dd741dbc1d99".parse().expect("sid"),
                    title: Some("Investigate locks".to_owned()),
                    directory: None,
                    updated_at: now - Duration::minutes(10),
                    state: SessionState::LikelyActive,
                },
                account_active_pids: 1,
            },
            ListedSession {
                account_id: "claude-main".parse().expect("id"),
                provider: ProviderKind::Claude,
                session: ProviderSession {
                    id: "52b5f9f1-87f7-41c9-a126-08096f396a66".parse().expect("sid"),
                    title: Some("Refactor routing".to_owned()),
                    directory: Some(PathBuf::from("/repo/toly")),
                    updated_at: now - Duration::hours(2),
                    state: SessionState::Saved,
                },
                account_active_pids: 0,
            },
        ],
        warnings: vec![],
    }
}

fn screen(state: &SessionsState) -> String {
    let theme = Theme::default();
    with_single_spaces(&rows_drawn(|frame| {
        SessionsFrame {
            state,
            theme: &theme,
        }
        .render(frame, frame.area());
    }))
}

#[test]
fn renders_active_and_open_sessions_and_filters_with_slash() {
    let mut state = SessionsState::new(
        PathBuf::from("/repo/toly"),
        SessionFilter::for_directory(Some(PathBuf::from("/repo/toly"))),
        vec![],
    );
    assert!(screen(&state).contains("Scanning provider profiles"));

    state.set_report(sample_report());
    let rendered = screen(&state);
    assert!(rendered.contains("codex codex-work ● active"));
    assert!(rendered.contains("Fix MCP auth"));
    assert!(rendered.contains("agy agy-work ◐ recent"));
    assert!(rendered.contains("Investigate locks"));
    assert!(rendered.contains("claude claude-main saved"));
    assert!(rendered.contains("Refactor routing"));

    assert_eq!(
        state.handle_key(KeyCode::Char('/'), KeyModifiers::NONE),
        SessionsEffect::None
    );
    for ch in "Refactor".chars() {
        state.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
    }
    state.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    let filtered = screen(&state);
    assert!(filtered.contains("Refactor routing"));
    assert!(!filtered.contains("Fix MCP auth"));

    let SessionsEffect::Launch(boxed) = state.handle_key(KeyCode::Enter, KeyModifiers::NONE) else {
        panic!("expected Launch");
    };
    let (_, req) = *boxed;
    assert_eq!(
        req.resume,
        Some(ResumeMode::Id(
            "52b5f9f1-87f7-41c9-a126-08096f396a66".parse().expect("sid")
        ))
    );
    assert!(!req.failover);
}

#[test]
fn toggles_scope_between_folder_and_all() {
    let mut state = SessionsState::new(
        PathBuf::from("/repo/toly"),
        SessionFilter::for_directory(Some(PathBuf::from("/repo/toly"))),
        vec![],
    );
    assert_eq!(
        state.handle_key(KeyCode::Char('a'), KeyModifiers::NONE),
        SessionsEffect::Reload
    );
    assert!(state.filter().directory.is_none());
    assert_eq!(
        state.handle_key(KeyCode::Char('a'), KeyModifiers::NONE),
        SessionsEffect::Reload
    );
    assert_eq!(
        state.filter().directory.as_deref(),
        Some(Path::new("/repo/toly"))
    );
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn sessions_screen_invariants_hold_for_arbitrary_keys_and_sizes(
        keys in proptest::collection::vec(0usize..9, 0..32),
        viewport_idx in 0usize..2,
    ) {
        use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};

        let mut state = SessionsState::new(
            PathBuf::from("/repo/toly"),
            SessionFilter::for_directory(Some(PathBuf::from("/repo/toly"))),
            vec![],
        );
        state.set_report(sample_report());
        let palette = [
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('a'),
            KeyCode::Char('/'),
            KeyCode::Char('r'),
            KeyCode::Char('?'),
            KeyCode::Esc,
        ];
        for idx in keys {
            let _ = state.handle_key(palette[idx], KeyModifiers::NONE);
        }

        let theme = Theme::default();
        let (w, h) = VIEWPORTS[viewport_idx];
        assert_frame_invariants(w, h, &["Sessions"], |frame| {
            SessionsFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        });
    }
}
