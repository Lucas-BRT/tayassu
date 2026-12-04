//! What the interface asks of the application.

use crate::doctor::CheckItem;
use crate::ops::account::NewAccount;
use crate::ops::autocompact::CalibrationApplyOutcome;
use crate::ops::import::{ImportCandidate, Imported};
use crate::ops::providers::{ProviderUpdateSummary, ProviderUpdateTarget};
use crate::ops::release::ReleaseCheck;
use crate::ops::sessions::{SessionFilter, SessionScanReport};
use crate::ops::setup::{SetupOperation, SetupOutcome, SetupStatus};
use crate::ops::uninstall::UninstallPlan;
use crate::run::agents::AgentRoute;
use crate::run::decision::RunPlan;
use crate::run::observer::RunObserver;
use crate::run::routing::RunRequest;
use crate::run::spawn::AgentExit;
use crate::tui::accounts::{AddPreview, FolderSize};
use crate::tui::maintenance::UpdateOutcome;
use crate::tui::probe::ProbeJob;
use crate::tui::routing::{RoutingChange, RoutingView};
use crate::tui::run::appearance::UiOptions;
use crate::tui::settings::{PreferenceChange, Preferences};
use anyhow::Result;
use std::path::Path;
use toly_core::{
    AccountConfig, AccountId, AccountLabel, AccountTelemetrySummary, AutocompactPreset, ChainName,
    Priority, ProviderKind,
};
use toly_store::RuntimeState;

/// What the interface asks of the program around it.
pub(crate) trait Host {
    /// The configured accounts.
    fn accounts(&self) -> &[AccountConfig];

    /// The agents of the project, the recommended one first, for a runtime state.
    fn routes(&self, state: &RuntimeState) -> Vec<AgentRoute>;

    /// Includes an account in routing or takes it out, saving the configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read or saved.
    fn set_enabled(&mut self, account: &AccountId, enabled: bool) -> Result<()>;

    /// Changes the label or priority of an account, saving the configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read or saved.
    fn edit_account(
        &mut self,
        account: &AccountId,
        label: Option<AccountLabel>,
        priority: Option<Priority>,
    ) -> Result<()>;

    /// What the profile folder of `account` holds; `None` for an unknown account.
    fn profile_size(&self, account: &AccountId) -> Option<FolderSize>;

    /// Removes an account, deleting its profile folder too with `purge`.
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be removed, such as while a session of it runs.
    fn remove_account(&mut self, account: &AccountId, purge: bool) -> Result<()>;

    /// What adding an account of `provider`, named `id` if it is given, would meet.
    fn add_preview(&self, provider: ProviderKind, id: Option<&AccountId>) -> AddPreview;

    /// Adds an account, without logging it in.
    ///
    /// # Errors
    ///
    /// Returns an error if the account cannot be added.
    fn add_account(&mut self, new: NewAccount) -> Result<AccountId>;

    /// The installed CLIs whose logins could be imported.
    fn import_candidates(&self) -> Vec<ImportCandidate>;

    /// Imports the CLIs of `providers`, keeping their original logins.
    ///
    /// # Errors
    ///
    /// Returns an error if one cannot be imported; those before it stay imported.
    fn import(&mut self, providers: Vec<ProviderKind>) -> Result<Vec<Imported>>;

    /// The routing settings as they are on disk now.
    ///
    /// # Errors
    ///
    /// Returns an error if a configuration file cannot be read.
    fn routing(&mut self, state: &RuntimeState) -> Result<RoutingView>;

    /// Saves one routing setting.
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be saved, leaving the file as it was.
    fn set_routing(&mut self, change: RoutingChange) -> Result<()>;

    /// What [`Surroundings`] holds that follows the routing settings: the project
    /// line, the default policy and the names of the chains.
    fn describe_project(&self) -> (String, String, Vec<ChainName>);

    /// The global preferences as they are on disk now.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read.
    fn preferences(&mut self) -> Result<Preferences>;

    /// Saves one preference, and returns how the interface looks and behaves with it.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be saved.
    fn set_preference(&mut self, change: PreferenceChange) -> Result<UiOptions>;

    /// Scans telemetry and calibrates autocompact thresholds for `preset`, persisting `config.toml`.
    ///
    /// # Errors
    ///
    /// Returns an error if the calibrated configuration cannot be saved.
    fn calibrate_autocompact(
        &mut self,
        preset: AutocompactPreset,
    ) -> Result<CalibrationApplyOutcome>;

    /// Checks binaries, profiles and credential permissions, changing nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read.
    fn doctor(&mut self) -> Result<Vec<CheckItem>>;

