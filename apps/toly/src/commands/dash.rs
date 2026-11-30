use crate::app::{App, Execute};
use crate::commands::login::Login;
use crate::probing::probe_accounts;
use crate::tui::{self, Departure};
use crate::update_notifier::UpdateNotifier;
use anyhow::{Context, Result};
use std::env;
use std::fs;
use std::io::Write;
use std::path::Path;
use toly_store::{ProjectConfig, RuntimeState};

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

/// Names the directory, its branch and the policy routing would use there.
fn project_line(app: &App, cwd: &Path, project: Option<&ProjectConfig>) -> String {
    let place = cwd.strip_prefix(&app.paths.home_dir).map_or_else(
        |_| cwd.display().to_string(),
        |below| Path::new("~").join(below).display().to_string(),
    );
    let mut parts = vec![place];
    parts.extend(branch_of(cwd));
    parts.push(match project {
        Some(project) => project.default_policy.map_or_else(
            || format!("policy {} (global)", app.config.default_policy),
            |policy| format!("policy {policy} (project)"),
        ),
        None => format!("policy {}, no .toly.toml", app.config.default_policy),
    });
    parts.join(", ")
}

/// Open the interactive terminal interface.
#[derive(Debug, clap::Args)]
pub struct Dash;

impl Execute for Dash {
    fn execute(self, app: &mut App, mut out: &mut dyn Write) -> Result<()> {
        let paths = app.paths.clone();
        let accounts = app.config.accounts.clone();
        let probe_accounts_list = accounts.clone();
        let probe_paths = paths.clone();
        let cwd = env::current_dir().context("failed to resolve current directory")?;
        let project = ProjectConfig::discover(&cwd)
            .context("failed to load .toly.toml")?
            .map(|(_, config)| config);

        let options = tui::UiOptions::resolve(&app.config, |name| env::var_os(name));
        let mut runtime_state = app.state.clone();
        let host: &App = app;
        let routes = |state: &RuntimeState| host.agent_routes(state, project.as_ref(), &cwd);
        let surroundings = tui::Surroundings {
            accounts: &accounts,
            state_file: &paths.state_file,
            project: project_line(host, &cwd, project.as_ref()),
            update: host
                .config
                .update_check
                .then(|| UpdateNotifier::cached_newer_version(&paths.state_file))
                .flatten()
                .map(|version| version.to_string()),
            routes: &routes,
        };

        let departure = tui::run(
            &surroundings,
            &mut runtime_state,
            options,
            move |state, on_result| {
                let (ok_count, err_count) = probe_accounts(
                    &probe_accounts_list,
                    &probe_accounts_list,
                    &probe_paths,
                    state,
                    false,
                    None,
                    on_result,
                )?;
                Ok(format!("Probe complete: {ok_count} ok, {err_count} failed"))
            },
            |state, account_id| {
                let (updated, cleared) = RuntimeState::update_locked(&paths.state_file, |st| {
                    let status = st.status_for_mut(account_id);
                    let count = status.cooldowns.len();
                    status.cooldowns.clear();
                    count
                })
                .with_context(|| format!("failed to save {}", paths.state_file.display()))?;
                *state = updated;
                Ok(format!("Cleared {cleared} cooldown(s) for '{account_id}'"))
            },
        )?;

        // The interface may have probed since the state was first loaded.
        app.state = RuntimeState::load(&app.paths.state_file)
            .with_context(|| format!("failed to load {}", app.paths.state_file.display()))?;
        match departure {
            None => Ok(()),
            Some(Departure::Run(target)) => {
                app.run_agent(&target.request(false), &mut out)?
                    .exit_process_if_failed();
                Ok(())
            }
            Some(Departure::Login(id)) => {
                let account = app.account(&id)?.clone();
                Login::run(app, &account, out)
            }
        }
    }
}
