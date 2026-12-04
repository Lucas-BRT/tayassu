use super::*;
use crate::doctor::CheckItem;
use crate::ops::account::NewAccount;
use crate::ops::autocompact::CalibrationApplyOutcome;
use crate::ops::import::{ImportCandidate, Imported};
use crate::ops::uninstall::UninstallPlan;
use crate::run::agents::{AgentRoute, AgentTarget};
use crate::run::decision::RunPlan;
use crate::run::observer::RunObserver;
use crate::run::routing::RunRequest;
use crate::run::spawn::AgentExit;
use crate::tui::accounts::{AddPreview, FolderSize};
use crate::tui::maintenance::UpdateOutcome;
use crate::tui::probe::ProbeJob;
use crate::tui::routing::{RoutingChange, RoutingView};
use crate::tui::run::screen::import_notice;
use crate::tui::settings::{PreferenceChange, Preferences};
use anyhow::Result;
use chrono::Utc;
use std::path::Path;
use std::sync::{Arc, Mutex};
use toly_core::ProbeFailure;
use toly_core::{
    AccountConfig, AccountId, AccountLabel, AutocompactPreset, ChainName, Priority, ProviderKind,
};
use toly_store::RefreshSettings;
use toly_store::RuntimeState;

/// A host whose probes save a reading, failing for the account `down`.
struct Probing {
    accounts: Vec<AccountConfig>,
    state_file: std::path::PathBuf,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Host for Probing {
    fn accounts(&self) -> &[AccountConfig] {
        &self.accounts
    }

    fn probe_job(&self, only: Option<&AccountId>) -> ProbeJob {
        let id = only
            .expect("the schedule probes one account at a time")
            .clone();
        self.asked.lock().expect("lock").push(id.to_string());
        let file = self.state_file.clone();
        Box::new(move |_, _| {
            RuntimeState::update_locked(&file, |state| {
                let status = state.status_for_mut(&id);
                status.last_probed_at = Some(Utc::now());
                if id.as_str() == "down" {
                    status.set_probe_failure(ProbeFailure::other("offline"));
                }
            })?;
            Ok(String::new())
        })
    }

    fn routes(&self, _: &RuntimeState) -> Vec<AgentRoute> {
        unimplemented!()
    }
    fn set_enabled(&mut self, _: &AccountId, _: bool) -> Result<()> {
        unimplemented!()
    }
    fn edit_account(
        &mut self,
        _: &AccountId,
        _: Option<AccountLabel>,
        _: Option<Priority>,
    ) -> Result<()> {
        unimplemented!()
    }
    fn profile_size(&self, _: &AccountId) -> Option<FolderSize> {
        unimplemented!()
    }
    fn remove_account(&mut self, _: &AccountId, _: bool) -> Result<()> {
        unimplemented!()
    }
    fn add_preview(&self, _: ProviderKind, _: Option<&AccountId>) -> AddPreview {
        unimplemented!()
    }
    fn add_account(&mut self, _: NewAccount) -> Result<AccountId> {
        unimplemented!()
    }
    fn import_candidates(&self) -> Vec<ImportCandidate> {
        unimplemented!()
    }
    fn import(&mut self, _: Vec<ProviderKind>) -> Result<Vec<Imported>> {
        unimplemented!()
    }
    fn routing(&mut self, _: &RuntimeState) -> Result<RoutingView> {
        unimplemented!()
    }
    fn set_routing(&mut self, _: RoutingChange) -> Result<()> {
        unimplemented!()
    }
    fn describe_project(&self) -> (String, String, Vec<ChainName>) {
        unimplemented!()
    }
    fn preferences(&mut self) -> Result<Preferences> {
        unimplemented!()
    }
    fn set_preference(&mut self, _: PreferenceChange) -> Result<UiOptions> {
        unimplemented!()
    }
    fn calibrate_autocompact(&mut self, _: AutocompactPreset) -> Result<CalibrationApplyOutcome> {
        unimplemented!()
    }
    fn finish_setup(&mut self) -> Result<()> {
        unimplemented!()
    }
    fn release_check_job(&self) -> ReleaseCheckJob {
        unimplemented!()
    }
    fn update(&mut self, _: &str) -> UpdateOutcome {
        unimplemented!()
    }
    fn uninstall_plan(&self) -> Result<UninstallPlan> {
        unimplemented!()
    }
    fn doctor(&mut self) -> Result<Vec<CheckItem>> {
        unimplemented!()
    }
    fn profile_of(&self, _: &AccountConfig) -> String {
        unimplemented!()
    }
    fn plan(&self, _: &RunRequest, _: &RuntimeState) -> Result<RunPlan> {
        unimplemented!()
    }
    fn run_agent(&mut self, _: &RunRequest, _: &mut dyn RunObserver) -> Result<AgentExit> {
        unimplemented!()
    }
    fn login(&mut self, _: &AccountId) -> Result<()> {
        unimplemented!()
    }
    fn cwd(&self) -> &Path {
        Path::new(".")
    }
    fn sessions_job(
        &self,
        _: &RuntimeState,
        _: &crate::ops::sessions::SessionFilter,
    ) -> crate::tui::run::host::SessionsJob {
        Box::new(crate::ops::sessions::SessionScanReport::default)
    }
    fn telemetry_job(&self) -> TelemetryJob {
        let accounts = self.accounts.clone();
        Box::new(move || {
            accounts
                .into_iter()
                .map(|acc| {
                    let mut sum = AccountTelemetrySummary::empty(acc.id, acc.provider);
                    sum.turns = 7;
                    sum
                })
                .collect()
        })
    }
}

#[test]
fn automatic_refreshes_take_in_readings_without_a_status_and_back_off_failures() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state_file = dir.path().join("state.json");
    let account = |id: &str| {
        AccountConfig::new(
            id.parse().expect("id"),
            ProviderKind::Codex,
            id.parse().expect("label"),
        )
    };
    let host = Probing {
        accounts: vec![account("up"), account("down")],
        state_file: state_file.clone(),
        asked: Arc::default(),
    };
    let mut feed = Feed::new(&state_file, RefreshSettings::default());
    let (mut state, mut status) = (RuntimeState::default(), String::new());
    let opened = Utc::now();

