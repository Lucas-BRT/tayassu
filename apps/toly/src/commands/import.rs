use crate::app::{App, Execute};
use crate::integrations::shell::provider_candidates;
use crate::ops::import::ImportRequest;
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{DEFAULT_ACCOUNT_PRIORITY, Priority, ProviderKind};

/// Auto-discover installed AI CLIs and safely import their host credentials into isolated profiles.
#[derive(Debug, Args)]
#[command(alias = "discover")]
pub struct Import {
    /// Include only specific provider(s) (repeatable). Defaults to all discovered providers.
    #[arg(long = "provider", add = ArgValueCandidates::new(provider_candidates))]
    include: Vec<ProviderKind>,
    /// Exclude specific provider(s) from discovery/import (repeatable).
    #[arg(long = "exclude", add = ArgValueCandidates::new(provider_candidates))]
    exclude: Vec<ProviderKind>,
    /// Preview discovered agents, files, and update-safety notes without modifying disk.
    #[arg(long)]
    dry_run: bool,
    /// Refresh credentials in profiles that are already registered.
    #[arg(long)]
    refresh: bool,
    /// Remove original host auth files after copying (never removes binaries or updater dirs).
    #[arg(long)]
    move_auth: bool,
    /// Selection priority assigned to imported accounts.
    #[arg(long, default_value_t = DEFAULT_ACCOUNT_PRIORITY)]
    priority: Priority,
}

impl Execute for Import {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        ImportRequest {
            include: self.include,
            exclude: self.exclude,
            dry_run: self.dry_run,
            refresh: self.refresh,
            move_auth: self.move_auth,
            priority: self.priority,
        }
        .execute(app, out)
    }
}
