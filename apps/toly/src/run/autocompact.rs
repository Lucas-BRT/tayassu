//! Observe and adaptive BRT compaction evaluation before resuming a session.

use crate::run::session::Console;
use chrono::{DateTime, Utc};
use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use toly_core::{
    AccountConfig, AutocompactMode, CompactionDecision, ModelTelemetryProfile, ResumeMode,
    SessionId, SessionTelemetrySummary, model_profile_key,
};
use toly_providers::{
    AdapterRegistry, CompactionOutcome, CompactionRequest, ProfileEnvironment, ProviderAdapter,
};
use toly_store::{
    AppConfig, CompactionEventRecord, ObservedModelStats, ProjectConfig, TelemetryStore,
    resolve_autocompact_mode,
};
use toly_usage::collect_account_telemetry;
use tracing::{debug, info};

/// Maximum newest sessions scanned when evaluating BRT before a resume launch.
const RESUME_TELEMETRY_SCAN_LIMIT: usize = 5;
/// Fallback window fraction (`85%`) when BRT does not specify an earlier warm trigger.
const ADAPTIVE_FALLBACK_WINDOW_PCT: u64 = 85;
/// Upper safety cap (`92%`) matching the native ceiling.
const ADAPTIVE_NATIVE_CAP_PCT: u64 = 92;
/// Poll interval for the live adaptive compaction watcher during interactive runs.
const LIVE_WATCH_INTERVAL: Duration = Duration::from_secs(15);

/// Background watcher that checks active session telemetry while an agent runs and
/// triggers non-disruptive control-socket compaction when `Adaptive` BRT recommends it.
pub(crate) struct LiveCompactionWatcher {
    stop_tx: mpsc::Sender<()>,
    handle: Option<JoinHandle<()>>,
}

impl LiveCompactionWatcher {
    /// Starts the watcher when effective mode is `Adaptive` and the provider supports live sockets.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        config: &AppConfig,
        project: Option<&ProjectConfig>,
        account: &AccountConfig,
        cli_override: Option<AutocompactMode>,
        profile: &ProfileEnvironment,
        executable: &Path,
        started_at: DateTime<Utc>,
        telemetry_path: Option<&Path>,
    ) -> Option<Self> {
        let resolved = resolve_autocompact_mode(
            &config.autocompact,
            project.and_then(|proj| proj.autocompact.as_ref()),
            cli_override,
            account.provider,
            &account.id,
        );
        if resolved.effective != AutocompactMode::Adaptive {
            return None;
        }
        let supports_live = AdapterRegistry
            .adapter_for(account.provider)
            .compaction_control()
            .is_some_and(toly_providers::CompactionControl::supports_live_socket_compaction);
        if !supports_live {
            return None;
        }

        let (stop_tx, stop_rx) = mpsc::channel();
        let autocompact = config.autocompact.clone();
        let account = account.clone();
        let profile = profile.clone();
        let executable = executable.to_path_buf();
        let telemetry_path = telemetry_path.map(Path::to_path_buf);

        let handle = thread::spawn(move || {
            let mut last_attempted_turns: u64 = 0;
            loop {
                match stop_rx.recv_timeout(LIVE_WATCH_INTERVAL) {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {
                        poll_live_compaction(
                            &autocompact,
                            &account,
                            &profile,
                            &executable,
                            started_at,
                            telemetry_path.as_deref(),
                            &mut last_attempted_turns,
                        );
                    }
                }
            }
        });

        Some(Self {
            stop_tx,
            handle: Some(handle),
        })
    }
}

