//! Quota-first optimal autocompact calibration engine (Renewal-Reward / EOQ + Bayesian shrinkage
//! + empirical `QuotaBurnSample` weight refinement + counterfactual session replay).

use crate::{
    ModelProfileOverride, ModelTelemetryProfile, ProviderKind, QuotaBurnSample,
    SessionTelemetrySummary, SessionTurnPoint, model_profile_key,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// EOQ Pareto-knee multiplier for [`AutocompactPreset::Economic`] (minimum quota burn).
const PRESET_EOQ_MULT_ECONOMIC: f64 = 1.00;
/// EOQ Pareto-knee multiplier for [`AutocompactPreset::Balanced`] (~2% off optimum, ~25% fewer compactions).
const PRESET_EOQ_MULT_BALANCED: f64 = 1.25;
/// EOQ Pareto-knee multiplier for [`AutocompactPreset::Focus`] (fewer interruptions, still under cliff).
const PRESET_EOQ_MULT_FOCUS: f64 = 1.55;

/// Minimum clean turns required for [`CalibrationConfidence::High`].
const HIGH_CONFIDENCE_MIN_TURNS: u64 = 200;
/// Minimum clean sessions required for [`CalibrationConfidence::High`] without quota samples.
const HIGH_CONFIDENCE_MIN_SESSIONS: usize = 5;
/// Minimum paired [`QuotaBurnSample`] observations required for [`CalibrationConfidence::High`]
/// and for empirical weight refinement.
pub const MIN_QUOTA_SAMPLES_FOR_WEIGHT_FIT: usize = 15;
/// Minimum clean turns required for [`CalibrationConfidence::Medium`].
const MEDIUM_CONFIDENCE_MIN_TURNS: u64 = 50;
/// Minimum clean sessions required for [`CalibrationConfidence::Medium`].
const MEDIUM_CONFIDENCE_MIN_SESSIONS: usize = 2;

/// Minimum counterfactual savings percentage required before recommending `Adaptive` over `Native`.
pub const MIN_ADAPTIVE_SAVINGS_PCT: f64 = 5.0;
/// Minimum turns remaining after a simulated compaction to avoid classifying it as a dead compaction.
const DEAD_COMPACTION_TAIL_TURNS: usize = 5;
/// Minimum valid turns in a session to include it in counterfactual replay.
const MIN_REPLAY_SESSION_TURNS: usize = 5;

/// Prior post-compaction cache-rebuild fraction.
const PRIOR_REBUILD_FRACTION: f64 = 0.45;
/// Prior post-compaction file-reread surge in tokens.
const PRIOR_REREAD_SURGE_TOKENS: f64 = 4_000.0;
/// Prior compaction summary output tokens.
const PRIOR_SUMMARY_OUTPUT_TOKENS: f64 = 2_000.0;
/// Prior cold-miss rate per non-first turn.
const PRIOR_COLD_MISS_RATE: f64 = 0.03;
/// Prior growth per turn when no positive deltas are observed.
const PRIOR_GROWTH_PER_TURN: f64 = 3_500.0;
/// Prior average output tokens per turn when no turns are observed.
const PRIOR_AVG_OUTPUT_TOKENS: f64 = 500.0;
/// Fallback post-compaction floor when no compactions or `L0` observations exist.
const FALLBACK_FLOOR_TOKENS: u64 = 18_000;

/// Bayesian shrinkage strength (pseudo-observations) for compaction-level parameters.
const PRIOR_COMPACTION_STRENGTH: f64 = 4.0;
/// Bayesian shrinkage strength (pseudo-turns) for cold-miss rate.
const PRIOR_COLD_MISS_STRENGTH: f64 = 40.0;
/// Bayesian shrinkage strength (pseudo-samples) for quota-burn weight refinement.
const PRIOR_WEIGHT_FIT_STRENGTH: f64 = 15.0;

/// Bounds for empirical parameters to prevent pathological outliers.
const MIN_GROWTH_PER_TURN: f64 = 1_000.0;
const MAX_GROWTH_PER_TURN: f64 = 50_000.0;
const MIN_REBUILD_FRACTION: f64 = 0.15;
const MAX_REBUILD_FRACTION: f64 = 1.00;
const MAX_REREAD_SURGE_TOKENS: f64 = 40_000.0;
const MIN_SUMMARY_OUTPUT_TOKENS: f64 = 500.0;
const MAX_SUMMARY_OUTPUT_TOKENS: f64 = 12_000.0;
const MIN_EFFECTIVE_WEIGHT: f64 = 0.01;

/// Minimum inter-turn idle gap (seconds) considered when estimating empirical cache TTL.
const MIN_TTL_PROBE_GAP_SECS: u64 = 60;
/// Cache-hit threshold (%) below which a post-gap turn is treated as a cache miss.
const COLD_HIT_THRESHOLD_PCT: f64 = 50.0;
/// Minimum cold and warm gap samples required before overriding profile TTL.
const MIN_TTL_SAMPLES_PER_SIDE: usize = 3;

/// Rounding granularity for calibrated context triggers, in tokens.
const TARGET_ROUNDING_STEP: u64 = 5_000;
/// Native window ceiling percentage (`92%` of `context_window`).
const NATIVE_WINDOW_CAP_PCT: u64 = 92;
/// Minimum growth steps above `L_post` for a valid trigger.
const MIN_TRIGGER_GROWTH_STEPS: u64 = 3;
/// One million tokens, used for `quota_pct_per_mtok_eq` conversion.
const TOKENS_PER_MTOK: f64 = 1_000_000.0;
/// Percentage scale multiplier.
const PERCENT_SCALE: f64 = 100.0;

/// Grid bounds and steps for bounded coordinate refinement of `read_weight` and `output_weight`.
const READ_WEIGHT_MIN: f64 = 0.02;
const READ_WEIGHT_MAX: f64 = 0.30;
const READ_WEIGHT_STEP: f64 = 0.01;
const OUTPUT_WEIGHT_MIN: f64 = 2.0;
const OUTPUT_WEIGHT_MAX: f64 = 12.0;
const OUTPUT_WEIGHT_STEP: f64 = 0.5;

/// User-facing compaction aggressiveness preset mapping to a Pareto-knee EOQ multiplier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutocompactPreset {
    /// Minimum quota burn (`kappa = 1.00`); compacts closest to the theoretical cost minimum.
    Economic,
    /// Pareto knee (`kappa = 1.25`); within ~2% of minimum quota burn with ~25% fewer compactions.
    #[default]
    Balanced,
    /// Fewer interruptions (`kappa = 1.55`); prioritizes long uninterrupted runs while avoiding cliffs.
    Focus,
}

