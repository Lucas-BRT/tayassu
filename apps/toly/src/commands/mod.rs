pub(crate) mod account_ops;
mod activate;
pub(crate) mod add;
mod auto;
mod config;
mod cooldown;
mod dash;
mod doctor;
pub(crate) mod import;
pub(crate) mod login;
mod ls;
mod migrate;
mod probe;
mod providers;
mod resume;
mod rm;
mod run;
mod setup;
mod task;
mod telemetry;
pub(crate) mod uninstall;
pub(crate) mod update;
pub(crate) mod use_;

use crate::app::{App, Execute};
use anyhow::Result;
use clap::Subcommand;
use std::io::Write;

/// Top-level CLI subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// List accounts with remaining quota and cooldowns (default).
    Ls(ls::Ls),
    /// Show local token, cache, and context telemetry.
    Telemetry(telemetry::Telemetry),
    /// Automatic routing and background probing.
    Auto(auto::Auto),
    /// Open an interactive live dashboard.
    #[command(visible_alias = "dashboard")]
    Dash(dash::Dash),
    /// Register an account and log in.
    Add(add::Add),
    /// Edit an account's label or selection priority.
    Edit(account_ops::Edit),
    /// Include an account in automatic routing.
    Enable(account_ops::Enable),
    /// Pause automatic routing to an account while keeping its profile.
    Disable(account_ops::Disable),
    /// Remove an account.
    Rm(rm::Rm),
    /// Authenticate an existing account.
    Login(login::Login),
    /// Discover installed CLIs and import their credentials.
    Import(import::Import),
    /// Pin routing for this project, or the global policy with `--global`.
    Use(use_::Use),
    /// Route to the best account and run its CLI.
    #[command(visible_aliases = ["r", "x"])]
    Run(run::Run),
    /// Manage staged agent tasks (`start`, `status`, `cancel`, `resume`, `rm`).
    Task(task::Task),
    /// List or resume saved and active sessions across all providers.
    Resume(resume::Resume),
    /// Show which account would be used right now.
    Where(run::Where),
    /// Refresh quota windows by probing each provider CLI.
    Probe(probe::Probe),
    /// Validate binaries, profiles and credential permissions.
    Doctor(doctor::Doctor),
    /// Print shell code for wrappers and completion (`eval "$(toly activate bash)"`).
    Activate(activate::Activate),
    /// Configure background probing or opt in to shell wrappers.
    Setup(setup::Setup),
    /// Read or write global settings.
    Config(config::Config),
    /// Update toly itself.
    Update(update::Update),
    /// Manage installed provider CLIs.
    Providers(providers::Providers),
    /// Remove toly hooks, timer, and binary.
    Uninstall(uninstall::Uninstall),
    /// Bring over the data of tayassu, the former name of toly.
    Migrate(migrate::Migrate),
    /// Manage cooldowns by hand.
    #[command(hide = true)]
    Cooldown(cooldown::Cooldown),
    /// Internal status line of the Claude Code sessions toly launches.
    #[command(name = crate::integrations::statusline::COMMAND_NAME, hide = true)]
    Statusline(crate::integrations::statusline::Statusline),
    /// Internal MCP status line server for the Codex CLI sessions toly launches.
    #[command(name = crate::integrations::statusline::CODEX_COMMAND_NAME, hide = true)]
    StatuslineCodex(crate::integrations::statusline::CodexStatusline),
    /// Internal JSON status line payload for the `OpenCode` TUI plugin.
    #[command(name = crate::integrations::statusline::JSON_COMMAND_NAME, hide = true)]
    StatuslineJson(crate::integrations::statusline::StatuslineJson),
    /// Internal background release check spawned by the update notifier.
    #[command(name = "__check-update", hide = true)]
    CheckUpdate,
    /// Internal shell-wrapper account check.
    #[command(name = "__has-account", hide = true)]
    HasAccount { provider: toly_core::ProviderKind },
}

impl Command {
    /// What `toly` without a command does: the dashboard for someone at a terminal, and
    /// the account list for pipes and scripts.
    pub(crate) fn bare(interactive: bool) -> Self {
        if interactive {
            Self::Dash(dash::Dash)
        } else {
            Self::Ls(ls::Ls::default())
        }
    }
}

impl Execute for Command {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        match self {
            Self::Ls(c) => c.execute(app, out),
            Self::Telemetry(c) => c.execute(app, out),
            Self::Auto(c) => c.execute(app, out),
            Self::Dash(c) => c.execute(app, out),
            Self::Add(c) => c.execute(app, out),
            Self::Edit(c) => c.execute(app, out),
            Self::Enable(c) => c.execute(app, out),
            Self::Disable(c) => c.execute(app, out),
            Self::Rm(c) => c.execute(app, out),
            Self::Login(c) => c.execute(app, out),
            Self::Import(c) => c.execute(app, out),
            Self::Use(c) => c.execute(app, out),
            Self::Run(c) => c.execute(app, out),
            Self::Task(c) => c.execute(app, out),
            Self::Resume(c) => c.execute(app, out),
            Self::Where(c) => c.execute(app, out),
            Self::Probe(c) => c.execute(app, out),
            Self::Doctor(c) => c.execute(app, out),
            Self::Activate(c) => c.execute(app, out),
            Self::Setup(c) => c.execute(app, out),
            Self::Config(c) => c.execute(app, out),
            Self::Update(c) => c.execute(app, out),
            Self::Providers(c) => c.execute(app, out),
            Self::Uninstall(c) => c.execute(app, out),
            Self::Migrate(c) => c.execute(app, out),
            Self::Cooldown(c) => c.execute(app, out),
            Self::Statusline(c) => c.run(out).map(drop),
            Self::StatuslineCodex(c) => c.run(),
            Self::StatuslineJson(c) => c.run(out),
            Self::CheckUpdate => crate::release::notifier::UpdateNotifier::refresh_cache_for(
                &crate::release::registry::GitHubReleases::new(),
                &app.paths.state_file,
                app.config.update_channel,
                chrono::Utc::now(),
            ),
            Self::HasAccount { provider } => {
                writeln!(
                    out,
                    "{}",
                    app.config
                        .accounts
                        .iter()
                        .any(|account| account.provider == provider)
                )?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_toly_opens_the_dashboard_only_for_someone_at_a_terminal() {
        assert!(matches!(Command::bare(true), Command::Dash(_)));
        assert!(matches!(Command::bare(false), Command::Ls(_)));
    }
}
