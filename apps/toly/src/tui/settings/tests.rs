use super::*;
use crate::tui::testing::{rows_drawn, with_single_spaces};
use crate::tui::theme::Theme;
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
    with_single_spaces(&rows_drawn(|frame| {
        SettingsFrame {
            state,
            theme: &theme,
        }
        .render(frame, frame.area());
    }))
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
            "[interface] quota status line updates routing",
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
        ],
    );
    press(&mut state, KeyCode::Tab);
    shows(
        &state,
        &[
            "> enabled off",
            "direction remaining",
            "style percent",
            "color mascot",
            "show reset off",
            "agy on",
            "claude on",
            "codex on",
            "opencode on",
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
    PreferenceChange::StatuslineDirection(StatuslineDirection::Used).apply(&mut config);
    PreferenceChange::StatuslineStyle(StatuslineStyle::Ascii).apply(&mut config);
    PreferenceChange::StatuslineColor(StatuslineColor::Theme).apply(&mut config);
    PreferenceChange::StatuslineShowReset(true).apply(&mut config);
    PreferenceChange::StatuslineTelemetry(true).apply(&mut config);
    PreferenceChange::StatuslineProvider(ProviderKind::Codex, false).apply(&mut config);
    let effective = config.effective_statusline();
    assert_eq!(effective.direction, StatuslineDirection::Used);
    assert_eq!(effective.style, StatuslineStyle::Ascii);
    assert_eq!(effective.color, StatuslineColor::Theme);
    assert!(effective.show_reset);
    assert!(effective.show_telemetry);
    assert!(!effective.providers.codex);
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
