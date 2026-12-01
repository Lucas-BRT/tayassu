use crate::app::{App, Execute};
use crate::integrations::shell::{account_candidates, chain_candidates};
use crate::run::builtin_chains::chain_names;
use anyhow::{Context, Result, bail};
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use toly_core::{AccountId, ChainName, SelectionPolicy};
use toly_store::{AppConfig, PROJECT_CONFIG_FILE_NAME, ProjectConfig};

/// Pin routing for this project (`.toly.toml`) or globally with `--global`.
#[derive(Debug, Args)]
pub struct Use {
    /// Prefer this account for its provider in the current project.
    #[arg(add = ArgValueCandidates::new(account_candidates))]
    account: Option<AccountId>,
    /// Default fallback chain for the current project.
    #[arg(long, add = ArgValueCandidates::new(chain_candidates))]
    chain: Option<ChainName>,
    /// Default selection policy.
    #[arg(long)]
    policy: Option<SelectionPolicy>,
    /// Write the policy to the global `config.toml` instead of the project file.
    #[arg(long)]
    global: bool,
}

impl Execute for Use {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        if self.account.is_none() && self.chain.is_none() && self.policy.is_none() {
            bail!("nothing to set: pass an account, `--chain <name>` or `--policy <policy>`");
        }
        if self.global {
            if self.account.is_some() || self.chain.is_some() {
                bail!("`--global` only supports `--policy`");
            }
            if let Some(policy) = self.policy {
                app.update_config(|cfg| {
                    cfg.default_policy = policy;
                })?;
                writeln!(out, "Global default policy set to '{policy}'")?;
            }
            return Ok(());
        }

        let cwd = env::current_dir().context("failed to resolve current directory")?;
        let path = update_project(&cwd, |project| {
            if let Some(id) = &self.account {
                let provider = app.account(id)?.provider;
                project
                    .preferred_accounts
                    .insert(provider.as_str().to_owned(), id.clone());
                writeln!(out, "Prefer '{id}' for {provider}")?;
            }
            if let Some(chain) = self.chain {
                ensure_known_chain(&app.config, &chain)?;
                writeln!(out, "Default chain set to '{chain}'")?;
                project.fallback_chain = Some(chain);
            }
            if let Some(policy) = self.policy {
                project.default_policy = Some(policy);
                writeln!(out, "Project policy set to '{policy}'")?;
            }
            Ok(())
        })?;
        writeln!(out, "Updated {}", path.display())?;
        Ok(())
    }
}

/// Fails unless a run could be given the chain `name`.
pub(crate) fn ensure_known_chain(config: &AppConfig, name: &ChainName) -> Result<()> {
    if !chain_names(config).contains(name) {
        bail!("fallback chain '{name}' not found in config.toml");
    }
    Ok(())
}

/// Applies `change` to the project file that covers `cwd`, as it is now, creating one
/// in `cwd` when none does. Returns where it was written. The file is rewritten whole,
/// so its comments are lost.
///
/// A `.toly.toml` in `cwd` that toly ignores, such as a link or one anybody can write,
/// is left alone rather than written over.
pub(crate) fn update_project(
    cwd: &Path,
    change: impl FnOnce(&mut ProjectConfig) -> Result<()>,
) -> Result<PathBuf> {
    let found = ProjectConfig::discover(cwd).context("failed to load .toly.toml")?;
    let (path, mut project) = if let Some((read, project)) = found {
        // A file of the former name is left as it is, and replaced by a new one.
        (read.with_file_name(PROJECT_CONFIG_FILE_NAME), project)
    } else {
        let path = cwd.join(PROJECT_CONFIG_FILE_NAME);
        if path.symlink_metadata().is_ok() {
            bail!(
                "toly ignores the .toly.toml here (a link, a file anybody can write, or one \
                 of another user), so it was left as it is: {}",
                path.display()
            );
        }
        (path, ProjectConfig::default())
    };
    change(&mut project)?;
    project
        .save_atomic(&path)
        .with_context(|| format!("failed to write {}", path.display()))?;
    Ok(path)
}
