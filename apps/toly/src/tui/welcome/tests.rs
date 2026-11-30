use super::*;
use crate::commands::import::ImportSource;
use crate::tui::theme::Theme;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::time::Duration;
use toly_mascot::{Appearance, ColorMode, Mascot, Motion};

fn press(state: &mut WelcomeState, code: KeyCode) -> WelcomeEffect {
    state.handle_key(code, KeyModifiers::NONE)
}

fn screen(state: &WelcomeState, appearance: Appearance) -> String {
    let theme = Theme::default();
    let mut mascot = Mascot::new(Motion::Off, ColorMode::TrueColor);
    mascot.appearance = appearance;
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            WelcomeFrame {
                state,
                theme: &theme,
                mascot,
                elapsed: Duration::ZERO,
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
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn candidate(source: ImportSource) -> ImportCandidate {
    ImportCandidate {
        provider: ProviderKind::Claude,
        id: "claude-host".parse().expect("id"),
        source,
        replaces_login: false,
    }
}

#[test]
fn the_first_step_asks_about_the_armadillo_it_draws() {
    let mut state = WelcomeState::start();
    let drawn = screen(&state, Appearance::Armadillo);
    assert!(drawn.contains("step 1 of 3"), "{drawn}");
    // The armadillo is made of block characters.
    assert!(
        drawn
            .chars()
            .any(|c| ('\u{2580}'..='\u{259f}').contains(&c)),
        "{drawn}"
    );
    let text = screen(&state, Appearance::TextOnly);
    assert!(
        !text.chars().any(|c| ('\u{2580}'..='\u{259f}').contains(&c)),
        "{text}"
    );

    assert_eq!(
        press(&mut state, KeyCode::Enter),
        WelcomeEffect::Choose { text_only: false }
    );
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        WelcomeEffect::Choose { text_only: true }
    );
}

#[test]
fn each_step_can_be_skipped_down_to_the_summary() {
    let mut state = WelcomeState::start();
    assert_eq!(
        press(&mut state, KeyCode::Char('s')),
        WelcomeEffect::ReadImport
    );
    state.found(vec![candidate(ImportSource::Files(1))]);
    assert!(screen(&state, Appearance::Armadillo).contains("step 2 of 3"));

    assert_eq!(press(&mut state, KeyCode::Char('s')), WelcomeEffect::None);

    let summary = screen(&state, Appearance::Armadillo);
    assert!(
        summary.contains("step 3 of 3") && summary.contains("Nothing was imported"),
        "{summary}"
    );
    assert_eq!(press(&mut state, KeyCode::Enter), WelcomeEffect::Finish);
}

#[test]
fn marked_logins_are_imported_and_an_empty_choice_says_how_to_go_on() {
    let mut state = WelcomeState::start();
    state.go_to_import();
    state.found(vec![candidate(ImportSource::Files(1))]);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        WelcomeEffect::Import(vec![ProviderKind::Claude])
    );
    press(&mut state, KeyCode::Char(' '));
    assert_eq!(press(&mut state, KeyCode::Enter), WelcomeEffect::None);
    assert!(state.notice.as_deref().expect("how").contains("press s"));

    state.imported(vec![Imported {
        id: "claude-host".parse().expect("id"),
        needs_login: true,
    }]);
    assert!(
        screen(&state, Appearance::Armadillo).contains("claude-host: still has to be signed in")
    );
}

#[test]
fn with_nothing_to_import_enter_goes_on_and_escape_leaves_the_setup() {
    let mut state = WelcomeState::start();
    state.go_to_import();
    // Still looking: enter does not skip what has not been shown.
    assert_eq!(press(&mut state, KeyCode::Enter), WelcomeEffect::None);
    assert!(screen(&state, Appearance::Armadillo).contains("step 2 of 3"));
    state.found(Vec::new());
    assert!(screen(&state, Appearance::Armadillo).contains("Press enter to go on."));
    press(&mut state, KeyCode::Enter);
    assert!(screen(&state, Appearance::Armadillo).contains("step 3 of 3"));

    for step in [WelcomeState::start(), state] {
        let mut step = step;
        assert_eq!(press(&mut step, KeyCode::Esc), WelcomeEffect::Finish);
    }
}
