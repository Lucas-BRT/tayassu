//! What the dashboard asks of the application.

use crate::app::App;
use crate::app::Execute;
use crate::commands::dash::location::{branch_of, from_home, shorten_home};
use crate::commands::dash::routing::{apply_to_project, delete_chain, routing_view, save_chain};
use crate::commands::{update, use_};
use crate::doctor::{CheckItem, DoctorReport};
use crate::ops::account::NewAccount;
use crate::ops::autocompact::{
    CALIBRATION_SCAN_SESSIONS, CalibrationApplyOutcome, CalibrationBatchReport, apply_calibration,
    calibrate_all,
};
use crate::ops::import::{ImportCandidate, Imported};
use crate::ops::login::sign_in;
use crate::ops::providers::{ProviderUpdateSummary, ProviderUpdateTarget};
use crate::ops::setup::{SetupOperation, SetupOutcome, SetupStatus};
use crate::ops::uninstall::UninstallPlan;
use crate::ops::{account, import, providers, release, setup, uninstall};
use crate::probing::probe_accounts;
use crate::release::registry::GitHubReleases;
use crate::run::agents::AgentRoute;
use crate::run::builtin_chains;
use crate::run::decision::RunPlan;
use crate::run::observer::RunObserver;
use crate::run::routing::RunRequest;
use crate::run::spawn::AgentExit;
use crate::tui::RoutingChange;
use crate::{folder_size, tui};
use anyhow::Context;
use anyhow::Result;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::{env, fs, io};
use toly_core::{
    AccountConfig, AccountId, AccountLabel, AutocompactPreset, ChainName, Priority, ProviderKind,
};
use toly_providers::AdapterRegistry;
use toly_store::{AppConfig, PROJECT_CONFIG_FILE_NAME, ProjectConfig, RuntimeState, SetupProgress};

/// The program behind the interface.
pub(in crate::commands::dash) struct DashHost<'a> {
    pub(in crate::commands::dash) app: &'a mut App,
    pub(in crate::commands::dash) project: Option<ProjectConfig>,
    pub(in crate::commands::dash) cwd: PathBuf,
    pub(in crate::commands::dash) calibration_cache: Option<CalibrationBatchReport>,
}