    feed.refresh(&host, &state, opened);
    while !feed.refreshing.is_empty() {
        std::thread::yield_now();
        feed.sync(&mut state, &mut status);
    }

    assert_eq!(state.statuses.len(), 2);
    assert_eq!(status, "");
    // Past the interval but within the doubled wait of the failed one.
    feed.refresh(&host, &state, opened + chrono::TimeDelta::seconds(450));
    assert_eq!(*host.asked.lock().expect("lock"), ["up", "down", "up"]);
}

#[test]
fn automatic_refreshes_wait_while_the_user_watches_a_probe() {
    let dir = tempfile::tempdir().expect("temp dir");
    let state_file = dir.path().join("state.json");
    let host = Probing {
        accounts: vec![AccountConfig::new(
            "up".parse().expect("id"),
            ProviderKind::Codex,
            "up".parse().expect("label"),
        )],
        state_file: state_file.clone(),
        asked: Arc::default(),
    };
    let mut feed = Feed::new(&state_file, RefreshSettings::default());
    let state = RuntimeState::default();
    let id = host.accounts[0].id.clone();

    assert!(feed.probe(&host, Some(&id), &state));
    feed.refresh(&host, &state, Utc::now() + chrono::TimeDelta::hours(1));

    assert_eq!(feed.refreshing.len(), 0);
    assert_eq!(*host.asked.lock().expect("lock"), ["up"]);
}

#[test]
fn only_a_run_that_measures_quota_first_launches_without_a_plan() {
    let preview = |require_quota| Preview {
        request: Ok(RunRequest {
            require_quota,
            ..AgentTarget::Provider(toly_core::ProviderKind::Claude).request(false)
        }),
        plan: Err("no account has quota left".to_owned()),
    };

    assert_eq!(
        preview(false).launchable(),
        Err("no account has quota left".to_owned())
    );
    assert!(preview(true).launchable().is_ok());
}

#[test]
fn the_import_notice_names_the_accounts_still_to_sign_in() {
    let imported = |id: &str, needs_login| Imported {
        id: id.parse().expect("id"),
        needs_login,
    };

    assert_eq!(import_notice(&[]), "Nothing was imported.");
    assert_eq!(
        import_notice(&[imported("claude-host", false)]),
        "Imported claude-host."
    );
    assert_eq!(
        import_notice(&[imported("claude-host", false), imported("agy-host", true)]),
        "Imported claude-host, agy-host. Log in: agy-host."
    );
}

#[test]
fn live_telemetry_refresh_polls_host_while_telemetry_screen_is_open() {
    use std::time::Duration;

    let dir = tempfile::tempdir().expect("temp dir");
    let id: AccountId = "claude-main".parse().expect("id");
    let host = Probing {
        accounts: vec![AccountConfig::new(
            id.clone(),
            ProviderKind::Claude,
            "Claude".parse().expect("label"),
        )],
        state_file: dir.path().join("state.json"),
        asked: Arc::default(),
    };
    let options = UiOptions::resolve(&toly_store::AppConfig::default(), |_| None);
    let mut interface = Interface::new(options, std::path::PathBuf::from("."));
    interface.telemetry_refreshed_at = Instant::now().checked_sub(Duration::from_secs(10));

    // Idle on Home: does not poll telemetry unnecessarily.
    interface.screen = Screen::Home;
    interface.maybe_refresh_telemetry(&host);
    assert!(interface.telemetry_job.is_none());

    // Open Telemetry screen: spawns background refresh and receives updated summaries.
    interface.screen = Screen::Telemetry;
    interface.maybe_refresh_telemetry(&host);
    assert!(interface.telemetry_job.is_some());
    for _ in 0..200 {
        interface.receive_telemetry();
        if interface.telemetry_job.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(interface.telemetry_job.is_none());
    assert_eq!(
        interface
            .account_telemetry
            .get(&id)
            .map(|summary| summary.turns),
        Some(7)
    );
}
