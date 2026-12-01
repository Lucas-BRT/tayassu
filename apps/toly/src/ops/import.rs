//! Bringing the logins of installed CLIs into profiles.

use crate::app::App;
use crate::notice;
use crate::run::spawn::transfer_credentials;
use anyhow::{Context, Result};
use chrono::Utc;
use std::env;
use std::io::Write;
use toly_core::{
    AccountConfig, AccountId, AccountLabel, DEFAULT_ACCOUNT_PRIORITY, Priority, ProviderKind,
};
use toly_mascot::Coat;
use toly_providers::{
    AdapterRegistry, AuthFlow, DiscoveredAgent, FAKE_HOME_SUBDIR, HostDiscovery, IsolationStrategy,
    MigrationMode, ProfileEnvironment,
};

/// What to import, and how.
#[derive(Debug, Clone)]
pub(crate) struct ImportRequest {
    /// Only these providers; all that are found when empty.
    pub(crate) include: Vec<ProviderKind>,
    pub(crate) exclude: Vec<ProviderKind>,
    /// Show what would be done, changing nothing.
    pub(crate) dry_run: bool,
    /// Copy the credentials of registered accounts again.
    pub(crate) refresh: bool,
    /// Whether the original credential files stay after they are copied.
    pub(crate) originals: MigrationMode,
    pub(crate) saved_logins: SavedLogins,
    pub(crate) priority: Priority,
}

/// What becomes of a login saved in a profile left from an earlier account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SavedLogins {
    /// The CLI is not imported, so that the login stays.
    Keep,
    /// The imported files write over it.
    Replace,
}

/// An installed CLI that is going to be imported.
struct Chosen {
    account: AccountConfig,
    profile: ProfileEnvironment,
    /// The account is already configured, and only its credentials are copied again.
    registered: bool,
}

impl ImportRequest {
    /// Imports under the configuration lock, which a preview does not need.
    pub(crate) fn execute(&self, app: &mut App, out: &mut dyn Write) -> Result<()> {
        if self.dry_run {
            return self.run_with(app, out).map(drop);
        }
        app.with_current_config(|locked| self.run_with(locked, out).map(drop))
    }
}

/// Where the login of an installed CLI would come from, or why it is not imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImportSource {
    /// Files of the host to copy.
    Files(usize),
    /// The CLI itself hands its login over.
    Export,
    /// The account would start signed out.
    Nothing,
    /// An account of this provider already has the name.
    Registered,
    /// An account of another provider has the name.
    NameTaken(ProviderKind),
}

impl ImportSource {
    pub(crate) const fn can_be_imported(self) -> bool {
        !matches!(self, Self::Registered | Self::NameTaken(_))
    }
}

/// An installed CLI as the dashboard offers to import it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportCandidate {
    pub(crate) provider: ProviderKind,
    /// The name the account would have.
    pub(crate) id: AccountId,
    pub(crate) source: ImportSource,
    /// A profile left from before under the name holds a login, which importing would
    /// write over.
    pub(crate) replaces_login: bool,
}

/// What became of one imported account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Imported {
    pub(crate) id: AccountId,
    /// It cannot be used until it is signed in.
    pub(crate) needs_login: bool,
}

fn discover(app: &App) -> Vec<DiscoveredAgent> {
    HostDiscovery.discover_all(&app.paths.home_dir, env::var_os("PATH").as_deref())
}

