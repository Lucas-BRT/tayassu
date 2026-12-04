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
            "[interface] quota status line autocompact updates routing",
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
            "quota format percent",
            "color mascot",
            "show reset off",
            "show telemetry off",
            "telemetry detail compact",
        ],
    );
    for _ in 0..12 {
        press(&mut state, KeyCode::Down);
    }
    shows(&state, &["advanced ▸ show"]);
    press(&mut state, KeyCode::Tab);
    shows(
        &state,
        &[
            "[autocompact]",
            "> mode native",
            "preset balanced",
            "[auto-calibrate] run",
            "model profile",
            "advanced ▸ show",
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
    PreferenceChange::StatuslineCompactDiagnostics(true).apply(&mut config);
    PreferenceChange::StatuslineCompactSavings(true).apply(&mut config);
    PreferenceChange::StatuslineCompactBreakEven(true).apply(&mut config);
    PreferenceChange::StatuslineProvider(ProviderKind::Codex, false).apply(&mut config);
    let effective = config.effective_statusline();
    assert_eq!(effective.direction, StatuslineDirection::Used);
    assert!(effective.show_compact_diagnostics);
    assert!(effective.show_compact_savings);
    assert!(effective.show_compact_break_even);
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

#[test]
fn autocompact_tab_shows_live_brt_preview_panel() {
    let mut state = opened();
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    let preview_idx = state
        .visible_settings()
        .iter()
        .position(|s| *s == Setting::AutocompactPreview)
        .expect("AutocompactPreview");
    for _ in 0..preview_idx {
        press(&mut state, KeyCode::Down);
    }
    press(&mut state, KeyCode::Enter);
    shows(
        &state,
        &[
            "BRT Forecast Preview",
            "claude-opus-5-5",
            "crossover",
            "save ",
            "compacts ",
            "Cumulative cost",
            "t=0",
            "t=40",
        ],
    );
}

#[test]
fn autocompact_preview_uses_observed_context_window_when_unoverridden() {
    use toly_core::{ProviderKind, TokenUsage};
    use toly_store::ObservedModelStats;

    let mut prefs = Preferences::of(&AppConfig::default());
    prefs.observed_models.insert(
        "claude/claude-opus-5-5".to_owned(),
        ObservedModelStats {
            provider: ProviderKind::Claude,
            model: "claude-opus-5-5".to_owned(),
            sessions: 1,
            turns: 10,
            compactions: 0,
            total_usage: TokenUsage::default(),
            total_reported_cost_usd: 0.0,
            max_context_tokens: 83_501,
            observed_context_window: Some(200_000),
            avg_cache_hit_percent: None,
            last_seen: None,
        },
    );
    let mut state = SettingsState::default();
    state.open();
    state.show(prefs);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    let preview_idx = state
        .visible_settings()
        .iter()
        .position(|s| *s == Setting::AutocompactPreview)
        .expect("AutocompactPreview");
    for _ in 0..preview_idx {
        press(&mut state, KeyCode::Down);
    }
    press(&mut state, KeyCode::Enter);
    shows(&state, &["200k(obs)"]);
}

#[test]
fn autocompact_tab_lists_observed_and_provider_wildcard_models_in_selector() {
    use toly_core::{ProviderKind, TokenUsage};
    use toly_store::ObservedModelStats;

    let mut prefs = Preferences::of(&AppConfig::default());
    prefs.observed_models.insert(
        "codex/gpt-5.4".to_owned(),
        ObservedModelStats {
            provider: ProviderKind::Codex,
            model: "gpt-5.4".to_owned(),
            sessions: 1,
            turns: 3,
            compactions: 0,
            total_usage: TokenUsage::default(),
            total_reported_cost_usd: 0.0,
            max_context_tokens: 120_000,
            observed_context_window: Some(400_000),
            avg_cache_hit_percent: None,
            last_seen: None,
        },
    );
    let mut state = SettingsState::default();
    state.open();
    state.show(prefs);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    let select_idx = Tab::Autocompact
        .lines(state.preferences.as_ref())
        .iter()
        .position(|s| *s == Setting::ModelSelect)
        .expect("ModelSelect");
    for _ in 0..select_idx {
        press(&mut state, KeyCode::Down);
    }
    press(&mut state, KeyCode::Enter);
    shows(&state, &["codex/gpt-5.4", "claude/*", "codex/*"]);
    press(&mut state, KeyCode::Up);
    shows(&state, &["> opencode/*"]);
}

#[test]
fn autocompact_tab_edits_account_override_and_remaining_model_fields() {
    use toly_core::{
        AccountConfig, AccountId, AutocompactMode, ModelProfileOverride, ProviderKind,
    };

    let account_id: AccountId = "claude-work".parse().expect("account id");
    let mut config = AppConfig {
        accounts: vec![AccountConfig::new(
            account_id.clone(),
            ProviderKind::Claude,
            "Claude Work".parse().expect("label"),
        )],
        ..AppConfig::default()
    };
    config.autocompact.models.insert(
        "claude/claude-opus-5-5".to_owned(),
        ModelProfileOverride {
            output_usd_per_mtok: Some(12.50),
            ..ModelProfileOverride::default()
        },
    );

    let mut state = SettingsState::default();
    state.open();
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);

    // Expand Advanced section first to reach per-account and manual model overrides.
    let adv_idx = state
        .visible_settings()
        .iter()
        .position(|s| *s == Setting::AutocompactAdvanced)
        .expect("AutocompactAdvanced");
    for _ in 0..adv_idx {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(press(&mut state, KeyCode::Enter), SettingsEffect::None);

    let lines = state.visible_settings();
    let acc_idx = lines
        .iter()
        .position(|s| matches!(s, Setting::AutocompactAccount(0)))
        .expect("AutocompactAccount");
    for _ in adv_idx..acc_idx {
        press(&mut state, KeyCode::Down);
    }
    shows(&state, &["> claude-work inherit"]);
    press(&mut state, KeyCode::Enter);
    shows(
        &state,
        &["> inherit (now)", "native", "observe", "adaptive"],
    );
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    let SettingsEffect::Save(change) = press(&mut state, KeyCode::Enter) else {
        panic!("expected account override save");
    };
    assert_eq!(
        change,
        PreferenceChange::AutocompactAccount(account_id.clone(), Some(AutocompactMode::Observe))
    );
    change.apply(&mut config);
    assert_eq!(
        config.autocompact.accounts.get(&account_id).copied(),
        Some(AutocompactMode::Observe)
    );

    let long_in_idx = lines
        .iter()
        .position(|s| *s == Setting::ModelLongContextInputMult)
        .expect("ModelLongContextInputMult");
    for _ in acc_idx..long_in_idx {
        press(&mut state, KeyCode::Down);
    }
    shows(&state, &["> long-ctx in mult default (1.0x)"]);

    let output_usd_idx = lines
        .iter()
        .position(|s| *s == Setting::ModelOutputUsd)
        .expect("ModelOutputUsd");
    for _ in long_in_idx..output_usd_idx {
        press(&mut state, KeyCode::Down);
    }
    shows(
        &state,
        &["long-ctx out mult default (1.0x)", "> output $/MTok $12.50"],
    );

    let key = "claude/claude-opus-5-5".to_owned();
    PreferenceChange::ModelLongContextInputMult(key.clone(), Some(2.0)).apply(&mut config);
    PreferenceChange::ModelLongContextOutputMult(key.clone(), Some(1.5)).apply(&mut config);
    PreferenceChange::ModelOutputUsd(key.clone(), Some(15.0)).apply(&mut config);
    let ovr = config.autocompact.models.get(&key).expect("override");
    assert_eq!(ovr.long_context_input_mult, Some(2.0));
    assert_eq!(ovr.long_context_output_mult, Some(1.5));
    assert_eq!(ovr.output_usd_per_mtok, Some(15.0));

    PreferenceChange::ModelLongContextInputMult(key.clone(), None).apply(&mut config);
    PreferenceChange::ModelLongContextOutputMult(key.clone(), None).apply(&mut config);
    PreferenceChange::ModelOutputUsd(key.clone(), None).apply(&mut config);
    assert!(!config.autocompact.models.contains_key(&key));
}

#[test]
fn settings_autocompact_tab_keeps_cursor_and_hint_visible_on_every_row_across_viewports() {
    use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};
    use toly_core::{AccountConfig, AccountId, ProviderKind};

    let account_id: AccountId = "claude-enterprise-prod".parse().expect("id");
    let config = AppConfig {
        accounts: vec![AccountConfig::new(
            account_id,
            ProviderKind::Claude,
            "Enterprise".parse().expect("label"),
        )],
        ..AppConfig::default()
    };
    let mut state = SettingsState::default();
    state.open();
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    assert_eq!(state.tab, Tab::Autocompact);

    let total_lines = state.visible_settings().len();
    let theme = Theme::default();
    for _ in 0..total_lines {
        let setting = state.visible_settings()[state.line];
        let label = setting.name(state.preferences.as_ref());
        let label = label.trim();
        for &(w, h) in &VIEWPORTS {
            assert_frame_invariants(w, h, &["[autocompact]", "> ", label], |frame| {
                SettingsFrame {
                    state: &state,
                    theme: &theme,
                }
                .render(frame, frame.area());
            });
        }
        press(&mut state, KeyCode::Down);
    }
}

proptest::proptest! {
    #[test]
    fn settings_screen_invariants_hold_for_arbitrary_keys_and_sizes(
        actions in proptest::collection::vec(0u8..8, 1..40),
        width in 80u16..140,
        height in 24u16..42,
    ) {
        use crate::tui::testing::assert_frame_invariants;
        use toly_core::{AccountConfig, AccountId, ProviderKind};

        let acc: AccountId = "codex-staging".parse().expect("id");
        let config = AppConfig {
            accounts: vec![AccountConfig::new(
                acc,
                ProviderKind::Codex,
                "Staging".parse().expect("label"),
            )],
            ..AppConfig::default()
        };
        let mut state = SettingsState::default();
        state.open();
        state.show(Preferences::of(&config));

        for op in actions {
            let key = match op {
                0 => KeyCode::Tab,
                1 => KeyCode::BackTab,
                2 => KeyCode::Down,
                3 => KeyCode::Up,
                4 => KeyCode::Enter,
                5 => KeyCode::Esc,
                6 => KeyCode::Char('?'),
                _ => KeyCode::Char('j'),
            };
            let effect = press(&mut state, key);
            if let SettingsEffect::Save(change) = effect {
                let mut updated = config.clone();
                change.apply(&mut updated);
                state.show(Preferences::of(&updated));
            }
        }

        let theme = Theme::default();
        let tab_marker = format!("[{}]", state.tab.name());
        let expected_marker = if state.preview_modal {
            "BRT Forecast Preview"
        } else {
            tab_marker.as_str()
        };
        let text = assert_frame_invariants(width, height, &[expected_marker], |frame| {
            SettingsFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        });
        if !state.help && !state.preview_modal && state.chooser.is_none() {
            let current = state.visible_settings()[state.line];
            let label = current.name(state.preferences.as_ref());
            proptest::prop_assert!(
                text.contains(label.trim()),
                "missing `{}` in:\n{text}",
                label.trim()
            );
        }
    }
}

#[test]
fn autocompact_preset_saves_and_calibrate_button_emits_effect() {
    let mut config = AppConfig::default();
    let mut state = SettingsState::default();
    state.open();
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);

    // Move to preset -> choose Focus.
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Enter);
    shows(&state, &["economic", "> balanced (now)", "focus"]);
    press(&mut state, KeyCode::Down);
    let SettingsEffect::Save(change) = press(&mut state, KeyCode::Enter) else {
        panic!("expected preset save");
    };
    assert_eq!(
        change,
        PreferenceChange::AutocompactPreset(toly_core::AutocompactPreset::Focus)
    );
    change.apply(&mut config);
    assert_eq!(
        config.autocompact.preset,
        toly_core::AutocompactPreset::Focus
    );

    // Refresh preferences, skip calibration & calibration interval, and trigger [auto-calibrate].
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        SettingsEffect::CalibrateAutocompact(toly_core::AutocompactPreset::Focus)
    );
}

