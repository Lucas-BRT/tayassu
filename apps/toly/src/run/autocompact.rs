//! Observe BRT decisions and configure provider-native automatic compaction.

use crate::run::session::Console;
use chrono::Utc;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use toly_core::{
    AccountConfig, AutocompactMode, CompactionDecision, ModelTelemetryProfile, PlanKind,
    ResumeMode, SessionTelemetrySummary, TelemetryProvenance, model_profile_key,
};
use toly_providers::{ProfileEnvironment, ProviderAdapter};
use toly_store::{
    AppConfig, CompactionEventRecord, LedgerEntry, ObservedModelStats, ProjectConfig,
    TelemetryLedger, TelemetryStore, resolve_autocompact_mode, resolve_autocompact_mode_for_model,
};
use toly_usage::collect_account_telemetry;
use tracing::{debug, info};

/// Maximum newest sessions scanned when evaluating BRT before a resume launch.
const RESUME_TELEMETRY_SCAN_LIMIT: usize = 5;
/// Maximum time spent identifying a CLI for which calibration data already exists.
const VERSION_PROBE_TIMEOUT: Duration = Duration::from_secs(1);
/// Maximum captured bytes per stream from a CLI version probe.
const VERSION_PROBE_BYTES: u64 = 4096;

pub(crate) struct NativeCompactionLaunch<'a> {
    pub(crate) profile: &'a ProfileEnvironment,
    pub(crate) cwd: &'a Path,
    pub(crate) executable: &'a Path,
    pub(crate) resume: Option<&'a ResumeMode>,
    pub(crate) resumed_session: Option<&'a SessionTelemetrySummary>,
}

/// Computes provider-specific adaptive autocompact CLI arguments when `mode == Adaptive`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn adaptive_autocompact_args(
    config: &AppConfig,
    project: Option<&ProjectConfig>,
    account: &AccountConfig,
    cli_override: Option<AutocompactMode>,
    model: Option<&str>,
    adapter: &dyn ProviderAdapter,
    existing_args: &[String],
    telemetry_path: Option<&Path>,
    launch: &NativeCompactionLaunch<'_>,
) -> Vec<String> {
    let Some(rules) = adapter.launch_rules() else {
        return Vec::new();
    };
    let resumed_context = launch
        .resumed_session
        .and_then(|session| session.latest_context);
    if !rules.allows_autocompact_override(launch.profile, launch.cwd)
        || (launch.resume.is_some()
            && (resumed_context.is_none()
                || !rules.allows_autocompact_resume(launch.profile, existing_args)))
    {
        return Vec::new();
    }
    let configured_model = rules.autocompact_profile_model(launch.profile);
    let Some(model) = model
        .or_else(|| {
            launch
                .resumed_session
                .and_then(|session| session.model.as_deref())
        })
        .or(configured_model.as_deref())
    else {
        return Vec::new();
    };
    let resolved = resolve_autocompact_mode_for_model(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        cli_override,
        account.provider,
        &account.id,
        Some(model),
    );
    if resolved.effective != AutocompactMode::Adaptive {
        return Vec::new();
    }
    let Some(store) = telemetry_path.and_then(|path| TelemetryStore::load(path).ok()) else {
        return Vec::new();
    };
    let samples = store.native_compaction_observations(account.provider, model);
    if samples.clone().next().is_none() {
        return Vec::new();
    }
    let Some(version) = cli_version(launch) else {
        return Vec::new();
    };
    let (profile_cfg, _) = config.autocompact.resolve_model_profile_with_observed(
        account.provider,
        Some(model),
        store
            .models
            .get(&model_profile_key(account.provider, model)),
    );
    let Some(target) =
        profile_cfg.calibrated_native_limit(samples.filter(|sample| sample.cli_version == version))
    else {
        return Vec::new();
    };
    if resumed_context.is_some_and(|context| {
        context.context_tokens >= target
            || context.context_window != Some(profile_cfg.context_window)
    }) {
        return Vec::new();
    }
    let extra = rules.autocompact_window_args(existing_args, target);
    if !extra.is_empty() {
        info!(account = %account.id, ?extra, "injected adaptive autocompact launch options");
    }
    extra
}

/// Persists calibration learned during the launch, including launches without a status line.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_native_compactions_after_exit(
    config: &AppConfig,
    project: Option<&ProjectConfig>,
    account: &AccountConfig,
    cli_override: Option<AutocompactMode>,
    profile: &ProfileEnvironment,
    started_at: chrono::DateTime<Utc>,
    telemetry_path: &Path,
) {
    let mode = resolve_autocompact_mode(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        cli_override,
        account.provider,
        &account.id,
    );
    if !mode.effective.collects_telemetry() {
        return;
    }
    let summary = collect_account_telemetry(account, profile, RESUME_TELEMETRY_SCAN_LIMIT);
    let mut sessions = summary
        .recent_sessions
        .iter()
        .filter(|session| {
            !session.native_compactions.is_empty()
                && session.last_activity.is_some_and(|time| time >= started_at)
        })
        .peekable();
    if sessions.peek().is_none() {
        return;
    }
    let now = Utc::now();
    if let Err(error) = TelemetryStore::update_locked(telemetry_path, |store| {
        for session in sessions {
            store.record_session_snapshot(&account.id, account.provider, session, now);
        }
    }) {
        debug!(%error, "failed to store native compaction observations");
    }
}

