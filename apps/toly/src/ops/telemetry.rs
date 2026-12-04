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
use tracing::{debug, warn};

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
    let ledger = TelemetryLedger::for_telemetry_file(&paths.telemetry_file);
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
        if let Err(err) = TelemetryStore::update_locked(&paths.telemetry_file, |store| {
            let (_, entries) =
                store.record_accounts_with_quotas(&summaries, &statuses, &capture, now);
            if (!entries.is_empty() || !store.pending_ledger_entries.is_empty())
                && let Err(ledger_err) = store.record_and_flush_ledger(&ledger, entries)
            {
                warn!(
                    err = %ledger_err,
                    dir = %ledger.dir().display(),
                    pending = store.pending_ledger_entries.len(),
                    "failed to append telemetry ledger; queued for retry"
                );
            }
        }) {
            debug!(%err, path = %paths.telemetry_file.display(), "failed to persist telemetry history");
        }
    } else if TelemetryStore::load(&paths.telemetry_file)
        .is_ok_and(|store| !store.pending_ledger_entries.is_empty())
    {
        let _ = TelemetryStore::update_locked(&paths.telemetry_file, |store| {
            if let Err(ledger_err) = store.flush_pending_ledger(&ledger) {
                warn!(
                    err = %ledger_err,
                    dir = %ledger.dir().display(),
                    pending = store.pending_ledger_entries.len(),
                    "failed to flush pending telemetry ledger entries"
                );
            }
        });
    }
    summaries
}

/// Default session cap used by the dashboard telemetry views.
#[must_use]
pub(crate) const fn default_max_sessions() -> usize {
    DEFAULT_MAX_TELEMETRY_SESSIONS
}

#[cfg(test)]
mod tests {
    use super::collect_telemetry_for;
    use chrono::Utc;
    use std::fs;
    use tempfile::TempDir;
    use toly_core::{AccountConfig, AccountId, AccountLabel, ProviderKind};
    use toly_store::{AppConfig, TelemetryLedger, TelemetryStore, XdgPaths};

    #[test]
    fn collect_telemetry_recovers_pending_ledger_after_transient_failure() {
        let dir = TempDir::new().expect("tempdir");
        let paths = XdgPaths::under(dir.path());
        let id: AccountId = "claude-rec".parse().expect("account id");
        let mut config = AppConfig::default();
        config.accounts.push(AccountConfig::new(
            id.clone(),
            ProviderKind::Claude,
            AccountLabel::default(),
        ));

        let session_dir = paths.profiles_dir.join("claude/claude-rec/projects/proj");
        fs::create_dir_all(&session_dir).expect("mkdir projects");
        let ts = Utc::now().to_rfc3339();
        let line = format!(
            r#"{{"timestamp":"{ts}","message":{{"model":"claude-sonnet-4-6","usage":{{"input_tokens":500,"cache_creation_input_tokens":100,"cache_read_input_tokens":10000,"output_tokens":200}}}}}}"#
        );
        fs::write(session_dir.join("ses-rec.jsonl"), format!("{line}\n"))
            .expect("write transcript");

        // Block `telemetry-ledger/` so the initial telemetry collection queues the entry.
        let ledger = TelemetryLedger::for_telemetry_file(&paths.telemetry_file);
        fs::create_dir_all(paths.telemetry_file.parent().expect("state dir")).expect("state dir");
        fs::write(ledger.dir(), b"blocked").expect("block ledger");

        let summaries = collect_telemetry_for(&config, &paths, None, 10);
        assert_eq!(summaries.len(), 1);
        let queued = TelemetryStore::load(&paths.telemetry_file).expect("load telemetry");
        assert_ne!(queued.pending_ledger_entries.len(), 0);

        // Remove blocker and re-run collection with unchanged transcript: pending entries flush.
        fs::remove_file(ledger.dir()).expect("remove blocker");
        let _ = collect_telemetry_for(&config, &paths, None, 10);
        let recovered = TelemetryStore::load(&paths.telemetry_file).expect("reload telemetry");
        assert_eq!(recovered.pending_ledger_entries.len(), 0);
        assert_ne!(ledger.read_all().expect("read ledger").len(), 0);
    }
}
