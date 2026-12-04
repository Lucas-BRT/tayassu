use super::*;
use crate::minutes::Minutes;
use crate::ops::providers::ProviderUpdateTarget;
use crate::ops::setup::{SetupOperation, SetupStatus, TimerState};
use crate::tui::testing::{VIEWPORTS, assert_frame_invariants, rows_drawn, with_single_spaces};
use crate::tui::theme::Theme;
use std::path::PathBuf;
use toly_core::ProviderKind;

fn press(state: &mut MaintenanceState, code: KeyCode) -> MaintenanceEffect {
    state.handle_key(code, KeyModifiers::NONE)
}

fn screen(state: &MaintenanceState) -> String {
    let theme = Theme::default();
    with_single_spaces(&rows_drawn(|frame| {
        MaintenanceFrame {
            state,
            theme: &theme,
            version: "1.2.3",
        }
        .render(frame, frame.area());
    }))
}

fn found(is_newer: bool) -> MaintenanceState {
    let mut state = MaintenanceState::default();
    state.searched(Ok(ReleaseCheck {
        latest: "v9.0.0".to_owned(),
        is_newer,
    }));
    state
}

fn sample_targets() -> Vec<ProviderUpdateTarget> {
    vec![
        ProviderUpdateTarget {
            provider: ProviderKind::Claude,
            binary_path: PathBuf::from("/usr/local/bin/claude"),
            update_args: Some(vec!["update".to_owned()]),
        },
        ProviderUpdateTarget {
            provider: ProviderKind::Agy,
            binary_path: PathBuf::from("/usr/local/bin/agy"),
            update_args: None,
        },
    ]
}

fn sample_setup_status() -> SetupStatus {
    SetupStatus {
        systemd_installed: true,
        systemd_interval: Some(Minutes::declared(15)),
        timer_state: TimerState::Inactive,
        shell_installed: vec!["bash: ~/.bashrc".to_owned()],
        completion_installed: Vec::new(),
    }
}

#[test]
fn nothing_is_looked_for_until_asked_and_only_once_at_a_time() {
    let mut state = MaintenanceState::default();
    assert!(screen(&state).contains("Not looked for a newer release yet."));
    assert!(!screen(&state).contains("update now"));

    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::Check);
    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::None);
    // Leaving and coming back keeps the search that is running.
    state.open();
    assert!(screen(&state).contains("Looking for a newer release..."));
}

#[test]
fn updating_is_offered_only_for_a_newer_release() {
    let mut current = found(false);
    assert!(screen(&current).contains("Up to date"));
    assert!(!screen(&current).contains("update now"));
    // Items without newer release: Check, Providers, Setup, Uninstall.
    press(&mut current, KeyCode::Down);
    press(&mut current, KeyCode::Down);
    press(&mut current, KeyCode::Down);
    assert_eq!(
        press(&mut current, KeyCode::Enter),
        MaintenanceEffect::ReadPlan
    );

    let mut failed = MaintenanceState::default();
    failed.searched(Err("offline".to_owned()));
    assert!(screen(&failed).contains("Could not look: offline"));
    assert!(!screen(&failed).contains("update now"));
}

#[test]
fn an_update_starts_on_cancel_and_installs_the_release_that_was_shown() {
    let mut state = found(true);
    press(&mut state, KeyCode::Down);
    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::None);
    let asked = screen(&state);
    assert!(
        asked.contains("Update toly to v9.0.0?") && asked.contains("> Cancel"),
        "{asked}"
    );
    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::None);
    assert!(matches!(state.mode, Mode::Menu));

    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::Update("v9.0.0".to_owned())
    );
}

#[test]
fn provider_cli_updates_subview_lists_updatable_and_package_manager_agents() {
    let mut state = MaintenanceState::default();
    state.set_provider_targets(sample_targets());
    // Move to Providers item (index 1).
    press(&mut state, KeyCode::Down);
    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::None);

    let shown = screen(&state);
    assert!(shown.contains("Update all updatable CLIs (1)"), "{shown}");
    assert!(shown.contains("claude"), "{shown}");
    assert!(shown.contains("update via package manager"), "{shown}");

    // Row 0 = Update all updatable CLIs.
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::UpdateProviders(None)
    );
    // Row 1 = claude (built-in updater).
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::UpdateProviders(Some(ProviderKind::Claude))
    );
    // Row 2 = agy (no built-in updater -> notice, no effect).
    press(&mut state, KeyCode::Down);
    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::None);
    assert!(
        screen(&state).contains("no built-in self-updater"),
        "{}",
        screen(&state)
    );
    // Esc returns to menu before leaving screen.
    assert_eq!(press(&mut state, KeyCode::Esc), MaintenanceEffect::None);
    assert_eq!(press(&mut state, KeyCode::Esc), MaintenanceEffect::Back);
}

