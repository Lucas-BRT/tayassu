use crate::app::{App, Execute};
use crate::integrations::artifacts::SystemdTimer;
use crate::integrations::systemd::Systemctl;
use crate::legacy::data::LegacyData;
use crate::legacy::integrations::{LegacyShellHooks, LegacyTimer};
use anyhow::{Context, Result, bail};
use std::env;
use std::io::{self, BufRead, Write};

/// Move the data of `tayassu`, the former name of toly, and replace its integrations.
#[derive(Debug, clap::Args)]
pub struct Migrate {
    /// Skip the confirmation prompt.
    #[arg(short, long)]
    yes: bool,
    /// Show what would change without changing anything.
    #[arg(long)]
    dry_run: bool,
}

impl Execute for Migrate {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let data = LegacyData::of(&app.paths);
        let timer = LegacyTimer::new(SystemdTimer::systemd_dir(app)?, Systemctl::default());
        let hooks = LegacyShellHooks::of(&app.paths);
        let pending = data.pending();
        let mut plan: Vec<String> = pending
            .iter()
            .map(|step| {
                format!(
                    "move {} to {}, leaving a link at the old path",
                    step.from.display(),
                    step.to.display()
                )
            })
            .collect();
        plan.extend(timer.plan());
        plan.extend(hooks.plan()?);
        if plan.is_empty() {
            writeln!(out, "Nothing to migrate.")?;
            return Ok(());
        }
        let prefix = if self.dry_run { "[dry-run] " } else { "" };
        for line in &plan {
            writeln!(out, "{prefix}{line}")?;
        }
        let env = |name: &str| env::var_os(name);
        data.check(env)?;
        if self.dry_run {
            return Ok(());
        }
        if !self.yes {
            write!(out, "Close every tayassu session first. Proceed? [y/N] ")?;
            out.flush()?;
            let mut answer = String::new();
            io::stdin()
                .lock()
                .read_line(&mut answer)
                .context("failed to read confirmation")?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                bail!("migration aborted");
            }
        }
        for step in data.migrate(env)? {
            writeln!(
                out,
                "moved {} to {}",
                step.from.display(),
                step.to.display()
            )?;
        }
        // The data is in place. A failure below is reported and can be retried.
        let executable = env::current_exe().context("failed to resolve the toly binary")?;
        for line in timer.replace(&executable)? {
            writeln!(out, "{line}")?;
        }
        for line in hooks.replace()? {
            writeln!(out, "{line}")?;
        }
        writeln!(
            out,
            "Migration complete. The old tayassu binary, if still installed, can be deleted."
        )?;
        writeln!(
            out,
            "Project files named .tayassu.toml are still read; rename them to .toly.toml."
        )?;
        Ok(())
    }
}