    /// A search for the newest release, to be run away from the interface.
    fn release_check_job(&self) -> ReleaseCheckJob;

    /// Updates toly to the release `tag`, writing to the terminal as it is.
    fn update(&mut self, tag: &str) -> UpdateOutcome;

    /// Discovered installed provider CLIs and whether each has a built-in self-updater.
    fn provider_update_targets(&self) -> Vec<ProviderUpdateTarget> {
        Vec::new()
    }

    /// Runs native self-updaters for installed provider CLIs, writing to the terminal as it is.
    ///
    /// # Errors
    ///
    /// Returns an error if spawning a provider updater fails.
    fn update_providers(
        &mut self,
        provider: Option<ProviderKind>,
    ) -> Result<ProviderUpdateSummary> {
        let _ = provider;
        Ok(ProviderUpdateSummary::default())
    }

    /// Inspects current background probe timer and shell integration status.
    ///
    /// # Errors
    ///
    /// Returns an error if configuration or unit directories cannot be inspected.
    fn setup_status(&self) -> Result<SetupStatus> {
        Ok(SetupStatus::default())
    }

    /// Applies one background probe timer or shell integration setup step.
    ///
    /// # Errors
    ///
    /// Returns an error if writing unit files or shell startup files fails.
    fn apply_setup(&mut self, operation: SetupOperation) -> Result<SetupOutcome> {
        let _ = operation;
        Ok(SetupOutcome {
            lines: Vec::new(),
            summary: String::new(),
        })
    }

    /// What uninstalling would remove, changing nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if what is installed cannot be inspected.
    fn uninstall_plan(&self) -> Result<UninstallPlan>;

    /// Records that the setup of the first run is over.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be saved.
    fn finish_setup(&mut self) -> Result<()>;

    /// Where the profile of `account` is.
    fn profile_of(&self, account: &AccountConfig) -> String;

    /// What `request` would launch from `state`, without fetching or changing anything.
    ///
    /// # Errors
    ///
    /// Returns why it would launch nothing.
    fn plan(&self, request: &RunRequest, state: &RuntimeState) -> Result<RunPlan>;

    /// Runs the agent `request` asks for, in the terminal as it is.
    ///
    /// # Errors
    ///
    /// Returns an error if the run cannot be carried out.
    fn run_agent(
        &mut self,
        request: &RunRequest,
        observer: &mut dyn RunObserver,
    ) -> Result<AgentExit>;

    /// Logs `account` in, in the terminal as it is.
    ///
    /// # Errors
    ///
    /// Returns an error if the login does not succeed.
    fn login(&mut self, account: &AccountId) -> Result<()>;

    /// A probe of one account, or of all of them.
    fn probe_job(&self, only: Option<&AccountId>) -> ProbeJob;

    /// Working directory of the dashboard session.
    fn cwd(&self) -> &Path;

    /// Background scan of resumable sessions matching `filter`.
    fn sessions_job(&self, state: &RuntimeState, filter: &SessionFilter) -> SessionsJob;

    /// Collects local telemetry summaries for all accounts, or one named account.
    fn account_telemetry(&self, account: Option<&AccountId>) -> Vec<AccountTelemetrySummary> {
        let _ = account;
        Vec::new()
    }

    /// Background collection of all accounts' local telemetry summaries.
    fn telemetry_job(&self) -> TelemetryJob {
        Box::new(Vec::new)
    }

    /// Loads persisted historical telemetry store (`telemetry.json`) for analytics views.
    fn telemetry_store(&self) -> toly_store::TelemetryStore {
        toly_store::TelemetryStore::default()
    }
}

/// A search for the newest release.
pub(crate) type ReleaseCheckJob = Box<dyn FnOnce() -> Result<ReleaseCheck> + Send>;

/// Background scan of resumable sessions.
pub(crate) type SessionsJob = Box<dyn FnOnce() -> SessionScanReport + Send>;

/// Background scan of local telemetry summaries.
pub(crate) type TelemetryJob = Box<dyn FnOnce() -> Vec<AccountTelemetrySummary> + Send>;

/// What the interface shows around its screens. Only a change of routing settings
/// alters it while it is open.
#[derive(Clone)]
pub(crate) struct Surroundings<'a> {
    pub(crate) state_file: &'a Path,
    /// The line naming the project and its routing policy.
    pub(crate) project: String,
    /// The policy a run uses when it names none, and where it comes from.
    pub(crate) default_policy: String,
    /// The names of the fallback chains.
    pub(crate) chains: Vec<ChainName>,
    /// A newer release known from the last update check.
    pub(crate) update: Option<String>,
}