fn cli_version(launch: &NativeCompactionLaunch<'_>) -> Option<String> {
    let mut command = Command::new(launch.executable);
    command.arg("--version").current_dir(launch.cwd);
    launch.profile.apply_to_command(&mut command);
    let output = toly_providers::process::run_bounded_output(
        &mut command,
        VERSION_PROBE_TIMEOUT,
        VERSION_PROBE_BYTES,
        "provider CLI version",
        &Console,
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .find(|part| part.starts_with(|ch: char| ch.is_ascii_digit()) && part.contains('.'))
        .map(str::to_owned)
}

fn observed_stats_for(
    telemetry_path: Option<&Path>,
    provider: toly_core::ProviderKind,
    model: Option<&str>,
) -> Option<ObservedModelStats> {
    let path = telemetry_path?;
    let model_name = model?;
    TelemetryStore::load(path)
        .ok()?
        .models
        .get(&model_profile_key(provider, model_name))
        .cloned()
}

/// Records the BRT decision for a resumed session. The provider compacts natively.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_before_resume(
    config: &AppConfig,
    project: Option<&ProjectConfig>,
    account: &AccountConfig,
    cli_override: Option<AutocompactMode>,
    profile: &ProfileEnvironment,
    resume: Option<&ResumeMode>,
    telemetry_path: Option<&Path>,
) -> Option<SessionTelemetrySummary> {
    let resume_mode = resume?;
    let resolved_base = resolve_autocompact_mode(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        cli_override,
        account.provider,
        &account.id,
    );
    let prefix = format!("{}/", account.provider);
    let any_model_collects = cli_override.is_none()
        && config.autocompact.models.iter().any(|(key, ovr)| {
            key.starts_with(&prefix) && ovr.mode.is_some_and(AutocompactMode::collects_telemetry)
        });
    if !resolved_base.effective.collects_telemetry() && !any_model_collects {
        return None;
    }

    let summary = collect_account_telemetry(account, profile, RESUME_TELEMETRY_SCAN_LIMIT);
    let session = target_session(&summary.recent_sessions, resume_mode)?;
    let resolved = resolve_autocompact_mode_for_model(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        cli_override,
        account.provider,
        &account.id,
        session.model.as_deref(),
    );
    if !resolved.effective.collects_telemetry() {
        return Some(session.clone());
    }
    let observed = observed_stats_for(telemetry_path, account.provider, session.model.as_deref());
    let (profile_cfg, _) = config.autocompact.resolve_model_profile_with_observed(
        account.provider,
        session.model.as_deref(),
        observed.as_ref(),
    );
    let now = Utc::now();
    let Some(decision) = session.evaluate_brt_with_profile(now, &profile_cfg) else {
        return Some(session.clone());
    };

    match decision {
        CompactionDecision::Compact {
            expected_delta_units,
            break_even_turns,
            cache_cold,
        } => {
            info!(
                account = %account.id,
                session = %session.session_id,
                mode = %resolved.effective,
                expected_delta_units,
                break_even_turns,
                cache_cold,
                "BRT recommends compaction before resume"
            );
        }
        CompactionDecision::Defer {
            reason,
            break_even_turns,
            ..
        } => {
            debug!(
                account = %account.id,
                session = %session.session_id,
                mode = %resolved.effective,
                ?reason,
                ?break_even_turns,
                "BRT deferred compaction before resume"
            );
        }
    }

    if let Some(path) = telemetry_path {
        record_autocompact_event(
            path,
            now,
            account,
            session,
            resolved.effective,
            decision,
            &profile_cfg,
            false,
        );
    }
    Some(session.clone())
}

#[allow(clippy::too_many_arguments)]
fn record_autocompact_event(
    path: &Path,
    now: chrono::DateTime<Utc>,
    account: &AccountConfig,
    session: &SessionTelemetrySummary,
    mode: AutocompactMode,
    decision: CompactionDecision,
    profile_cfg: &ModelTelemetryProfile,
    external_triggered: bool,
) {
    let event = build_compaction_event(
        now,
        account,
        session,
        mode,
        decision,
        profile_cfg,
        external_triggered,
    );
    let capture = crate::ops::telemetry::capture_context();
    let provenance = TelemetryProvenance {
        toly_version: capture.toly_version,
        harness_version: session.harness_version.clone(),
        parser_revision: session.parser_revision,
        machine_id: capture.machine_id,
        plan_kind: PlanKind::infer(account.provider, session.reported_cost_usd.is_some()),
        captured_at: now,
    };
    let ledger_entry = LedgerEntry::CompactionEvent {
        provenance,
        event: event.clone(),
    };
    let ledger = TelemetryLedger::for_telemetry_file(path);
    if let Err(err) = TelemetryStore::update_locked(path, |store| {
        store.record_session_snapshot(&account.id, account.provider, session, now);
        store.record_compaction_event(event);
        if let Err(ledger_err) = store.record_and_flush_ledger(&ledger, vec![ledger_entry]) {
            tracing::warn!(
                err = %ledger_err,
                dir = %ledger.dir().display(),
                pending = store.pending_ledger_entries.len(),
                "failed to append compaction event to ledger; queued for retry"
            );
        }
    }) {
        debug!(%err, path = %path.display(), "failed to persist autocompact event");
    }
}

