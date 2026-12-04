use crate::app::{App, Execute};
use crate::doctor::DoctorReport;
use anyhow::{Context, Result, bail};
use clap::Args;
use std::io::Write;
use toly_store::XdgPaths;

/// Validate installed binaries, fake-HOME symlinks, and credential file permissions.
#[derive(Debug, Args)]
pub struct Doctor {
    /// Exit non-zero on warnings as well as errors.
    #[arg(long)]
    strict: bool,
}

impl Doctor {
    /// Runs `doctor` directly from `paths` without requiring `state.json` or `config.toml` to parse.
    pub(crate) fn run_standalone(self, paths: &XdgPaths, out: &mut dyn Write) -> Result<()> {
        let (_, report) = DoctorReport::run_diagnostic(paths);
        self.finish(&report, out)
    }

    fn finish(self, report: &DoctorReport, mut out: &mut dyn Write) -> Result<()> {
        report
            .write_to(&mut out)
            .context("failed to write doctor report")?;
        if report.has_errors() || (self.strict && report.has_warnings_or_errors()) {
            bail!("doctor reported issues");
        }
        Ok(())
    }
}

impl Execute for Doctor {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let report = DoctorReport::run(&app.config.accounts, &app.paths);
        self.finish(&report, out)
    }
}
