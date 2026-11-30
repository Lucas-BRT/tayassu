use crate::app::{App, Execute};
use crate::artifacts::{
    BinaryFile, ManagedArtifact, ShellActivation, ShellCompletion, SystemdTimer, UserData,
};
use crate::session::ActiveSessions;
use crate::systemd::DEFAULT_PROBE_INTERVAL_MINUTES;
use crate::tui::UninstallPlan;
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use std::io::{self, BufRead, Write};
use toly_store::RuntimeState;

/// Remove toly shell hooks, systemd timer, and binary (and optionally user data with `--purge`).
///
/// `--purge` is refused, before anything is removed, while any account has an active
/// `toly run` session.
#[derive(Debug, Args)]
pub struct Uninstall {
    /// Skip confirmation prompts.
    #[arg(long, short = 'y')]
    yes: bool,
    /// Show what would be removed without deleting anything.
    #[arg(long)]
    dry_run: bool,
    /// Also delete config, state, and isolated account profiles (contains credentials).
    #[arg(long)]
    purge: bool,
}

impl Uninstall {
    fn artifacts(&self) -> Vec<Box<dyn ManagedArtifact>> {
        let mut items: Vec<Box<dyn ManagedArtifact>> = vec![
            Box::new(ShellActivation),
            Box::new(ShellCompletion),
            Box::new(SystemdTimer {
                interval_minutes: DEFAULT_PROBE_INTERVAL_MINUTES,
            }),
            Box::new(BinaryFile),
        ];
        if self.purge {
            items.push(Box::new(UserData));
        }
        items
    }

    /// What a run of the command would remove, without and then with `--purge`,
    /// changing nothing.
    pub(crate) fn plan(app: &App) -> Result<UninstallPlan> {
        let mut plan = UninstallPlan::default();
        let mut command = Self {
            yes: false,
            dry_run: true,
            purge: true,
        };
        let all = command.artifacts();
        command.purge = false;
        let kept_data = command.artifacts().len();
        for (at, artifact) in all.iter().enumerate() {
            let list = if at < kept_data {
                &mut plan.removes
            } else {
                &mut plan.purge_also
            };
            for item in artifact.planned_removals(app)? {
                list.push(format!("{}: {item}", artifact.label()));
            }
        }
        Ok(plan)
    }

    /// Fails, naming each affected account, if any `toly run` session is live.
    fn refuse_live_sessions(mut state: RuntimeState) -> Result<()> {
        let active: Vec<_> = ActiveSessions::in_state(&mut state)
            .iter()
            .map(ToString::to_string)
            .collect();
        ensure!(
            active.is_empty(),
            "refusing to purge, nothing was removed: {}; close them before running `toly uninstall --purge`",
            active.join("; ")
        );
        Ok(())
    }

    fn remove_all(
        artifacts: &[Box<dyn ManagedArtifact>],
        app: &App,
        out: &mut dyn Write,
    ) -> Result<()> {
        for artifact in artifacts {
            for line in artifact.remove(app)? {
                writeln!(out, "{}: {line}", artifact.label())?;
            }
        }
        Ok(())
    }

    /// Removes everything, including user data, unless a session is live.
    ///
    /// Both locks are held from the session check until the last deletion: `config.lock`
    /// keeps `add` and `import` out, and `SessionGuard::acquire` waits on the state lock,
    /// then finds no configured account.
    fn purge_all(
        artifacts: &[Box<dyn ManagedArtifact>],
        app: &mut App,
        out: &mut dyn Write,
    ) -> Result<()> {
        app.with_current_config(|locked| {
            RuntimeState::with_current_locked(&locked.paths.state_file.clone(), |state| {
                Self::refuse_live_sessions(state)?;
                Self::remove_all(artifacts, locked, out)
            })
        })
    }
}

impl Execute for Uninstall {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let artifacts = self.artifacts();
        let mut plan = Vec::new();
        for artifact in &artifacts {
            for item in artifact.planned_removals(app)? {
                plan.push((artifact.label(), item));
            }
        }

        if plan.is_empty() {
            writeln!(out, "Nothing to uninstall.")?;
            return Ok(());
        }

        for (label, item) in &plan {
            let prefix = if self.dry_run { "[dry-run] " } else { "" };
            writeln!(out, "{prefix}{label}: {item}")?;
        }

        if self.dry_run {
            return Ok(());
        }

        // Fail before prompting. No lock is held while waiting for the answer, so
        // `purge_all` checks again.
        if self.purge {
            let state = RuntimeState::load(&app.paths.state_file)
                .with_context(|| format!("failed to load {}", app.paths.state_file.display()))?;
            Self::refuse_live_sessions(state)?;
        }

        if !self.yes {
            let prompt = if self.purge {
                "Proceed with uninstall AND delete all credentials/profiles? [y/N] "
            } else {
                "Proceed with uninstall? [y/N] "
            };
            write!(out, "{prompt}")?;
            out.flush()?;
            let mut answer = String::new();
            io::stdin()
                .lock()
                .read_line(&mut answer)
                .context("failed to read confirmation")?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                bail!("uninstall aborted");
            }
        }

        if self.purge {
            Self::purge_all(&artifacts, app, out)?;
        } else {
            Self::remove_all(&artifacts, app, out)?;
        }
        writeln!(
            out,
            "shell: restart your shell to remove active provider wrappers and refresh its command cache"
        )?;
        Ok(())
    }
}