#[test]
fn autocompact_calibration_schedule_and_model_mode_save_and_clear_auto_calibrated() {
    use toly_core::{AutocompactMode, ModelProfileOverride};
    use toly_store::{CalibrationInterval, CalibrationType};

    let mut config = AppConfig::default();
    config.autocompact.models.insert(
        "claude/claude-opus-5-5".to_owned(),
        ModelProfileOverride {
            mode: Some(AutocompactMode::Observe),
            auto_calibrated: true,
            ..ModelProfileOverride::default()
        },
    );
    let mut state = SettingsState::default();
    state.open();
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);

    // Move to `calibration` (row 2) -> choose `periodic`.
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Enter);
    shows(&state, &["> manual (now)", "periodic", "auto"]);
    press(&mut state, KeyCode::Down);
    let SettingsEffect::Save(change) = press(&mut state, KeyCode::Enter) else {
        panic!("expected calibration type save");
    };
    assert_eq!(
        change,
        PreferenceChange::AutocompactCalibrationType(CalibrationType::Periodic)
    );
    change.apply(&mut config);
    assert_eq!(
        config.autocompact.calibration_type,
        CalibrationType::Periodic
    );

    // Move to `calibration interval` (row 3) -> choose `24h`.
    state.show(Preferences::of(&config));
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Enter);
    shows(&state, &["24h", "3d", "> 7d (now)", "30d"]);
    press(&mut state, KeyCode::Up);
    press(&mut state, KeyCode::Up);
    let SettingsEffect::Save(change) = press(&mut state, KeyCode::Enter) else {
        panic!("expected calibration interval save");
    };
    assert_eq!(
        change,
        PreferenceChange::AutocompactCalibrationInterval(CalibrationInterval::ONE_DAY)
    );
    change.apply(&mut config);
    assert_eq!(
        config.autocompact.calibration_interval,
        CalibrationInterval::ONE_DAY
    );

    // Manual model mode change clears `auto_calibrated` so scheduled runs preserve it.
    let model_change = PreferenceChange::ModelMode(
        "claude/claude-opus-5-5".to_owned(),
        Some(AutocompactMode::Adaptive),
    );
    model_change.apply(&mut config);
    let ovr = config
        .autocompact
        .models
        .get("claude/claude-opus-5-5")
        .expect("model override");
    assert_eq!(ovr.mode, Some(AutocompactMode::Adaptive));
    assert!(!ovr.auto_calibrated);
}

