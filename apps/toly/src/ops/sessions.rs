//! Listing and resolving resumable sessions across all configured accounts.

use crate::run::routing::RunRequest;
use anyhow::{Result, bail};
use std::cmp::Reverse;
use std::path::PathBuf;
use toly_core::{AccountConfig, AccountId, ProviderKind, ResumeMode};
use toly_providers::process::{Caller, account_executable};
use toly_providers::{AdapterRegistry, ProviderSession, SessionQuery, SessionState};
use toly_store::{AppConfig, RuntimeState, XdgPaths};

/// Default maximum sessions read per account when listing.
pub(crate) const DEFAULT_SESSION_LIMIT: usize = 20;

/// Filter controlling which accounts and directories are scanned for sessions.
#[derive(Debug, Clone)]
pub(crate) struct SessionFilter {
    pub(crate) provider: Option<ProviderKind>,
    pub(crate) account: Option<AccountId>,
    pub(crate) directory: Option<PathBuf>,
    pub(crate) limit_per_account: usize,
}

impl SessionFilter {
    pub(crate) fn for_directory(directory: Option<PathBuf>) -> Self {
        Self {
            provider: None,
            account: None,
            directory,
            limit_per_account: DEFAULT_SESSION_LIMIT,
        }
    }
}

/// One resumable session paired with the account that owns it and its live PID count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedSession {
    pub(crate) account_id: AccountId,
    pub(crate) provider: ProviderKind,
    pub(crate) session: ProviderSession,
    pub(crate) account_active_pids: u32,
}

impl ListedSession {
    /// Live activity state of this session (`Active`, `LikelyActive`, or `Saved`).
    #[must_use]
    pub(crate) const fn state(&self) -> SessionState {
        self.session.state
    }
}

/// Aggregated session listing across matching accounts, newest first.
#[derive(Debug, Clone, Default)]
pub(crate) struct SessionScanReport {
    pub(crate) sessions: Vec<ListedSession>,
    pub(crate) warnings: Vec<(AccountId, String)>,
}

/// Scans matching enabled accounts for resumable sessions.
pub(crate) fn list_sessions(
    config: &AppConfig,
    state: &RuntimeState,
    paths: &XdgPaths,
    filter: &SessionFilter,
    caller: &dyn Caller,
) -> SessionScanReport {
    let eligible: Vec<&AccountConfig> = config
        .accounts
        .iter()
        .filter(|account| account.enabled)
        .filter(|account| filter.provider.is_none_or(|p| account.provider == p))
        .filter(|account| filter.account.as_ref().is_none_or(|id| &account.id == id))
        .collect();

    let mut report = SessionScanReport::default();
    let per_account: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = eligible
            .iter()
            .map(|&account| {
                let active_pids = state
                    .status_for(&account.id)
                    .map_or(0, |status| status.sessions.count());
                scope.spawn(move || {
                    if caller.cancelled() {
                        return (
                            account.id.clone(),
                            account.provider,
                            active_pids,
                            Ok(Vec::new()),
                        );
                    }
                    let adapter = AdapterRegistry.adapter_for(account.provider);
                    let Some(catalog) = adapter.session_catalog() else {
                        return (
                            account.id.clone(),
                            account.provider,
                            active_pids,
                            Ok(Vec::new()),
                        );
                    };
                    let executable = account_executable(account, &paths.home_dir);
                    let profile = adapter.build_environment(account, &paths.profiles_dir);
                    let query = SessionQuery {
                        executable: &executable,
                        profile: &profile,
                        directory: filter.directory.as_deref(),
                        limit: filter.limit_per_account,
                        caller,
                    };
                    let res = catalog.list_sessions(&query);
                    (account.id.clone(), account.provider, active_pids, res)
                })
            })
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().ok())
            .collect()
    });

    for (account_id, provider, account_active_pids, res) in per_account {
        match res {
            Ok(items) => {
                for session in items {
                    report.sessions.push(ListedSession {
                        account_id: account_id.clone(),
                        provider,
                        session,
                        account_active_pids,
                    });
                }
            }
            Err(err) => report.warnings.push((account_id, err.to_string())),
        }
    }

    report
        .sessions
        .sort_by_key(|item| Reverse(item.session.updated_at));
    report
}

/// Builds a [`RunRequest`] that resumes `listed` on its owning account.
#[must_use]
pub(crate) fn resume_request_for(listed: &ListedSession, extra_args: Vec<String>) -> RunRequest {
    RunRequest {
        account: Some(listed.account_id.clone()),
        provider: Some(listed.provider),
        chain: None,
        model: None,
        policy: None,
        autocompact: None,
        dry_run: false,
        require_quota: false,
        failover: false,
        resume: Some(ResumeMode::Id(listed.session.id.clone())),
        args: extra_args,
    }
}

/// Resolves `--last` / `-c` for `toly resume`: uses the named target directly, or finds
/// the most recent session in `filter.directory` across all configured accounts.
pub(crate) fn resolve_last_session(
    config: &AppConfig,
    state: &RuntimeState,
    paths: &XdgPaths,
    filter: &SessionFilter,
    extra_args: Vec<String>,
    caller: &dyn Caller,
) -> Result<RunRequest> {
    if filter.account.is_some() || filter.provider.is_some() {
        return Ok(RunRequest {
            account: filter.account.clone(),
            provider: filter.provider,
            chain: None,
            model: None,
            policy: None,
            autocompact: None,
            dry_run: false,
            require_quota: false,
            failover: false,
            resume: Some(ResumeMode::Last),
            args: extra_args,
        });
    }

    let report = list_sessions(config, state, paths, filter, caller);
    if let Some(newest) = report.sessions.first() {
        return Ok(resume_request_for(newest, extra_args));
    }

    let scope = filter.directory.as_ref().map_or_else(
        || "any folder".to_owned(),
        |dir| format!("'{}'", dir.display()),
    );
    bail!("no resumable session found in {scope}; pass a provider, account, or --all")
}
