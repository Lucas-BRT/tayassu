mod app;
mod artifacts;
mod claude_usage;
mod cli;
#[cfg(target_os = "linux")]
mod codex_daemon;
mod commands;
mod decision;
mod doctor;
mod opencode_usage;
mod probing;
mod quota_rpc;
mod release;
mod render;
mod routing;
mod session;
mod shell;
mod spawn;
mod systemd;
mod tui;
mod update_notifier;

use anyhow::Result;
use app::{App, Execute};
use artifacts::SystemdTimer;
use chrono::Utc;
use clap::{CommandFactory, Parser};
use clap_complete::CompleteEnv;
use cli::Cli;
use commands::Command;
use session::{RECEIVED_INT, install_ctrlc_handler, prune_all_sessions};
use shell::COMPLETION_ENV;
use spawn::SIGINT_EXIT_CODE;
use std::env;
use std::io::{self, IsTerminal};
use std::process;
use std::sync::atomic::Ordering;
use systemd::{Systemctl, SystemdUnits};
use tayassu_store::RuntimeState;
use tracing_subscriber::EnvFilter;
use update_notifier::UpdateNotifier;

/// Default tracing filter when `RUST_LOG` is unset.
const DEFAULT_LOG_FILTER: &str = "warn";

fn main() -> Result<()> {
    init_tracing();
    install_ctrlc_handler();
    CompleteEnv::with_factory(Cli::command)
        .var(COMPLETION_ENV)
        .complete();
    let cli = Cli::parse();
    let mut app = App::load()?;
    let mut stdout = io::stdout();

    let skip_update_check = UpdateNotifier::should_skip(cli.command.as_ref(), &app.config);
    if !skip_update_check {
        UpdateNotifier::maybe_spawn_background(&app.paths.state_file, Utc::now());
    }

    repair_probe_units(cli.command.as_ref(), &app);

    let result = cli
        .command
        .unwrap_or_default()
        .execute(&mut app, &mut stdout);
    if RECEIVED_INT.load(Ordering::SeqCst) {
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

/// Repairs units broken by an `update` that an older binary executed.
///
/// That update never runs the new binary, and the dead timer cannot run it either, so the
/// next command does. Failures only warn: they must not block the command.
fn repair_probe_units(command: Option<&Command>, app: &App) {
    // Shell-hook, background, `update` (which repairs itself) and `uninstall` paths.
    if matches!(
        command,
        Some(
            Command::Activate(_)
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
                tracing::warn!("systemd: {line}");
            }
        }
        Err(error) => tracing::warn!("could not repair the probe units: {error:#}"),
    }
}

fn init_tracing() {
    let filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();
}
