use super::*;
use crate::*;
use chrono::{TimeDelta, Utc};
use tempfile::TempDir;
use toly_core::{AccountId, CooldownEntry, ModelBucket, ProbeFailure, ProviderKind};
use toly_core::{
    AccountStatus, Metric, MetricPeriod, MetricReading, MetricRole, MetricScope, Money,
};

/// Cooldown duration in hours used for persistence round-trip tests.
const TEST_COOLDOWN_HOURS: i64 = 5;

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
            ran_model: None,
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
