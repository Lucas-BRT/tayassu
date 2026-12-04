//! Shared provider CLI discovery and native self-update operations.

use crate::app::App;
use crate::run::spawn::apply_real_host_env;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::env;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command as ProcessCommand;
use toly_core::ProviderKind;
use toly_providers::process::account_executable;
use toly_providers::{AdapterRegistry, HostDiscovery};
use tracing::warn;

/// One discovered installed provider CLI and its optional native self-updater arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderUpdateTarget {
    pub(crate) provider: ProviderKind,
    pub(crate) binary_path: PathBuf,
    pub(crate) update_args: Option<Vec<String>>,
}

impl ProviderUpdateTarget {
    /// Whether this provider CLI ships a built-in self-updater command.
    #[must_use]
    pub(crate) const fn has_builtin_updater(&self) -> bool {
        self.update_args.is_some()
    }

    /// Formats the updater command arguments, when supported.
    #[must_use]
    pub(crate) fn command_preview(&self) -> Option<String> {
        self.update_args
            .as_ref()
            .map(|args| format!("{} {}", self.binary_path.display(), args.join(" ")))
    }
}

/// Result of attempting to update one discovered provider CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderUpdateStatus {
    Updated,
    Failed(Option<i32>),
    SkippedNoUpdater,
    DryRun,
}

/// Per-target outcome recorded during [`update_providers`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderUpdateItem {
    pub(crate) provider: ProviderKind,
    pub(crate) status: ProviderUpdateStatus,
}

/// Summary returned after running provider CLI updates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ProviderUpdateSummary {
    pub(crate) items: Vec<ProviderUpdateItem>,
}

impl ProviderUpdateSummary {
    /// Concise human-readable notice for the dashboard after returning from the shell.
    #[must_use]
    pub(crate) fn notice(&self) -> String {
        if self.items.is_empty() {
            return "No installed AI CLI agents found to update.".to_owned();
        }
        let updated: Vec<String> = self
            .items
            .iter()
            .filter(|item| item.status == ProviderUpdateStatus::Updated)
            .map(|item| item.provider.to_string())
            .collect();
        let failed: Vec<String> = self
            .items
            .iter()
            .filter_map(|item| match item.status {
                ProviderUpdateStatus::Failed(Some(code)) => {
                    Some(format!("{} (exit {code})", item.provider))
                }
                ProviderUpdateStatus::Failed(None) => Some(format!("{} (failed)", item.provider)),
                _ => None,
            })
            .collect();
        let skipped: Vec<String> = self
            .items
            .iter()
            .filter(|item| item.status == ProviderUpdateStatus::SkippedNoUpdater)
            .map(|item| item.provider.to_string())
            .collect();

        let mut parts = Vec::new();
        if !updated.is_empty() {
            parts.push(format!("Updated: {}", updated.join(", ")));
        }
        if !failed.is_empty() {
            parts.push(format!("Failed: {}", failed.join(", ")));
        }
        if !skipped.is_empty() {
            parts.push(format!(
                "Update via package manager: {}",
                skipped.join(", ")
            ));
        }
        if parts.is_empty() {
            "Dry run complete.".to_owned()
        } else {
            format!("{}.", parts.join(". "))
        }
    }
}

