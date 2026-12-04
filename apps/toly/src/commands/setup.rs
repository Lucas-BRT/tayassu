use crate::app::{App, Execute};
use crate::integrations::artifacts::{
    ManagedArtifact, ShellActivation, ShellCompletion, SystemdTimer,
};
use crate::integrations::systemd::DEFAULT_PROBE_INTERVAL;
use crate::minutes::Minutes;
use crate::ops::setup::{TimerState, install_artifact};
use anyhow::Result;
use clap::{Args, Subcommand};
use std::io::Write;

/// Configure background probing; shell wrappers require an explicit subcommand.
#[derive(Debug, Args)]
pub struct Setup {
    #[command(subcommand)]
    action: Option<SetupAction>,
    /// Background probe interval in minutes.
    #[arg(long, default_value_t = DEFAULT_PROBE_INTERVAL)]
    interval_minutes: Minutes,
    /// Skip installing the systemd probe timer.
    #[arg(long)]
    no_systemd: bool,
}

#[derive(Debug, Subcommand)]
enum SetupAction {
    /// Install shell wrappers and completion into shell startup files.
    Shell,
    /// Install shell completion without enabling provider wrappers.
    Completion,
}

impl Execute for Setup {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let shell = matches!(self.action, Some(SetupAction::Shell));
        let completion = matches!(self.action, Some(SetupAction::Completion));
        let mut steps: Vec<Box<dyn ManagedArtifact>> = Vec::new();
        if shell {
            steps.push(Box::new(ShellActivation));
        } else if completion {
            steps.push(Box::new(ShellCompletion));
        } else if !self.no_systemd {
            steps.push(Box::new(SystemdTimer {
                interval: self.interval_minutes,
            }));
        }
        for step in steps {
            for line in install_artifact(app, step.as_ref())? {
                writeln!(out, "{line}")?;
            }
        }
        if !shell && !completion && !self.no_systemd {
            writeln!(out, "{}", TimerState::query_systemctl().cli_status_line())?;
        }
        if shell {
            writeln!(
                out,
                "shell: to activate in this session, run `eval \"$(toly activate bash)\"` for bash (use `zsh` for zsh; fish: `toly activate fish | source`)"
            )?;
        } else if completion {
            writeln!(out, "completion: restart your shell to load completion")?;
        } else {
            writeln!(
                out,
                "shell: run `toly setup shell` to enable provider wrappers and completion"
            )?;
        }
        Ok(())
    }
}
