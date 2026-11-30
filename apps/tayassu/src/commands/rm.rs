use crate::app::{App, Execute};
use crate::session::process_token;
use crate::shell::account_candidates;
use anyhow::{Context, Result, bail};
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::fs;
use std::io::{ErrorKind, Write};
use tayassu_core::{AccountConfig, AccountId};
use tayassu_providers::AdapterRegistry;
use tayassu_store::RuntimeState;

/// Remove an account from `config.toml` (pass `--purge` to also delete profile data on disk).
///
/// Refused while the account has an active `tayassu run` session.
#[derive(Debug, Args)]
pub struct Rm {
    /// Account identifier to remove.
    #[arg(add = ArgValueCandidates::new(account_candidates))]
    id: AccountId,
    /// Also delete the isolated profile directory.
    #[arg(long)]
    purge: bool,
}

impl Rm {
    /// Drops the account from `config.toml` and `state.json` unless a session is live.
    ///
    /// Must run under `config.lock`. The state lock is held from the session check until
    /// the configuration is saved, which is what `SessionGuard::acquire` relies on.
    fn unregister(&self, app: &mut App) -> Result<AccountConfig> {
        let id = &self.id;
        let account = app.account(id)?.clone();
        let state_file = app.paths.state_file.clone();
        let (state, outcome) = RuntimeState::update_locked(&state_file, |state| {
            if state.status_for(id).is_some() {
                let status = state.status_for_mut(id);
                status.prune_sessions_with(process_token);
                if !status.session_pids.is_empty() {
                    let pids: Vec<_> = status.session_pids.iter().map(u32::to_string).collect();
                    bail!(
                        "account '{id}' has {} active session(s) (tayassu PID {}); close them before removing it",
                        pids.len(),
                        pids.join(", ")
                    );
                }
            }
            app.config.remove_account(id);
            app.save_config()?;
            state.remove_account(id);
            Ok(())
        })
        .with_context(|| format!("failed to save {}", state_file.display()))?;
        outcome?;
        app.state = state;
        Ok(account)
    }
}

impl Execute for Rm {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        // `config.lock` is held through the purge so `add` cannot reuse the profile meanwhile.
        app.with_current_config(|locked| {
            let account = self.unregister(locked)?;
            let id = &self.id;
            let adapter = AdapterRegistry.adapter_for(account.provider);
            let profile = adapter.build_environment(&account, &locked.paths.profiles_dir);
            if self.purge {
                if let Err(err) = fs::remove_dir_all(&profile.profile_dir)
                    && err.kind() != ErrorKind::NotFound
                {
                    return Err(err).with_context(|| {
                        format!(
                            "failed to delete profile directory {}",
                            profile.profile_dir.display()
                        )
                    });
                }
                writeln!(
                    out,
                    "Removed account '{id}' from config and deleted {}",
                    profile.profile_dir.display()
                )?;
            } else {
                writeln!(
                    out,
                    "Removed account '{id}' from config (profile kept at {}; pass --purge to delete)",
                    profile.profile_dir.display()
                )?;
            }
            Ok(())
        })
    }
}