#[test]
fn autocompact_calibration_table_and_real_data_preview_render_observed_rates() {
    use toly_core::{
        AutocompactPreset, CalibrationConfidence, CalibrationRecommendation,
        CounterfactualReplayResult, EmpiricalModelMetrics, ModelCalibrationReport, ProviderKind,
        default_model_profile,
    };

    let mut config = AppConfig::default();
    config.autocompact.mode = toly_core::AutocompactMode::Adaptive;
    let report = ModelCalibrationReport {
        model_key: "claude/claude-opus-5-5".to_owned(),
        provider: ProviderKind::Claude,
        model: "claude-opus-5-5".to_owned(),
        preset: AutocompactPreset::Balanced,
        confidence: CalibrationConfidence::High,
        recommendation: CalibrationRecommendation::Adaptive {
            warm_trigger_tokens: 92_000,
            cold_trigger_tokens: 64_000,
        },
        metrics: EmpiricalModelMetrics {
            clean_sessions: 8,
            clean_turns: 160,
            observed_compactions: 4,
            quota_burn_samples: 6,
            observed_context_window: Some(1_000_000),
            l0_median_tokens: Some(14_000),
            l_post_median_tokens: Some(22_000),
            effective_floor_tokens: 22_000,
            static_overhead_tokens: Some(12_000),
            growth_per_turn_median: 4_200.0,
            avg_output_tokens: 800.0,
            cold_miss_rate: 0.15,
            empirical_ttl_secs: Some(3_600),
            rebuild_fraction: 0.25,
            reread_surge_tokens: 3_000.0,
            summary_output_tokens: 1_500.0,
            quota_pct_per_mtok_eq: Some(1.2),
            effective_read_weight: 0.1,
            effective_write_weight: 1.25,
            effective_output_weight: 5.0,
            weights_refined_from_quota: true,
        },
        replay: CounterfactualReplayResult {
            replayed_sessions: 8,
            replayed_turns: 160,
            baseline_eq_tokens: 1_000_000.0,
            calibrated_eq_tokens: 850_000.0,
            savings_pct: 15.0,
            estimated_quota_pct_saved: Some(0.18),
            simulated_compactions: 3,
            dead_compactions: 0,
            avg_turns_per_cycle: 18.0,
        },
        base_profile: default_model_profile(ProviderKind::Claude, Some("claude-opus-5-5")),
        calibrated_override: None,
    };

    let mut state = SettingsState::default();
    state.open();
    state.show(Preferences::of(&config).with_calibration_reports(vec![report]));
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);

    shows(&state, &["92k/64k", "+15%", "high", "22k / 4.2k"]);

    let preview_idx = state
        .visible_settings()
        .iter()
        .position(|s| *s == Setting::AutocompactPreview)
        .expect("AutocompactPreview");
    for _ in 0..preview_idx {
        press(&mut state, KeyCode::Down);
    }
    press(&mut state, KeyCode::Enter);

    let theme = Theme::default();
    crate::tui::testing::assert_frame_invariants(
        120,
        36,
        &[
            "BRT Forecast Preview",
            "L_post 22k",
            "4.2k/t",
            "Live context L(t): Compact vs No compact",
            "Cumulative cost (k eq): Compact vs No compact",
        ],
        |frame| {
            SettingsFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        },
    );
}