#[test]
fn setup_subview_configures_background_timer_interval_and_shell_integrations() {
    let mut state = MaintenanceState::default();
    state.set_setup_status(sample_setup_status());
    state.open_at(MaintenanceStart::Setup);

    let shown = screen(&state);
    assert!(
        shown.contains("Systemd timer probes quotas while toly dash is closed"),
        "{shown}"
    );
    assert!(
        shown.contains("installed, inactive (every 15 min)"),
        "{shown}"
    );
    assert!(shown.contains("configured (1)"), "{shown}");

    // Row 0 = Install / update background probe timer -> opens interval picker pre-selected on 15m.
    assert_eq!(press(&mut state, KeyCode::Enter), MaintenanceEffect::None);
    let intervals = screen(&state);
    assert!(intervals.contains("> every 15 min (now)"), "{intervals}");
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::ApplySetup(SetupOperation::InstallTimer(Minutes::declared(30)))
    );

    // Row 1 = Enable & start background timer.
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::ApplySetup(SetupOperation::EnableTimer)
    );

    // Row 2 = Shell wrappers & completion.
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::ApplySetup(SetupOperation::InstallShell)
    );

    // Row 3 = Completion only.
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::ApplySetup(SetupOperation::InstallCompletion)
    );
}

#[test]
fn the_uninstall_list_scrolls_and_escape_leaves_it_before_the_screen() {
    let mut state = MaintenanceState::default();
    state.show_plan(UninstallPlan {
        removes: (0..30).map(|number| format!("hook-{number:02}")).collect(),
        purge_also: vec!["data: ~/profiles".to_owned()],
    });
    assert!(screen(&state).contains("hook-00"));
    for _ in 0..40 {
        press(&mut state, KeyCode::Down);
    }
    let end = screen(&state);
    assert!(
        end.contains("~/profiles") && end.contains("never removes"),
        "{end}"
    );

    assert_eq!(press(&mut state, KeyCode::Esc), MaintenanceEffect::None);
    assert_eq!(press(&mut state, KeyCode::Esc), MaintenanceEffect::Back);
}

proptest::proptest! {
    #[test]
    fn maintenance_screen_invariants_hold_for_arbitrary_keys_and_sizes(
        actions in proptest::collection::vec(0u8..12, 1..40),
        has_newer in proptest::bool::ANY,
        start_mode in 0u8..3,
        width in 80u16..140,
        height in 24u16..42,
    ) {
        let mut state = MaintenanceState::default();
        state.searched(Ok(ReleaseCheck {
            latest: "v9.0.0".to_owned(),
            is_newer: has_newer,
        }));
        state.set_provider_targets(sample_targets());
        state.set_setup_status(sample_setup_status());
        match start_mode {
            1 => state.open_at(MaintenanceStart::Setup),
            2 => state.show_plan(UninstallPlan {
                removes: (0..25).map(|i| format!("artifact-{i:02}")).collect(),
                purge_also: vec!["data: ~/.local/share/toly".to_owned()],
            }),
            _ => {}
        }

        let theme = Theme::default();
        for op in actions {
            let key = match op {
                0 => KeyCode::Down,
                1 => KeyCode::Up,
                2 => KeyCode::Char('j'),
                3 => KeyCode::Char('k'),
                4 => KeyCode::Enter,
                5 => KeyCode::Esc,
                6 => KeyCode::Char('?'),
                7 => KeyCode::PageDown,
                8 => KeyCode::PageUp,
                9 => KeyCode::Home,
                10 => KeyCode::End,
                _ => KeyCode::Char('q'),
            };
            let effect = press(&mut state, key);
            if effect == MaintenanceEffect::ReadPlan {
                state.show_plan(UninstallPlan {
                    removes: vec!["binary: ~/.local/bin/toly".to_owned()],
                    purge_also: vec!["data: ~/.local/share/toly".to_owned()],
                });
            }
            let _ = assert_frame_invariants(width, height, &["Maintenance"], |frame| {
                MaintenanceFrame {
                    state: &state,
                    theme: &theme,
                    version: "1.2.3",
                }
                .render(frame, frame.area());
            });
        }
        for &(vw, vh) in &VIEWPORTS {
            let _ = assert_frame_invariants(vw, vh, &["Maintenance"], |frame| {
                MaintenanceFrame {
                    state: &state,
                    theme: &theme,
                    version: "1.2.3",
                }
                .render(frame, frame.area());
            });
        }
    }
}
