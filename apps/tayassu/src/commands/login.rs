use crate::app::{App, Execute};
use crate::probing::probe_accounts;
use crate::shell::account_candidates;
use crate::spawn::{account_executable, spawn_interactive};
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use tayassu_core::{AccountConfig, AccountId};
use tayassu_providers::AdapterRegistry;

/// Authenticate an account by launching its provider CLI inside the isolated profile.
#[derive(Debug, Args)]
pub struct Login {
    /// Account identifier to authenticate.
    #[arg(add = ArgValueCandidates::new(account_candidates))]
    id: AccountId,
}

impl Login {
    /// Prepares the profile of `account`, runs its interactive login flow, and refreshes state.
    pub fn run(app: &mut App, account: &AccountConfig, out: &mut dyn Write) -> Result<()> {
        let adapter = AdapterRegistry.adapter_for(account.provider);
        let env_profile = crate::spawn::prepare_profile(account, &app.paths)?;
        writeln!(
            out,
            "Logging in '{}' ({}) using isolated profile {}",
            account.id,
            account.provider,
            env_profile.profile_dir.display()
        )?;
        out.flush()?;
        let executable = account_executable(account, &app.paths.home_dir);
        let args = adapter.login_args();
        spawn_interactive(account, &executable, &env_profile, &app.paths, &args)?;

        let account_id = account.id.clone();
        app.update_state(|state| {
            state.status_for_mut(&account_id).last_probe_error = None;
        })?;

        let _ = probe_accounts(
            std::slice::from_ref(account),
            &app.config.accounts,
            &app.paths,
            &mut app.state,
            false,
            Some(out),
        );
        Ok(())
    }
}

impl Execute for Login {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let account = app.account(&self.id)?.clone();
        Self::run(app, &account, out)
    }
}
