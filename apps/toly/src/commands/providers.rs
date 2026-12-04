use crate::app::{App, Execute};
use crate::ops::providers::update_providers;
use anyhow::Result;
use clap::{Args, Subcommand};
use std::io::Write;
use toly_core::ProviderKind;

/// Manage installed provider CLIs.
#[derive(Debug, Args)]
pub struct Providers {
    #[command(subcommand)]
    action: ProvidersAction,
}

#[derive(Debug, Subcommand)]
enum ProvidersAction {
    /// Run each installed CLI's native self-updater using the real host `$HOME`.
    Update {
        /// Restrict updates to a single provider.
        provider: Option<ProviderKind>,
        /// Print updater commands without executing them.
        #[arg(long)]
        dry_run: bool,
    },
}

impl Execute for Providers {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        match self.action {
            ProvidersAction::Update { provider, dry_run } => {
                let _ = update_providers(app, provider, dry_run, out)?;
                Ok(())
            }
        }
    }
}
