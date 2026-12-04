//! Shared setup operations for background probing (`systemd --user`) and shell integration.

use crate::app::App;
use crate::integrations::artifacts::{
    ManagedArtifact, ShellActivation, ShellCompletion, SystemdTimer,
};
use crate::integrations::systemd::{
    DEFAULT_PROBE_INTERVAL, SYSTEMD_TIMER_NAME, Systemctl, SystemdUnits,
};
use crate::minutes::Minutes;
use anyhow::Result;
use std::fs;
use std::process::Command;

/// Preset background probe intervals offered in the dashboard setup screen, in minutes.
pub(crate) const TIMER_INTERVAL_PRESETS: [Minutes; 5] = [
    Minutes::declared(5),
    Minutes::declared(10),
    DEFAULT_PROBE_INTERVAL,
    Minutes::declared(30),
    Minutes::declared(60),
];

/// Current state of the `systemd --user` background quota probe timer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TimerState {
    #[default]
    NotInstalled,
    Active,
    Inactive,
    Unknown,
}

impl TimerState {
    /// Short human-readable status label.
    #[must_use]
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::NotInstalled => "not installed",
            Self::Active => "active",
            Self::Inactive => "installed, inactive",
            Self::Unknown => "installed, status unknown",
        }
    }

    /// Queries `systemctl --user is-active` for the probe timer.
    #[must_use]
    pub(crate) fn query_systemctl() -> Self {
        match Command::new("systemctl")
            .args(["--user", "is-active", SYSTEMD_TIMER_NAME])
            .output()
        {
            Ok(output) if output.status.success() => Self::Active,
            Ok(output) if output.stdout.trim_ascii() == b"inactive" => Self::Inactive,
            _ => Self::Unknown,
        }
    }

    /// CLI status line describing the timer after `toly setup`.
    #[must_use]
    pub(crate) fn cli_status_line(self) -> String {
        match self {
            Self::Active => "systemd: timer is active".to_owned(),
            Self::Inactive => "systemd: timer is inactive".to_owned(),
            Self::NotInstalled | Self::Unknown => format!(
                "systemd: timer status could not be confirmed; check with `systemctl --user status {SYSTEMD_TIMER_NAME}`"
            ),
        }
    }
}

/// Snapshot of installed background probe and shell integration artifacts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SetupStatus {
    pub(crate) systemd_installed: bool,
    pub(crate) systemd_interval: Option<Minutes>,
    pub(crate) timer_state: TimerState,
    pub(crate) shell_installed: Vec<String>,
    pub(crate) completion_installed: Vec<String>,
}

impl SetupStatus {
    /// Inspects current `systemd --user` timer and shell integration files without changing anything.
    ///
    /// # Errors
    ///
    /// Returns an error if the XDG config directory or shell integration files cannot be inspected.
    pub(crate) fn inspect(app: &App) -> Result<Self> {
        let dir = SystemdTimer::systemd_dir(app)?;
        let installed_units = SystemdUnits::installed_in(&dir);
        let systemd_installed = !installed_units.is_empty();
        let systemd_interval = fs::read_to_string(dir.join(SYSTEMD_TIMER_NAME))
            .ok()
            .and_then(|body| SystemdUnits::timer_interval(&body));
        let timer_state = if systemd_installed {
            TimerState::query_systemctl()
        } else {
            TimerState::NotInstalled
        };
        let shell_installed = ShellActivation.planned_removals(app)?;
        let completion_installed = ShellCompletion.planned_removals(app)?;
        Ok(Self {
            systemd_installed,
            systemd_interval,
            timer_state,
            shell_installed,
            completion_installed,
        })
    }

    /// Concise summary of the background probe timer state.
    #[must_use]
    pub(crate) fn timer_summary(&self) -> String {
        match (self.timer_state, self.systemd_interval) {
            (TimerState::NotInstalled, _) => "not installed".to_owned(),
            (state, Some(interval)) => format!("{} (every {interval} min)", state.label()),
            (state, None) => state.label().to_owned(),
        }
    }

    /// Concise summary of shell wrapper installation.
    #[must_use]
    pub(crate) fn shell_summary(&self) -> String {
        if self.shell_installed.is_empty() {
            "not configured".to_owned()
        } else {
            format!("configured ({})", self.shell_installed.len())
        }
    }

    /// Concise summary of shell completion installation.
    #[must_use]
    pub(crate) fn completion_summary(&self) -> String {
        if self.completion_installed.is_empty() {
            "not configured".to_owned()
        } else {
            format!("configured ({})", self.completion_installed.len())
        }
    }
}

/// Interactive setup action requested by the CLI or dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetupOperation {
    /// Install or update the `systemd --user` background probe timer units.
    InstallTimer(Minutes),
    /// Reload systemd user units and enable + start the background probe timer.
    EnableTimer,
    /// Install shell wrappers and shell completion into shell rc files.
    InstallShell,
    /// Install shell completion without enabling provider wrappers.
    InstallCompletion,
}