impl AutocompactPreset {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Economic => "economic",
            Self::Balanced => "balanced",
            Self::Focus => "focus",
        }
    }

    /// EOQ multiplier (`kappa`) applied to the theoretical optimal cycle length.
    #[must_use]
    pub const fn eoq_multiplier(self) -> f64 {
        match self {
            Self::Economic => PRESET_EOQ_MULT_ECONOMIC,
            Self::Balanced => PRESET_EOQ_MULT_BALANCED,
            Self::Focus => PRESET_EOQ_MULT_FOCUS,
        }
    }

    /// All presets in user-facing order.
    #[must_use]
    pub const fn all() -> [Self; 3] {
        [Self::Economic, Self::Balanced, Self::Focus]
    }
}

impl fmt::Display for AutocompactPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AutocompactPreset {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "economic" | "eco" => Ok(Self::Economic),
            "balanced" | "default" => Ok(Self::Balanced),
            "focus" | "deep" => Ok(Self::Focus),
            _ => Err(format!(
                "invalid autocompact preset '{raw}'; expected economic, balanced, or focus"
            )),
        }
    }
}

/// Confidence tier of an empirical model calibration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CalibrationConfidence {
    Low,
    Medium,
    High,
}

impl CalibrationConfidence {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Computes confidence tier from clean telemetry sample sizes.
    #[must_use]
    pub const fn from_samples(
        clean_sessions: usize,
        clean_turns: u64,
        quota_burn_samples: usize,
    ) -> Self {
        if clean_turns >= HIGH_CONFIDENCE_MIN_TURNS
            && (clean_sessions >= HIGH_CONFIDENCE_MIN_SESSIONS
                || quota_burn_samples >= MIN_QUOTA_SAMPLES_FOR_WEIGHT_FIT)
        {
            Self::High
        } else if clean_turns >= MEDIUM_CONFIDENCE_MIN_TURNS
            && clean_sessions >= MEDIUM_CONFIDENCE_MIN_SESSIONS
        {
            Self::Medium
        } else {
            Self::Low
        }
    }
}

impl fmt::Display for CalibrationConfidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Reason why calibration recommends keeping provider-native compaction instead of overriding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeepNativeReason {
    /// Not enough clean telemetry sessions/turns yet to trust an override.
    InsufficientData,
    /// Counterfactual replay shows less than `MIN_ADAPTIVE_SAVINGS_PCT` (5%) savings.
    MarginalSavings,
    /// Optimal trigger is too close to the post-compaction floor or native ceiling.
    NearFloorOrCeiling,
}

impl KeepNativeReason {
    /// Human-readable short explanation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientData => "insufficient clean telemetry",
            Self::MarginalSavings => "projected savings below 5%",
            Self::NearFloorOrCeiling => "trigger too close to floor or native window",
        }
    }

    /// Compact table label for CLI and TUI columns.
    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::InsufficientData => "low data",
            Self::MarginalSavings => "<5% gain",
            Self::NearFloorOrCeiling => "near floor",
        }
    }
}

impl fmt::Display for KeepNativeReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Final actionable recommendation produced by [`calibrate_model`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum CalibrationRecommendation {
    /// Override autocompact triggers with calibrated warm/cold thresholds.
    Adaptive {
        warm_trigger_tokens: u64,
        cold_trigger_tokens: u64,
    },
    /// Leave the provider's native compaction untouched.
    KeepNative { reason: KeepNativeReason },
}

/// Empirical parameters extracted for one `(provider, model)` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EmpiricalModelMetrics {
    pub clean_sessions: usize,
    pub clean_turns: u64,
    pub observed_compactions: usize,
    pub quota_burn_samples: usize,
    pub observed_context_window: Option<u64>,
    pub l0_median_tokens: Option<u64>,
    pub l_post_median_tokens: Option<u64>,
    pub effective_floor_tokens: u64,
    pub static_overhead_tokens: Option<u64>,
    pub growth_per_turn_median: f64,
    pub avg_output_tokens: f64,
    pub cold_miss_rate: f64,
    pub empirical_ttl_secs: Option<u64>,
    pub rebuild_fraction: f64,
    pub reread_surge_tokens: f64,
    pub summary_output_tokens: f64,
    pub quota_pct_per_mtok_eq: Option<f64>,
    pub effective_read_weight: f64,
    pub effective_write_weight: f64,
    pub effective_output_weight: f64,
    pub weights_refined_from_quota: bool,
}

/// Counterfactual replay comparison of observed native sessions vs calibrated triggers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CounterfactualReplayResult {
    pub replayed_sessions: usize,
    pub replayed_turns: u64,
    pub baseline_eq_tokens: f64,
    pub calibrated_eq_tokens: f64,
    pub savings_pct: f64,
    pub estimated_quota_pct_saved: Option<f64>,
    pub simulated_compactions: usize,
    pub dead_compactions: usize,
    pub avg_turns_per_cycle: f64,
}

/// Complete calibration result for one `<provider>/<model>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCalibrationReport {
    pub model_key: String,
    pub provider: ProviderKind,
    pub model: String,
    pub preset: AutocompactPreset,
    pub confidence: CalibrationConfidence,
    pub recommendation: CalibrationRecommendation,
    pub metrics: EmpiricalModelMetrics,
    pub replay: CounterfactualReplayResult,
    pub base_profile: ModelTelemetryProfile,
    /// Ready-to-persist override when [`Self::recommendation`] is `Adaptive`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calibrated_override: Option<ModelProfileOverride>,
}