impl Drop for LiveCompactionWatcher {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn poll_live_compaction(
    autocompact: &toly_store::AutocompactSettings,
    account: &AccountConfig,
    profile: &ProfileEnvironment,
    executable: &Path,
    started_at: DateTime<Utc>,
    telemetry_path: Option<&Path>,
    last_attempted_turns: &mut u64,
) {
    let summary = collect_account_telemetry(account, profile, 1);
    let Some(session) = summary.recent_sessions.first() else {
        return;
    };
    if session.turns <= *last_attempted_turns
        || session.last_activity.is_none_or(|ts| ts < started_at)
    {
        return;
    }
    let observed = observed_stats_for(telemetry_path, account.provider, session.model.as_deref());
    let (profile_cfg, _) = autocompact.resolve_model_profile_with_observed(
        account.provider,
        session.model.as_deref(),
        observed.as_ref(),
    );
    let now = Utc::now();
    let Some(decision) = session.evaluate_brt_with_profile(now, &profile_cfg) else {
        return;
    };
    let CompactionDecision::Compact { .. } = decision else {
        return;
    };
    let Some(session_id) = extract_thread_session_id(&session.session_id) else {
        return;
    };
    let adapter = AdapterRegistry.adapter_for(account.provider);
    let Some(control) = adapter.compaction_control() else {
        return;
    };
    let req = CompactionRequest {
        executable,
        profile,
        session_id: &session_id,
        caller: &Console,
    };
    *last_attempted_turns = session.turns;
    let triggered = match control.trigger_live_compaction(&req) {
        Ok(CompactionOutcome::Triggered) => {
            info!(account = %account.id, session = %session.session_id, "live compaction confirmed");
            true
        }
        Ok(CompactionOutcome::NotSupported { reason }) => {
            tracing::debug!(account = %account.id, session = %session.session_id, reason, "live compaction declined");
            false
        }
        Err(error) => {
            tracing::debug!(account = %account.id, session = %session.session_id, %error, "live compaction could not be confirmed");
            false
        }
    };
    if let Some(path) = telemetry_path {
        record_autocompact_event(
            path,
            now,
            account,
            session,
            AutocompactMode::Adaptive,
            decision,
            &profile_cfg,
            triggered,
        );
    }
}

fn extract_thread_session_id(raw: &str) -> Option<SessionId> {
    if raw.starts_with("rollout-") && raw.len() > 36 {
        let tail = &raw[raw.len() - 36..];
        if tail.bytes().filter(|&b| b == b'-').count() == 4
            && let Ok(id) = SessionId::parse(tail)
        {
            return Some(id);
        }
    }
    SessionId::parse(raw).ok()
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
) -> Vec<String> {
    let resolved = resolve_autocompact_mode(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        cli_override,
        account.provider,
        &account.id,
    );
    if resolved.effective != AutocompactMode::Adaptive {
        return Vec::new();
    }
    let Some(rules) = adapter.launch_rules() else {
        return Vec::new();
    };
    let observed = observed_stats_for(telemetry_path, account.provider, model);
    let (profile_cfg, _) = config.autocompact.resolve_model_profile_with_observed(
        account.provider,
        model,
        observed.as_ref(),
    );
    let cap = profile_cfg
        .context_window
        .saturating_mul(ADAPTIVE_NATIVE_CAP_PCT)
        / 100;
    let target = profile_cfg
        .warm_trigger_tokens()
        .unwrap_or_else(|| {
            profile_cfg
                .context_window
                .saturating_mul(ADAPTIVE_FALLBACK_WINDOW_PCT)
                / 100
        })
        .min(cap);
    let extra = rules.autocompact_window_args(existing_args, target);
    if !extra.is_empty() {
        info!(account = %account.id, ?extra, "injected adaptive autocompact launch options");
    }
    extra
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

/// Evaluates BRT on the target session when `AutocompactMode` is `Observe` or `Adaptive`,
/// and requests external compaction when `Adaptive` recommends it and the provider supports it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn evaluate_before_resume(
    config: &AppConfig,
    project: Option<&ProjectConfig>,
    account: &AccountConfig,
    cli_override: Option<AutocompactMode>,
    profile: &ProfileEnvironment,
    adapter: &dyn ProviderAdapter,
    executable: &Path,
    resume: Option<&ResumeMode>,
    telemetry_path: Option<&Path>,
) {
    let Some(resume_mode) = resume else {
        return;
    };
    let resolved = resolve_autocompact_mode(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        cli_override,
        account.provider,
        &account.id,
    );
    if !resolved.effective.collects_telemetry() {
        return;
    }

    let summary = collect_account_telemetry(account, profile, RESUME_TELEMETRY_SCAN_LIMIT);
    let Some(session) = target_session(&summary.recent_sessions, resume_mode) else {
        return;
    };
    let observed = observed_stats_for(telemetry_path, account.provider, session.model.as_deref());
    let (profile_cfg, _) = config.autocompact.resolve_model_profile_with_observed(
        account.provider,
        session.model.as_deref(),
        observed.as_ref(),
    );
    let now = Utc::now();
    let Some(decision) = session.evaluate_brt_with_profile(now, &profile_cfg) else {
        return;
    };

    let mut external_triggered = false;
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
            if resolved.effective == AutocompactMode::Adaptive
                && let Some(control) = adapter.compaction_control()
                && control.supports_external_compaction()
                && let Ok(session_id) = SessionId::parse(&session.session_id)
            {
                let req = CompactionRequest {
                    executable,
                    profile,
                    session_id: &session_id,
                    caller: &Console,
                };
                match control.trigger_compaction(&req) {
                    Ok(CompactionOutcome::Triggered) => {
                        external_triggered = true;
                        info!(
                            account = %account.id,
                            session = %session.session_id,
                            "external compaction triggered before resume"
                        );
                    }
                    Ok(CompactionOutcome::NotSupported { reason }) => {
                        debug!(reason, "external compaction not supported for this session");
                    }
                    Err(err) => debug!(%err, "external compaction request failed"),
                }
            }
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
            external_triggered,
        );
    }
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
    if let Err(err) = TelemetryStore::update_locked(path, |store| {
        store.record_session_snapshot(&account.id, account.provider, session, now);
        store.record_compaction_event(event);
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
        ResumeMode::Id(id) => sessions
            .iter()
            .find(|ses| ses.session_id == id.as_str() || ses.session_id.starts_with(id.as_str())),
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
        let id = SessionId::parse("ses_old").expect("valid");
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

    #[test]
    fn cli_override_sets_autocompact_mode_above_or_below_config() {
        use toly_core::{AccountId, ProviderKind};
        use toly_providers::AdapterRegistry;

        let account = AccountConfig::new(
            "claude-work".parse::<AccountId>().expect("id"),
            ProviderKind::Claude,
            "Work".parse().expect("label"),
        );
        let adapter = AdapterRegistry.adapter_for(ProviderKind::Claude);

        let mut cfg = AppConfig::default();
        cfg.autocompact.mode = AutocompactMode::Adaptive;
        assert_ne!(
            adaptive_autocompact_args(
                &cfg,
                None,
                &account,
                None,
                None,
                adapter.as_ref(),
                &[],
                None,
            ),
            Vec::<String>::new()
        );
        assert_eq!(
            adaptive_autocompact_args(
                &cfg,
                None,
                &account,
                Some(AutocompactMode::Observe),
                None,
                adapter.as_ref(),
                &[],
                None,
            ),
            Vec::<String>::new()
        );

        cfg.autocompact.mode = AutocompactMode::Native;
        assert_ne!(
            adaptive_autocompact_args(
                &cfg,
                None,
                &account,
                Some(AutocompactMode::Adaptive),
                None,
                adapter.as_ref(),
                &[],
                None,
            ),
            Vec::<String>::new()
        );
    }

    #[test]
    fn live_watcher_starts_only_for_adaptive_live_socket_providers_and_extracts_rollout_id() {
        use toly_core::{AccountId, ProviderKind};
        use toly_providers::{IsolationStrategy, ProfileEnvironment};

        let claude = AccountConfig::new(
            "claude-work".parse::<AccountId>().expect("id"),
            ProviderKind::Claude,
            "Work".parse().expect("label"),
        );
        let codex = AccountConfig::new(
            "codex-work".parse::<AccountId>().expect("id"),
            ProviderKind::Codex,
            "Codex".parse().expect("label"),
        );
        let profile = ProfileEnvironment::new(
            std::path::PathBuf::from("/tmp/toly-watch-test"),
            IsolationStrategy::NativeEnvVar {
                var_name: "CODEX_HOME",
            },
        );

        let mut cfg = AppConfig::default();
        cfg.autocompact.mode = AutocompactMode::Adaptive;
        assert!(
            LiveCompactionWatcher::start(
                &cfg,
                None,
                &claude,
                None,
                &profile,
                Path::new("claude"),
                Utc::now(),
                None,
            )
            .is_none()
        );
        assert!(
            LiveCompactionWatcher::start(
                &cfg,
                None,
                &codex,
                Some(AutocompactMode::Observe),
                &profile,
                Path::new("codex"),
                Utc::now(),
                None,
            )
            .is_none()
        );

        let watcher = LiveCompactionWatcher::start(
            &cfg,
            None,
            &codex,
            None,
            &profile,
            Path::new("codex"),
            Utc::now(),
            None,
        )
        .expect("codex adaptive watcher");
        drop(watcher);

        let extracted = extract_thread_session_id(
            "rollout-2026-12-01T19-00-01-01a23442-f554-7b30-a605-bd5f8417fe6d",
        )
        .expect("uuid suffix");
        assert_eq!(extracted.as_str(), "01a23442-f554-7b30-a605-bd5f8417fe6d");
    }
}