/// The installed CLIs, without changing anything.
pub(crate) fn candidates(app: &App) -> Vec<ImportCandidate> {
    discover(app)
        .into_iter()
        .map(|agent| {
            let adapter = AdapterRegistry.adapter_for(agent.provider);
            let account = AccountConfig::new(
                agent.default_account_id.clone(),
                agent.provider,
                AccountLabel::default(),
            );
            let source = match app.config.find_account(&account.id) {
                Some(owner) if owner.provider == agent.provider => ImportSource::Registered,
                Some(owner) => ImportSource::NameTaken(owner.provider),
                None if adapter
                    .auth_flow()
                    .and_then(AuthFlow::credential_transfer)
                    .is_some() =>
                {
                    ImportSource::Export
                }
                // Files copied for an agent that still asks to sign in hold no login.
                None if agent.existing_file_count() > 0 && !agent.requires_relogin => {
                    ImportSource::Files(agent.existing_file_count())
                }
                None => ImportSource::Nothing,
            };
            let profile = adapter.build_environment(&account, &app.paths.profiles_dir);
            ImportCandidate {
                provider: agent.provider,
                id: account.id,
                source,
                // A profile that cannot be inspected is not marked by default either.
                replaces_login: source.can_be_imported()
                    && adapter.holds_login(&profile).unwrap_or(true),
            }
        })
        .collect()
}

/// Imports the CLIs of `providers` the way `toly import` does, keeping the originals and
/// leaving registered accounts as they are. A saved login is written over: whoever chose
/// the providers was shown which of them do that, and those start unmarked.
pub(crate) fn import_only(
    app: &mut App,
    providers: Vec<ProviderKind>,
    out: &mut dyn Write,
) -> Result<Vec<Imported>> {
    if providers.is_empty() {
        return Ok(Vec::new());
    }
    let import = ImportRequest {
        include: providers,
        exclude: Vec::new(),
        dry_run: false,
        refresh: false,
        originals: MigrationMode::Copy,
        saved_logins: SavedLogins::Replace,
        priority: DEFAULT_ACCOUNT_PRIORITY,
    };
    let mut imported = Vec::new();
    app.with_current_config(|locked| {
        imported = import.run_with(locked, out)?;
        Ok(())
    })?;
    Ok(imported)
}

impl ImportRequest {
    /// The account `agent` would be imported into, or `None` after telling why it is
    /// left alone.
    fn choose(
        &self,
        app: &App,
        agent: &DiscoveredAgent,
        out: &mut dyn Write,
    ) -> Result<Option<Chosen>> {
        let existing = app.config.find_account(&agent.default_account_id);
        if let Some(existing) = existing {
            if existing.provider != agent.provider {
                writeln!(
                    out,
                    "Skipping '{}': ID already belongs to {}",
                    existing.id, existing.provider
                )?;
                return Ok(None);
            }
            if !self.refresh {
                writeln!(
                    out,
                    "Skipping '{}': already configured (use --refresh to copy credentials again)",
                    existing.id
                )?;
                return Ok(None);
            }
        }
        let account = existing.cloned().unwrap_or_else(|| {
            let mut account = AccountConfig::new(
                agent.default_account_id.clone(),
                agent.provider,
                format!("{} (imported)", agent.provider)
                    .parse()
                    .expect("a provider name has no control characters"),
            );
            account.priority = self.priority;
            account
        });

        let adapter = AdapterRegistry.adapter_for(agent.provider);
        let profile = adapter.build_environment(&account, &app.paths.profiles_dir);
        // Copying writes over what an account removed without `--purge` left. A profile
        // that cannot be inspected may hold a login too.
        if existing.is_none()
            && self.saved_logins == SavedLogins::Keep
            && adapter.holds_login(&profile).unwrap_or(true)
        {
            writeln!(
                out,
                "Skipping '{}': a login is saved in {}, left from an earlier account; \
                 importing would write over it (use --replace-login to do so)",
                account.id,
                profile.profile_dir.display()
            )?;
            return Ok(None);
        }
        Ok(Some(Chosen {
            registered: existing.is_some(),
            account,
            profile,
        }))
    }