/// Discovers installed provider CLI binaries and whether each supports native self-updating.
#[must_use]
pub(crate) fn discover_update_targets(
    app: &App,
    provider_filter: Option<ProviderKind>,
) -> Vec<ProviderUpdateTarget> {
    let mut targets = Vec::new();
    let mut seen_binaries = BTreeSet::new();

    for agent in HostDiscovery.discover_all(&app.paths.home_dir, env::var_os("PATH").as_deref()) {
        if provider_filter.is_none_or(|p| agent.provider == p)
            && seen_binaries.insert(agent.binary_path.clone())
        {
            let adapter = AdapterRegistry.adapter_for(agent.provider);
            targets.push(ProviderUpdateTarget {
                provider: agent.provider,
                binary_path: agent.binary_path,
                update_args: adapter.update_args(),
            });
        }
    }
    for account in &app.config.accounts {
        if account.binary_override.is_some()
            && provider_filter.is_none_or(|p| account.provider == p)
        {
            let bin = account_executable(account, &app.paths.home_dir);
            if bin.is_file() && seen_binaries.insert(bin.clone()) {
                let adapter = AdapterRegistry.adapter_for(account.provider);
                targets.push(ProviderUpdateTarget {
                    provider: account.provider,
                    binary_path: bin,
                    update_args: adapter.update_args(),
                });
            }
        }
    }
    targets
}

/// Runs native self-updaters for discovered provider CLIs using the real host `$HOME`.
///
/// # Errors
///
/// Returns an error if writing output or spawning a provider updater process fails.
pub(crate) fn update_providers(
    app: &App,
    provider_filter: Option<ProviderKind>,
    dry_run: bool,
    out: &mut dyn Write,
) -> Result<ProviderUpdateSummary> {
    let targets = discover_update_targets(app, provider_filter);
    if targets.is_empty() {
        writeln!(out, "No installed AI CLI agents found to update.")?;
        return Ok(ProviderUpdateSummary::default());
    }

    let mut summary = ProviderUpdateSummary::default();
    for target in &targets {
        let Some(args) = &target.update_args else {
            writeln!(
                out,
                "{}: no built-in self-updater (update via your package manager)",
                target.provider,
            )?;
            summary.items.push(ProviderUpdateItem {
                provider: target.provider,
                status: ProviderUpdateStatus::SkippedNoUpdater,
            });
            continue;
        };

        if dry_run {
            writeln!(
                out,
                "[dry-run] {} -> {} {}",
                target.provider,
                target.binary_path.display(),
                args.join(" ")
            )?;
            summary.items.push(ProviderUpdateItem {
                provider: target.provider,
                status: ProviderUpdateStatus::DryRun,
            });
            continue;
        }

        writeln!(
            out,
            "Updating {} via {} {}...",
            target.provider,
            target.binary_path.display(),
            args.join(" ")
        )?;
        out.flush()?;

        let mut cmd = ProcessCommand::new(&target.binary_path);
        cmd.args(args);
        apply_real_host_env(&mut cmd, &app.paths.home_dir);
        let status = cmd
            .status()
            .with_context(|| format!("failed to run updater for {}", target.provider))?;

        if status.success() {
            summary.items.push(ProviderUpdateItem {
                provider: target.provider,
                status: ProviderUpdateStatus::Updated,
            });
        } else {
            warn!(provider = %target.provider, code = ?status.code(), "updater returned non-zero");
            writeln!(
                out,
                "{}: updater exited with status {:?}",
                target.provider,
                status.code()
            )?;
            summary.items.push(ProviderUpdateItem {
                provider: target.provider,
                status: ProviderUpdateStatus::Failed(status.code()),
            });
        }
    }

    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_update_summary_formats_updated_failed_and_skipped_items() {
        let empty = ProviderUpdateSummary::default();
        assert_eq!(
            empty.notice(),
            "No installed AI CLI agents found to update."
        );

        let mixed = ProviderUpdateSummary {
            items: vec![
                ProviderUpdateItem {
                    provider: ProviderKind::Claude,
                    status: ProviderUpdateStatus::Updated,
                },
                ProviderUpdateItem {
                    provider: ProviderKind::Codex,
                    status: ProviderUpdateStatus::Failed(Some(2)),
                },
                ProviderUpdateItem {
                    provider: ProviderKind::Agy,
                    status: ProviderUpdateStatus::SkippedNoUpdater,
                },
            ],
        };
        assert_eq!(
            mixed.notice(),
            "Updated: claude. Failed: codex (exit 2). Update via package manager: agy."
        );
    }
}