/// Outcome of running a [`SetupOperation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SetupOutcome {
    pub(crate) lines: Vec<String>,
    pub(crate) summary: String,
}

/// Installs one [`ManagedArtifact`] and formats CLI-compatible status lines.
///
/// # Errors
///
/// Returns an error if installing or inspecting the artifact fails.
pub(crate) fn install_artifact(app: &App, step: &dyn ManagedArtifact) -> Result<Vec<String>> {
    let changes = step.install(app)?;
    if changes.is_empty() {
        let message = if step.planned_removals(app)?.is_empty() {
            format!("{}: no supported shell configuration found", step.label())
        } else {
            format!("{}: already configured", step.label())
        };
        return Ok(vec![message]);
    }
    Ok(changes
        .into_iter()
        .map(|line| format!("{}: {line}", step.label()))
        .collect())
}

/// Runs a [`SetupOperation`] and returns both detailed lines and a concise user notice.
///
/// # Errors
///
/// Returns an error if writing units or shell configuration fails.
pub(crate) fn apply_setup(app: &App, operation: SetupOperation) -> Result<SetupOutcome> {
    match operation {
        SetupOperation::InstallTimer(interval) => {
            let step = SystemdTimer { interval };
            let lines = install_artifact(app, &step)?;
            let state = TimerState::query_systemctl();
            let summary = match state {
                TimerState::Active => {
                    format!("Background timer set to every {interval} min (active).")
                }
                TimerState::Inactive => format!(
                    "Background timer written (every {interval} min), currently inactive. Choose Enable timer to start it."
                ),
                TimerState::NotInstalled | TimerState::Unknown => format!(
                    "Background timer written (every {interval} min). {}",
                    Systemctl::enable_instructions()
                ),
            };
            Ok(SetupOutcome { lines, summary })
        }
        SetupOperation::EnableTimer => {
            let systemctl = Systemctl::default();
            let reloaded = systemctl.user(&["daemon-reload"]);
            let enabled = reloaded && systemctl.enable_probe_timer();
            let (line, summary) = if enabled {
                let text = format!("systemd: enabled and started {SYSTEMD_TIMER_NAME}");
                (
                    text,
                    "Background probe timer enabled and started.".to_owned(),
                )
            } else {
                let instructions = Systemctl::enable_instructions();
                (
                    format!("systemd: could not enable timer; {instructions}"),
                    format!("Could not reach systemd --user; {instructions}"),
                )
            };
            Ok(SetupOutcome {
                lines: vec![line],
                summary,
            })
        }
        SetupOperation::InstallShell => {
            let lines = install_artifact(app, &ShellActivation)?;
            let summary = if ShellActivation.planned_removals(app)?.is_empty() {
                "No supported shell rc file found for bash, zsh, or fish.".to_owned()
            } else {
                "Shell wrappers and completion configured. Open a new shell or run `eval \"$(toly activate bash)\"`."
                    .to_owned()
            };
            Ok(SetupOutcome { lines, summary })
        }
        SetupOperation::InstallCompletion => {
            let lines = install_artifact(app, &ShellCompletion)?;
            let summary = if ShellCompletion.planned_removals(app)?.is_empty() {
                "No supported shell rc file found for completion.".to_owned()
            } else {
                "Shell completion configured. Restart your shell to load completion.".to_owned()
            };
            Ok(SetupOutcome { lines, summary })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_store::{AppConfig, RuntimeState, XdgPaths};

    #[test]
    fn setup_status_reports_not_installed_in_clean_temp_home() {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = App {
            paths: XdgPaths::under(dir.path()),
            config: AppConfig::default(),
            state: RuntimeState::default(),
        };

        let status = SetupStatus::inspect(&app).expect("inspect");
        assert!(!status.systemd_installed);
        assert_eq!(status.systemd_interval, None);
        assert_eq!(status.timer_state, TimerState::NotInstalled);
        assert_eq!(status.timer_summary(), "not installed");
        assert_eq!(status.shell_summary(), "not configured");
        assert_eq!(status.completion_summary(), "not configured");
    }

    #[test]
    fn install_timer_writes_units_with_chosen_interval_and_status_reads_it_back() {
        let dir = tempfile::tempdir().expect("tempdir");
        let app = App {
            paths: XdgPaths::under(dir.path()),
            config: AppConfig::default(),
            state: RuntimeState::default(),
        };
        let interval = Minutes::declared(30);

        let outcome = apply_setup(&app, SetupOperation::InstallTimer(interval)).expect("install");
        assert!(
            outcome.summary.contains("30 min"),
            "unexpected summary: {}",
            outcome.summary
        );

        let status = SetupStatus::inspect(&app).expect("inspect after install");
        assert!(status.systemd_installed);
        assert_eq!(status.systemd_interval, Some(interval));
        assert!(status.timer_summary().contains("every 30 min"));
    }
}
