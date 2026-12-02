//! Observe and adaptive BRT compaction evaluation before resuming a session.

use crate::run::session::Console;
use chrono::Utc;
use std::path::Path;
use toly_core::{
    AccountConfig, AutocompactMode, BrtConfig, CompactionDecision, DEFAULT_BRT_REMAINING_TURNS,
    ResumeMode, SessionId, SessionTelemetrySummary,
};
use toly_providers::{CompactionRequest, ProfileEnvironment, ProviderAdapter};
use toly_store::{AppConfig, ProjectConfig, resolve_autocompact_mode};
use toly_usage::collect_account_telemetry;
use tracing::{debug, info};

/// Maximum newest sessions scanned when evaluating BRT before a resume launch.
const RESUME_TELEMETRY_SCAN_LIMIT: usize = 5;

/// Evaluates BRT on the target session when `AutocompactMode` is `Observe` or `Adaptive`,
/// and requests external compaction when `Adaptive` recommends it and the provider supports it.
pub(crate) fn evaluate_before_resume(
    config: &AppConfig,
    project: Option<&ProjectConfig>,
    account: &AccountConfig,
    profile: &ProfileEnvironment,
    adapter: &dyn ProviderAdapter,
    executable: &Path,
    resume: Option<&ResumeMode>,
) {
    let Some(resume_mode) = resume else {
        return;
    };
    let resolved = resolve_autocompact_mode(
        &config.autocompact,
        project.and_then(|proj| proj.autocompact.as_ref()),
        None,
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
    let Some(decision) = session.evaluate_brt(
        Utc::now(),
        DEFAULT_BRT_REMAINING_TURNS,
        &BrtConfig::default(),
    ) else {
        return;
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
                    Ok(outcome) => debug!(?outcome, "external compaction attempt finished"),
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
}