impl tui::Host for DashHost<'_> {
    fn accounts(&self) -> &[AccountConfig] {
        &self.app.config.accounts
    }

    fn routes(&self, state: &RuntimeState) -> Vec<AgentRoute> {
        self.app
            .agent_routes(state, self.project.as_ref(), &self.cwd)
    }

    fn set_enabled(&mut self, account: &AccountId, enabled: bool) -> Result<()> {
        account::set_enabled(self.app, account, enabled, &mut io::sink())
    }

    fn edit_account(
        &mut self,
        account: &AccountId,
        label: Option<AccountLabel>,
        priority: Option<Priority>,
    ) -> Result<()> {
        account::edit(self.app, account, label, priority, None, &mut io::sink())
    }

    fn profile_size(&self, account: &AccountId) -> Option<tui::FolderSize> {
        let account = self.app.account(account).ok()?;
        let (bytes, partial) = folder_size::measure(&self.profile_dir(account));
        Some(tui::FolderSize { bytes, partial })
    }

    fn remove_account(&mut self, account: &AccountId, purge: bool) -> Result<()> {
        account::remove(self.app, account, purge, &mut io::sink())
    }

    fn add_preview(&self, provider: ProviderKind, id: Option<&AccountId>) -> tui::AddPreview {
        let default_id = self.app.config.next_free_id(provider);
        let id = id.unwrap_or(&default_id).clone();
        // An existing name is refused when added, so nothing of it is at stake.
        let saved_login = self.app.config.find_account(&id).is_none() && {
            let adapter = AdapterRegistry.adapter_for(provider);
            let account = AccountConfig::new(id, provider, AccountLabel::default());
            let profile = adapter.build_environment(&account, &self.app.paths.profiles_dir);
            // A profile that cannot be inspected is refused when added.
            adapter.holds_login(&profile).unwrap_or(false)
        };
        tui::AddPreview {
            default_id,
            saved_login,
        }
    }

    fn add_account(&mut self, new: NewAccount) -> Result<AccountId> {
        account::register(self.app, new, &mut io::sink()).map(|account| account.id)
    }

    fn import_candidates(&self) -> Vec<ImportCandidate> {
        import::candidates(self.app)
    }

    fn import(&mut self, providers: Vec<ProviderKind>) -> Result<Vec<Imported>> {
        import::import_only(self.app, providers, &mut io::sink())
    }

    fn finish_setup(&mut self) -> Result<()> {
        self.app
            .update_config(|config| config.setup = SetupProgress::Done)?;
        Ok(())
    }

    fn release_check_job(&self) -> tui::ReleaseCheckJob {
        let channel = self.app.config.update_channel;
        Box::new(move || release::check_latest_for(&GitHubReleases::new(), channel))
    }

    fn update(&mut self, tag: &str) -> tui::UpdateOutcome {
        // The path names the replaced file afterwards, so it is read before.
        let program = env::current_exe().ok();
        let identity = |path: &PathBuf| fs::metadata(path).ok().map(|file| file.ino());
        let before = program.as_ref().and_then(identity);
        let result = update::Update::to(tag.to_owned()).execute(self.app, &mut io::stdout());
        tui::UpdateOutcome {
            replaced: program.as_ref().and_then(identity) != before,
            result,
        }
    }

    fn provider_update_targets(&self) -> Vec<ProviderUpdateTarget> {
        providers::discover_update_targets(self.app, None)
    }

    fn update_providers(
        &mut self,
        provider: Option<ProviderKind>,
    ) -> Result<ProviderUpdateSummary> {
        providers::update_providers(self.app, provider, false, &mut io::stdout())
    }

    fn setup_status(&self) -> Result<SetupStatus> {
        let mut status = SetupStatus::inspect(self.app)?;
        for item in status
            .shell_installed
            .iter_mut()
            .chain(&mut status.completion_installed)
        {
            *item = shorten_home(item, &self.app.paths.home_dir);
        }
        Ok(status)
    }

    fn apply_setup(&mut self, operation: SetupOperation) -> Result<SetupOutcome> {
        setup::apply_setup(self.app, operation)
    }

    fn uninstall_plan(&self) -> Result<UninstallPlan> {
        let mut plan = uninstall::plan(self.app)?;
        for item in plan.removes.iter_mut().chain(&mut plan.purge_also) {
            *item = shorten_home(item, &self.app.paths.home_dir);
        }
        Ok(plan)
    }

    fn doctor(&mut self) -> Result<Vec<CheckItem>> {
        let (config, report) = DoctorReport::run_diagnostic(&self.app.paths);
        if let Some(config) = config {
            self.app.config = config;
        }
        let mut findings = report.into_items();
        for finding in &mut findings {
            finding.message = shorten_home(&finding.message, &self.app.paths.home_dir);
        }
        Ok(findings)
    }

    fn preferences(&mut self) -> Result<tui::Preferences> {
        self.app.config =
            AppConfig::load(&self.app.paths.config_file).context("failed to load config.toml")?;
        let observed = toly_store::TelemetryStore::load(&self.app.paths.telemetry_file)
            .map(|store| store.models)
            .unwrap_or_default();
        let preset = self.app.config.autocompact.preset;
        if self
            .calibration_cache
            .as_ref()
            .is_none_or(|cached| cached.preset != preset)
        {
            self.calibration_cache = Some(calibrate_all(
                &self.app.config,
                &self.app.paths,
                preset,
                None,
                CALIBRATION_SCAN_SESSIONS,
            ));
        }
        let reports = self
            .calibration_cache
            .as_ref()
            .map(|cached| cached.models.clone())
            .unwrap_or_default();
        Ok(tui::Preferences::of(&self.app.config)
            .with_observed_models(observed)
            .with_calibration_reports(reports))
    }

    fn set_preference(&mut self, change: tui::PreferenceChange) -> Result<tui::UiOptions> {
        self.app.update_config(|config| change.apply(config))?;
        Ok(tui::UiOptions::resolve(&self.app.config, |name| {
            env::var_os(name)
        }))
    }

    fn calibrate_autocompact(
        &mut self,
        preset: AutocompactPreset,
    ) -> Result<CalibrationApplyOutcome> {
        let report = calibrate_all(
            &self.app.config,
            &self.app.paths,
            preset,
            None,
            CALIBRATION_SCAN_SESSIONS,
        );
        let (updated_config, outcome) = apply_calibration(&self.app.paths, &report)?;
        self.app.config = updated_config;
        self.calibration_cache = Some(report);
        Ok(outcome)
    }

    fn routing(&mut self, state: &RuntimeState) -> Result<tui::RoutingView> {
        self.app.config =
            AppConfig::load(&self.app.paths.config_file).context("failed to load config.toml")?;
        let found = ProjectConfig::discover(&self.cwd).context("failed to load .toly.toml")?;
        let file = found.as_ref().map_or_else(
            || self.cwd.join(PROJECT_CONFIG_FILE_NAME),
            |(path, _)| path.clone(),
        );
        let file_exists = found.is_some();
        self.project = found.map(|(_, project)| project);
        Ok(routing_view(
            self.app,
            self.project.as_ref(),
            state,
            tui::RoutingView {
                directory: from_home(self.app, &self.cwd),
                file: from_home(self.app, &file),
                file_exists,
                project_policy: None,
                project_chain: None,
                preferences: Vec::new(),
                global_policy: self.app.config.default_policy,
                chains: Vec::new(),
                known_targets: Vec::new(),
            },
        ))
    }

    fn set_routing(&mut self, change: RoutingChange) -> Result<()> {
        match change {
            RoutingChange::GlobalPolicy(policy) => {
                self.app
                    .update_config(|config| config.default_policy = policy)?;
            }
            RoutingChange::SaveChain { name, targets, new } => {
                save_chain(self.app, name, &targets, new)?;
            }
            RoutingChange::DeleteChain(name) => delete_chain(self.app, &name)?,
            change => {
                let app = &*self.app;
                use_::update_project(&self.cwd, |project| apply_to_project(app, project, change))?;
                self.project = ProjectConfig::discover(&self.cwd)
                    .context("failed to load .toly.toml")?
                    .map(|(_, project)| project);
            }
        }
        Ok(())
    }

    fn describe_project(&self) -> (String, String, Vec<ChainName>) {
        (
            project_line(self.app, &self.cwd, self.project.as_ref()),
            default_policy(self.app, self.project.as_ref()),
            builtin_chains::chain_names(&self.app.config),
        )
    }

    fn plan(&self, request: &RunRequest, state: &RuntimeState) -> Result<RunPlan> {
        self.app
            .plan_run(request, self.project.as_ref(), &self.cwd, state)
    }

    fn run_agent(
        &mut self,
        request: &RunRequest,
        observer: &mut dyn RunObserver,
    ) -> Result<AgentExit> {
        // The interface may have probed since the state was loaded.
        self.reload_state()?;
        self.app.run_agent(request, observer, &mut io::stdout())
    }

    fn login(&mut self, account: &AccountId) -> Result<()> {
        self.reload_state()?;
        let account = self.app.account(account)?.clone();
        sign_in(self.app, &account, &mut io::stdout())
    }

    fn probe_job(&self, only: Option<&AccountId>) -> tui::ProbeJob {
        let configured = self.app.config.accounts.clone();
        let targets: Vec<AccountConfig> = configured
            .iter()
            .filter(|account| only.is_none_or(|id| &account.id == id))
            .cloned()
            .collect();
        let paths = self.app.paths.clone();
        Box::new(move |state, on_result| {
            let (ok_count, err_count) =
                probe_accounts(&targets, &configured, &paths, state, false, None, on_result)?;
            Ok(format!("Probe complete: {ok_count} ok, {err_count} failed"))
        })
    }

    fn profile_of(&self, account: &AccountConfig) -> String {
        from_home(self.app, &self.profile_dir(account))
    }

    fn cwd(&self) -> &Path {
        &self.cwd
    }

    fn sessions_job(
        &self,
        state: &RuntimeState,
        filter: &crate::ops::sessions::SessionFilter,
    ) -> tui::SessionsJob {
        let config = self.app.config.clone();
        let state = state.clone();
        let paths = self.app.paths.clone();
        let filter = filter.clone();
        Box::new(move || {
            crate::ops::sessions::list_sessions(
                &config,
                &state,
                &paths,
                &filter,
                &crate::run::session::Console,
            )
        })
    }

    fn account_telemetry(
        &self,
        account: Option<&AccountId>,
    ) -> Vec<toly_core::AccountTelemetrySummary> {
        crate::ops::telemetry::collect_telemetry(
            self.app,
            account,
            crate::ops::telemetry::default_max_sessions(),
        )
    }

    fn telemetry_job(&self) -> tui::TelemetryJob {
        let config = self.app.config.clone();
        let paths = self.app.paths.clone();
        Box::new(move || {
            crate::ops::telemetry::collect_telemetry_for(
                &config,
                &paths,
                None,
                crate::ops::telemetry::default_max_sessions(),
            )
        })
    }

    fn telemetry_store(&self) -> toly_store::TelemetryStore {
        toly_store::TelemetryStore::load(&self.app.paths.telemetry_file).unwrap_or_default()
    }
}

