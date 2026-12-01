//! XDG configuration (`config.toml`) and atomic state persistence (`state.json`) for `toly`.

mod atomic;
pub mod config;
pub mod error;
pub mod paths;
pub mod project;
mod refresh_interval;
pub mod state;

pub use atomic::{FileLock, Persistable, StorageFormat, create_private_dir_all, write_atomic};
pub use config::{
    AnimationSetting, AppConfig, MascotSetting, RefreshSettings, SetupProgress, ThemeSetting,
};
pub use error::StoreError;
pub use paths::{
    APP_DIR_NAME, CONFIG_FILE_NAME, ENV_HOST_CONFIG_FILE, ENV_HOST_HOME, ENV_HOST_PROFILES_DIR,
    ENV_HOST_STATE_FILE, LEGACY_APP_DIR_NAME, PROFILES_DIR_NAME, STATE_FILE_NAME, XdgPaths,
};
pub use project::{PROJECT_CONFIG_FILE_NAME, ProjectConfig};
pub use refresh_interval::{InvalidRefreshInterval, RefreshInterval};
pub use state::{RuntimeState, STATE_SCHEMA_VERSION};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, Utc};
    use tempfile::TempDir;
    use toly_core::{
        AccountConfig, AccountId, CooldownEntry, ModelBucket, ProbeFailure, ProviderKind,
    };

    /// Cooldown duration in hours used for persistence round-trip tests.
    const TEST_COOLDOWN_HOURS: i64 = 5;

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
        assert_eq!(every(toly_core::ProviderKind::Custom), None);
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

    #[test]
    fn state_round_trips_atomically() {
        let dir = TempDir::new().expect("temp dir");
        let paths = XdgPaths::under(dir.path());
        let account_id = "agy-pro".parse().expect("id");

        let mut state = RuntimeState::default();
        state
            .status_for_mut(&account_id)
            .set_cooldown(CooldownEntry {
                bucket: ModelBucket::default_bucket(),
                resets_at: Utc::now() + TimeDelta::hours(TEST_COOLDOWN_HOURS),
                reason: "manual".to_owned(),
            });
        state
            .status_for_mut(&account_id)
            .set_probe_failure(ProbeFailure::authentication("not logged in"));
        state.save_atomic(&paths.state_file).expect("save state");

        let loaded = RuntimeState::load(&paths.state_file).expect("load state");
        assert_eq!(loaded.schema_version, STATE_SCHEMA_VERSION);
        let status = loaded.status_for(&account_id).expect("status");
        assert!(
            status
                .last_probe_error
                .as_ref()
                .is_some_and(ProbeFailure::is_authentication)
        );
    }

    #[test]
    fn locked_update_cwd_memory_and_project_config_discovery() {
        let dir = TempDir::new().expect("temp dir");
        let paths = XdgPaths::under(dir.path());
        let repo_root = dir.path().join("repo");
        let nested = repo_root.join("crates/sub");
        std::fs::create_dir_all(&nested).expect("mkdir nested");

        std::fs::write(
            repo_root.join(PROJECT_CONFIG_FILE_NAME),
            "default_policy = \"most-quota\"\n[preferred_accounts]\nclaude = \"claude-work\"\n",
        )
        .expect("write .toly.toml");

        let (found_path, project_cfg) = ProjectConfig::discover(&nested)
            .expect("discover")
            .expect("config should be found");
        assert_eq!(found_path, repo_root.join(PROJECT_CONFIG_FILE_NAME));
        assert_eq!(
            project_cfg
                .preferred_account_for(ProviderKind::Claude)
                .map(AccountId::as_str),
            Some("claude-work")
        );

        let work_id: AccountId = "claude-work".parse().expect("id");
        let (updated, ()) = RuntimeState::update_locked(&paths.state_file, |st| {
            st.record_cwd_account(&nested, ProviderKind::Claude, work_id.clone());
        })
        .expect("locked update");
        assert_eq!(
            updated.last_cwd_account(&nested, ProviderKind::Claude),
            Some(&work_id)
        );
    }
}

#[cfg(test)]
mod validation_tests {
    use crate::AppConfig;
    use tempfile::TempDir;

    /// A value that breaks a rule of its type stops the whole file from loading, so that
    /// nothing ever runs with it.
    #[test]
    fn a_stored_path_that_leaves_the_home_stops_the_configuration_from_loading() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().join("config.toml");
        for field in ["shared_home_links", "login_paths"] {
            let text = format!(
                "[[accounts]]\nid = \"a\"\nprovider = \"custom\"\nlabel = \"A\"\n{field} = [\"../secret\"]\n"
            );
            std::fs::write(&path, text).expect("write");

            let error = AppConfig::load(&path).expect_err("must be refused");

            let shown = format!(
                "{error}: {}",
                std::error::Error::source(&error).map_or_else(String::new, ToString::to_string)
            );
            for part in [field, "../secret", "parent directory traversal"] {
                assert!(shown.contains(part), "{part} is missing from: {shown}");
            }
        }
    }
}

#[cfg(test)]
mod metric_tests {
    use toly_core::{
        AccountStatus, Metric, MetricPeriod, MetricReading, MetricRole, MetricScope, Money,
    };

    #[test]
    fn a_state_saved_before_metrics_loads_and_a_metric_survives_a_round_trip() {
        let old = r#"{"account_id":"work","last_probed_at":null}"#;
        let mut status: AccountStatus = serde_json::from_str(old).expect("old status");
        assert_eq!(status.metrics, Vec::new());

        status.metrics.push(Metric {
            scope: MetricScope::Account,
            period: Some(MetricPeriod::Month),
            reading: MetricReading::Spend {
                used: Money {
                    minor: 250,
                    currency: "USD".to_owned(),
                    exponent: 2,
                },
                limit: None,
            },
            role: MetricRole::Reserve { usable: true },
        });
        status.metrics.push(Metric {
            scope: MetricScope::Account,
            period: None,
            reading: MetricReading::Credits {
                balance: Some("12.5".to_owned()),
                unlimited: false,
            },
            role: MetricRole::Reserve { usable: false },
        });
        let saved = serde_json::to_string(&status).expect("json");

        let loaded: AccountStatus = serde_json::from_str(&saved).expect("saved status");
        assert_eq!(loaded, status);
    }
}