#[test]
fn autocompact_view_preview_modal_opens_switches_views_and_closes() {
    let mut state = opened();
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Tab);

    let preview_idx = state
        .visible_settings()
        .iter()
        .position(|s| *s == Setting::AutocompactPreview)
        .expect("AutocompactPreview");
    for _ in 0..preview_idx {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(press(&mut state, KeyCode::Enter), SettingsEffect::None);
    assert!(state.preview_modal);

    let theme = Theme::default();
    crate::tui::testing::assert_frame_invariants(
        120,
        36,
        &[
            "BRT Forecast Preview",
            "[1: Context & Cumulative]",
            "── no compact",
            "Live context L(t): Compact vs No compact",
            "Cumulative cost (k eq): Compact vs No compact",
        ],
        |frame| {
            SettingsFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        },
    );

    press(&mut state, KeyCode::Char('3'));
    crate::tui::testing::assert_frame_invariants(
        120,
        36,
        &[
            "[3: Per-turn cost]",
            "Per-turn cost (k eq/turn): Compact vs No compact",
        ],
        |frame| {
            SettingsFrame {
                state: &state,
                theme: &theme,
            }
            .render(frame, frame.area());
        },
    );

    assert_eq!(press(&mut state, KeyCode::Esc), SettingsEffect::None);
    assert!(!state.preview_modal);
}