impl DashHost<'_> {
    fn profile_dir(&self, account: &AccountConfig) -> PathBuf {
        AdapterRegistry
            .adapter_for(account.provider)
            .build_environment(account, &self.app.paths.profiles_dir)
            .profile_dir
    }

    fn reload_state(&mut self) -> Result<()> {
        let file = &self.app.paths.state_file;
        self.app.state = RuntimeState::load(file)
            .with_context(|| format!("failed to load {}", file.display()))?;
        Ok(())
    }
}

/// Names the directory, its branch and the policy routing would use there.
pub(in crate::commands::dash) fn project_line(
    app: &App,
    cwd: &Path,
    project: Option<&ProjectConfig>,
) -> String {
    let mut parts = vec![from_home(app, cwd)];
    parts.extend(branch_of(cwd));
    parts.push(match project {
        Some(_) => format!("policy {}", default_policy(app, project)),
        None => format!("policy {}, no .toly.toml", app.config.default_policy),
    });
    parts.join(", ")
}

/// The policy a run in the project uses when it names none, and where it comes from.
pub(in crate::commands::dash) fn default_policy(
    app: &App,
    project: Option<&ProjectConfig>,
) -> String {
    project
        .and_then(|project| project.default_policy)
        .map_or_else(
            || format!("{} (global)", app.config.default_policy),
            |policy| format!("{policy} (project)"),
        )
}
