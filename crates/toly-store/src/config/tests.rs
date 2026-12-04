use super::*;
use crate::*;
use chrono::{TimeDelta, Utc};
use tempfile::TempDir;
use toly_core::{AccountConfig, ProviderKind};

/// Shades each provider has in these tests.
const TEST_SHADES: usize = 3;

const fn test_shades(_: ProviderKind) -> usize {
    TEST_SHADES
}

fn account(id: &str, provider: ProviderKind) -> AccountConfig {
    AccountConfig::new(
        id.parse().expect("id"),
        provider,
        id.parse().expect("label"),
    )
}

fn connect(config: &mut AppConfig, id: &str, provider: ProviderKind) {
    let now = Utc::now();
    config.connect_account(account(id, provider), now, test_shades);
}

fn shades(config: &AppConfig) -> Vec<(&str, u8)> {
    config
        .accounts_by_connection()
        .into_iter()
        .map(|account| (account.id.as_str(), account.shade.expect("shade").index()))
        .collect()
}

#[test]
fn refresh_intervals_can_be_set_per_provider_and_turned_off() {
    let config: AppConfig =
        toml::from_str("[refresh]\nclaude = 900\ncodex = 0\nagy = 60\n").expect("parses");

    let every = |provider| config.refresh.interval(provider);
    let seconds = std::time::Duration::from_secs;
    assert_eq!(every(toly_core::ProviderKind::Claude), Some(seconds(900)));
    assert_eq!(every(toly_core::ProviderKind::Copilot), Some(seconds(300)));
    assert_eq!(every(toly_core::ProviderKind::Codex), None);
    assert_eq!(every(toly_core::ProviderKind::Agy), Some(seconds(60)));
    let off: AppConfig = toml::from_str("[refresh]\nenabled = false\n").expect("parses");
    assert_eq!(off.refresh.interval(toly_core::ProviderKind::Claude), None);
    assert!(toml::from_str::<AppConfig>("[refresh]\nclaud = 60\n").is_err());
    assert!(toml::from_str::<AppConfig>("[refresh]\nagy = 59\n").is_err());
    let written = toml::to_string(&AppConfig::default()).expect("serializes");
    assert!(!written.contains("refresh"), "{written}");
}

#[test]
fn model_names_are_read_from_their_entries_in_both_directions() {
    let config: AppConfig = toml::from_str(
        r#"
        [[model_equivalents]]
        claude = "opus"
        agy = "pro"

        [[model_equivalents]]
        claude = "opus"
        codex = "big"
        "#,
    )
    .expect("config");
    let (claude, codex, agy) = (ProviderKind::Claude, ProviderKind::Codex, ProviderKind::Agy);

    let name = |from, model, to| {
        config
            .model_equivalent(from, model, to)
            .map(ToString::to_string)
    };
    assert_eq!(name(claude, "opus", codex).as_deref(), Some("big"));
    assert_eq!(name(codex, "big", claude).as_deref(), Some("opus"));
    assert_eq!(name(claude, "opus", agy).as_deref(), Some("pro"));
    assert_eq!(name(codex, "big", agy), None);
    assert_eq!(name(claude, "Opus", codex), None);
    let option = "[[model_equivalents]]\nclaude = \"haiku\"\ncodex = \"--yolo\"";
    assert!(toml::from_str::<AppConfig>(option).is_err());

    let saved = toml::to_string(&config).expect("toml");
    let loaded: AppConfig = toml::from_str(&saved).expect("saved config");
    assert_eq!(loaded, config);
    let typo = "[[model_equivalents]]\nclaud = \"opus\"";
    assert!(toml::from_str::<AppConfig>(typo).is_err());
}

#[test]
fn config_round_trips_atomically() {
    let dir = TempDir::new().expect("temp dir");
    let paths = XdgPaths::under(dir.path());

    let mut cfg = AppConfig::default();
    cfg.upsert_account(AccountConfig::new(
        "agy-student".parse().expect("id"),
        ProviderKind::Agy,
        "Antigravity Student".parse().expect("label"),
    ));
    cfg.save_atomic(&paths.config_file).expect("save config");

    let loaded = AppConfig::load(&paths.config_file).expect("load config");
    assert_eq!(loaded, cfg);
}

