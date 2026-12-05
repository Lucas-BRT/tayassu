//! Shared quota-first autocompact calibration workflow used by both CLI and dashboard.

use crate::app::App;
use crate::ops::telemetry::{CarcaraWeightPrior, collect_telemetry_for, pull_carcara_weights};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;
use toly_core::{
    AccountId, AccountTelemetrySummary, AutocompactMode, AutocompactPreset, CalibrationConfidence,
    ModelCalibrationReport, ProviderKind, QuotaBurnSample, SessionTelemetrySummary,
    calibrate_model, default_model_profile,
};
use toly_store::{AppConfig, LedgerEntry, RuntimeState, TelemetryLedger, TelemetryStore, XdgPaths};
use tracing::debug;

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
    pub(crate) manual_overrides_preserved: usize,
}

/// Validates that an optional calibration `--account` filter exists in `config`.
pub(crate) fn validate_calibration_account(
    config: &AppConfig,
    account_filter: Option<&AccountId>,
) -> Result<()> {
    if let Some(id) = account_filter
        && config.find_account(id).is_none()
    {
        bail!("account '{id}' not found");
    }
    Ok(())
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
    let carcara_priors = pull_carcara_weights(config);
    calibrate_from_summaries(&summaries, &quota_samples, &carcara_priors, preset)
}

