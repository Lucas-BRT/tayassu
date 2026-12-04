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
    assert!(rendered.contains("Sessions · recovery"));
    assert!(rendered.contains("Scope: folder toly"));
    assert!(rendered.contains("up to 20 recent/acct"));
    assert!(rendered.contains("Session recovery: resumes on owning account"));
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
    assert!(filtered.contains("Search loaded scope: /Refactor"));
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

#[test]
fn load_more_raises_recent_cap_and_clear_scope_resets_filters() {
    let mut state = SessionsState::new(
        PathBuf::from("/repo/toly"),
        SessionFilter {
            provider: Some(ProviderKind::Claude),
            account: Some("claude-main".parse().expect("id")),
            directory: Some(PathBuf::from("/repo/toly")),
            limit_per_account: DEFAULT_SESSION_LIMIT,
        },
        vec![],
    );
    state.set_report(sample_report());
    let rendered = screen(&state);
    assert!(rendered.contains("claude · claude-main"));
    assert!(rendered.contains("up to 20 recent/acct"));

    assert_eq!(
        state.handle_key(KeyCode::Char('m'), KeyModifiers::NONE),
        SessionsEffect::Reload
    );
    assert_eq!(
        state.filter().limit_per_account,
        DEFAULT_SESSION_LIMIT + LOAD_MORE_STEP
    );

    // Clear scope drops folder, provider, account, and active query.
    state.set_report(sample_report());
    state.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
    state.handle_key(KeyCode::Char('x'), KeyModifiers::NONE);
    state.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        state.handle_key(KeyCode::Char('c'), KeyModifiers::NONE),
        SessionsEffect::Reload
    );
    assert!(state.filter().directory.is_none());
    assert!(state.filter().provider.is_none());
    assert!(state.filter().account.is_none());
    assert!(state.query.is_empty());
    assert!(!state.has_scope_restriction());
}

#[test]
fn ctrl_c_quits_even_while_help_or_search_is_open() {
    let mut state = SessionsState::default();
    state.handle_key(KeyCode::Char('?'), KeyModifiers::NONE);
    assert_eq!(
        state.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
        SessionsEffect::Quit
    );
    state.handle_key(KeyCode::Char('q'), KeyModifiers::NONE);
    assert!(!state.help);

    state.handle_key(KeyCode::Char('/'), KeyModifiers::NONE);
    assert_eq!(
        state.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
        SessionsEffect::Quit
    );
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(48))]

    #[test]
    fn sessions_navigation_filter_scope_and_focus_invariants_hold(
        keys in proptest::collection::vec(0usize..18, 0..48),
        viewport_idx in 0usize..2,
        scoped_account in proptest::bool::ANY,
    ) {
        use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};

        let filter = if scoped_account {
            SessionFilter {
                provider: Some(ProviderKind::Codex),
                account: Some("codex-work".parse().expect("id")),
                directory: Some(PathBuf::from("/repo/toly")),
                limit_per_account: DEFAULT_SESSION_LIMIT,
            }
        } else {
            SessionFilter::for_directory(Some(PathBuf::from("/repo/toly")))
        };
        let mut state = SessionsState::new(PathBuf::from("/repo/toly"), filter, vec![]);
        state.set_report(sample_report());
        let palette = [
            (KeyCode::Down, KeyModifiers::NONE),
            (KeyCode::Up, KeyModifiers::NONE),
            (KeyCode::Home, KeyModifiers::NONE),
            (KeyCode::End, KeyModifiers::NONE),
            (KeyCode::Char('j'), KeyModifiers::NONE),
            (KeyCode::Char('k'), KeyModifiers::NONE),
            (KeyCode::Char('a'), KeyModifiers::NONE),
            (KeyCode::Char('c'), KeyModifiers::NONE),
            (KeyCode::Char('m'), KeyModifiers::NONE),
            (KeyCode::Char('/'), KeyModifiers::NONE),
            (KeyCode::Char('r'), KeyModifiers::NONE),
            (KeyCode::Char('?'), KeyModifiers::NONE),
            (KeyCode::Esc, KeyModifiers::NONE),
            (KeyCode::Enter, KeyModifiers::NONE),
            (KeyCode::Left, KeyModifiers::NONE),
            (KeyCode::Right, KeyModifiers::NONE),
            (KeyCode::Backspace, KeyModifiers::NONE),
            (KeyCode::Char('u'), KeyModifiers::CONTROL),
        ];
        for idx in keys {
            let (code, mods) = palette[idx];
            let effect = state.handle_key(code, mods);
            if effect == SessionsEffect::Reload {
                state.set_report(sample_report());
            }
            // Focus exclusivity: help and search are never open simultaneously.
            proptest::prop_assert!(!(state.help && state.searching));
            // Cap bounds.
            proptest::prop_assert!(state.filter().limit_per_account >= DEFAULT_SESSION_LIMIT);
            proptest::prop_assert!(state.filter().limit_per_account <= MAX_SESSION_LIMIT);
            // Cursor bounds against filtered list.
            let vis = state.visible();
            if vis.is_empty() {
                proptest::prop_assert_eq!(state.cursor, 0);
            } else {
                proptest::prop_assert!(state.cursor < vis.len());
            }
            // Query cursor invariant.
            proptest::prop_assert!(state.query.cursor() <= state.query.len_chars());
        }

        // Ctrl+C always quits regardless of state.
        proptest::prop_assert_eq!(
            state.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL),
            SessionsEffect::Quit
        );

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