#[test]
fn replacing_an_account_keeps_when_it_was_connected_and_its_place() {
    let mut config = AppConfig::default();
    connect(&mut config, "first", ProviderKind::Claude);
    connect(&mut config, "second", ProviderKind::Codex);
    let before = config.clone();

    let mut replacement = account("first", ProviderKind::Claude);
    replacement.label = "Renamed".to_owned().parse().expect("label");
    config.upsert_account(replacement.clone());
    config.connect_account(replacement, Utc::now() + TimeDelta::days(1), test_shades);

    assert_eq!(config.accounts[0].label, "Renamed".parse().expect("label"));
    assert_eq!(
        config.accounts[0].connected_at,
        before.accounts[0].connected_at
    );
    assert_eq!(config.accounts[0].shade, before.accounts[0].shade);
    assert_eq!(config.accounts[1], before.accounts[1]);
}

#[test]
fn companions_take_free_shades_and_removal_does_not_recolor_the_others() {
    let mut config = AppConfig::default();
    for id in ["main", "a", "b", "c", "d"] {
        connect(&mut config, id, ProviderKind::Claude);
    }
    connect(&mut config, "other", ProviderKind::Codex);
    // The main account keeps the natural coat, so its shade is still free; after
    // every shade is taken they repeat.
    assert_eq!(
        shades(&config),
        [
            ("main", 0),
            ("a", 0),
            ("b", 1),
            ("c", 2),
            ("d", 0),
            ("other", 0)
        ]
    );

    assert!(config.remove_account(&"b".parse().expect("id"), test_shades));
    connect(&mut config, "e", ProviderKind::Claude);
    assert_eq!(
        shades(&config),
        [
            ("main", 0),
            ("a", 0),
            ("c", 2),
            ("d", 0),
            ("other", 0),
            ("e", 1)
        ]
    );

    assert!(config.remove_account(&"main".parse().expect("id"), test_shades));
    assert_eq!(config.accounts_by_connection()[0].id.as_str(), "a");
    assert_eq!(
        shades(&config),
        [("a", 0), ("c", 2), ("d", 0), ("other", 0), ("e", 1)]
    );
}

#[test]
fn accounts_from_before_the_record_come_first_in_file_order() {
    let mut config: AppConfig = toml::from_str(
        r#"
[[accounts]]
id = "old-main"
provider = "claude"
label = "Old"

[[accounts]]
id = "old-second"
provider = "claude"
label = "Old"

[[accounts]]
id = "old-third"
provider = "claude"
label = "Old"
"#,
    )
    .expect("legacy config");
    assert!(
        config
            .accounts
            .iter()
            .all(|account| { account.connected_at.is_none() && account.shade.is_none() })
    );
    connect(&mut config, "new", ProviderKind::Claude);

    assert_eq!(
        shades(&config),
        [
            ("old-main", 0),
            ("old-second", 0),
            ("old-third", 1),
            ("new", 2)
        ]
    );
    assert!(config.accounts_by_connection()[3].connected_at.is_some());
    assert!(
        config.accounts[..3]
            .iter()
            .all(|a| a.connected_at.is_none())
    );

    // The order does not depend on where a timestamped account sits in the file.
    config.accounts.rotate_right(1);
    assert_eq!(config.accounts[0].id.as_str(), "new");
    assert_eq!(config.accounts_by_connection()[0].id.as_str(), "old-main");

    let dir = TempDir::new().expect("temp dir");
    let path = XdgPaths::under(dir.path()).config_file;
    config.save_atomic(&path).expect("save");
    assert_eq!(AppConfig::load(&path).expect("load"), config);
}

#[test]
fn interface_settings_default_to_automatic_animation_without_the_mouse() {
    let legacy: AppConfig = toml::from_str("update_check = false").expect("legacy config");
    assert_eq!(legacy.animations, AnimationSetting::Auto);
    assert!(!legacy.mouse);

    for (name, setting) in [
        ("auto", AnimationSetting::Auto),
        ("full", AnimationSetting::Full),
        ("reduced", AnimationSetting::Reduced),
        ("off", AnimationSetting::Off),
    ] {
        let raw = format!("animations = \"{name}\"\nmouse = true");
        let config: AppConfig = toml::from_str(&raw).expect("settings");
        assert_eq!((config.animations, config.mouse), (setting, true));
        let saved = toml::to_string_pretty(&config).expect("serialize");
        assert_eq!(toml::from_str::<AppConfig>(&saved).expect("reload"), config);
    }
    assert!(toml::from_str::<AppConfig>("animations = \"fast\"").is_err());
}

