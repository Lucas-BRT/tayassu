use super::*;
use crate::tui::theme::Theme;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn press(state: &mut MaintenanceState, code: KeyCode) -> MaintenanceEffect {
    state.handle_key(code, KeyModifiers::NONE)
}

fn screen(state: &MaintenanceState) -> String {
    let theme = Theme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            MaintenanceFrame {
                state,
                theme: &theme,
                version: "1.2.3",
            }
            .render(frame, frame.area());
        })
        .expect("draw");
    terminal
        .backend()
        .buffer()
        .content()
        .chunks(80)
        .map(|row| {
            row.iter()
                .map(ratatui::buffer::Cell::symbol)
                .collect::<String>()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn found(is_newer: bool) -> MaintenanceState {
    let mut state = MaintenanceState::default();
    state.searched(Ok(ReleaseCheck {
        latest: "v9.0.0".to_owned(),
        is_newer,
    }));
    state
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
    assert!(state.confirmation.is_none());

    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        MaintenanceEffect::Update("v9.0.0".to_owned())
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