pub(crate) fn build_compaction_event(
    now: chrono::DateTime<Utc>,
    account: &AccountConfig,
    session: &SessionTelemetrySummary,
    mode: AutocompactMode,
    decision: CompactionDecision,
    profile_cfg: &ModelTelemetryProfile,
    external_triggered: bool,
) -> CompactionEventRecord {
    let (decision_label, expected_delta_units, break_even_turns, cache_cold) = match decision {
        CompactionDecision::Compact {
            expected_delta_units,
            break_even_turns,
            cache_cold,
        } => (
            if external_triggered {
                "triggered"
            } else {
                "compact"
            },
            expected_delta_units,
            Some(break_even_turns),
            cache_cold,
        ),
        CompactionDecision::Defer {
            expected_delta_units,
            break_even_turns,
            cache_cold,
            ..
        } => ("defer", expected_delta_units, break_even_turns, cache_cold),
    };
    CompactionEventRecord {
        timestamp: now,
        account_id: account.id.clone(),
        provider: account.provider,
        model: session.model.clone(),
        session_id: session.session_id.clone(),
        mode,
        context_tokens: session.latest_context.map_or(0, |ctx| ctx.context_tokens),
        context_window: session.latest_context.and_then(|ctx| ctx.context_window),
        decision: decision_label.to_owned(),
        expected_delta_units,
        estimated_savings_usd: decision.estimated_savings_usd(profile_cfg),
        break_even_turns,
        cache_cold,
        external_triggered,
    }
}

fn target_session<'a>(
    sessions: &'a [SessionTelemetrySummary],
    resume: &ResumeMode,
) -> Option<&'a SessionTelemetrySummary> {
    match resume {
        ResumeMode::Last => sessions.first(),
        ResumeMode::Id(id) => sessions.iter().find(|ses| {
            ses.session_id == id.as_str()
                || (ses.session_id.starts_with("rollout-")
                    && ses
                        .session_id
                        .strip_suffix(id.as_str())
                        .is_some_and(|prefix| prefix.ends_with('-')))
        }),
        ResumeMode::Picker => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_session_matches_last_or_specific_id() {
        let sessions = vec![
            SessionTelemetrySummary {
                session_id: "ses_new".to_owned(),
                ..SessionTelemetrySummary::default()
            },
            SessionTelemetrySummary {
                session_id: "ses_old".to_owned(),
                ..SessionTelemetrySummary::default()
            },
        ];
        assert_eq!(
            target_session(&sessions, &ResumeMode::Last).map(|s| s.session_id.as_str()),
            Some("ses_new")
        );
        let id = toly_core::SessionId::parse("ses_old").expect("valid");
        assert_eq!(
            target_session(&sessions, &ResumeMode::Id(id)).map(|s| s.session_id.as_str()),
            Some("ses_old")
        );
    }

    #[test]
    fn only_triggered_outcome_sets_external_triggered_flag() {
        use toly_core::{AccountId, ContextOccupancy, ModelTelemetryProfile, ProviderKind};

        let account = AccountConfig::new(
            "codex-main".parse::<AccountId>().expect("id"),
            ProviderKind::Codex,
            "Codex".parse().expect("label"),
        );
        let session = SessionTelemetrySummary {
            session_id: "ses-1".to_owned(),
            model: Some("gpt-6.2-sol".to_owned()),
            latest_context: Some(ContextOccupancy {
                context_tokens: 120_000,
                context_window: Some(475_000),
            }),
            ..SessionTelemetrySummary::default()
        };
        let decision = CompactionDecision::Compact {
            expected_delta_units: 20_000.0,
            break_even_turns: 4.5,
            cache_cold: false,
        };
        let profile_cfg = ModelTelemetryProfile::default();
        let now = Utc::now();

        let triggered = build_compaction_event(
            now,
            &account,
            &session,
            AutocompactMode::Adaptive,
            decision,
            &profile_cfg,
            true,
        );
        assert_eq!(triggered.decision, "triggered");
        assert!(triggered.external_triggered);

        let not_triggered = build_compaction_event(
            now,
            &account,
            &session,
            AutocompactMode::Adaptive,
            decision,
            &profile_cfg,
            false,
        );
        assert_eq!(not_triggered.decision, "compact");
        assert!(!not_triggered.external_triggered);
    }
}