/// A value that breaks a rule of its type stops the whole file from loading, so that
/// nothing ever runs with it.
#[test]
fn a_stored_path_that_leaves_the_home_stops_the_configuration_from_loading() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("config.toml");
    let text = "[[accounts]]\nid = \"a\"\nprovider = \"claude\"\nlabel = \"A\"\nshared_home_links = [\"../secret\"]\n";
    std::fs::write(&path, text).expect("write");

    let error = AppConfig::load(&path).expect_err("must be refused");

    let shown = format!(
        "{error}: {}",
        std::error::Error::source(&error).map_or_else(String::new, ToString::to_string)
    );
    for part in [
        "shared_home_links",
        "../secret",
        "parent directory traversal",
    ] {
        assert!(shown.contains(part), "{part} is missing from: {shown}");
    }
}

#[test]
fn statusline_settings_round_trip_and_honor_legacy_bridge_flag() {
    let default_toml = toml::to_string_pretty(&AppConfig::default()).expect("serialize");
    assert!(!default_toml.contains("[statusline]"), "{default_toml}");

    let legacy: AppConfig = toml::from_str("statusline_bridge = true\n").expect("legacy");
    let effective = legacy.effective_statusline();
    assert!(effective.enabled);
    assert!(effective.enabled_for(ProviderKind::Codex));
    assert!(effective.enabled_for(ProviderKind::Opencode));
    assert!(!effective.enabled_for(ProviderKind::Copilot));

    let custom: AppConfig = toml::from_str(
        r#"
[statusline]
enabled = true
direction = "used"
style = "blocks"
color = "mascot"
show_reset = true

[statusline.providers]
codex = false
"#,
    )
    .expect("custom");
    let effective = custom.effective_statusline();
    assert_eq!(effective.direction, StatuslineDirection::Used);
    assert_eq!(effective.style, StatuslineStyle::Blocks);
    assert_eq!(effective.color, StatuslineColor::Mascot);
    assert!(effective.show_reset);
    assert!(effective.enabled_for(ProviderKind::Claude));
    assert!(!effective.enabled_for(ProviderKind::Codex));

    let serialized = toml::to_string_pretty(&custom).expect("serialize");
    assert_eq!(
        toml::from_str::<AppConfig>(&serialized).expect("reload"),
        custom
    );
    assert!(toml::from_str::<AppConfig>("[statusline]\nstyle = \"sparkline\"").is_err());

    // Readable aliases and advanced explicit opt-ins round-trip cleanly.
    let aliased: AppConfig = toml::from_str(
        r#"
[statusline]
enabled = true
show_telemetry = true
telemetry_detail = "full"
show_compact_advice = true
show_compact_diagnostics = true
show_compact_savings = true
show_compact_break_even = true

[statusline.telemetry_metrics.cache]
enabled = false

[statusline.telemetry_metrics.context]
style = "blocks"

[statusline.telemetry_metrics.compact_advice]
enabled = true
"#,
    )
    .expect("aliased statusline config");
    let eff = aliased.effective_statusline();
    assert!(eff.show_compact_warning);
    assert!(eff.show_compact_diagnostics);
    assert!(eff.show_compact_savings);
    assert!(eff.show_compact_break_even);
    let resolved = eff.effective_telemetry_metrics();
    assert!(!resolved.hit.enabled);
    assert!(resolved.ctx.enabled);
    assert!(resolved.cost.enabled);
    assert!(resolved.turns.enabled);
    // Token breakdown and TTFT require explicit per-metric opt-in even under `full`.
    assert!(!resolved.tokens.enabled);
    assert!(!resolved.ttft.enabled);
    assert!(resolved.compact_warning.enabled);
}

#[test]
fn resolve_model_profile_with_observed_respects_manual_overrides() {
    use crate::ObservedModelStats;
    use toly_core::{ModelProfileOverride, TokenUsage};

    let observed = ObservedModelStats {
        provider: ProviderKind::Claude,
        model: "claude-opus-5-5".to_owned(),
        sessions: 2,
        turns: 20,
        compactions: 0,
        total_usage: TokenUsage::default(),
        total_reported_cost_usd: 0.0,
        max_context_tokens: 90_000,
        observed_context_window: Some(200_000),
        avg_cache_hit_percent: None,
        last_seen: None,
    };

    let mut cfg = AutocompactSettings::default();
    let (resolved, used_obs) = cfg.resolve_model_profile_with_observed(
        ProviderKind::Claude,
        Some("claude-opus-5-5"),
        Some(&observed),
    );
    assert!(used_obs);
    assert_eq!(resolved.context_window, 200_000);

    cfg.models.insert(
        "claude/claude-opus-5-5".to_owned(),
        ModelProfileOverride {
            context_window: Some(500_000),
            ..ModelProfileOverride::default()
        },
    );
    let (manual, used_obs_manual) = cfg.resolve_model_profile_with_observed(
        ProviderKind::Claude,
        Some("claude-opus-5-5"),
        Some(&observed),
    );
    assert!(!used_obs_manual);
    assert_eq!(manual.context_window, 500_000);
}

