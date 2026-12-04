//! Shared quota-first autocompact calibration workflow used by both CLI and dashboard.

use crate::ops::telemetry::collect_telemetry_for;
use anyhow::{Context, Result};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use toly_core::{
    AccountId, AccountTelemetrySummary, AutocompactPreset, ModelCalibrationReport, ProviderKind,
    QuotaBurnSample, SessionTelemetrySummary, calibrate_model, default_model_profile,
};
use toly_store::{AppConfig, LedgerEntry, TelemetryLedger, TelemetryStore, XdgPaths};

/// Default session scan limit used during auto-calibration (wider than summary view to maximize
/// clean empirical sample size).
pub(crate) const CALIBRATION_SCAN_SESSIONS: usize = 100;

/// Aggregated calibration run across all discovered `<provider>/<model>` pairs.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct CalibrationBatchReport {
    pub(crate) preset: AutocompactPreset,
    pub(crate) scanned_accounts: usize,
    pub(crate) scanned_sessions: usize,
    pub(crate) quota_samples_loaded: usize,
    pub(crate) models: Vec<ModelCalibrationReport>,
}

/// Summary of applying a [`CalibrationBatchReport`] to `config.toml`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub(crate) struct CalibrationApplyOutcome {
    pub(crate) preset: AutocompactPreset,
    pub(crate) adaptive_models_applied: usize,
    pub(crate) native_models_kept: usize,
    pub(crate) stale_overrides_cleared: usize,
}

/// Scans live sessions + append-only ledger quota samples and calibrates every discovered model.
#[must_use]
pub(crate) fn calibrate_all(
    config: &AppConfig,
    paths: &XdgPaths,
    preset: AutocompactPreset,
    account_filter: Option<&AccountId>,
    max_sessions: usize,
) -> CalibrationBatchReport {
    let summaries = collect_telemetry_for(config, paths, account_filter, max_sessions);
    let quota_samples = load_quota_samples(paths);
    calibrate_from_summaries(&summaries, &quota_samples, preset)
}

/// Pure calibration over pre-collected account summaries and quota-burn samples.
#[must_use]
pub(crate) fn calibrate_from_summaries(
    summaries: &[AccountTelemetrySummary],
    quota_samples: &[QuotaBurnSample],
    preset: AutocompactPreset,
) -> CalibrationBatchReport {
    let mut grouped: BTreeMap<(ProviderKind, String), Vec<&SessionTelemetrySummary>> =
        BTreeMap::new();
    let mut overheads: BTreeMap<(ProviderKind, String), Vec<u64>> = BTreeMap::new();
    let mut scanned_sessions = 0usize;

    for account in summaries {
        let acct_overhead = {
            let tokens = account.static_overhead.total_fixed_tokens_est();
            (tokens > 0).then_some(tokens)
        };
        for session in &account.recent_sessions {
            scanned_sessions += 1;
            let Some(model) = session
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
            else {
                continue;
            };
            let key = (account.provider, model.to_owned());
            grouped.entry(key.clone()).or_default().push(session);
            if let Some(tokens) = acct_overhead {
                overheads.entry(key).or_default().push(tokens);
            }
        }
    }

    let mut models: Vec<ModelCalibrationReport> = grouped
        .into_iter()
        .map(|((provider, model), sessions)| {
            let base = default_model_profile(provider, Some(&model));
            let matching_samples: Vec<&QuotaBurnSample> = quota_samples
                .iter()
                .filter(|sample| {
                    sample.provider == provider
                        && sample
                            .model
                            .as_deref()
                            .is_some_and(|m| m.trim() == model.as_str())
                })
                .collect();
            let static_overhead = overheads.get(&(provider, model.clone())).and_then(|vals| {
                let mut sorted = vals.clone();
                sorted.sort_unstable();
                sorted.get(sorted.len() / 2).copied()
            });
            calibrate_model(
                provider,
                &model,
                &base,
                &sessions,
                &matching_samples,
                static_overhead,
                preset,
            )
        })
        .collect();

    models.sort_by_key(|m| (Reverse(m.metrics.clean_turns), m.model_key.clone()));

    CalibrationBatchReport {
        preset,
        scanned_accounts: summaries.len(),
        scanned_sessions,
        quota_samples_loaded: quota_samples.len(),
        models,
    }
}

/// Applies calibrated overrides from `report` atomically to `config.toml` and returns the updated
/// [`AppConfig`] along with counts of applied/kept models.
pub(crate) fn apply_calibration(
    paths: &XdgPaths,
    report: &CalibrationBatchReport,
) -> Result<(AppConfig, CalibrationApplyOutcome)> {
    AppConfig::update_locked(&paths.config_file, |cfg| {
        apply_calibration_to_config(cfg, report)
    })
    .with_context(|| {
        format!(
            "failed to persist calibrated autocompact settings to {}",
            paths.config_file.display()
        )
    })
}

/// Mutates an in-memory [`AppConfig`] with calibrated triggers from `report`.
pub(crate) fn apply_calibration_to_config(
    config: &mut AppConfig,
    report: &CalibrationBatchReport,
) -> CalibrationApplyOutcome {
    config.autocompact.preset = report.preset;
    let mut outcome = CalibrationApplyOutcome {
        preset: report.preset,
        ..CalibrationApplyOutcome::default()
    };

    for model in &report.models {
        if let Some(calibrated) = &model.calibrated_override {
            let entry = config
                .autocompact
                .models
                .entry(model.model_key.clone())
                .or_default();
            entry.warm_trigger_tokens = calibrated.warm_trigger_tokens;
            entry.cold_trigger_tokens = calibrated.cold_trigger_tokens;
            if let Some(window) = calibrated.context_window {
                entry.context_window = Some(window);
            }
            if let Some(ttl) = calibrated.cache_ttl_secs {
                entry.cache_ttl_secs = Some(ttl);
            }
            if let Some(rw) = calibrated.read_weight {
                entry.read_weight = Some(rw);
            }
            if let Some(ow) = calibrated.output_weight {
                entry.output_weight = Some(ow);
            }
            outcome.adaptive_models_applied += 1;
        } else {
            outcome.native_models_kept += 1;
            if let Some(existing) = config.autocompact.models.get_mut(&model.model_key) {
                let had_triggers = existing.warm_trigger_tokens.is_some()
                    || existing.cold_trigger_tokens.is_some();
                existing.warm_trigger_tokens = None;
                existing.cold_trigger_tokens = None;
                if had_triggers {
                    outcome.stale_overrides_cleared += 1;
                }
                if existing.is_empty() {
                    config.autocompact.models.remove(&model.model_key);
                }
            }
        }
    }

    outcome
}

fn load_quota_samples(paths: &XdgPaths) -> Vec<QuotaBurnSample> {
    let ledger = TelemetryLedger::for_telemetry_file(&paths.telemetry_file);
    if let Ok(entries) = ledger.read_all() {
        let samples: Vec<QuotaBurnSample> = entries
            .into_iter()
            .filter_map(|entry| match entry {
                LedgerEntry::QuotaBurn(sample) => Some(sample),
                LedgerEntry::SessionSnapshot { .. }
                | LedgerEntry::CompactionEvent { .. }
                | LedgerEntry::OverheadSnapshot { .. } => None,
            })
            .collect();
        if !samples.is_empty() {
            return samples;
        }
    }
    TelemetryStore::load(&paths.telemetry_file)
        .map(|store| store.quota_burn_samples)
        .unwrap_or_default()
}
