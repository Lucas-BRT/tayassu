//! Shared telemetry collection for the CLI and dashboard.

use crate::app::App;
use chrono::Utc;
use std::collections::BTreeMap;
use std::fs;
use toly_core::{AccountId, AccountTelemetrySummary, TelemetryProvenance};
use toly_providers::AdapterRegistry;
use toly_store::{
    AppConfig, RuntimeState, TelemetryCaptureContext, TelemetryLedger, TelemetryStore, XdgPaths,
};
use toly_usage::{DEFAULT_MAX_TELEMETRY_SESSIONS, collect_account_telemetry};
use tracing::debug;

/// Path on Linux holding the local hostname for anonymous machine fingerprinting.
const ETC_HOSTNAME_PATH: &str = "/etc/hostname";

/// Builds provenance capture metadata for the running `toly` binary and host.
#[must_use]
pub(crate) fn capture_context() -> TelemetryCaptureContext {
    let hostname = std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| fs::read_to_string(ETC_HOSTNAME_PATH).ok());
    TelemetryCaptureContext {
        toly_version: env!("CARGO_PKG_VERSION").to_owned(),
        machine_id: hostname
            .as_deref()
            .and_then(TelemetryProvenance::machine_fingerprint),
    }
}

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
    if !summaries.is_empty() {
        let statuses: BTreeMap<_, _> = RuntimeState::load(&paths.state_file)
            .map(|state| {
                state
                    .statuses
                    .into_iter()
                    .map(|status| (status.account_id.clone(), status))
                    .collect()
            })
            .unwrap_or_default();
        let capture = capture_context();
        let now = Utc::now();
        match TelemetryStore::update_locked(&paths.telemetry_file, |store| {
            store.record_accounts_with_quotas(&summaries, &statuses, &capture, now)
        }) {
            Ok((_, (_, entries))) if !entries.is_empty() => {
                let ledger = TelemetryLedger::for_telemetry_file(&paths.telemetry_file);
                if let Err(err) = ledger.append_entries(&entries) {
                    debug!(%err, dir = %ledger.dir().display(), "failed to append telemetry ledger");
                }
            }
            Ok(_) => {}
            Err(err) => {
                debug!(%err, path = %paths.telemetry_file.display(), "failed to persist telemetry history");
            }
        }
    }
    summaries
}

/// Default session cap used by the dashboard telemetry views.
#[must_use]
pub(crate) const fn default_max_sessions() -> usize {
    DEFAULT_MAX_TELEMETRY_SESSIONS
}