/// Calibrates autocompact thresholds for one `(provider, model)` from clean sessions,
/// paired [`QuotaBurnSample`] observations, and optional static profile overhead.
#[must_use]
pub fn calibrate_model(
    provider: ProviderKind,
    model: &str,
    base_profile: &ModelTelemetryProfile,
    sessions: &[&SessionTelemetrySummary],
    quota_samples: &[&QuotaBurnSample],
    static_overhead_tokens: Option<u64>,
    preset: AutocompactPreset,
) -> ModelCalibrationReport {
    let mut profile = *base_profile;
    let metrics =
        extract_empirical_metrics(&profile, sessions, quota_samples, static_overhead_tokens);
    if let Some(obs_win) = metrics.observed_context_window.filter(|&w| w > 0) {
        profile.context_window = obs_win;
    }
    if let Some(ttl) = metrics.empirical_ttl_secs {
        profile.cache_ttl_secs = ttl;
    }
    profile.read_weight = metrics.effective_read_weight;
    profile.write_weight = metrics.effective_write_weight;
    profile.output_weight = metrics.effective_output_weight;

    let confidence = CalibrationConfidence::from_samples(
        metrics.clean_sessions,
        metrics.clean_turns,
        metrics.quota_burn_samples,
    );

    let (warm_trigger, cold_trigger) = compute_eoq_triggers(&profile, &metrics, preset);
    let replay =
        run_counterfactual_replay(&profile, &metrics, sessions, warm_trigger, cold_trigger);

    let recommendation = decide_recommendation(
        &profile,
        &metrics,
        confidence,
        warm_trigger,
        cold_trigger,
        &replay,
    );
    let calibrated_override = match recommendation {
        CalibrationRecommendation::Adaptive {
            warm_trigger_tokens,
            cold_trigger_tokens,
        } => Some(build_calibrated_override(
            base_profile,
            &metrics,
            warm_trigger_tokens,
            cold_trigger_tokens,
        )),
        CalibrationRecommendation::KeepNative { .. } => None,
    };

    ModelCalibrationReport {
        model_key: model_profile_key(provider, model),
        provider,
        model: model.to_owned(),
        preset,
        confidence,
        recommendation,
        metrics,
        replay,
        base_profile: *base_profile,
        calibrated_override,
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn extract_empirical_metrics(
    base_profile: &ModelTelemetryProfile,
    sessions: &[&SessionTelemetrySummary],
    quota_samples: &[&QuotaBurnSample],
    static_overhead_tokens: Option<u64>,
) -> EmpiricalModelMetrics {
    let mut acc = SessionMetricsAccumulator::default();
    for session in sessions {
        acc.observe_session(session, base_profile.cache_ttl_secs);
    }

    let l0_median_tokens = median_u64(&mut acc.l0_samples);
    let l_post_median_tokens = median_u64(&mut acc.l_post_samples);
    let bounded_static =
        static_overhead_tokens.map(|est| l0_median_tokens.map_or(est, |l0| est.min(l0)));
    let effective_floor_tokens = l_post_median_tokens
        .or(l0_median_tokens)
        .or(bounded_static)
        .unwrap_or(FALLBACK_FLOOR_TOKENS);

    let growth_per_turn_median = winsorized_mean_p95(&mut acc.growth_samples)
        .unwrap_or(PRIOR_GROWTH_PER_TURN)
        .clamp(MIN_GROWTH_PER_TURN, MAX_GROWTH_PER_TURN);
    let avg_output_tokens = if acc.clean_turns > 0 {
        (acc.total_output as f64) / (acc.clean_turns as f64)
    } else {
        PRIOR_AVG_OUTPUT_TOKENS
    };

    let cold_miss_rate = shrink(
        if acc.non_first_turns > 0 {
            (acc.cold_miss_turns as f64) / (acc.non_first_turns as f64)
        } else {
            PRIOR_COLD_MISS_RATE
        },
        acc.non_first_turns as f64,
        PRIOR_COLD_MISS_RATE,
        PRIOR_COLD_MISS_STRENGTH,
    );

    let rebuild_n = acc.rebuild_samples.len() as f64;
    let rebuild_fraction = shrink(
        median_f64(&mut acc.rebuild_samples).unwrap_or(PRIOR_REBUILD_FRACTION),
        rebuild_n,
        PRIOR_REBUILD_FRACTION,
        PRIOR_COMPACTION_STRENGTH,
    )
    .clamp(MIN_REBUILD_FRACTION, MAX_REBUILD_FRACTION);

    let reread_n = acc.reread_samples.len() as f64;
    let reread_surge_tokens = shrink(
        median_f64(&mut acc.reread_samples).unwrap_or(PRIOR_REREAD_SURGE_TOKENS),
        reread_n,
        PRIOR_REREAD_SURGE_TOKENS,
        PRIOR_COMPACTION_STRENGTH,
    )
    .clamp(0.0, MAX_REREAD_SURGE_TOKENS);

    let summary_n = acc.summary_output_samples.len() as f64;
    let summary_output_tokens = shrink(
        median_f64(&mut acc.summary_output_samples).unwrap_or(PRIOR_SUMMARY_OUTPUT_TOKENS),
        summary_n,
        PRIOR_SUMMARY_OUTPUT_TOKENS,
        PRIOR_COMPACTION_STRENGTH,
    )
    .clamp(MIN_SUMMARY_OUTPUT_TOKENS, MAX_SUMMARY_OUTPUT_TOKENS);

    let empirical_ttl_secs = estimate_empirical_ttl(&mut acc.cold_gap_secs, &mut acc.warm_gap_secs);

    let (quota_pct_per_mtok_eq, effective_read_weight, effective_output_weight, weights_refined) =
        fit_quota_weights(base_profile, quota_samples);

    EmpiricalModelMetrics {
        clean_sessions: acc.clean_sessions,
        clean_turns: acc.clean_turns,
        observed_compactions: acc.l_post_samples.len(),
        quota_burn_samples: valid_quota_samples(quota_samples).len(),
        observed_context_window: acc.max_context_window,
        l0_median_tokens,
        l_post_median_tokens,
        effective_floor_tokens,
        static_overhead_tokens: bounded_static,
        growth_per_turn_median,
        avg_output_tokens,
        cold_miss_rate,
        empirical_ttl_secs,
        rebuild_fraction,
        reread_surge_tokens,
        summary_output_tokens,
        quota_pct_per_mtok_eq,
        effective_read_weight,
        effective_write_weight: base_profile.write_weight,
        effective_output_weight,
        weights_refined_from_quota: weights_refined,
    }
}

#[derive(Default)]
struct SessionMetricsAccumulator {
    clean_sessions: usize,
    clean_turns: u64,
    non_first_turns: u64,
    cold_miss_turns: u64,
    total_output: u64,
    max_context_window: Option<u64>,
    l0_samples: Vec<u64>,
    l_post_samples: Vec<u64>,
    growth_samples: Vec<f64>,
    rebuild_samples: Vec<f64>,
    reread_samples: Vec<f64>,
    summary_output_samples: Vec<f64>,
    cold_gap_secs: Vec<u64>,
    warm_gap_secs: Vec<u64>,
}

impl SessionMetricsAccumulator {
    #[allow(clippy::cast_precision_loss)]
    fn observe_session(&mut self, session: &SessionTelemetrySummary, ttl_secs: u64) {
        let valid_turns: Vec<&SessionTurnPoint> = session
            .turn_history
            .iter()
            .filter(|turn| turn.context.is_some_and(|c| c.context_tokens > 0))
            .collect();
        if valid_turns.is_empty() {
            return;
        }
        self.clean_sessions += 1;

        for turn in &valid_turns {
            if let Some(win) = turn.context.and_then(|c| c.context_window)
                && win > 0
            {
                self.max_context_window = Some(self.max_context_window.map_or(win, |m| m.max(win)));
            }
            if turn.is_summary_turn && turn.usage.output > 0 {
                self.summary_output_samples.push(turn.usage.output as f64);
            }
        }

        let real_turns: Vec<&SessionTurnPoint> = valid_turns
            .into_iter()
            .filter(|turn| !turn.is_summary_turn)
            .collect();
        if real_turns.is_empty() {
            return;
        }
        if let Some(first_ctx) = real_turns[0].context.map(|c| c.context_tokens) {
            self.l0_samples.push(first_ctx);
        }

        let (idle_misses, spontaneous) = session.cache_miss_counts(ttl_secs);
        self.cold_miss_turns = self
            .cold_miss_turns
            .saturating_add(idle_misses.saturating_add(spontaneous));

        for (idx, turn) in real_turns.iter().enumerate() {
            let ctx = turn.context.map_or(0, |c| c.context_tokens);
            self.clean_turns = self.clean_turns.saturating_add(1);
            self.total_output = self.total_output.saturating_add(turn.usage.output);
            if idx == 0 {
                continue;
            }
            self.non_first_turns = self.non_first_turns.saturating_add(1);
            let prev = real_turns[idx - 1];
            let prev_ctx = prev.context.map_or(0, |c| c.context_tokens);

            if turn.compacted {
                self.l_post_samples.push(ctx);
                if ctx > 0 {
                    let write_ratio = (turn.usage.cache_write_total() as f64) / (ctx as f64);
                    if write_ratio > 0.0 {
                        self.rebuild_samples.push(write_ratio);
                    }
                }
                let post_surge: u64 = real_turns
                    .iter()
                    .skip(idx + 1)
                    .take(2)
                    .map(|t| {
                        t.usage
                            .uncached_input
                            .saturating_add(t.usage.cache_write_total())
                    })
                    .sum();
                if post_surge > 0 {
                    self.reread_samples.push(post_surge as f64);
                }
            } else {
                if ctx > prev_ctx {
                    self.growth_samples.push((ctx - prev_ctx) as f64);
                }
                if let (Some(prev_ts), Some(cur_ts), Some(hit_pct)) = (
                    prev.timestamp,
                    turn.timestamp,
                    turn.usage.cache_hit_percent(),
                ) && let Ok(gap) = cur_ts.signed_duration_since(prev_ts).to_std()
                {
                    let secs = gap.as_secs();
                    if secs >= MIN_TTL_PROBE_GAP_SECS {
                        if hit_pct < COLD_HIT_THRESHOLD_PCT {
                            self.cold_gap_secs.push(secs);
                        } else {
                            self.warm_gap_secs.push(secs);
                        }
                    }
                }
            }
        }
    }
}

fn estimate_empirical_ttl(cold_gaps: &mut [u64], warm_gaps: &mut [u64]) -> Option<u64> {
    if cold_gaps.len() < MIN_TTL_SAMPLES_PER_SIDE || warm_gaps.len() < MIN_TTL_SAMPLES_PER_SIDE {
        return None;
    }
    cold_gaps.sort_unstable();
    warm_gaps.sort_unstable();
    let cold_p25 = cold_gaps[cold_gaps.len() / 4];
    let warm_p75 = warm_gaps[(warm_gaps.len() * 3) / 4];
    if cold_p25 <= warm_p75 {
        return None;
    }
    Some(warm_p75.midpoint(cold_p25))
}

fn valid_quota_samples<'a>(samples: &[&'a QuotaBurnSample]) -> Vec<&'a QuotaBurnSample> {
    samples
        .iter()
        .copied()
        .filter(|s| s.quota_delta_pct > 0 && s.tokens_delta.total_tokens() > 0)
        .collect()
}

