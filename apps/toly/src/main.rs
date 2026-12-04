mod app;
mod cli;
mod commands;
mod doctor;
mod folder_size;
mod integrations;
#[cfg(test)]
mod layers;
mod legacy;
mod minutes;
mod notice;
mod ops;
mod probing;
mod release;
mod render;
mod run;
mod task;
mod tui;

use anyhow::{Context, Result, bail};
use app::{App, Execute};
use chrono::Utc;
use clap::{CommandFactory, Parser};
use clap_complete::CompleteEnv;
use cli::Cli;
use commands::Command;
use integrations::artifacts::SystemdTimer;
use integrations::shell::COMPLETION_ENV;
use integrations::systemd::{Systemctl, SystemdUnits};
use legacy::data::LegacyData;
use release::notifier::UpdateNotifier;
use run::session::{INTERRUPTS, install_ctrlc_handler, prune_all_sessions};
use run::spawn::SIGINT_EXIT_CODE;
use std::env;
use std::io::{self, IsTerminal};
use std::process;
use toly_store::{RuntimeState, XdgPaths};
use tracing_subscriber::EnvFilter;

/// Variable that names the kind of terminal.
const TERM_VAR: &str = "TERM";
/// The kind of terminal that cannot move the cursor.
const DUMB_TERMINAL: &str = "dumb";
/// Tracing filter when `RUST_LOG` is unset: the log is only shown when asked for.
const DEFAULT_LOG_FILTER: &str = "off";

fn main() -> Result<()> {
    init_tracing();
    install_ctrlc_handler();
    CompleteEnv::with_factory(Cli::command)
        .var(COMPLETION_ENV)
        .complete();
    let cli = Cli::parse();
    // Claude Code runs it after every response, so it skips everything else.
    if let Some(Command::Statusline(statusline)) = &cli.command {
        process::exit(statusline.run(&mut io::stdout())?);
    }
    // Codex runs it as an MCP server over stdio, so skip app loading and update checks.
    if let Some(Command::StatuslineCodex(statusline)) = &cli.command {
        return statusline.run();
    }
    // OpenCode's TUI plugin polls this JSON payload, so skip app loading and update checks.
    if let Some(Command::StatuslineJson(statusline)) = &cli.command {
        return statusline.run(&mut io::stdout());
    }
    // Before anything is loaded or written, so that no empty setup is created next to the
    // old one.
    require_migrated_data(cli.command.as_ref())?;
    // Run `doctor` without failing on corrupted `state.json` or `config.toml` so it can diagnose them.
    if let Some(Command::Doctor(doctor)) = cli.command {
        let paths = XdgPaths::from_env().context("failed to resolve XDG directories")?;
        return doctor.run_standalone(&paths, &mut io::stdout());
    }
    let mut app = App::load()?;
    let mut stdout = io::stdout();

    let skip_update_check = UpdateNotifier::should_skip(cli.command.as_ref(), &app.config);
    if !skip_update_check {
        UpdateNotifier::maybe_spawn_background(&app.paths.state_file, Utc::now());
    }

    repair_probe_units(cli.command.as_ref(), &app);

    let result = cli
        .command
        .unwrap_or_else(|| Command::bare(at_a_terminal()))
        .execute(&mut app, &mut stdout);
    if INTERRUPTS.pending() {
        let _ = RuntimeState::update_locked(&app.paths.state_file, prune_all_sessions);
        process::exit(SIGINT_EXIT_CODE);
    }
    if !skip_update_check && result.is_ok() {
        let mut stderr = io::stderr().lock();
        let is_tty = stderr.is_terminal();
        UpdateNotifier::maybe_notify(&app.paths.state_file, Utc::now(), is_tty, &mut stderr);
    }
    result
}

/// Whether someone can use an interface here: input and output are a terminal that can
/// move the cursor.
fn at_a_terminal() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && env::var_os(TERM_VAR).is_none_or(|term| term != DUMB_TERMINAL)
}

/// Stops every command but `migrate` while data of the former name is still in place.
fn require_migrated_data(command: Option<&Command>) -> Result<()> {
    if matches!(command, Some(Command::Migrate(_))) {
        return Ok(());
    }
    let paths = XdgPaths::from_env().context("failed to resolve XDG directories")?;
    if let Some(step) = LegacyData::of(&paths).pending().first() {
        bail!(
            "found data from tayassu, the former name of toly, in {}; run `toly migrate` (add --dry-run to preview)",
            step.from.display()
        );
    }
    Ok(())
}

/// Repairs units broken by an `update` that an older binary executed.
///
/// That update never runs the new binary, and the dead timer cannot run it either, so the
/// next command does. Failures only warn: they must not block the command.
fn repair_probe_units(command: Option<&Command>, app: &App) {
    // Shell-hook, background, `update` (which repairs itself) and `uninstall` paths.
    if matches!(
        command,
        Some(
            Command::Migrate(_)
                | Command::Activate(_)
                | Command::HasAccount { .. }
                | Command::CheckUpdate
                | Command::Update(_)
                | Command::Uninstall(_)
        )
    ) {
        return;
    }
    let repair = || -> Result<Vec<String>> {
        SystemdUnits::repair_replaced_binary_in(
            &SystemdTimer::systemd_dir(app)?,
            &env::current_exe()?,
            &Systemctl::default(),
        )
    };
    match repair() {
        Ok(report) => {
            for line in report {
                notice::tell(format_args!("systemd: {line}"));
            }
        }
        Err(error) => notice::tell(format_args!("could not repair the probe units: {error:#}")),
    }
}

fn init_tracing() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(notice::log_writer)
        .init();
}
