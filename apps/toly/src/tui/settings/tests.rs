use super::*;
use crate::tui::theme::Theme;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use toly_store::RefreshInterval;

fn interval(seconds: u64) -> RefreshInterval {
    RefreshInterval::from_secs(seconds).expect("interval")
}

fn opened() -> SettingsState {
    let mut state = SettingsState::default();
    state.open();
    state.show(Preferences::of(&AppConfig::default()));
    state
}

fn press(state: &mut SettingsState, code: KeyCode) -> SettingsEffect {
    state.handle_key(code, KeyModifiers::NONE)
}

fn screen(state: &SettingsState) -> String {
    let theme = Theme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            SettingsFrame {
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

fn shows(state: &SettingsState, lines: &[&str]) {
    let shown = screen(state);
    for line in lines {
        assert!(shown.contains(line), "no `{line}` in:\n{shown}");
    }
}

#[test]
fn each_tab_shows_its_settings_and_their_values() {
    let mut state = opened();
    shows(
        &state,
        &[
            "[interface] quota updates routing",
            "> animations auto",
            "theme auto",
            "mouse off",
        ],
    );
    assert!(!screen(&state).contains("see /doctor"));

    press(&mut state, KeyCode::Tab);
    shows(
        &state,
        &[
            "> auto refresh on",
            "claude every 10 min",
            "codex every 5 min",
            "status line off",
        ],
    );
    press(&mut state, KeyCode::Tab);
    shows(&state, &["> check for updates on", "next time toly starts"]);
    press(&mut state, KeyCode::Tab);
    shows(&state, &["> default policy most-quota"]);
    press(&mut state, KeyCode::Tab);
    shows(&state, &["[interface]"]);
}

#[test]
fn only_another_value_is_saved_and_it_reaches_the_configuration() {
    let mut state = opened();
    press(&mut state, KeyCode::Enter);
    shows(&state, &["> auto (now)", "reduces them over SSH"]);
    assert_eq!(press(&mut state, KeyCode::Enter), SettingsEffect::None);

    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Up);
    let SettingsEffect::Save(change) = press(&mut state, KeyCode::Enter) else {
        panic!("nothing saved");
    };
    assert_eq!(change, PreferenceChange::Animations(AnimationSetting::Off));
    let mut config = AppConfig::default();
    change.apply(&mut config);
    assert_eq!(config.animations, AnimationSetting::Off);
    PreferenceChange::Interval(ProviderKind::Codex, RefreshInterval::OFF).apply(&mut config);
    assert_eq!(config.refresh.interval(ProviderKind::Codex), None);
}

#[test]
fn an_interval_written_by_hand_stays_on_offer() {
    let mut config = AppConfig::default();
    config.refresh.agy = interval(90);
    let mut state = SettingsState::default();
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Down);
    shows(&state, &["> agy every 90 s"]);
    press(&mut state, KeyCode::Enter);

    shows(
        &state,
        &["> every 90 s (now)", "every 1 min", "every 2 min", "off"],
    );
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        SettingsEffect::Save(PreferenceChange::Interval(ProviderKind::Agy, interval(120)))
    );
}

#[test]
fn older_accounts_are_warned_about_and_escape_goes_back() {
    let mut preferences = Preferences::of(&AppConfig::default());
    preferences.older_accounts = 2;
    let mut state = SettingsState::default();
    state.show(preferences);

    shows(&state, &["! 2 accounts share as when added: see /doctor"]);
    press(&mut state, KeyCode::Enter);
    assert_eq!(press(&mut state, KeyCode::Esc), SettingsEffect::None);
    assert_eq!(press(&mut state, KeyCode::Esc), SettingsEffect::Back);
}
