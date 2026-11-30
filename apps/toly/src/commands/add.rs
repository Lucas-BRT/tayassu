use super::login::Login;
use crate::app::{App, Execute};
use crate::shell::provider_candidates;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::Write;
use toly_core::{AccountConfig, AccountId, DEFAULT_ACCOUNT_PRIORITY, ProviderKind};
use toly_mascot::Coat;
use toly_providers::{AdapterRegistry, validate_relative_link};

/// Register an account, prepare its isolated profile and log in.
#[derive(Debug, Args)]
pub struct Add {
    /// Provider kind (`agy`, `claude`, `codex`, `copilot`, `opencode`, `custom`).
    #[arg(add = ArgValueCandidates::new(provider_candidates))]
    provider: ProviderKind,
    /// Account slug; defaults to the provider name, then `<provider>-2`, `-3`, ...
    id: Option<AccountId>,
    /// Human-readable label shown in status output.
    #[arg(long, default_value = "")]
    label: String,
    /// Selection priority (lower value is preferred first).
    #[arg(long, default_value_t = DEFAULT_ACCOUNT_PRIORITY)]
    priority: u8,
    /// Optional custom binary path or executable name.
    #[arg(long)]
    binary: Option<String>,
    /// Extra path, relative to your home, to link into the profile (repeatable). For `agy`,
    /// `opencode` and `custom`. Do not name a path where the CLI keeps its login.
    #[arg(long = "share", value_name = "PATH")]
    share: Vec<String>,
    /// Share only agent skills and settings with this account; everything but the provider
    /// login is shared by default. `claude`, `codex` and `copilot` keep your real home, so
    /// for them only `gh` is separated.
    #[arg(long)]
    isolate_tools: bool,
    /// Path, relative to your home, where a `custom` CLI keeps its login (repeatable). It
    /// stays private to the account and the rest of your home is shared.
    #[arg(long = "login-path", value_name = "PATH")]
    login_path: Vec<String>,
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
            login_paths: self.login_path,
            replace_login: self.replace_login,
        };
        let account = register(app, new, out)?;
        if self.no_login {
            writeln!(out, "next: run `toly login {}`", account.id)?;
        } else {
            Login::run(app, &account, out)?;
        }
        Ok(())
    }
}

/// What is chosen about an account to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewAccount {
    pub(crate) provider: ProviderKind,
    /// `None` takes the next free name of the provider.
    pub(crate) id: Option<AccountId>,
    /// Empty takes the provider and the name.
    pub(crate) label: String,
    pub(crate) priority: u8,
    pub(crate) binary: Option<String>,
    pub(crate) share: Vec<String>,
    pub(crate) isolate_tools: bool,
    pub(crate) login_paths: Vec<String>,
    /// A login saved under this name may be deleted.
    pub(crate) replace_login: bool,
}

/// Validates `new`, prepares its profile and saves it to the configuration.
pub(crate) fn register(
    app: &mut App,
    new: NewAccount,
    out: &mut dyn Write,
) -> Result<AccountConfig> {
    let provider = new.provider;
    let mut added = None;
    app.with_current_config(|locked| {
        let id = new
            .id
            .unwrap_or_else(|| locked.config.next_free_id(provider));
        if locked.config.find_account(&id).is_some() {
            bail!("account '{id}' already exists; run `toly rm {id}` first to re-register");
        }
        let label = if new.label.is_empty() {
            format!("{provider} ({id})")
        } else {
            new.label
        };
        let mut account = AccountConfig::new(id.clone(), provider, label);
        account.priority = new.priority;
        account.binary_override = new.binary;
        account.shared_home_links = new.share;
        account.isolate_tools = new.isolate_tools;
        account.login_paths = new.login_paths;
        if provider == ProviderKind::Custom {
            if account.login_paths.is_empty() && !account.isolate_tools {
                bail!(
                    "custom accounts need --login-path <PATH>, relative to your home, so that \
                         the rest of it can be shared; use --isolate-tools to share only the paths \
                         you declare with --share"
                );
            }
        } else if !account.login_paths.is_empty() {
            bail!("--login-path only applies to custom accounts; {provider} logins are known");
        }
        for path in &account.login_paths {
            validate_relative_link(path)
                .with_context(|| format!("invalid --login-path '{path}'"))?;
        }

        let adapter = AdapterRegistry.adapter_for(provider);
        if !account.shared_home_links.is_empty() && adapter.spec().native_env_var.is_some() {
            bail!("--share has no effect for {provider}: its profile does not replace your home");
        }
        let env_profile = adapter.build_environment(&account, &locked.paths.profiles_dir);
        if !new.replace_login
            && adapter
                .holds_login(&env_profile)
                .with_context(|| format!("failed to inspect the profile of {id}"))?
        {
            bail!(
                "a login is saved in {}, left from an earlier account '{id}'; adding would \
                 delete it. Choose another name, or pass --replace-login to delete it",
                env_profile.profile_dir.display()
            );
        }
        adapter
            .clear_auth(&env_profile)
            .with_context(|| format!("failed to clear stale credentials for {id}"))?;
        let notices = env_profile
            .prepare(&locked.paths.home_dir)
            .with_context(|| format!("failed to prepare profile for {id}"))?;
        notices.into_iter().for_each(crate::notice::tell);

        locked
            .config
            .connect_account(account.clone(), Utc::now(), Coat::shade_count);
        locked.save_config()?;
        writeln!(
            out,
            "Added account '{id}' ({provider}) at {}",
            env_profile.profile_dir.display()
        )?;
        if let Some(caveat) = adapter.spec().allowlist.login_caveat {
            writeln!(out, "note: {caveat}")?;
        }
        added = Some(account);
        Ok(())
    })?;
    added.context("no account was added")
}
