use crate::app::{App, Execute};
use crate::commands::{update, use_};
use crate::doctor::{CheckItem, DoctorReport};
use crate::folder_size;
use crate::ops::account::{self, NewAccount};
use crate::ops::import::{self, ImportCandidate, Imported};
use crate::ops::login::sign_in;
use crate::ops::release::{self};
use crate::ops::uninstall::{self, UninstallPlan};
use crate::probing::probe_accounts;
use crate::release::notifier::UpdateNotifier;
use crate::release::registry::GitHubReleases;
use crate::run::agents::AgentRoute;
use crate::run::builtin_chains::{self, BuiltinChain};
use crate::run::decision::RunPlan;
use crate::run::observer::RunObserver;
use crate::run::routing::RunRequest;
use crate::run::spawn::AgentExit;
use crate::tui::{self, RoutingChange};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use toly_core::{
    AccountConfig, AccountId, AccountLabel, AccountRouter, ChainName, FallbackTarget, ModelBucket,
    Priority, ProviderKind, StatusLookup,
};
use toly_providers::AdapterRegistry;
use toly_store::{AppConfig, PROJECT_CONFIG_FILE_NAME, ProjectConfig, RuntimeState, SetupProgress};

/// Entry of a repository root: a directory, or a file pointing at one in a worktree.
const GIT_ENTRY: &str = ".git";
/// File naming what is checked out.
const GIT_HEAD: &str = "HEAD";
/// Start of a `HEAD` that is on a branch.
const BRANCH_REF: &str = "ref: refs/heads/";
/// Start of a worktree's `.git` file.
const GIT_DIR_POINTER: &str = "gitdir: ";

/// The branch checked out in the repository holding `dir`, read without running git.
fn branch_of(dir: &Path) -> Option<String> {
    let root = dir.ancestors().find(|dir| dir.join(GIT_ENTRY).exists())?;
    let entry = root.join(GIT_ENTRY);
    let git_dir = if entry.is_dir() {
        entry
    } else {
        let pointer = fs::read_to_string(entry).ok()?;
        root.join(pointer.trim().strip_prefix(GIT_DIR_POINTER)?)
    };
    let head = fs::read_to_string(git_dir.join(GIT_HEAD)).ok()?;
    head.trim().strip_prefix(BRANCH_REF).map(str::to_owned)
}

/// `path` written from the home directory.
fn from_home(app: &App, path: &Path) -> String {
    path.strip_prefix(&app.paths.home_dir).map_or_else(
        |_| path.display().to_string(),
        |below| Path::new("~").join(below).display().to_string(),
    )
}

/// `text` with the paths below `home` written from `~`, so that more of a line shows.
fn shorten_home(text: &str, home: &Path) -> String {
    let below = format!("{}{}", home.display(), std::path::MAIN_SEPARATOR);
    text.replace(&below, "~/")
}