    fn run_with(&self, app: &mut App, out: &mut dyn Write) -> Result<Vec<Imported>> {
        let discovered: Vec<_> = discover(app)
            .into_iter()
            .filter(|agent| self.include.is_empty() || self.include.contains(&agent.provider))
            .filter(|agent| !self.exclude.contains(&agent.provider))
            .collect();

        if discovered.is_empty() {
            writeln!(
                out,
                "No matching installed AI CLI agents found. Check PATH or add an account with `toly add <provider> [id]`."
            )?;
            return Ok(Vec::new());
        }

        let mut imported = Vec::new();
        for agent in &discovered {
            let Some(Chosen {
                account,
                profile: profile_env,
                registered,
            }) = self.choose(app, agent, out)?
            else {
                continue;
            };

            if self.dry_run {
                write_preview(agent, &profile_env, self.originals, out)?;
                continue;
            }

            let summary = agent
                .apply(&profile_env, &app.paths.home_dir, self.originals)
                .with_context(|| format!("failed to import {}", agent.provider))?;
            summary.notices.iter().for_each(notice::tell);

            if !registered {
                app.config
                    .connect_account(account, Utc::now(), Coat::shade_count);
                app.save_config()?;
            }
            let adapter = AdapterRegistry.adapter_for(agent.provider);

            writeln!(
                out,
                "Imported '{}' ({}) -> {} ({} file(s) copied, {} host auth file(s) moved)",
                agent.default_account_id,
                agent.provider,
                profile_env.profile_dir.display(),
                summary.copied_files,
                summary.removed_source_files
            )?;
            writeln!(out, "  update-safety: {}", agent.update_safety_note)?;
            let transferred = adapter
                .auth_flow()
                .and_then(AuthFlow::credential_transfer)
                .map(|transfer| {
                    transfer_credentials(
                        agent.provider,
                        transfer,
                        &agent.binary_path,
                        &profile_env,
                        &app.paths.home_dir,
                    )
                });
            let transfer_failed = matches!(transferred, Some(Err(_)));
            let credentials_transferred = report_transfer(agent.provider, transferred, out)?;
            let needs_login = summary.requires_relogin && !credentials_transferred;
            if needs_login {
                writeln!(out, "  next: run `toly login {}`", agent.default_account_id)?;
            }
            imported.push(Imported {
                id: agent.default_account_id.clone(),
                needs_login: needs_login || transfer_failed,
            });
        }
        Ok(imported)
    }
}

/// Reports a credential transfer, if the provider has one, and whether it succeeded. A
/// failure only warns: the user can still sign in.
fn report_transfer(
    provider: ProviderKind,
    transferred: Option<Result<()>>,
    out: &mut dyn Write,
) -> Result<bool> {
    match transferred {
        Some(Ok(())) => {
            writeln!(out, "  credentials: exported from host and imported")?;
            Ok(true)
        }
        Some(Err(err)) => {
            notice::tell(format_args!(
                "{provider} credential transfer failed: {err:#}"
            ));
            Ok(false)
        }
        None => Ok(false),
    }
}

fn write_preview(
    agent: &DiscoveredAgent,
    profile: &ProfileEnvironment,
    mode: MigrationMode,
    out: &mut dyn Write,
) -> Result<()> {
    writeln!(
        out,
        "[dry-run] {} -> account '{}' (binary: {}, {} credential/config file(s) found)",
        agent.provider,
        agent.default_account_id,
        agent.binary_path.display(),
        agent.existing_file_count()
    )?;
    let root = match profile.strategy {
        IsolationStrategy::NativeEnvVar { .. } => profile.profile_dir.clone(),
        IsolationStrategy::FakeHome { .. } => profile.profile_dir.join(FAKE_HOME_SUBDIR),
    };
    for file in agent.files.iter().filter(|file| file.exists) {
        let action = if mode == MigrationMode::MoveAuth && file.removable_on_move {
            "copy, then remove source"
        } else {
            "copy; keep source"
        };
        writeln!(
            out,
            "  {} -> {} ({action})",
            file.source_path.display(),
            root.join(&file.dest_rel).display()
        )?;
    }
    writeln!(out, "  update-safety: {}", agent.update_safety_note)?;
    if agent.requires_relogin {
        writeln!(
            out,
            "  note: run `toly login {}` after import",
            agent.default_account_id
        )?;
    }
    Ok(())
}
