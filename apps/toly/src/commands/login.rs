use crate::app::{App, Execute};
use crate::probing::probe_accounts;
use crate::session::Console;
use crate::shell::account_candidates;
use crate::spawn::spawn_interactive;
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{AccountConfig, AccountId};
use toly_providers::process::{account_executable, prepare_profile};
use toly_providers::{AdapterRegistry, AuthFlow};

/// Exit status emitted when an interactive child exits via `Ctrl-C` (`SIGINT`).
const SIGINT_EXIT_STATUS: &str = "exited with status 130";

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
        let env_profile = prepare_profile(
            account,
            &app.paths.profiles_dir,
            &app.paths.home_dir,
            &Console,
        )?;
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
        let login_result = spawn_interactive(account, &executable, &env_profile, &app.paths, &args);
        if let Err(login_err) = login_result {
            let left_by_interrupting = adapter
                .auth_flow()
                .is_some_and(AuthFlow::login_is_left_by_interrupting);
            if !left_by_interrupting {
                return Err(login_err);
            }
            let probe_ok = probe_accounts(
                std::slice::from_ref(account),
                &app.config.accounts,
                &app.paths,
                &mut app.state,
                false,
                Some(out),
                &mut |_| {},
            )
            .is_ok_and(|(ok_count, _)| ok_count > 0);
            if probe_ok && login_err.to_string().contains(SIGINT_EXIT_STATUS) {
                return Ok(());
            }
            return Err(login_err);
        }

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
            &mut |_| {},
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