/// The program behind the interface.
struct DashHost<'a> {
    app: &'a mut App,
    project: Option<ProjectConfig>,
    cwd: PathBuf,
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
        account::edit(self.app, account, label, priority, &mut io::sink())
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
        Box::new(|| release::check_latest(&GitHubReleases::new()))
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

    fn uninstall_plan(&self) -> Result<UninstallPlan> {
        let mut plan = uninstall::plan(self.app)?;
        for item in plan.removes.iter_mut().chain(&mut plan.purge_also) {
            *item = shorten_home(item, &self.app.paths.home_dir);
        }
        Ok(plan)
    }

    fn doctor(&mut self) -> Result<Vec<CheckItem>> {
        self.app.config =
            AppConfig::load(&self.app.paths.config_file).context("failed to load config.toml")?;
        let mut findings =
            DoctorReport::run(&self.app.config.accounts, &self.app.paths).into_items();
        for finding in &mut findings {
            finding.message = shorten_home(&finding.message, &self.app.paths.home_dir);
        }
        Ok(findings)
    }

    fn preferences(&mut self) -> Result<tui::Preferences> {
        self.app.config =
            AppConfig::load(&self.app.paths.config_file).context("failed to load config.toml")?;
        Ok(tui::Preferences::of(&self.app.config))
    }

    fn set_preference(&mut self, change: tui::PreferenceChange) -> Result<tui::UiOptions> {
        self.app.update_config(|config| change.apply(config))?;
        Ok(tui::UiOptions::resolve(&self.app.config, |name| {
            env::var_os(name)
        }))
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
fn project_line(app: &App, cwd: &Path, project: Option<&ProjectConfig>) -> String {
    let mut parts = vec![from_home(app, cwd)];
    parts.extend(branch_of(cwd));
    parts.push(match project {
        Some(_) => format!("policy {}", default_policy(app, project)),
        None => format!("policy {}, no .toly.toml", app.config.default_policy),
    });
    parts.join(", ")
}

/// The policy a run in the project uses when it names none, and where it comes from.
fn default_policy(app: &App, project: Option<&ProjectConfig>) -> String {
    project
        .and_then(|project| project.default_policy)
        .map_or_else(
            || format!("{} (global)", app.config.default_policy),
            |policy| format!("{policy} (project)"),
        )
}

/// `view` filled in with what the project, the configuration and the readings say.
fn routing_view(
    app: &App,
    project: Option<&ProjectConfig>,
    state: &RuntimeState,
    mut view: tui::RoutingView,
) -> tui::RoutingView {
    view.project_policy = project.and_then(|project| project.default_policy);
    view.project_chain = project.and_then(|project| project.fallback_chain.clone());
    let accounts = &app.config.accounts;
    let mut providers: Vec<_> = accounts.iter().map(|account| account.provider).collect();
    providers.sort_unstable();
    providers.dedup();
    view.preferences = providers
        .into_iter()
        .map(|provider| tui::Preference {
            provider,
            current: project
                .and_then(|project| project.preferred_account_for(provider))
                .cloned(),
            choices: accounts
                .iter()
                .filter(|account| account.provider == provider)
                .map(|account| account.id.clone())
                .collect(),
        })
        .collect();
    let router = AccountRouter::new(view.project_policy.unwrap_or(app.config.default_policy));
    view.chains = builtin_chains::chain_names(&app.config)
        .into_iter()
        .map(|name| {
            let built_in = BuiltinChain::named(&app.config, name.as_str());
            let targets = built_in.map_or_else(
                || {
                    app.config
                        .fallback_chains
                        .get(&name)
                        .cloned()
                        .unwrap_or_default()
                },
                |chain| chain.targets(accounts, &state.statuses, router, Utc::now()),
            );
            tui::ChainSummary {
                targets: targets.iter().map(target_label).collect(),
                built_in: built_in.is_some(),
                name,
            }
        })
        .collect();
    view.known_targets = known_targets(accounts, state)
        .iter()
        .map(target_label)
        .collect();
    view
}

/// The targets a chain can usefully name: the default limit of each provider with an
/// account, and every other limit or model a reading of those accounts showed. The
/// default one of a provider comes first.
fn known_targets(accounts: &[AccountConfig], state: &RuntimeState) -> Vec<FallbackTarget> {
    let default = ModelBucket::default_bucket();
    let mut known = BTreeSet::new();
    for account in accounts {
        let readings = state.statuses.status_for(&account.id);
        let buckets = readings.into_iter().flat_map(|status| {
            status
                .windows
                .iter()
                .map(|window| &window.bucket)
                .chain(status.model_buckets.keys())
        });
        for bucket in std::iter::once(&default).chain(buckets) {
            known.insert((account.provider, *bucket != default, bucket.clone()));
        }
    }
    known
        .into_iter()
        .map(|(provider, _, bucket)| FallbackTarget::new(provider, bucket))
        .collect()
}

/// Writes a chain of the user to the configuration as it is now.
fn save_chain(app: &mut App, name: ChainName, targets: &[String], new: bool) -> Result<()> {
    let targets = targets
        .iter()
        .map(|target| target.parse())
        .collect::<Result<Vec<FallbackTarget>, _>>()?;
    if targets.is_empty() {
        bail!("a chain needs a target");
    }
    app.with_current_config(|locked| {
        if new {
            ChainName::for_new_chain(name.as_str())?;
            if builtin_chains::chain_names(&locked.config).contains(&name) {
                bail!("a chain called '{name}' already exists");
            }
        } else if !locked.config.fallback_chains.contains_key(&name) {
            bail!("the chain '{name}' is no longer configured");
        }
        locked.config.fallback_chains.insert(name, targets);
        locked.save_config()
    })
}

fn delete_chain(app: &mut App, name: &ChainName) -> Result<()> {
    app.with_current_config(|locked| {
        if locked.config.fallback_chains.remove(name).is_none() {
            bail!("the chain '{name}' is no longer configured");
        }
        locked.save_config()
    })
}

/// A target as short as it can be written: the default bucket goes without saying.
fn target_label(target: &FallbackTarget) -> String {
    if target.bucket == ModelBucket::default_bucket() {
        target.provider.to_string()
    } else {
        target.to_string()
    }
}

/// Makes one change of the routing screen to a project file.
fn apply_to_project(app: &App, project: &mut ProjectConfig, change: RoutingChange) -> Result<()> {
    match change {
        RoutingChange::ProjectPolicy(policy) => project.default_policy = policy,
        RoutingChange::ProjectChain(chain) => {
            if let Some(name) = &chain {
                use_::ensure_known_chain(&app.config, name)?;
            }
            project.fallback_chain = chain;
        }
        RoutingChange::Preferred(provider, Some(id)) => {
            app.account(&id)?.ensure_provider(Some(provider))?;
            project
                .preferred_accounts
                .insert(provider.as_str().to_owned(), id);
        }
        RoutingChange::Preferred(provider, None) => {
            project.preferred_accounts.remove(provider.as_str());
        }
        RoutingChange::GlobalPolicy(_)
        | RoutingChange::SaveChain { .. }
        | RoutingChange::DeleteChain(_) => bail!("not a project setting"),
    }
    Ok(())
}

/// Open the interactive terminal interface.
#[derive(Debug, clap::Args)]
pub struct Dash;

impl Execute for Dash {
    fn execute(self, app: &mut App, _out: &mut dyn Write) -> Result<()> {
        let paths = app.paths.clone();
        let cwd = env::current_dir().context("failed to resolve current directory")?;
        let project = ProjectConfig::discover(&cwd)
            .context("failed to load .toly.toml")?
            .map(|(_, config)| config);

        let options = tui::UiOptions::resolve(&app.config, |name| env::var_os(name));
        let mut runtime_state = app.state.clone();
        let surroundings = tui::Surroundings {
            state_file: &paths.state_file,
            project: project_line(app, &cwd, project.as_ref()),
            default_policy: default_policy(app, project.as_ref()),
            chains: builtin_chains::chain_names(&app.config),
            update: app
                .config
                .update_check
                .then(|| UpdateNotifier::cached_newer_version(&paths.state_file))
                .flatten()
                .map(|version| version.to_string()),
        };
        let mut host = DashHost { app, project, cwd };

        tui::run(&mut host, &surroundings, &mut runtime_state, options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_below_the_home_are_shortened() {
        let home = Path::new("/home/me");

        let shown = shorten_home("move /home/me/a to /home/me/b, not /home/meal/c", home);

        assert_eq!(shown, "move ~/a to ~/b, not /home/meal/c");
    }
}