#[allow(clippy::cast_precision_loss)]
fn quota_rates_by_window<'a>(
    valid: &[&'a QuotaBurnSample],
    rw: f64,
    ww: f64,
    ow: f64,
) -> std::collections::BTreeMap<&'a str, f64> {
    let mut sums: std::collections::BTreeMap<&'a str, (f64, f64)> =
        std::collections::BTreeMap::new();
    for sample in valid {
        let eq = sample_eq_tokens(sample, rw, ww, ow) / TOKENS_PER_MTOK;
        let entry = sums
            .entry(sample.window_name.as_str())
            .or_insert((0.0, 0.0));
        entry.0 += f64::from(sample.quota_delta_pct);
        entry.1 += eq;
    }
    sums.into_iter()
        .filter_map(|(win, (num, den))| (den > 0.0 && num > 0.0).then_some((win, num / den)))
        .collect()
}

fn primary_quota_window<'a>(valid: &[&'a QuotaBurnSample]) -> Option<&'a str> {
    let mut counts: std::collections::BTreeMap<&'a str, (usize, u64)> =
        std::collections::BTreeMap::new();
    for sample in valid {
        let entry = counts.entry(sample.window_name.as_str()).or_insert((0, 0));
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(u64::from(sample.quota_delta_pct));
    }
    counts
        .into_iter()
        .max_by_key(|(_, (cnt, dq))| (*cnt, *dq))
        .map(|(win, _)| win)
}

