//! The command that opens the dashboard.

mod host;
mod location;
mod routing;

use crate::app::{App, Execute};
use crate::commands::dash::host::{DashHost, default_policy, project_line};
use crate::ops::sessions::SessionFilter;
use crate::release::notifier::UpdateNotifier;
use crate::run::builtin_chains;
use crate::tui;
use anyhow::Context;
use anyhow::Result;
use std::env;
use std::io::Write;
use toly_store::ProjectConfig;

/// Open the interactive terminal interface.
#[derive(Debug, clap::Args)]
pub struct Dash;

impl Execute for Dash {
    fn execute(self, app: &mut App, _out: &mut dyn Write) -> Result<()> {
        run_tui(app, None)
    }
}

/// Opens the TUI directly on the sessions browser with `filter` and trailing `extra_args`.
pub(crate) fn open_sessions(
    app: &mut App,
    filter: SessionFilter,
    extra_args: Vec<String>,
) -> Result<()> {
    run_tui(app, Some(tui::InitialSessions { filter, extra_args }))
}

fn run_tui(app: &mut App, initial_sessions: Option<tui::InitialSessions>) -> Result<()> {
    crate::ops::autocompact::maybe_run_scheduled_calibration(app);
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
    let mut host = DashHost {
        app,
        project,
        cwd,
        calibration_cache: None,
    };

    tui::run_with_sessions(
        &mut host,
        &surroundings,
        &mut runtime_state,
        options,
        initial_sessions,
    )
}
