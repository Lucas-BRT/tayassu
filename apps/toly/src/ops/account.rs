//! Adding, changing and removing accounts.

use crate::app::App;
use crate::run::session::ActiveSessions;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use std::fs;
use std::io::{ErrorKind, Write};
use toly_core::{AccountConfig, AccountId, AccountLabel, Priority, ProviderKind, RelativeLink};
use toly_mascot::Coat;
use toly_providers::AdapterRegistry;
use toly_store::RuntimeState;

/// What is chosen about an account to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NewAccount {
    pub(crate) provider: ProviderKind,
    /// `None` takes the next free name of the provider.
    pub(crate) id: Option<AccountId>,
    /// Empty takes the provider and the name.
    pub(crate) label: AccountLabel,
    pub(crate) priority: Priority,
    pub(crate) binary: Option<String>,
    pub(crate) share: Vec<RelativeLink>,
    pub(crate) isolate_tools: bool,
    pub(crate) login_paths: Vec<RelativeLink>,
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
            format!("{provider} ({id})").parse()?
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

/// Changes the values given for `id` and saves the configuration.
pub(crate) fn edit(
    app: &mut App,
    id: &AccountId,
    label: Option<AccountLabel>,
    priority: Option<Priority>,
    out: &mut dyn Write,
) -> Result<()> {
    app.with_current_config(|locked| {
        let account = locked
            .config
            .find_account_mut(id)
            .with_context(|| format!("account '{id}' not found"))?;
        if let Some(label) = label {
            account.label = label;
        }
        if let Some(priority) = priority {
            account.priority = priority;
        }
        locked.save_config()?;
        writeln!(out, "Updated account '{id}'")?;
        Ok(())
    })
}

/// Includes an account in automatic routing, or leaves it out.
pub(crate) fn set_enabled(
    app: &mut App,
    id: &AccountId,
    enabled: bool,
    out: &mut dyn Write,
) -> Result<()> {
    app.with_current_config(|locked| {
        locked
            .config
            .find_account_mut(id)
            .with_context(|| format!("account '{id}' not found"))?
            .enabled = enabled;
        locked.save_config()?;
        let verb = if enabled { "Enabled" } else { "Disabled" };
        writeln!(out, "{verb} account '{id}'")?;
        Ok(())
    })
}

/// Drops the account from `config.toml` and `state.json` unless a session is live.
///
/// Must run under `config.lock`. The state lock is held from the session check until
/// the configuration is saved, which is what `SessionGuard::acquire` relies on.
fn unregister(app: &mut App, id: &AccountId) -> Result<AccountConfig> {
    let account = app.account(id)?.clone();
    let state_file = app.paths.state_file.clone();
    let (state, outcome) = RuntimeState::update_locked(&state_file, |state| {
        if state.status_for(id).is_some()
            && let Some(active) = ActiveSessions::prune(state.status_for_mut(id))
        {
            bail!("{active}; close them before removing it");
        }
        app.config.remove_account(id, Coat::shade_count);
        app.save_config()?;
        state.remove_account(id);
        Ok(())
    })
    .with_context(|| format!("failed to save {}", state_file.display()))?;
    outcome?;
    app.state = state;
    Ok(account)
}

/// Removes `id`, deleting its profile directory too with `purge`.
pub(crate) fn remove(
    app: &mut App,
    id: &AccountId,
    purge: bool,
    out: &mut dyn Write,
) -> Result<()> {
    // `config.lock` is held through the purge so `add` cannot reuse the profile meanwhile.
    app.with_current_config(|locked| {
        let account = unregister(locked, id)?;
        let adapter = AdapterRegistry.adapter_for(account.provider);
        let profile = adapter.build_environment(&account, &locked.paths.profiles_dir);
        if purge {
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