#[allow(clippy::cast_precision_loss)]
fn fit_quota_weights(
    base_profile: &ModelTelemetryProfile,
    quota_samples: &[&QuotaBurnSample],
) -> (Option<f64>, f64, f64, bool) {
    let valid = valid_quota_samples(quota_samples);
    if valid.is_empty() {
        return (
            None,
            base_profile.read_weight,
            base_profile.output_weight,
            false,
        );
    }

    let rates_by_window =
        |rw: f64, ow: f64| quota_rates_by_window(&valid, rw, base_profile.write_weight, ow);

    let primary_window = primary_quota_window(&valid);

    if valid.len() < MIN_QUOTA_SAMPLES_FOR_WEIGHT_FIT {
        let rates = rates_by_window(base_profile.read_weight, base_profile.output_weight);
        let rate = primary_window
            .and_then(|w| rates.get(w).copied())
            .unwrap_or(0.0);
        return (
            (rate > 0.0).then_some(rate),
            base_profile.read_weight,
            base_profile.output_weight,
            false,
        );
    }

    let mut best_read_w = base_profile.read_weight;
    let mut best_out_w = base_profile.output_weight;
    let mut best_loss = f64::INFINITY;
    let n = valid.len() as f64;
    let prior_ratio = PRIOR_WEIGHT_FIT_STRENGTH / (n + PRIOR_WEIGHT_FIT_STRENGTH);

    let mut read_w = READ_WEIGHT_MIN;
    while read_w <= READ_WEIGHT_MAX + f64::EPSILON {
        let mut out_w = OUTPUT_WEIGHT_MIN;
        while out_w <= OUTPUT_WEIGHT_MAX + f64::EPSILON {
            let rates = rates_by_window(read_w, out_w);
            if !rates.is_empty() {
                let mse = valid
                    .iter()
                    .map(|sample| {
                        let rate = rates
                            .get(sample.window_name.as_str())
                            .copied()
                            .unwrap_or(0.0);
                        let pred =
                            (sample_eq_tokens(sample, read_w, base_profile.write_weight, out_w)
                                / TOKENS_PER_MTOK)
                                * rate;
                        let err = pred - f64::from(sample.quota_delta_pct);
                        err * err
                    })
                    .sum::<f64>()
                    / n;
                let reg_read =
                    (read_w - base_profile.read_weight) / base_profile.read_weight.max(0.05);
                let reg_out =
                    (out_w - base_profile.output_weight) / base_profile.output_weight.max(1.0);
                let loss = mse + prior_ratio * (reg_read * reg_read + reg_out * reg_out);
                if loss < best_loss {
                    best_loss = loss;
                    best_read_w = read_w;
                    best_out_w = out_w;
                }
            }
            out_w += OUTPUT_WEIGHT_STEP;
        }
        read_w += READ_WEIGHT_STEP;
    }

    let shrunk_read_w = shrink(
        best_read_w,
        n,
        base_profile.read_weight,
        PRIOR_WEIGHT_FIT_STRENGTH,
    );
    let shrunk_out_w = shrink(
        best_out_w,
        n,
        base_profile.output_weight,
        PRIOR_WEIGHT_FIT_STRENGTH,
    );
    let final_rates = rates_by_window(shrunk_read_w, shrunk_out_w);
    let final_rate = primary_window
        .and_then(|w| final_rates.get(w).copied())
        .unwrap_or(0.0);
    (
        (final_rate > 0.0).then_some(final_rate),
        (shrunk_read_w * 1_000.0).round() / 1_000.0,
        (shrunk_out_w * 100.0).round() / 100.0,
        true,
    )
}

