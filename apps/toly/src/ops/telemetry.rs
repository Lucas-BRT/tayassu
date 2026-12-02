//! Shared telemetry collection for the CLI and dashboard.

use crate::app::App;
use chrono::Utc;
use toly_core::{AccountId, AccountTelemetrySummary};
use toly_providers::AdapterRegistry;
use toly_store::{AppConfig, TelemetryStore, XdgPaths};
use toly_usage::{DEFAULT_MAX_TELEMETRY_SESSIONS, collect_account_telemetry};
use tracing::debug;

/// Collects local telemetry summaries for all configured accounts, or one named account.
#[must_use]
pub(crate) fn collect_telemetry(
    app: &App,
    account_filter: Option<&AccountId>,
    max_sessions: usize,
) -> Vec<AccountTelemetrySummary> {
    collect_telemetry_for(&app.config, &app.paths, account_filter, max_sessions)
}

/// Collects local telemetry summaries from owned `config` and `paths` (safe for background threads).
#[must_use]
pub(crate) fn collect_telemetry_for(
    config: &AppConfig,
    paths: &XdgPaths,
    account_filter: Option<&AccountId>,
    max_sessions: usize,
) -> Vec<AccountTelemetrySummary> {
    let mut summaries: Vec<AccountTelemetrySummary> = config
        .accounts
        .iter()
        .filter(|account| account_filter.is_none_or(|id| &account.id == id))
        .map(|account| {
            let profile = AdapterRegistry
                .adapter_for(account.provider)
                .build_environment(account, &paths.profiles_dir);
            collect_account_telemetry(account, &profile, max_sessions)
        })
        .collect();
    summaries.sort_by(|a, b| {
        b.turns
            .cmp(&a.turns)
            .then_with(|| a.account_id.as_str().cmp(b.account_id.as_str()))
    });
    if !summaries.is_empty()
        && let Err(err) = TelemetryStore::update_locked(&paths.telemetry_file, |store| {
            store.record_accounts(&summaries, Utc::now())
        })
    {
        debug!(%err, path = %paths.telemetry_file.display(), "failed to persist telemetry history");
    }
    summaries
}

/// Default session cap used by the dashboard telemetry views.
#[must_use]
pub(crate) const fn default_max_sessions() -> usize {
    DEFAULT_MAX_TELEMETRY_SESSIONS
}
