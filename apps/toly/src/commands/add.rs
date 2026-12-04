use crate::app::{App, Execute};
use crate::integrations::shell::provider_candidates;
use crate::ops::account::{NewAccount, register};
use crate::ops::login::sign_in;
use anyhow::Result;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{
    AccountId, AccountLabel, DEFAULT_ACCOUNT_PRIORITY, Priority, ProviderKind, RelativeLink,
    ShareBetweenAccounts,
};

/// Register an account, prepare its isolated profile and log in.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools)]
pub struct Add {
    /// Provider kind (`agy`, `claude`, `codex`, `copilot`, `opencode`).
    #[arg(add = ArgValueCandidates::new(provider_candidates))]
    provider: ProviderKind,
    /// Account slug; defaults to the provider name, then `<provider>-2`, `-3`, ...
    id: Option<AccountId>,
    /// Human-readable label shown in status output.
    #[arg(long, default_value = "")]
    label: AccountLabel,
    /// Selection priority (lower value is preferred first).
    #[arg(long, default_value_t = DEFAULT_ACCOUNT_PRIORITY)]
    priority: Priority,
    /// Optional custom binary path or executable name.
    #[arg(long)]
    binary: Option<String>,
    /// Extra path, relative to your home, to link into the profile (repeatable). For `agy`
    /// and `opencode`. Do not name a path where the CLI keeps its login.
    #[arg(long = "share", value_name = "PATH")]
    share: Vec<RelativeLink>,
    /// Share only agent skills and settings with this account; everything but the provider
    /// login is shared by default. `claude`, `codex` and `copilot` keep your real home, so
    /// for them only `gh` is separated.
    #[arg(long)]
    isolate_tools: bool,
    /// Block desktop keyring (Secret Service / D-Bus) access for this account so logins fall
    /// back to files in the isolated profile. Also disables D-Bus notifications and keyring
    /// credential helpers for commands launched in this account.
    #[arg(long)]
    isolate_keyring: bool,
    /// Control which non-auth host configs are shared across accounts of this provider
    /// (`all`, `none`, or comma-separated: `mcp`, `permissions`, `trust`, `plugins`).
    #[arg(long, value_name = "SPEC", default_value_t = ShareBetweenAccounts::all())]
    share_between_accounts: ShareBetweenAccounts,
    /// Delete the login saved in a profile folder left from before under this name.
    /// Without it, adding such a name is refused.
    #[arg(long)]
    replace_login: bool,
    /// Register only; skip the interactive login.
    #[arg(long)]
    no_login: bool,
}

impl Execute for Add {
    fn execute(self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        let new = NewAccount {
            provider: self.provider,
            id: self.id,
            label: self.label,
            priority: self.priority,
            binary: self.binary,
            share: self.share,
            isolate_tools: self.isolate_tools,
            isolate_keyring: self.isolate_keyring,
            share_between_accounts: self.share_between_accounts,
            replace_login: self.replace_login,
        };
        let account = register(app, new, out)?;
        if self.no_login {
            writeln!(out, "next: run `toly login {}`", account.id)?;
        } else {
            sign_in(app, &account, out)?;
        }
        Ok(())
    }
}