#[allow(clippy::cast_precision_loss)]
fn sample_eq_tokens(sample: &QuotaBurnSample, rw: f64, ww: f64, ow: f64) -> f64 {
    let u = &sample.tokens_delta;
    (u.uncached_input as f64)
        + (u.cache_read as f64) * rw
        + (u.cache_write_total() as f64) * ww
        + (u.output as f64) * ow
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn compute_eoq_triggers(
    profile: &ModelTelemetryProfile,
    metrics: &EmpiricalModelMetrics,
    preset: AutocompactPreset,
) -> (u64, u64) {
    let l_post = metrics.effective_floor_tokens as f64;
    let g = metrics.growth_per_turn_median;
    let w_eff = ((1.0 - metrics.cold_miss_rate) * profile.read_weight
        + metrics.cold_miss_rate * profile.write_weight)
        .max(MIN_EFFECTIVE_WEIGHT);

    let k_warm = metrics.rebuild_fraction * profile.write_weight * l_post
        + profile.write_weight * metrics.reread_surge_tokens
        + profile.output_weight * metrics.summary_output_tokens;
    let k_cold = profile.write_weight * metrics.reread_surge_tokens
        + profile.output_weight * metrics.summary_output_tokens;

    let kappa = preset.eoq_multiplier();
    let raw_warm = l_post + kappa * ((2.0 * k_warm * g) / w_eff).sqrt();
    let raw_cold = l_post + kappa * ((2.0 * k_cold * g) / w_eff).sqrt();

    let native_cap = profile.context_window.saturating_mul(NATIVE_WINDOW_CAP_PCT) / 100;
    let min_floor = metrics
        .effective_floor_tokens
        .saturating_add((g as u64).saturating_mul(MIN_TRIGGER_GROWTH_STEPS));

    let cliff_cap = profile.long_context_cliff.and_then(|cliff| {
        let margin = (g as u64).max(TARGET_ROUNDING_STEP);
        let below_cliff = cliff.saturating_sub(margin);
        (below_cliff > min_floor).then_some(below_cliff)
    });

    let upper_cap = cliff_cap.map_or(native_cap, |c| native_cap.min(c));
    let warm = round_to_step(raw_warm.round() as u64, TARGET_ROUNDING_STEP).min(upper_cap);
    let cold = round_to_step(raw_cold.round() as u64, TARGET_ROUNDING_STEP)
        .clamp(min_floor.min(warm), warm);

    (warm, cold)
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn run_counterfactual_replay(
    profile: &ModelTelemetryProfile,
    metrics: &EmpiricalModelMetrics,
    sessions: &[&SessionTelemetrySummary],
    warm_trigger: u64,
    cold_trigger: u64,
) -> CounterfactualReplayResult {
    let mut result = CounterfactualReplayResult::default();
    let l_post = metrics.effective_floor_tokens;
    let g_fallback = metrics.growth_per_turn_median.round() as u64;

    let mut total_cycle_turns = 0usize;
    let mut cycle_count = 0usize;

    for session in sessions {
        let turns: Vec<&SessionTurnPoint> = session
            .turn_history
            .iter()
            .filter(|t| !t.is_summary_turn && t.context.is_some_and(|c| c.context_tokens > 0))
            .collect();
        if turns.len() < MIN_REPLAY_SESSION_TURNS {
            continue;
        }
        result.replayed_sessions += 1;

        let mut sim_ctx = turns[0].context.map_or(l_post, |c| c.context_tokens);
        let mut turns_since_compact = 0usize;

        for (idx, turn) in turns.iter().enumerate() {
            let obs_ctx = turn.context.map_or(0, |c| c.context_tokens);
            let is_cold = idx == 0
                || is_turn_cold(
                    turn,
                    idx.checked_sub(1).map(|p| turns[p]),
                    profile.cache_ttl_secs,
                );
            let out_tokens = turn.usage.output as f64;
            let delta_ctx = if idx == 0 {
                0
            } else if turn.compacted {
                g_fallback
            } else {
                let prev_obs = turns[idx - 1].context.map_or(0, |c| c.context_tokens);
                obs_ctx.saturating_sub(prev_obs)
            };

            result.baseline_eq_tokens +=
                turn_eq_cost(profile, obs_ctx, delta_ctx, out_tokens, is_cold);
            result.replayed_turns = result.replayed_turns.saturating_add(1);

            if idx > 0 {
                sim_ctx = sim_ctx
                    .saturating_add(delta_ctx)
                    .min(profile.context_window);
            }
            turns_since_compact += 1;

            let trigger = if is_cold { cold_trigger } else { warm_trigger };
            if idx > 0 && sim_ctx >= trigger && sim_ctx > l_post {
                let compact_cost = compaction_eq_cost(profile, metrics, sim_ctx, l_post, is_cold);
                result.calibrated_eq_tokens +=
                    compact_cost + out_tokens * cliff_output_weight(profile, sim_ctx);
                sim_ctx = l_post;
                result.simulated_compactions += 1;
                if turns.len().saturating_sub(idx + 1) < DEAD_COMPACTION_TAIL_TURNS {
                    result.dead_compactions += 1;
                }
                total_cycle_turns += turns_since_compact;
                cycle_count += 1;
                turns_since_compact = 0;
            } else {
                result.calibrated_eq_tokens +=
                    turn_eq_cost(profile, sim_ctx, delta_ctx, out_tokens, is_cold);
            }
        }
    }

    if result.baseline_eq_tokens > 0.0 {
        result.savings_pct = ((result.baseline_eq_tokens - result.calibrated_eq_tokens)
            / result.baseline_eq_tokens)
            * PERCENT_SCALE;
    }
    result.estimated_quota_pct_saved = metrics.quota_pct_per_mtok_eq.map(|rate| {
        ((result.baseline_eq_tokens - result.calibrated_eq_tokens) / TOKENS_PER_MTOK) * rate
    });
    if cycle_count > 0 {
        result.avg_turns_per_cycle = (total_cycle_turns as f64) / (cycle_count as f64);
    }
    result
}

fn is_turn_cold(turn: &SessionTurnPoint, prev: Option<&SessionTurnPoint>, ttl_secs: u64) -> bool {
    if let (Some(p), Some(cur_ts)) = (prev.and_then(|p| p.timestamp), turn.timestamp)
        && let Ok(gap) = cur_ts.signed_duration_since(p).to_std()
        && gap.as_secs() > ttl_secs
    {
        return true;
    }
    turn.usage
        .cache_hit_percent()
        .is_some_and(|hit| hit < COLD_HIT_THRESHOLD_PCT)
}

#[allow(clippy::cast_precision_loss)]
fn turn_eq_cost(
    profile: &ModelTelemetryProfile,
    ctx: u64,
    delta_ctx: u64,
    out_tokens: f64,
    is_cold: bool,
) -> f64 {
    let over_cliff = profile.long_context_cliff.is_some_and(|cliff| ctx > cliff);
    let in_mult = if over_cliff {
        profile.long_context_input_mult
    } else {
        1.0
    };
    let rw = profile.read_weight * in_mult;
    let ww = profile.write_weight * in_mult;
    let ow = cliff_output_weight(profile, ctx);
    let prefix = ctx.saturating_sub(delta_ctx) as f64;
    let input_cost = if is_cold {
        (ctx as f64) * ww
    } else {
        prefix * rw + (delta_ctx as f64) * ww
    };
    input_cost + out_tokens * ow
}

#[allow(clippy::cast_precision_loss)]
fn compaction_eq_cost(
    profile: &ModelTelemetryProfile,
    metrics: &EmpiricalModelMetrics,
    ctx: u64,
    l_post: u64,
    is_cold: bool,
) -> f64 {
    let over_cliff = profile.long_context_cliff.is_some_and(|cliff| ctx > cliff);
    let in_mult = if over_cliff {
        profile.long_context_input_mult
    } else {
        1.0
    };
    let rw = profile.read_weight * in_mult;
    let ww = profile.write_weight * in_mult;
    let ow = cliff_output_weight(profile, ctx);
    let read_mult = if is_cold { ww } else { rw };
    let rebuild = if is_cold {
        0.0
    } else {
        (l_post as f64) * metrics.rebuild_fraction * profile.write_weight
    };
    (ctx as f64) * read_mult
        + metrics.summary_output_tokens * ow
        + rebuild
        + metrics.reread_surge_tokens * profile.write_weight
}

fn cliff_output_weight(profile: &ModelTelemetryProfile, ctx: u64) -> f64 {
    let over_cliff = profile.long_context_cliff.is_some_and(|cliff| ctx > cliff);
    if over_cliff {
        profile.output_weight * profile.long_context_output_mult
    } else {
        profile.output_weight
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn decide_recommendation(
    profile: &ModelTelemetryProfile,
    metrics: &EmpiricalModelMetrics,
    confidence: CalibrationConfidence,
    warm_trigger: u64,
    cold_trigger: u64,
    replay: &CounterfactualReplayResult,
) -> CalibrationRecommendation {
    if confidence == CalibrationConfidence::Low {
        return CalibrationRecommendation::KeepNative {
            reason: KeepNativeReason::InsufficientData,
        };
    }
    let min_useful = metrics.effective_floor_tokens.saturating_add(
        (metrics.growth_per_turn_median.round() as u64).saturating_mul(MIN_TRIGGER_GROWTH_STEPS),
    );
    let native_cap = profile.context_window.saturating_mul(NATIVE_WINDOW_CAP_PCT) / 100;
    if warm_trigger <= min_useful || warm_trigger >= native_cap {
        return CalibrationRecommendation::KeepNative {
            reason: KeepNativeReason::NearFloorOrCeiling,
        };
    }
    if replay.savings_pct < MIN_ADAPTIVE_SAVINGS_PCT {
        return CalibrationRecommendation::KeepNative {
            reason: KeepNativeReason::MarginalSavings,
        };
    }
    CalibrationRecommendation::Adaptive {
        warm_trigger_tokens: warm_trigger,
        cold_trigger_tokens: cold_trigger,
    }
}

fn build_calibrated_override(
    base_profile: &ModelTelemetryProfile,
    metrics: &EmpiricalModelMetrics,
    warm_trigger_tokens: u64,
    cold_trigger_tokens: u64,
) -> ModelProfileOverride {
    ModelProfileOverride {
        context_window: metrics
            .observed_context_window
            .filter(|&w| w > 0 && w != base_profile.context_window),
        cache_ttl_secs: metrics
            .empirical_ttl_secs
            .filter(|&ttl| ttl != base_profile.cache_ttl_secs),
        read_weight: metrics
            .weights_refined_from_quota
            .then_some(metrics.effective_read_weight),
        output_weight: metrics
            .weights_refined_from_quota
            .then_some(metrics.effective_output_weight),
        warm_trigger_tokens: Some(warm_trigger_tokens),
        cold_trigger_tokens: Some(cold_trigger_tokens),
        ..ModelProfileOverride::default()
    }
}

fn shrink(observed: f64, n: f64, prior: f64, prior_strength: f64) -> f64 {
    if n <= 0.0 {
        return prior;
    }
    (n * observed + prior_strength * prior) / (n + prior_strength)
}

const fn round_to_step(value: u64, step: u64) -> u64 {
    if step == 0 {
        return value;
    }
    ((value.saturating_add(step / 2)) / step).saturating_mul(step)
}

fn median_u64(values: &mut [u64]) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(values[mid - 1].midpoint(values[mid]))
    }
}

fn median_f64(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(f64::midpoint(values[mid - 1], values[mid]))
    }
}

/// Computes the p95-winsorized mean of positive per-turn context growth.
///
/// Renewal-reward cycle length depends on `E[g]` rather than the median, because
/// agent workloads are right-skewed (many small tool turns + periodic large file reads).
#[allow(clippy::cast_precision_loss)]
fn winsorized_mean_p95(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let cap_idx = ((values.len() - 1) * 95) / 100;
    let cap = values[cap_idx];
    let sum: f64 = values.iter().map(|&v| v.min(cap)).sum();
    Some(sum / (values.len() as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AccountId, CURRENT_PARSER_REVISION, ContextBandTokens, ContextOccupancy, ModelBucket,
        PlanKind, TelemetryProvenance, TokenUsage, default_model_profile,
    };
    use chrono::{Duration, TimeZone, Utc};

    fn make_long_session(
        id: &str,
        start_ctx: u64,
        growth: u64,
        turns: usize,
        window: u64,
    ) -> SessionTelemetrySummary {
        let mut summary = SessionTelemetrySummary {
            session_id: id.to_owned(),
            parser_revision: CURRENT_PARSER_REVISION,
            ..SessionTelemetrySummary::default()
        };
        let t0 = Utc.with_ymd_and_hms(2026, 12, 1, 10, 0, 0).unwrap();
        for i in 0..turns {
            let ctx = start_ctx + (i as u64) * growth;
            let usage = if i == 0 {
                TokenUsage {
                    cache_write_1h: ctx,
                    output: 600,
                    ..TokenUsage::default()
                }
            } else {
                TokenUsage {
                    cache_read: ctx - growth,
                    cache_write_1h: growth,
                    output: 600,
                    ..TokenUsage::default()
                }
            };
            summary.record_turn(
                Some(t0 + Duration::seconds(i64::try_from(i).unwrap() * 30)),
                usage,
                Some(ContextOccupancy {
                    context_tokens: ctx,
                    context_window: Some(window),
                }),
            );
        }
        summary
    }

    #[test]
    fn preset_roundtrip_and_monotonic_eoq_multipliers() {
        assert_eq!(
            "economic".parse::<AutocompactPreset>().unwrap(),
            AutocompactPreset::Economic
        );
        assert_eq!(
            "balanced".parse::<AutocompactPreset>().unwrap(),
            AutocompactPreset::Balanced
        );
        assert_eq!(
            "focus".parse::<AutocompactPreset>().unwrap(),
            AutocompactPreset::Focus
        );
        assert!(
            AutocompactPreset::Economic.eoq_multiplier()
                < AutocompactPreset::Balanced.eoq_multiplier()
        );
        assert!(
            AutocompactPreset::Balanced.eoq_multiplier()
                < AutocompactPreset::Focus.eoq_multiplier()
        );
    }

    #[test]
    fn low_data_keeps_native_with_insufficient_data() {
        let profile = default_model_profile(ProviderKind::Claude, Some("claude-sonnet-5-5"));
        let s1 = make_long_session("s1", 30_000, 3_000, 10, 1_000_000);
        let report = calibrate_model(
            ProviderKind::Claude,
            "claude-sonnet-5-5",
            &profile,
            &[&s1],
            &[],
            None,
            AutocompactPreset::Balanced,
        );
        assert_eq!(report.confidence, CalibrationConfidence::Low);
        assert_eq!(
            report.recommendation,
            CalibrationRecommendation::KeepNative {
                reason: KeepNativeReason::InsufficientData
            }
        );
        assert!(report.calibrated_override.is_none());
    }

    #[test]
    fn claude_long_sessions_calibrate_adaptive_with_positive_savings() {
        let profile = default_model_profile(ProviderKind::Claude, Some("claude-sonnet-5-5"));
        let sessions: Vec<_> = (0..5)
            .map(|i| make_long_session(&format!("c-{i}"), 35_000, 4_000, 60, 1_000_000))
            .collect();
        let refs: Vec<&_> = sessions.iter().collect();

        let eco = calibrate_model(
            ProviderKind::Claude,
            "claude-sonnet-5-5",
            &profile,
            &refs,
            &[],
            Some(25_000),
            AutocompactPreset::Economic,
        );
        let bal = calibrate_model(
            ProviderKind::Claude,
            "claude-sonnet-5-5",
            &profile,
            &refs,
            &[],
            Some(25_000),
            AutocompactPreset::Balanced,
        );
        assert_eq!(bal.confidence, CalibrationConfidence::High);
        let CalibrationRecommendation::Adaptive {
            warm_trigger_tokens: bal_warm,
            cold_trigger_tokens: bal_cold,
        } = bal.recommendation
        else {
            panic!(
                "expected adaptive recommendation, got {:?}",
                bal.recommendation
            );
        };
        let CalibrationRecommendation::Adaptive {
            warm_trigger_tokens: eco_warm,
            ..
        } = eco.recommendation
        else {
            panic!("expected eco adaptive recommendation");
        };
        assert!(eco_warm <= bal_warm);
        assert!(bal_cold <= bal_warm);
        assert!(bal.replay.savings_pct >= MIN_ADAPTIVE_SAVINGS_PCT);
        assert!(bal.calibrated_override.is_some());
    }

    #[test]
    fn agy_calibration_caps_trigger_under_200k_long_context_cliff() {
        let profile = default_model_profile(ProviderKind::Agy, Some("gemini-4-neon"));
        let sessions: Vec<_> = (0..5)
            .map(|i| make_long_session(&format!("a-{i}"), 20_000, 5_000, 60, 1_000_000))
            .collect();
        let refs: Vec<&_> = sessions.iter().collect();

        let report = calibrate_model(
            ProviderKind::Agy,
            "gemini-4-neon",
            &profile,
            &refs,
            &[],
            Some(58_000), // Lazy-loaded MCP schemas on disk > observed L0 (20k)
            AutocompactPreset::Focus,
        );
        // Static overhead must be bounded by observed L0 (20k), not 58k.
        assert_eq!(report.metrics.static_overhead_tokens, Some(20_000));
        if let CalibrationRecommendation::Adaptive {
            warm_trigger_tokens,
            ..
        } = report.recommendation
        {
            assert!(
                warm_trigger_tokens < 200_000,
                "warm trigger {warm_trigger_tokens} must stay under 200k Gemini cliff"
            );
        } else {
            panic!("expected adaptive recommendation for agy long sessions");
        }
    }

    #[test]
    fn quota_burn_samples_refine_rate_and_weights_once_threshold_met() {
        let profile = default_model_profile(ProviderKind::Claude, Some("claude-sonnet-5-5"));
        let account: AccountId = "claude-host".parse().unwrap();
        let ts = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();
        let samples: Vec<QuotaBurnSample> = (0..MIN_QUOTA_SAMPLES_FOR_WEIGHT_FIT)
            .map(|i| QuotaBurnSample {
                provenance: TelemetryProvenance {
                    toly_version: "0.7.0".to_owned(),
                    harness_version: None,
                    parser_revision: CURRENT_PARSER_REVISION,
                    machine_id: None,
                    plan_kind: PlanKind::Subscription,
                    captured_at: ts,
                },
                timestamp_start: ts,
                timestamp_end: ts,
                account_id: account.clone(),
                provider: ProviderKind::Claude,
                model: Some("claude-sonnet-5-5".to_owned()),
                window_name: "5h".to_owned(),
                bucket: ModelBucket::default_bucket(),
                window_resets_at: None,
                quota_before_pct: 90,
                quota_after_pct: 84,
                quota_delta_pct: 6,
                tokens_delta: TokenUsage {
                    cache_read: 4_000_000 + (i as u64) * 100_000,
                    cache_write_1h: 100_000,
                    output: 20_000,
                    ..TokenUsage::default()
                },
                turns_delta: 20,
                context_bands: ContextBandTokens::default(),
                peak_context_tokens: 180_000,
                cold_miss_turns: 0,
                spontaneous_eviction_turns: 0,
                compactions_in_interval: 0,
                reported_cost_usd_delta: None,
            })
            .collect();
        let sample_refs: Vec<&_> = samples.iter().collect();
        let sessions: Vec<_> = (0..5)
            .map(|i| make_long_session(&format!("q-{i}"), 35_000, 4_000, 50, 1_000_000))
            .collect();
        let session_refs: Vec<&_> = sessions.iter().collect();

        let report = calibrate_model(
            ProviderKind::Claude,
            "claude-sonnet-5-5",
            &profile,
            &session_refs,
            &sample_refs,
            None,
            AutocompactPreset::Balanced,
        );
        assert!(report.metrics.weights_refined_from_quota);
        assert!(
            report
                .metrics
                .quota_pct_per_mtok_eq
                .is_some_and(|r| r > 0.0)
        );
        assert!(report.replay.estimated_quota_pct_saved.is_some());
    }
}
