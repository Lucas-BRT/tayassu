use crate::app::{App, Execute};
use crate::run::spawn::apply_real_host_env;
use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use std::collections::BTreeSet;
use std::env;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use toly_core::ProviderKind;
use toly_providers::process::account_executable;
use toly_providers::{AdapterRegistry, HostDiscovery};
use tracing::warn;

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
                update_providers(app, provider, dry_run, out)
            }
        }
    }
}

fn update_providers(
    app: &App,
    provider_filter: Option<ProviderKind>,
    dry_run: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let mut targets: Vec<(ProviderKind, PathBuf)> = Vec::new();
    let mut seen_binaries = BTreeSet::new();

    for agent in HostDiscovery.discover_all(&app.paths.home_dir, env::var_os("PATH").as_deref()) {
        if provider_filter.is_none_or(|p| agent.provider == p)
            && seen_binaries.insert(agent.binary_path.clone())
        {
            targets.push((agent.provider, agent.binary_path));
        }
    }
    for account in &app.config.accounts {
        if account.binary_override.is_some()
            && provider_filter.is_none_or(|p| account.provider == p)
        {
            let bin = account_executable(account, &app.paths.home_dir);
            if bin.is_file() && seen_binaries.insert(bin.clone()) {
                targets.push((account.provider, bin));
            }
        }
    }

    if targets.is_empty() {
        writeln!(out, "No installed AI CLI agents found to update.")?;
        return Ok(());
    }

    for (provider, binary_path) in &targets {
        let adapter = AdapterRegistry.adapter_for(*provider);
        let Some(args) = adapter.update_args() else {
            writeln!(
                out,
                "{provider}: no built-in self-updater (update via your package manager)",
            )?;
            continue;
        };

        if dry_run {
            writeln!(
                out,
                "[dry-run] {provider} -> {} {}",
                binary_path.display(),
                args.join(" ")
            )?;
            continue;
        }

        writeln!(
            out,
            "Updating {provider} via {} {}...",
            binary_path.display(),
            args.join(" ")
        )?;
        out.flush()?;

        let mut cmd = ProcessCommand::new(binary_path);
        cmd.args(&args);
        apply_real_host_env(&mut cmd, &app.paths.home_dir);
        let status = cmd
            .status()
            .with_context(|| format!("failed to run updater for {provider}"))?;

        if !status.success() {
            warn!(%provider, code = ?status.code(), "updater returned non-zero");
            writeln!(
                out,
                "{provider}: updater exited with status {:?}",
                status.code()
            )?;
        }
    }

    Ok(())
}