/// Pure calibration over pre-collected account summaries and quota-burn samples.
#[must_use]
pub(crate) fn calibrate_from_summaries(
    summaries: &[AccountTelemetrySummary],
    quota_samples: &[QuotaBurnSample],
    carcara_priors: &BTreeMap<String, CarcaraWeightPrior>,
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
            let mut base = default_model_profile(provider, Some(&model));
            let model_key = format!("{}/{model}", provider.as_str());
            if let Some(prior) = carcara_priors.get(&model_key) {
                base.read_weight = prior.cache_read_ratio;
                base.output_weight = prior.output_ratio;
            }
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

/// Applies calibrated overrides from `report` atomically to `config.toml`, records
/// `last_calibrated_at` in `state.json`, and returns the updated [`AppConfig`] and outcome.
pub(crate) fn apply_calibration(
    paths: &XdgPaths,
    report: &CalibrationBatchReport,
) -> Result<(AppConfig, CalibrationApplyOutcome)> {
    let updated = AppConfig::update_locked(&paths.config_file, |cfg| {
        apply_calibration_to_config(cfg, report)
    })
    .with_context(|| {
        format!(
            "failed to persist calibrated autocompact settings to {}",
            paths.config_file.display()
        )
    })?;
    let now = Utc::now();
    if let Err(error) = RuntimeState::update_locked(&paths.state_file, |state| {
        state.last_calibrated_at = Some(now);
    }) {
        debug!(%error, "failed to record last_calibrated_at in state.json");
    }
    Ok(updated)
}

/// Runs automatic calibration at `dash` / `run` startup when `calibration_type` is `Auto`
/// or `Periodic` (and due relative to `last_calibrated_at`), without overwriting manual overrides.
pub(crate) fn maybe_run_scheduled_calibration(app: &mut App) {
    let now = Utc::now();
    if !app
        .config
        .autocompact
        .is_calibration_due(app.state.last_calibrated_at, now)
    {
        return;
    }
    let report = calibrate_all(
        &app.config,
        &app.paths,
        app.config.autocompact.preset,
        None,
        CALIBRATION_SCAN_SESSIONS,
    );
    match apply_calibration(&app.paths, &report) {
        Ok((updated, _outcome)) => {
            app.config = updated;
            app.state.last_calibrated_at = RuntimeState::load(&app.paths.state_file)
                .ok()
                .and_then(|state| state.last_calibrated_at)
                .or(Some(now));
        }
        Err(error) => {
            debug!(%error, "scheduled autocompact calibration failed");
        }
    }
}

/// Mutates an in-memory [`AppConfig`] with calibrated triggers from `report`, gating per-model
/// `mode` by [`CalibrationConfidence`] and preserving manual user overrides.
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
        if let Some(existing) = config.autocompact.models.get(&model.model_key)
            && !existing.auto_calibrated
        {
            outcome.manual_overrides_preserved += 1;
            continue;
        }

        if let Some(calibrated) = &model.calibrated_override
            && model.confidence != CalibrationConfidence::Low
        {
            let mode = match model.confidence {
                CalibrationConfidence::High => AutocompactMode::Adaptive,
                CalibrationConfidence::Medium => AutocompactMode::Observe,
                CalibrationConfidence::Low => unreachable!("filtered out above"),
            };
            let entry = config
                .autocompact
                .models
                .entry(model.model_key.clone())
                .or_default();
            entry.auto_calibrated = true;
            entry.mode = Some(mode);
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
                    || existing.cold_trigger_tokens.is_some()
                    || existing.mode.is_some();
                existing.warm_trigger_tokens = None;
                existing.cold_trigger_tokens = None;
                existing.mode = None;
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
    let store = TelemetryStore::load(&paths.telemetry_file).ok();
    let mut entries = ledger.read_all().unwrap_or_default();
    if let Some(store) = &store {
        entries.extend(store.pending_ledger_entries.iter().cloned());
    }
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
    store
        .map(|store| store.quota_burn_samples)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;
    use tempfile::TempDir;
    use toly_core::{CalibrationRecommendation, KeepNativeReason, ModelProfileOverride};
    use toly_store::CalibrationType;

    fn sample_report_entry(
        model_key: &str,
        confidence: CalibrationConfidence,
        warm_trigger: Option<u64>,
    ) -> ModelCalibrationReport {
        let recommendation = match warm_trigger {
            Some(warm) => CalibrationRecommendation::Adaptive {
                warm_trigger_tokens: warm,
                cold_trigger_tokens: warm.saturating_add(10_000),
            },
            None => CalibrationRecommendation::KeepNative {
                reason: KeepNativeReason::InsufficientData,
            },
        };
        let calibrated_override = warm_trigger.map(|warm| ModelProfileOverride {
            warm_trigger_tokens: Some(warm),
            cold_trigger_tokens: Some(warm.saturating_add(10_000)),
            ..ModelProfileOverride::default()
        });
        let model = model_key.split_once('/').map_or(model_key, |(_, m)| m);
        let mut report = calibrate_model(
            ProviderKind::Claude,
            model,
            &default_model_profile(ProviderKind::Claude, Some(model)),
            &[],
            &[],
            None,
            AutocompactPreset::Balanced,
        );
        report.confidence = confidence;
        report.recommendation = recommendation;
        report.calibrated_override = calibrated_override;
        report
    }

    #[test]
    fn apply_calibration_gates_mode_by_confidence() {
        let mut config = AppConfig::default();
        let report = CalibrationBatchReport {
            preset: AutocompactPreset::Balanced,
            scanned_accounts: 1,
            scanned_sessions: 10,
            quota_samples_loaded: 0,
            models: vec![
                sample_report_entry(
                    "claude/claude-opus-4-6",
                    CalibrationConfidence::High,
                    Some(120_000),
                ),
                sample_report_entry(
                    "claude/claude-sonnet-4-6",
                    CalibrationConfidence::Medium,
                    Some(110_000),
                ),
                sample_report_entry("claude/claude-haiku-4-5", CalibrationConfidence::Low, None),
            ],
        };

        let outcome = apply_calibration_to_config(&mut config, &report);
        assert_eq!(outcome.adaptive_models_applied, 2);
        assert_eq!(outcome.native_models_kept, 1);

        let opus = config
            .autocompact
            .models
            .get("claude/claude-opus-4-6")
            .expect("opus calibrated");
        assert_eq!(opus.mode, Some(AutocompactMode::Adaptive));
        assert!(opus.auto_calibrated);

        let sonnet = config
            .autocompact
            .models
            .get("claude/claude-sonnet-4-6")
            .expect("sonnet calibrated");
        assert_eq!(sonnet.mode, Some(AutocompactMode::Observe));
        assert!(sonnet.auto_calibrated);

        assert!(
            !config
                .autocompact
                .models
                .contains_key("claude/claude-haiku-4-5")
        );
    }

    #[test]
    fn apply_calibration_preserves_manual_overrides() {
        let mut config = AppConfig::default();
        config.autocompact.models.insert(
            "claude/claude-opus-4-6".to_owned(),
            ModelProfileOverride {
                mode: Some(AutocompactMode::Observe),
                warm_trigger_tokens: Some(95_000),
                auto_calibrated: false,
                ..ModelProfileOverride::default()
            },
        );
        config.autocompact.models.insert(
            "claude/claude-sonnet-4-6".to_owned(),
            ModelProfileOverride {
                mode: Some(AutocompactMode::Observe),
                warm_trigger_tokens: Some(80_000),
                auto_calibrated: true,
                ..ModelProfileOverride::default()
            },
        );

        let report = CalibrationBatchReport {
            preset: AutocompactPreset::Balanced,
            scanned_accounts: 1,
            scanned_sessions: 10,
            quota_samples_loaded: 0,
            models: vec![
                sample_report_entry(
                    "claude/claude-opus-4-6",
                    CalibrationConfidence::High,
                    Some(130_000),
                ),
                sample_report_entry(
                    "claude/claude-sonnet-4-6",
                    CalibrationConfidence::High,
                    Some(115_000),
                ),
            ],
        };

        let outcome = apply_calibration_to_config(&mut config, &report);
        assert_eq!(outcome.manual_overrides_preserved, 1);
        assert_eq!(outcome.adaptive_models_applied, 1);

        let opus = config
            .autocompact
            .models
            .get("claude/claude-opus-4-6")
            .expect("manual opus preserved");
        assert_eq!(opus.mode, Some(AutocompactMode::Observe));
        assert_eq!(opus.warm_trigger_tokens, Some(95_000));
        assert!(!opus.auto_calibrated);

        let sonnet = config
            .autocompact
            .models
            .get("claude/claude-sonnet-4-6")
            .expect("auto sonnet updated");
        assert_eq!(sonnet.mode, Some(AutocompactMode::Adaptive));
        assert_eq!(sonnet.warm_trigger_tokens, Some(115_000));
    }

    #[test]
    fn maybe_run_scheduled_calibration_updates_state_when_due() {
        let tmp = TempDir::new().expect("tempdir");
        let paths = XdgPaths::under(tmp.path());
        let mut config = AppConfig::default();
        config.autocompact.calibration_type = CalibrationType::Periodic;
        config.save_atomic(&paths.config_file).expect("save config");

        let mut app = App {
            paths: paths.clone(),
            config,
            state: RuntimeState::default(),
        };

        assert!(app.state.last_calibrated_at.is_none());
        maybe_run_scheduled_calibration(&mut app);
        assert!(app.state.last_calibrated_at.is_some());

        let persisted = RuntimeState::load(&paths.state_file).expect("load state");
        assert_eq!(persisted.last_calibrated_at, app.state.last_calibrated_at);

        // Subsequent call before interval elapses should not overwrite timestamp.
        let recent = Utc::now() - TimeDelta::hours(1);
        app.state.last_calibrated_at = Some(recent);
        maybe_run_scheduled_calibration(&mut app);
        assert_eq!(app.state.last_calibrated_at, Some(recent));
    }

    #[test]
    fn apply_calibration_preserves_manual_overrides_on_low_data() {
        let mut config = AppConfig::default();
        let manual = ModelProfileOverride {
            mode: Some(AutocompactMode::Adaptive),
            warm_trigger_tokens: Some(92_000),
            cold_trigger_tokens: Some(80_000),
            context_window: Some(250_000),
            auto_calibrated: false,
            ..ModelProfileOverride::default()
        };
        config
            .autocompact
            .models
            .insert("claude/claude-opus-4-6".to_owned(), manual.clone());
        config.autocompact.models.insert(
            "claude/claude-haiku-4-5".to_owned(),
            ModelProfileOverride {
                mode: Some(AutocompactMode::Observe),
                warm_trigger_tokens: Some(85_000),
                auto_calibrated: true,
                ..ModelProfileOverride::default()
            },
        );

        let mut low_with_stale_override =
            sample_report_entry("claude/claude-opus-4-6", CalibrationConfidence::Low, None);
        // Even if a caller populates a Low-confidence calibrated_override, manual overrides
        // stay untouched and Low confidence never writes calibrated overrides.
        low_with_stale_override.calibrated_override = Some(ModelProfileOverride {
            warm_trigger_tokens: Some(140_000),
            ..ModelProfileOverride::default()
        });

        let report = CalibrationBatchReport {
            preset: AutocompactPreset::Balanced,
            scanned_accounts: 1,
            scanned_sessions: 1,
            quota_samples_loaded: 0,
            models: vec![
                low_with_stale_override,
                sample_report_entry("claude/claude-haiku-4-5", CalibrationConfidence::Low, None),
                sample_report_entry("claude/claude-sonnet-4-6", CalibrationConfidence::Low, None),
            ],
        };

        let outcome = apply_calibration_to_config(&mut config, &report);
        assert_eq!(outcome.manual_overrides_preserved, 1);
        assert_eq!(outcome.adaptive_models_applied, 0);
        assert_eq!(outcome.stale_overrides_cleared, 1);
        assert_eq!(
            config.autocompact.models.get("claude/claude-opus-4-6"),
            Some(&manual)
        );
        assert!(
            !config
                .autocompact
                .models
                .contains_key("claude/claude-haiku-4-5")
        );
        assert!(
            !config
                .autocompact
                .models
                .contains_key("claude/claude-sonnet-4-6")
        );
    }

    #[test]
    fn validate_calibration_account_rejects_missing_account() {
        let config = AppConfig::default();
        let missing: AccountId = "missing-acct".parse().expect("valid id");
        let err = validate_calibration_account(&config, Some(&missing))
            .expect_err("missing account must fail before apply");
        assert!(err.to_string().contains("account 'missing-acct' not found"));
        validate_calibration_account(&config, None).expect("no filter allowed");
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config::with_cases(32))]

        #[test]
        fn prop_apply_calibration_preserves_every_manual_override_and_ignores_low_confidence(
            preset_idx in 0usize..3,
            entries in proptest::collection::vec(
                (0u8..3, proptest::option::of(60_000u64..180_000), proptest::bool::ANY),
                3,
            ),
            manual_flags in proptest::collection::vec(proptest::bool::ANY, 3),
        ) {
            const KEYS: [&str; 3] = [
                "claude/claude-opus-4-6",
                "claude/claude-sonnet-4-6",
                "claude/claude-haiku-4-5",
            ];
            let preset = AutocompactPreset::all()[preset_idx];
            let mut config = AppConfig::default();
            let mut expected_manual = BTreeMap::new();

            for (idx, is_manual) in manual_flags.into_iter().enumerate() {
                if is_manual {
                    let ovr = ModelProfileOverride {
                        mode: Some(AutocompactMode::Observe),
                        warm_trigger_tokens: Some(90_000 + u64::try_from(idx).expect("idx") * 1_000),
                        auto_calibrated: false,
                        ..ModelProfileOverride::default()
                    };
                    config.autocompact.models.insert(KEYS[idx].to_owned(), ovr.clone());
                    expected_manual.insert(KEYS[idx].to_owned(), ovr);
                } else {
                    config.autocompact.models.insert(
                        KEYS[idx].to_owned(),
                        ModelProfileOverride {
                            mode: Some(AutocompactMode::Adaptive),
                            warm_trigger_tokens: Some(110_000),
                            auto_calibrated: true,
                            ..ModelProfileOverride::default()
                        },
                    );
                }
            }

            let models: Vec<ModelCalibrationReport> = entries
                .into_iter()
                .enumerate()
                .filter(|(_, (_, _, include))| *include)
                .map(|(key_idx, (conf_idx, warm, _))| {
                    let confidence = match conf_idx {
                        0 => CalibrationConfidence::Low,
                        1 => CalibrationConfidence::Medium,
                        _ => CalibrationConfidence::High,
                    };
                    sample_report_entry(KEYS[key_idx], confidence, warm)
                })
                .collect();

            let report = CalibrationBatchReport {
                preset,
                scanned_accounts: 1,
                scanned_sessions: 5,
                quota_samples_loaded: 0,
                models,
            };

            let _ = apply_calibration_to_config(&mut config, &report);

            for (key, manual_ovr) in &expected_manual {
                proptest::prop_assert_eq!(config.autocompact.models.get(key), Some(manual_ovr));
            }
            for item in &report.models {
                if item.confidence == CalibrationConfidence::Low
                    && !expected_manual.contains_key(&item.model_key)
                {
                    proptest::prop_assert!(
                        !config.autocompact.models.contains_key(&item.model_key),
                        "low-confidence entry {} must not persist auto override",
                        item.model_key
                    );
                }
            }
        }
    }
}
