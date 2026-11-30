use super::*;
use crate::tui::theme::Theme;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn finding(level: CheckLevel, subject: &str, message: &str) -> CheckItem {
    CheckItem {
        level,
        subject: subject.to_owned(),
        message: message.to_owned(),
        advice: None,
    }
}

fn checked(findings: Vec<CheckItem>) -> DoctorState {
    let mut state = DoctorState::default();
    state.open();
    state.show(findings);
    state
}

fn press(state: &mut DoctorState, code: KeyCode) -> DoctorEffect {
    state.handle_key(code, KeyModifiers::NONE)
}

fn screen(state: &DoctorState) -> String {
    let theme = Theme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            DoctorFrame {
                state,
                theme: &theme,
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

#[test]
fn problems_come_first_and_the_selected_one_is_shown_in_full_with_its_advice() {
    let long = format!("a finding that {}ends here", "goes on and ".repeat(8));
    let mut broken = finding(CheckLevel::Error, "work", &long);
    broken.advice = Some("Do this about it.");
    let state = checked(vec![
        finding(CheckLevel::Ok, "work", "binary found"),
        finding(CheckLevel::Warn, "profiles", "an orphan"),
        broken,
    ]);

    let shown = screen(&state);

    assert!(shown.contains("1 error, 1 warning, 1 ok"), "{shown}");
    let at = |text: &str| {
        shown
            .find(text)
            .unwrap_or_else(|| panic!("no `{text}`:\n{shown}"))
    };
    assert!(at("> error work") < at("warn profiles"));
    assert!(at("warn profiles") < at("ok work"));
    assert!(shown.contains("ends here"), "{shown}");
    assert!(shown.contains("Do this about it."), "{shown}");
}

#[test]
fn the_list_follows_the_selection_without_wrapping_and_can_check_again() {
    let mut state = checked(
        (0..30)
            .map(|number| finding(CheckLevel::Ok, &format!("account-{number:02}"), "fine"))
            .collect(),
    );
    press(&mut state, KeyCode::Up);
    assert_eq!(state.line, 0);
    press(&mut state, KeyCode::End);
    press(&mut state, KeyCode::Down);

    let shown = screen(&state);

    assert!(shown.contains("> ok account-29"), "{shown}");
    assert!(!shown.contains("account-00"), "{shown}");
    assert_eq!(press(&mut state, KeyCode::Char('r')), DoctorEffect::Check);
    assert!(screen(&state).contains("Checking..."));
    assert_eq!(press(&mut state, KeyCode::Esc), DoctorEffect::Back);
}