#[test]
fn calibration_schedule_serializes_and_checks_due_state() {
    use chrono::{TimeDelta, Utc};

    let mut cfg = AppConfig::default();
    assert_eq!(cfg.autocompact.calibration_type, CalibrationType::Manual);
    assert_eq!(
        cfg.autocompact.calibration_interval,
        CalibrationInterval::SEVEN_DAYS
    );

    cfg.autocompact.calibration_type = CalibrationType::Periodic;
    cfg.autocompact.calibration_interval = CalibrationInterval::THREE_DAYS;
    let encoded = toml::to_string_pretty(&cfg).expect("serialize");
    let decoded: AppConfig = toml::from_str(&encoded).expect("deserialize");
    assert_eq!(
        decoded.autocompact.calibration_type,
        CalibrationType::Periodic
    );
    assert_eq!(
        decoded.autocompact.calibration_interval,
        CalibrationInterval::THREE_DAYS
    );

    assert!(CalibrationInterval::try_from(MIN_CALIBRATION_INTERVAL_SECS - 1).is_err());

    let now = Utc::now();
    assert!(decoded.autocompact.is_calibration_due(None, now));
    assert!(
        decoded
            .autocompact
            .is_calibration_due(Some(now - TimeDelta::days(3)), now)
    );
    assert!(
        !decoded
            .autocompact
            .is_calibration_due(Some(now - TimeDelta::hours(71)), now)
    );

    cfg.autocompact.calibration_type = CalibrationType::Manual;
    assert!(!cfg.autocompact.is_calibration_due(None, now));

    cfg.autocompact.calibration_type = CalibrationType::Auto;
    assert!(cfg.autocompact.is_calibration_due(Some(now), now));
}

#[test]
fn resolve_autocompact_mode_for_model_respects_per_model_mode_and_project_cap() {
    use toly_core::{AutocompactMode, ModelProfileOverride};

    let mut global = AutocompactSettings::default();
    global.models.insert(
        "claude/claude-opus-4-6".to_owned(),
        ModelProfileOverride {
            mode: Some(AutocompactMode::Adaptive),
            auto_calibrated: true,
            ..ModelProfileOverride::default()
        },
    );
    global.models.insert(
        "claude/claude-sonnet-4-6".to_owned(),
        ModelProfileOverride {
            mode: Some(AutocompactMode::Observe),
            auto_calibrated: true,
            ..ModelProfileOverride::default()
        },
    );
    let account: AccountId = "work".parse().expect("valid account id");

    let opus = resolve_autocompact_mode_for_model(
        &global,
        None,
        None,
        ProviderKind::Claude,
        &account,
        Some("claude-opus-4-6"),
    );
    assert_eq!(opus.effective, AutocompactMode::Adaptive);
    assert_eq!(opus.source, "global.model");

    let sonnet = resolve_autocompact_mode_for_model(
        &global,
        None,
        None,
        ProviderKind::Claude,
        &account,
        Some("claude-sonnet-4-6"),
    );
    assert_eq!(sonnet.effective, AutocompactMode::Observe);
    assert_eq!(sonnet.source, "global.model");

    let project = AutocompactSettings {
        mode: AutocompactMode::Observe,
        ..AutocompactSettings::default()
    };
    let capped = resolve_autocompact_mode_for_model(
        &global,
        Some(&project),
        None,
        ProviderKind::Claude,
        &account,
        Some("claude-opus-4-6"),
    );
    assert_eq!(capped.effective, AutocompactMode::Observe);
}

#[test]
fn runtime_state_persists_last_calibrated_at() {
    use crate::RuntimeState;
    use chrono::Utc;

    let now = Utc::now();
    let state = RuntimeState {
        last_calibrated_at: Some(now),
        ..RuntimeState::default()
    };
    let json = serde_json::to_string(&state).expect("serialize state");
    let decoded: RuntimeState = serde_json::from_str(&json).expect("deserialize state");
    assert_eq!(decoded.last_calibrated_at, Some(now));
}
