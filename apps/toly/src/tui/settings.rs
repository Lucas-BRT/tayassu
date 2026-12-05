//! The settings screen: the global preferences, one tab for each subject.

#[cfg(test)]
mod tests;
mod view;

use crate::ops::autocompact::{
    CalibrationApplyOutcome, CalibrationBatchReport, apply_calibration_to_config,
};
use crossterm::event::{KeyCode, KeyModifiers};
use std::cell::Cell;
use std::collections::BTreeMap;
use toly_core::{
    AccountId, AutocompactMode, AutocompactPreset, CalibrationConfidence, ModelCalibrationReport,
    ModelProfileOverride, ModelTelemetryProfile, ProviderKind, SelectionPolicy,
    default_model_profile,
};
use toly_store::{
    AnimationSetting, AppConfig, AutocompactSettings, CalibrationInterval, CalibrationType,
    MascotSetting, ObservedModelStats, RefreshInterval, RefreshSettings, StatuslineColor,
    StatuslineDirection, StatuslineSettings, StatuslineStyle, StatuslineTelemetryDetail,
    StatuslineTelemetryStyle, TelemetryMetric, ThemeSetting, UpdateChannel,
};

pub(super) use view::SettingsFrame;

/// Built-in `<provider>/<model>` presets offered in the autocompact model editor.
const MODEL_PRESETS: [&str; 5] = [
    "claude/claude-opus-5-5",
    "claude/claude-sonnet-5-5",
    "claude/claude-haiku-5-5",
    "codex/gpt-5.3-codex",
    "agy/gemini-4-hydrogen-medium",
];
/// Seconds in a minute, the unit the refresh intervals are offered in.
const MINUTE: u64 = 60;
/// The refresh intervals offered, in minutes. Zero stops the refresh of a provider.
const INTERVAL_MINUTES: [u32; 7] = [1, 2, 5, 10, 15, 30, 60];
/// The providers whose quota is refreshed.
const REFRESHED: [ProviderKind; 5] = [
    ProviderKind::Agy,
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Copilot,
    ProviderKind::Opencode,
];
/// The providers with a status line integration.
const STATUSLINE_PROVIDERS: [ProviderKind; 4] = [
    ProviderKind::Agy,
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Opencode,
];

/// The settings as they stand.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct Preferences {
    pub(crate) default_policy: SelectionPolicy,
    pub(crate) autocompact: AutocompactSettings,
    pub(crate) telemetry_panel: bool,
    pub(crate) animations: AnimationSetting,
    pub(crate) theme: ThemeSetting,
    pub(crate) mascot: MascotSetting,
    pub(crate) mouse: bool,
    pub(crate) refresh: RefreshSettings,
    pub(crate) statusline: StatuslineSettings,
    pub(crate) update_check: bool,
    pub(crate) update_channel: UpdateChannel,
    pub(crate) telemetry_share: bool,
    /// Real-world per-`<provider>/<model>` observations loaded from `telemetry.json`.
    pub(crate) observed_models: BTreeMap<String, ObservedModelStats>,
    /// Empirical per-`<provider>/<model>` calibration reports for the active preset.
    pub(crate) calibration_reports: Vec<ModelCalibrationReport>,
    /// Accounts shown for per-account autocompact overrides.
    pub(crate) autocompact_accounts: Vec<AccountId>,
    /// Accounts that still share as before the present default.
    pub(crate) older_accounts: usize,
}

impl Preferences {
    pub(crate) fn of(config: &AppConfig) -> Self {
        let mut autocompact_accounts: Vec<AccountId> = config
            .accounts
            .iter()
            .map(|account| account.id.clone())
            .collect();
        for id in config.autocompact.accounts.keys() {
            if !autocompact_accounts.contains(id) {
                autocompact_accounts.push(id.clone());
            }
        }
        Self {
            default_policy: config.default_policy,
            autocompact: config.autocompact.clone(),
            telemetry_panel: config.telemetry_panel,
            animations: config.animations,
            theme: config.theme,
            mascot: config.mascot,
            mouse: config.mouse,
            refresh: config.refresh,
            statusline: config.effective_statusline(),
            update_check: config.update_check,
            update_channel: config.update_channel,
            telemetry_share: config.telemetry_share,
            observed_models: BTreeMap::new(),
            calibration_reports: Vec::new(),
            autocompact_accounts,
            older_accounts: config
                .accounts
                .iter()
                .filter(|account| account.sharing.is_legacy())
                .count(),
        }
    }

    pub(crate) fn with_observed_models(
        mut self,
        observed_models: BTreeMap<String, ObservedModelStats>,
    ) -> Self {
        self.observed_models = observed_models;
        self
    }

    pub(crate) fn with_calibration_reports(
        mut self,
        calibration_reports: Vec<ModelCalibrationReport>,
    ) -> Self {
        self.calibration_reports = calibration_reports;
        self
    }

    /// Simulates applying calibration to a copy of the current autocompact config, without saving.
    pub(super) fn preview_calibration(&self) -> CalibrationConsequences {
        let batch = CalibrationBatchReport {
            preset: self.autocompact.preset,
            scanned_accounts: self.autocompact_accounts.len(),
            scanned_sessions: self
                .calibration_reports
                .iter()
                .map(|r| r.metrics.clean_sessions)
                .sum(),
            quota_samples_loaded: self
                .calibration_reports
                .iter()
                .map(|r| r.metrics.quota_burn_samples)
                .sum(),
            models: self.calibration_reports.clone(),
        };
        let mut simulated = AppConfig {
            autocompact: self.autocompact.clone(),
            ..AppConfig::default()
        };
        let outcome = apply_calibration_to_config(&mut simulated, &batch);
        let rows = self
            .calibration_reports
            .iter()
            .map(|report| {
                let before = self.autocompact.models.get(&report.model_key);
                let after = simulated.autocompact.models.get(&report.model_key);
                let preserved_manual = before.is_some_and(|m| !m.auto_calibrated);
                let summary = if preserved_manual {
                    "manual override preserved (unchanged)".to_owned()
                } else if let Some(after_ovr) = after
                    && (after_ovr.warm_trigger_tokens.is_some()
                        || after_ovr.cold_trigger_tokens.is_some())
                {
                    let before_mode = before
                        .and_then(|m| m.mode)
                        .map_or_else(|| "inherit".to_owned(), |m| m.to_string());
                    let after_mode = after_ovr
                        .mode
                        .map_or_else(|| "inherit".to_owned(), |m| m.to_string());
                    let warm = after_ovr
                        .warm_trigger_tokens
                        .map_or_else(|| "-".to_owned(), |t| format!("{}k", t / 1_000));
                    let cold = after_ovr
                        .cold_trigger_tokens
                        .map_or_else(|| "-".to_owned(), |t| format!("{}k", t / 1_000));
                    format!("{before_mode} -> {after_mode} (warm {warm} / cold {cold})")
                } else if before.is_some_and(|m| {
                    m.warm_trigger_tokens.is_some()
                        || m.cold_trigger_tokens.is_some()
                        || m.mode.is_some()
                }) {
                    "clear stale auto-triggers -> inherit".to_owned()
                } else {
                    "keep native (no override added)".to_owned()
                };
                let conf = match report.confidence {
                    CalibrationConfidence::High => "high",
                    CalibrationConfidence::Medium => "medium",
                    CalibrationConfidence::Low => "low",
                };
                let est_save = if report.replay.replayed_sessions > 0 {
                    format!("est. {:+.0}%", report.replay.savings_pct)
                } else {
                    "no replay".to_owned()
                };
                let impact = format!(
                    "{conf} conf · {} turns · {est_save}",
                    report.metrics.clean_turns
                );
                CalibrationChangeRow {
                    model_key: report.model_key.clone(),
                    summary,
                    impact,
                    preserved_manual,
                }
            })
            .collect();
        CalibrationConsequences { outcome, rows }
    }
}

/// Unsaved consequences of running auto-calibration with the active preset.
#[derive(Debug, Clone)]
pub(super) struct CalibrationConsequences {
    pub(super) outcome: CalibrationApplyOutcome,
    pub(super) rows: Vec<CalibrationChangeRow>,
}

/// One model's before/after summary in the calibration preview modal.
#[derive(Debug, Clone)]
pub(super) struct CalibrationChangeRow {
    pub(super) model_key: String,
    pub(super) summary: String,
    pub(super) impact: String,
    pub(super) preserved_manual: bool,
}

/// One setting to save.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PreferenceChange {
    DefaultPolicy(SelectionPolicy),
    Autocompact(AutocompactMode),
    AutocompactPreset(AutocompactPreset),
    AutocompactCalibrationType(CalibrationType),
    AutocompactCalibrationInterval(CalibrationInterval),
    AutocompactHideDefer(bool),
    AutocompactProvider(ProviderKind, Option<AutocompactMode>),
    AutocompactAccount(AccountId, Option<AutocompactMode>),
    AutocompactTtl(u64),
    AutocompactWarmMargin(u64),
    AutocompactColdMargin(u64),
    AutocompactHorizon(u64),
    ModelMode(String, Option<AutocompactMode>),
    ModelContextWindow(String, Option<u64>),
    ModelCliff(String, Option<u64>),
    ModelLongContextInputMult(String, Option<f64>),
    ModelLongContextOutputMult(String, Option<f64>),
    ModelTtl(String, Option<u64>),
    ModelMinCache(String, Option<u64>),
    ModelReadWeight(String, Option<f64>),
    ModelWriteWeight(String, Option<f64>),
    ModelOutputWeight(String, Option<f64>),
    ModelInputUsd(String, Option<f64>),
    ModelOutputUsd(String, Option<f64>),
    ModelWarmMargin(String, Option<f64>),
    ModelColdMargin(String, Option<f64>),
    ModelHorizon(String, Option<u64>),
    ModelReset(String),
    TelemetryPanel(bool),
    Animations(AnimationSetting),
    Theme(ThemeSetting),
    Mascot(MascotSetting),
    Mouse(bool),
    AutoRefresh(bool),
    /// How often a provider is read again.
    Interval(ProviderKind, RefreshInterval),
    StatuslineBridge(bool),
    StatuslineDirection(StatuslineDirection),
    StatuslineStyle(StatuslineStyle),
    StatuslineColor(StatuslineColor),
    StatuslineShowReset(bool),
    StatuslineTelemetry(bool),
    StatuslineTelemetryDetail(StatuslineTelemetryDetail),
    StatuslineTelemetryStyle(StatuslineTelemetryStyle),
    StatuslineCompactDiagnostics(bool),
    StatuslineCompactSavings(bool),
    StatuslineCompactBreakEven(bool),
    StatuslineMetricEnabled(TelemetryMetric, Option<bool>),
    StatuslineMetricStyle(TelemetryMetric, StatuslineTelemetryStyle),
    StatuslineProvider(ProviderKind, bool),
    UpdateCheck(bool),
    UpdateChannel(UpdateChannel),
    TelemetryShare(bool),
}

impl PreferenceChange {
    #[allow(clippy::too_many_lines)]
    pub(crate) fn apply(self, config: &mut AppConfig) {
        match self {
            Self::DefaultPolicy(policy) => config.default_policy = policy,
            Self::Autocompact(mode) => config.autocompact.mode = mode,
            Self::AutocompactPreset(preset) => config.autocompact.preset = preset,
            Self::AutocompactCalibrationType(kind) => {
                config.autocompact.calibration_type = kind;
            }
            Self::AutocompactCalibrationInterval(interval) => {
                config.autocompact.calibration_interval = interval;
            }
            Self::AutocompactHideDefer(enabled) => config.autocompact.hide_defer_advice = enabled,
            Self::AutocompactProvider(provider, mode) => match mode {
                Some(value) => {
                    config.autocompact.providers.insert(provider, value);
                }
                None => {
                    config.autocompact.providers.remove(&provider);
                }
            },
            Self::AutocompactAccount(account, mode) => match mode {
                Some(value) => {
                    config.autocompact.accounts.insert(account, value);
                }
                None => {
                    config.autocompact.accounts.remove(&account);
                }
            },
            Self::AutocompactTtl(secs) => config.autocompact.provider_ttl_secs = secs,
            Self::AutocompactWarmMargin(units) => config.autocompact.warm_min_savings_eq = units,
            Self::AutocompactColdMargin(units) => config.autocompact.cold_min_savings_eq = units,
            Self::AutocompactHorizon(turns) => config.autocompact.payback_turns = turns,
            Self::ModelMode(key, val) => update_model_override(config, &key, |o| {
                o.mode = val;
            }),
            Self::ModelContextWindow(key, val) => update_model_override(config, &key, |o| {
                o.context_window = val;
            }),
            Self::ModelCliff(key, val) => update_model_override(config, &key, |o| {
                o.long_context_cliff = val;
            }),
            Self::ModelLongContextInputMult(key, val) => update_model_override(config, &key, |o| {
                o.long_context_input_mult = val;
            }),
            Self::ModelLongContextOutputMult(key, val) => {
                update_model_override(config, &key, |o| {
                    o.long_context_output_mult = val;
                });
            }
            Self::ModelTtl(key, val) => update_model_override(config, &key, |o| {
                o.cache_ttl_secs = val;
            }),
            Self::ModelMinCache(key, val) => update_model_override(config, &key, |o| {
                o.min_cache_tokens = val;
            }),
            Self::ModelReadWeight(key, val) => update_model_override(config, &key, |o| {
                o.read_weight = val;
            }),
            Self::ModelWriteWeight(key, val) => update_model_override(config, &key, |o| {
                o.write_weight = val;
            }),
            Self::ModelOutputWeight(key, val) => update_model_override(config, &key, |o| {
                o.output_weight = val;
            }),
            Self::ModelInputUsd(key, val) => update_model_override(config, &key, |o| {
                o.input_usd_per_mtok = val;
            }),
            Self::ModelOutputUsd(key, val) => update_model_override(config, &key, |o| {
                o.output_usd_per_mtok = val;
            }),
            Self::ModelWarmMargin(key, val) => update_model_override(config, &key, |o| {
                o.warm_min_savings_eq = val;
            }),
            Self::ModelColdMargin(key, val) => update_model_override(config, &key, |o| {
                o.cold_min_savings_eq = val;
            }),
            Self::ModelHorizon(key, val) => update_model_override(config, &key, |o| {
                o.payback_turns = val;
            }),
            Self::ModelReset(key) => {
                config.autocompact.models.remove(&key);
            }
            Self::TelemetryPanel(show) => config.telemetry_panel = show,
            Self::Animations(animations) => config.animations = animations,
            Self::Theme(theme) => config.theme = theme,
            Self::Mascot(mascot) => config.mascot = mascot,
            Self::Mouse(mouse) => config.mouse = mouse,
            Self::AutoRefresh(enabled) => config.refresh.enabled = enabled,
            Self::Interval(provider, interval) => config.refresh.choose(provider, interval),
            Self::StatuslineBridge(bridge) => config.set_statusline_enabled(bridge),
            Self::StatuslineDirection(direction) => config.statusline.direction = direction,
            Self::StatuslineStyle(style) => config.statusline.style = style,
            Self::StatuslineColor(color) => config.statusline.color = color,
            Self::StatuslineShowReset(show) => config.statusline.show_reset = show,
            Self::StatuslineTelemetry(show) => config.statusline.show_telemetry = show,
            Self::StatuslineTelemetryDetail(detail) => config.statusline.telemetry_detail = detail,
            Self::StatuslineTelemetryStyle(style) => config.statusline.telemetry_style = style,
            Self::StatuslineCompactDiagnostics(show) => {
                config.statusline.show_compact_diagnostics = show;
            }
            Self::StatuslineCompactSavings(show) => config.statusline.show_compact_savings = show,
            Self::StatuslineCompactBreakEven(show) => {
                config.statusline.show_compact_break_even = show;
            }
            Self::StatuslineMetricEnabled(metric, enabled) => {
                config.statusline.telemetry_metrics.get_mut(metric).enabled = enabled;
            }
            Self::StatuslineMetricStyle(metric, style) => {
                config.statusline.telemetry_metrics.get_mut(metric).style = style;
            }
            Self::StatuslineProvider(provider, enabled) => {
                config.statusline.providers.set(provider, enabled);
            }
            Self::UpdateCheck(check) => config.update_check = check,
            Self::UpdateChannel(channel) => config.update_channel = channel,
            Self::TelemetryShare(share) => config.telemetry_share = share,
        }
    }
}

fn update_model_override(
    config: &mut AppConfig,
    key: &str,
    mutate: impl FnOnce(&mut ModelProfileOverride),
) {
    let entry = config.autocompact.models.entry(key.to_owned()).or_default();
    mutate(entry);
    entry.auto_calibrated = false;
    if entry.is_empty() {
        config.autocompact.models.remove(key);
    }
}

/// An interval as the screen writes it.
fn interval_label(interval: RefreshInterval) -> String {
    match interval.as_secs() {
        0 => "off".to_owned(),
        seconds if seconds.is_multiple_of(MINUTE) => format!("every {} min", seconds / MINUTE),
        seconds => format!("every {seconds} s"),
    }
}

const fn on_or_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// A subject of settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Interface,
    Quota,
    Statusline,
    Autocompact,
    Updates,
    Routing,
}

impl Tab {
    const ALL: [Self; 6] = [
        Self::Interface,
        Self::Quota,
        Self::Statusline,
        Self::Autocompact,
        Self::Updates,
        Self::Routing,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Interface => "interface",
            Self::Quota => "quota",
            Self::Statusline => "status line",
            Self::Autocompact => "autocompact",
            Self::Updates => "updates",
            Self::Routing => "routing",
        }
    }

    #[cfg(test)]
    pub(super) fn lines(self, now: Option<&Preferences>) -> Vec<Setting> {
        self.lines_for(now, false, false)
    }

    pub(super) fn lines_for(
        self,
        now: Option<&Preferences>,
        statusline_advanced: bool,
        autocompact_advanced: bool,
    ) -> Vec<Setting> {
        match self {
            Self::Interface => vec![
                Setting::Animations,
                Setting::Theme,
                Setting::Mouse,
                Setting::Mascot,
            ],
            Self::Quota => std::iter::once(Setting::AutoRefresh)
                .chain(REFRESHED.map(Setting::Interval))
                .collect(),
            Self::Statusline => {
                let mut rows = vec![
                    Setting::StatuslineBridge,
                    Setting::StatuslineDirection,
                    Setting::StatuslineStyle,
                    Setting::StatuslineColor,
                    Setting::StatuslineShowReset,
                    Setting::StatuslineTelemetry,
                    Setting::StatuslineTelemetryDetail,
                    Setting::StatuslineTelemetryStyle,
                ];
                rows.extend(STATUSLINE_PROVIDERS.map(Setting::StatuslineProvider));
                rows.push(Setting::StatuslineAdvanced);
                if statusline_advanced {
                    rows.extend([
                        Setting::StatuslineCompactDiagnostics,
                        Setting::StatuslineCompactSavings,
                        Setting::StatuslineCompactBreakEven,
                    ]);
                    rows.extend(TelemetryMetric::ALL.into_iter().flat_map(|metric| {
                        [
                            Setting::StatuslineMetricEnabled(metric),
                            Setting::StatuslineMetricStyle(metric),
                        ]
                    }));
                }
                rows
            }
            Self::Autocompact => {
                let mut rows = vec![
                    Setting::Autocompact,
                    Setting::AutocompactPreset,
                    Setting::AutocompactCalibrationType,
                    Setting::AutocompactCalibrationInterval,
                    Setting::AutocompactCalibrate,
                    Setting::ModelSelect,
                    Setting::AutocompactPreview,
                    Setting::AutocompactAdvanced,
                ];
                if autocompact_advanced {
                    rows.extend([
                        Setting::AutocompactHideDefer,
                        Setting::TelemetryPanel,
                        Setting::AutocompactTtl,
                        Setting::AutocompactWarmMargin,
                        Setting::AutocompactColdMargin,
                        Setting::AutocompactHorizon,
                    ]);
                    rows.extend(REFRESHED.map(Setting::AutocompactProvider));
                    rows.extend(
                        (0..now.map_or(0, |prefs| prefs.autocompact_accounts.len()))
                            .map(Setting::AutocompactAccount),
                    );
                    rows.extend([
                        Setting::ModelMode,
                        Setting::ModelContextWindow,
                        Setting::ModelCliff,
                        Setting::ModelLongContextInputMult,
                        Setting::ModelLongContextOutputMult,
                        Setting::ModelTtl,
                        Setting::ModelMinCache,
                        Setting::ModelReadWeight,
                        Setting::ModelWriteWeight,
                        Setting::ModelOutputWeight,
                        Setting::ModelInputUsd,
                        Setting::ModelOutputUsd,
                        Setting::ModelWarmMargin,
                        Setting::ModelColdMargin,
                        Setting::ModelHorizon,
                        Setting::ModelReset,
                    ]);
                }
                rows
            }
            Self::Updates => vec![
                Setting::UpdateCheck,
                Setting::UpdateChannel,
                Setting::TelemetryShare,
            ],
            Self::Routing => vec![Setting::DefaultPolicy],
        }
    }
}

/// A line of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Setting {
    DefaultPolicy,
    Autocompact,
    AutocompactPreset,
    AutocompactCalibrationType,
    AutocompactCalibrationInterval,
    AutocompactCalibrate,
    AutocompactPreview,
    AutocompactAdvanced,
    AutocompactHideDefer,
    AutocompactProvider(ProviderKind),
    AutocompactAccount(usize),
    AutocompactTtl,
    AutocompactWarmMargin,
    AutocompactColdMargin,
    AutocompactHorizon,
    ModelSelect,
    ModelMode,
    ModelContextWindow,
    ModelCliff,
    ModelLongContextInputMult,
    ModelLongContextOutputMult,
    ModelTtl,
    ModelMinCache,
    ModelReadWeight,
    ModelWriteWeight,
    ModelOutputWeight,
    ModelInputUsd,
    ModelOutputUsd,
    ModelWarmMargin,
    ModelColdMargin,
    ModelHorizon,
    ModelReset,
    TelemetryPanel,
    Animations,
    Theme,
    Mouse,
    Mascot,
    AutoRefresh,
    Interval(ProviderKind),
    StatuslineBridge,
    StatuslineDirection,
    StatuslineStyle,
    StatuslineColor,
    StatuslineShowReset,
    StatuslineTelemetry,
    StatuslineTelemetryDetail,
    StatuslineTelemetryStyle,
    StatuslineAdvanced,
    StatuslineCompactDiagnostics,
    StatuslineCompactSavings,
    StatuslineCompactBreakEven,
    StatuslineMetricEnabled(TelemetryMetric),
    StatuslineMetricStyle(TelemetryMetric),
    StatuslineProvider(ProviderKind),
    UpdateCheck,
    UpdateChannel,
    TelemetryShare,
}

/// A value a setting can take, and whether it is the one in force.
type Choice = (String, PreferenceChange, bool);

fn switch(now: bool, change: fn(bool) -> PreferenceChange) -> Vec<Choice> {
    [true, false]
        .map(|value| (on_or_off(value).to_owned(), change(value), value == now))
        .to_vec()
}

fn choice_list<T: Copy + PartialEq + ToString>(
    items: &[T],
    now: T,
    change: fn(T) -> PreferenceChange,
) -> Vec<Choice> {
    items
        .iter()
        .map(|&value| (value.to_string(), change(value), value == now))
        .collect()
}

fn interval_choices(now: &Preferences, provider: ProviderKind) -> Vec<Choice> {
    let stored = now.refresh.chosen(provider);
    let mut intervals: Vec<_> = std::iter::once(RefreshInterval::OFF)
        .chain(INTERVAL_MINUTES.map(RefreshInterval::from_mins))
        .collect();
    // A value written by hand stays on offer.
    if !intervals.contains(&stored) {
        intervals.push(stored);
        intervals.sort_unstable();
    }
    intervals
        .into_iter()
        .map(|value| {
            (
                interval_label(value),
                PreferenceChange::Interval(provider, value),
                value == stored,
            )
        })
        .collect()
}

impl Setting {
    fn name(self, now: Option<&Preferences>) -> String {
        match self {
            Self::DefaultPolicy => "default policy".to_owned(),
            Self::Autocompact => "mode".to_owned(),
            Self::AutocompactPreset => "preset".to_owned(),
            Self::AutocompactCalibrationType => "calibration".to_owned(),
            Self::AutocompactCalibrationInterval => "calibration interval".to_owned(),
            Self::AutocompactCalibrate => "[auto-calibrate]".to_owned(),
            Self::AutocompactPreview => "[view preview]".to_owned(),
            Self::AutocompactAdvanced | Self::StatuslineAdvanced => "advanced".to_owned(),
            Self::AutocompactHideDefer => "hide defer advice".to_owned(),
            Self::AutocompactProvider(provider)
            | Self::Interval(provider)
            | Self::StatuslineProvider(provider) => {
                format!("  {provider}")
            }
            Self::AutocompactAccount(index) => now
                .and_then(|prefs| prefs.autocompact_accounts.get(index))
                .map_or_else(|| "  account".to_owned(), |id| format!("  {id}")),
            Self::AutocompactTtl => "cache ttl".to_owned(),
            Self::AutocompactWarmMargin => "warm min savings".to_owned(),
            Self::AutocompactColdMargin => "cold min savings".to_owned(),
            Self::AutocompactHorizon => "payback horizon".to_owned(),
            Self::ModelSelect => "model profile".to_owned(),
            Self::ModelMode => "  mode".to_owned(),
            Self::ModelContextWindow => "  ctx window".to_owned(),
            Self::ModelCliff => "  long-ctx cliff".to_owned(),
            Self::ModelLongContextInputMult => "  long-ctx in mult".to_owned(),
            Self::ModelLongContextOutputMult => "  long-ctx out mult".to_owned(),
            Self::ModelTtl => "  cache ttl".to_owned(),
            Self::ModelMinCache => "  min cache".to_owned(),
            Self::ModelReadWeight => "  read mult".to_owned(),
            Self::ModelWriteWeight => "  write mult".to_owned(),
            Self::ModelOutputWeight => "  output mult".to_owned(),
            Self::ModelInputUsd => "  input $/MTok".to_owned(),
            Self::ModelOutputUsd => "  output $/MTok".to_owned(),
            Self::ModelWarmMargin => "  warm min savings".to_owned(),
            Self::ModelColdMargin => "  cold min savings".to_owned(),
            Self::ModelHorizon => "  payback horizon".to_owned(),
            Self::ModelReset => "  reset model".to_owned(),
            Self::TelemetryPanel => "telemetry panel".to_owned(),
            Self::Animations => "animations".to_owned(),
            Self::Theme => "theme".to_owned(),
            Self::Mouse => "mouse".to_owned(),
            Self::Mascot => "armadillo".to_owned(),
            Self::AutoRefresh => "dashboard refresh".to_owned(),
            Self::StatuslineBridge => "enabled".to_owned(),
            Self::StatuslineDirection => "direction".to_owned(),
            Self::StatuslineStyle => "quota format".to_owned(),
            Self::StatuslineColor => "color".to_owned(),
            Self::StatuslineShowReset => "show reset".to_owned(),
            Self::StatuslineTelemetry => "show telemetry".to_owned(),
            Self::StatuslineTelemetryDetail => "telemetry detail".to_owned(),
            Self::StatuslineTelemetryStyle => "telemetry format".to_owned(),
            Self::StatuslineCompactDiagnostics => "compact diagnostics".to_owned(),
            Self::StatuslineCompactSavings => "compact savings".to_owned(),
            Self::StatuslineCompactBreakEven => "compact break-even".to_owned(),
            Self::StatuslineMetricEnabled(metric) => format!("  {}", metric.label()),
            Self::StatuslineMetricStyle(metric) => format!("  {} style", metric.label()),
            Self::UpdateCheck => "check for updates".to_owned(),
            Self::UpdateChannel => "update channel".to_owned(),
            Self::TelemetryShare => "share quota telemetry".to_owned(),
        }
    }

    /// What the line says about itself under the list.
    #[allow(clippy::too_many_lines)]
    fn hint(self, now: Option<&Preferences>) -> &'static str {
        match self {
            Self::DefaultPolicy => "How an account is chosen where no project says otherwise.",
            Self::Autocompact => match now.map(|prefs| prefs.autocompact.mode) {
                Some(AutocompactMode::Native) => "Using the provider CLI's default compaction.",
                Some(AutocompactMode::Observe) => {
                    "Track context and advise when compaction pays off."
                }
                Some(AutocompactMode::Adaptive) | None => {
                    "Auto-tune compaction thresholds from local session logs."
                }
            },
            Self::AutocompactPreset => match now.map(|prefs| prefs.autocompact.preset) {
                Some(AutocompactPreset::Economic) => "Compact earlier to cut estimated token cost.",
                Some(AutocompactPreset::Balanced) | None => {
                    "Balance token savings against compaction pauses."
                }
                Some(AutocompactPreset::Focus) => {
                    "Compact less often to preserve uninterrupted context."
                }
            },
            Self::AutocompactCalibrationType => {
                match now.map(|prefs| prefs.autocompact.calibration_type) {
                    Some(CalibrationType::Manual) => {
                        "Recalibrate thresholds only when triggered manually."
                    }
                    Some(CalibrationType::Periodic) => {
                        "Recalibrate thresholds automatically on the configured interval."
                    }
                    Some(CalibrationType::Auto) | None => {
                        "Recalibrate thresholds automatically on startup."
                    }
                }
            }
            Self::AutocompactCalibrationInterval => {
                "Minimum elapsed time between periodic automatic calibrations."
            }
            Self::AutocompactCalibrate => {
                "Preview exact per-model trigger and mode changes from local logs before saving."
            }
            Self::AutocompactPreview => {
                "Open simulated 40-turn context and estimated cost charts comparing compaction vs no compaction."
            }
            Self::AutocompactAdvanced => {
                "Show or hide manual cache TTL, savings margins, payback turns, and per-model overrides."
            }
            Self::AutocompactHideDefer => {
                "Hide 'keep going' (defer) tips in telemetry; show advice only when compacting saves estimated cost."
            }
            Self::AutocompactProvider(_) => {
                "Per-provider autocompact override (inherit uses the default mode)."
            }
            Self::AutocompactAccount(_) => {
                "Per-account autocompact override (inherit uses the provider or default mode)."
            }
            Self::AutocompactTtl => {
                "Prompt-cache lifetime (TTL) used to distinguish warm cache hits from expired cold cache."
            }
            Self::AutocompactWarmMargin => {
                "Minimum estimated weighted-token savings before recommending compaction while cache is warm."
            }
            Self::AutocompactColdMargin => {
                "Minimum estimated weighted-token savings before recommending compaction after cache expires."
            }
            Self::AutocompactHorizon => {
                "Turns ahead to amortize compaction overhead when estimating whether compacting pays off."
            }
            Self::ModelSelect => {
                "Choose which <provider>/<model> profile to inspect or override below."
            }
            Self::ModelMode => {
                "Per-model autocompact mode override (inherit uses account, provider, or global mode)."
            }
            Self::ModelContextWindow => "Maximum context window size for the selected model.",
            Self::ModelCliff => "Token threshold where long-context pricing kicks in (if any).",
            Self::ModelLongContextInputMult => {
                "Input/cache cost multiplier applied above the long-context cliff."
            }
            Self::ModelLongContextOutputMult => {
                "Output cost multiplier applied above the long-context cliff."
            }
            Self::ModelTtl => "Prompt-cache TTL for the selected model.",
            Self::ModelMinCache => "Minimum tokens required before prompt caching activates.",
            Self::ModelReadWeight => "Cache-read cost multiplier relative to uncached input.",
            Self::ModelWriteWeight => "Cache-write cost multiplier relative to uncached input.",
            Self::ModelOutputWeight => "Output token cost multiplier relative to uncached input.",
            Self::ModelInputUsd => "Base uncached input price ($ per million tokens).",
            Self::ModelOutputUsd => "Base uncached output price ($ per million tokens).",
            Self::ModelWarmMargin | Self::ModelColdMargin => {
                "Net equivalent-token saving margin required before recommending compaction."
            }
            Self::ModelHorizon => "Post-compaction payback horizon (in turns) for this model.",
            Self::ModelReset => {
                "Clear manual overrides for this model and restore researched defaults."
            }
            Self::TelemetryPanel => {
                "Show the side-by-side telemetry panel next to quota in Account Details."
            }
            Self::Animations => "auto reduces them over SSH.",
            Self::Theme => {
                "auto uses your terminal's native background; dark and light paint the Mata palette."
            }
            Self::Mouse => "With the mouse on, the terminal no longer selects text itself.",
            Self::Mascot => "Use text only where the drawing does not render well.",
            Self::AutoRefresh => {
                "Auto-probe while toly dash is open (dashboard only). For background probes when closed, use /setup."
            }
            Self::Interval(_) => {
                "Dashboard-only cadence while toly dash is open (not the systemd timer). Too frequent may rate-limit."
            }
            Self::StatuslineBridge => {
                "Shows account and quota in launched sessions; records quota without extra polling."
            }
            Self::StatuslineDirection => "Show quota remaining until limit or quota already used.",
            Self::StatuslineStyle => "How each quota window is drawn in the status line.",
            Self::StatuslineColor => {
                "mascot uses each session's armadillo coat; theme follows CLI colors."
            }
            Self::StatuslineShowReset => "Include the time until the quota window resets.",
            Self::StatuslineTelemetry => {
                "Append live cache and context telemetry from the active session."
            }
            Self::StatuslineTelemetryDetail => {
                "Session summary detail: compact (cache/context), standard (+window size), or full (+turns/cost)."
            }
            Self::StatuslineTelemetryStyle => {
                "Format for telemetry meters (inherit follows quota format)."
            }
            Self::StatuslineAdvanced => {
                "Show or hide advanced compaction diagnostics, savings, break-even, and per-metric overrides."
            }
            Self::StatuslineCompactDiagnostics => {
                "Opt-in: show cache state and why compaction advice was suppressed."
            }
            Self::StatuslineCompactSavings => {
                "Opt-in: show estimated compaction savings (~USD or ~eq tokens; never guaranteed)."
            }
            Self::StatuslineCompactBreakEven => {
                "Opt-in: show estimated break-even turns alongside compaction advice."
            }
            Self::StatuslineMetricEnabled(metric) => match metric {
                TelemetryMetric::Hit => "Override cache hit % visibility in the status bar.",
                TelemetryMetric::Ctx => "Override context occupancy visibility in the status bar.",
                TelemetryMetric::Tokens => {
                    "Opt-in: show read/write/new/out token breakdown in the status bar."
                }
                TelemetryMetric::Cost => "Override session USD cost visibility in the status bar.",
                TelemetryMetric::Ttft => {
                    "Opt-in: show average TTFT latency diagnostic in the status bar."
                }
                TelemetryMetric::Turns => {
                    "Override turn and compaction counts visibility in the status bar."
                }
                TelemetryMetric::CompactWarning => {
                    "Override plain compaction advice visibility in the status bar."
                }
            },
            Self::StatuslineMetricStyle(_) => {
                "Visual style override for this specific status bar metric."
            }
            Self::StatuslineProvider(_) => "Enable or disable the status line for this provider.",
            Self::UpdateCheck => "Applies the next time toly starts.",
            Self::UpdateChannel => {
                "stable: tagged releases from main. preview: rolling developer builds from develop."
            }
            Self::TelemetryShare => {
                "Opt-in: send anonymized numeric quota-drop samples to Carcara (no IDs, paths, or prompts)."
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    fn choices(self, now: &Preferences) -> Vec<Choice> {
        match self {
            Self::DefaultPolicy => choice_list(
                &[
                    SelectionPolicy::MostQuota,
                    SelectionPolicy::Priority,
                    SelectionPolicy::SoonestReset,
                ],
                now.default_policy,
                PreferenceChange::DefaultPolicy,
            ),
            Self::Autocompact
            | Self::AutocompactPreset
            | Self::AutocompactCalibrationType
            | Self::AutocompactCalibrationInterval
            | Self::AutocompactHideDefer
            | Self::AutocompactProvider(_)
            | Self::AutocompactAccount(_)
            | Self::AutocompactTtl
            | Self::AutocompactWarmMargin
            | Self::AutocompactColdMargin
            | Self::AutocompactHorizon
            | Self::TelemetryPanel => autocompact_choices(self, now),
            Self::AutocompactCalibrate
            | Self::AutocompactPreview
            | Self::AutocompactAdvanced
            | Self::ModelSelect
            | Self::ModelMode
            | Self::ModelContextWindow
            | Self::ModelCliff
            | Self::ModelLongContextInputMult
            | Self::ModelLongContextOutputMult
            | Self::ModelTtl
            | Self::ModelMinCache
            | Self::ModelReadWeight
            | Self::ModelWriteWeight
            | Self::ModelOutputWeight
            | Self::ModelInputUsd
            | Self::ModelOutputUsd
            | Self::ModelWarmMargin
            | Self::ModelColdMargin
            | Self::ModelHorizon
            | Self::ModelReset
            | Self::StatuslineAdvanced => Vec::new(),
            Self::Animations => [
                ("auto", AnimationSetting::Auto),
                ("full", AnimationSetting::Full),
                ("reduced", AnimationSetting::Reduced),
                ("off", AnimationSetting::Off),
            ]
            .map(|(label, value)| {
                (
                    label.to_owned(),
                    PreferenceChange::Animations(value),
                    value == now.animations,
                )
            })
            .to_vec(),
            Self::Theme => [
                ("auto", ThemeSetting::Auto),
                ("dark", ThemeSetting::Dark),
                ("light", ThemeSetting::Light),
            ]
            .map(|(label, value)| {
                (
                    label.to_owned(),
                    PreferenceChange::Theme(value),
                    value == now.theme,
                )
            })
            .to_vec(),
            Self::Mouse => switch(now.mouse, PreferenceChange::Mouse),
            Self::Mascot => [
                ("drawn", MascotSetting::Armadillo),
                ("text only", MascotSetting::Text),
            ]
            .map(|(label, value)| {
                (
                    label.to_owned(),
                    PreferenceChange::Mascot(value),
                    value == now.mascot,
                )
            })
            .to_vec(),
            Self::AutoRefresh => switch(now.refresh.enabled, PreferenceChange::AutoRefresh),
            Self::Interval(provider) => interval_choices(now, provider),
            Self::StatuslineBridge
            | Self::StatuslineDirection
            | Self::StatuslineStyle
            | Self::StatuslineColor
            | Self::StatuslineShowReset
            | Self::StatuslineTelemetry
            | Self::StatuslineTelemetryDetail
            | Self::StatuslineTelemetryStyle
            | Self::StatuslineCompactDiagnostics
            | Self::StatuslineCompactSavings
            | Self::StatuslineCompactBreakEven
            | Self::StatuslineMetricEnabled(_)
            | Self::StatuslineMetricStyle(_)
            | Self::StatuslineProvider(_) => statusline_choices(self, now),
            Self::UpdateCheck => switch(now.update_check, PreferenceChange::UpdateCheck),
            Self::UpdateChannel => choice_list(
                &[UpdateChannel::Stable, UpdateChannel::Preview],
                now.update_channel,
                PreferenceChange::UpdateChannel,
            ),
            Self::TelemetryShare => switch(now.telemetry_share, PreferenceChange::TelemetryShare),
        }
    }
}

/// Choices of a status line appearance setting.
#[allow(clippy::too_many_lines)]
fn statusline_choices(setting: Setting, now: &Preferences) -> Vec<Choice> {
    match setting {
        Setting::StatuslineBridge => {
            switch(now.statusline.enabled, PreferenceChange::StatuslineBridge)
        }
        Setting::StatuslineDirection => choice_list(
            &[StatuslineDirection::Remaining, StatuslineDirection::Used],
            now.statusline.direction,
            PreferenceChange::StatuslineDirection,
        ),
        Setting::StatuslineStyle => choice_list(
            &[
                StatuslineStyle::Percent,
                StatuslineStyle::Ascii,
                StatuslineStyle::Blocks,
                StatuslineStyle::Compact,
            ],
            now.statusline.style,
            PreferenceChange::StatuslineStyle,
        ),
        Setting::StatuslineColor => choice_list(
            &[
                StatuslineColor::Mascot,
                StatuslineColor::Theme,
                StatuslineColor::Fixed,
                StatuslineColor::None,
            ],
            now.statusline.color,
            PreferenceChange::StatuslineColor,
        ),
        Setting::StatuslineShowReset => switch(
            now.statusline.show_reset,
            PreferenceChange::StatuslineShowReset,
        ),
        Setting::StatuslineTelemetry => switch(
            now.statusline.show_telemetry,
            PreferenceChange::StatuslineTelemetry,
        ),
        Setting::StatuslineTelemetryDetail => choice_list(
            &[
                StatuslineTelemetryDetail::Compact,
                StatuslineTelemetryDetail::Standard,
                StatuslineTelemetryDetail::Full,
            ],
            now.statusline.telemetry_detail,
            PreferenceChange::StatuslineTelemetryDetail,
        ),
        Setting::StatuslineTelemetryStyle => choice_list(
            &[
                StatuslineTelemetryStyle::Inherit,
                StatuslineTelemetryStyle::Percent,
                StatuslineTelemetryStyle::Ascii,
                StatuslineTelemetryStyle::Blocks,
                StatuslineTelemetryStyle::Compact,
            ],
            now.statusline.telemetry_style,
            PreferenceChange::StatuslineTelemetryStyle,
        ),
        Setting::StatuslineCompactDiagnostics => switch(
            now.statusline.show_compact_diagnostics,
            PreferenceChange::StatuslineCompactDiagnostics,
        ),
        Setting::StatuslineCompactSavings => switch(
            now.statusline.show_compact_savings,
            PreferenceChange::StatuslineCompactSavings,
        ),
        Setting::StatuslineCompactBreakEven => switch(
            now.statusline.show_compact_break_even,
            PreferenceChange::StatuslineCompactBreakEven,
        ),
        Setting::StatuslineMetricEnabled(metric) => statusline_metric_enabled_choices(metric, now),
        Setting::StatuslineMetricStyle(metric) => {
            let current = now.statusline.telemetry_metrics.get(metric).style;
            [
                StatuslineTelemetryStyle::Inherit,
                StatuslineTelemetryStyle::Percent,
                StatuslineTelemetryStyle::Ascii,
                StatuslineTelemetryStyle::Blocks,
                StatuslineTelemetryStyle::Compact,
            ]
            .into_iter()
            .map(|value| {
                (
                    value.to_string(),
                    PreferenceChange::StatuslineMetricStyle(metric, value),
                    value == current,
                )
            })
            .collect()
        }
        Setting::StatuslineProvider(provider) => {
            let enabled = now.statusline.providers.enabled_for(provider);
            [true, false]
                .map(|value| {
                    (
                        on_or_off(value).to_owned(),
                        PreferenceChange::StatuslineProvider(provider, value),
                        value == enabled,
                    )
                })
                .to_vec()
        }
        _ => Vec::new(),
    }
}

/// Choices for toggling one per-metric visibility override.
fn statusline_metric_enabled_choices(metric: TelemetryMetric, now: &Preferences) -> Vec<Choice> {
    let enabled = now.statusline.telemetry_metrics.get(metric).enabled;
    let inherited = now.statusline.inherited_metric_enabled(metric);
    [
        (format!("inherit ({})", on_or_off(inherited)), None),
        ("on".to_owned(), Some(true)),
        ("off".to_owned(), Some(false)),
    ]
    .into_iter()
    .map(|(label, value)| {
        (
            label,
            PreferenceChange::StatuslineMetricEnabled(metric, value),
            value == enabled,
        )
    })
    .collect()
}

/// Choices of the autocompact tab.
fn autocompact_choices(setting: Setting, now: &Preferences) -> Vec<Choice> {
    match setting {
        Setting::Autocompact => choice_list(
            &[
                AutocompactMode::Native,
                AutocompactMode::Observe,
                AutocompactMode::Adaptive,
            ],
            now.autocompact.mode,
            PreferenceChange::Autocompact,
        ),
        Setting::AutocompactPreset => choice_list(
            &AutocompactPreset::all(),
            now.autocompact.preset,
            PreferenceChange::AutocompactPreset,
        ),
        Setting::AutocompactCalibrationType => choice_list(
            &CalibrationType::all(),
            now.autocompact.calibration_type,
            PreferenceChange::AutocompactCalibrationType,
        ),
        Setting::AutocompactCalibrationInterval => calibration_interval_choices(now),
        Setting::AutocompactHideDefer => switch(
            now.autocompact.hide_defer_advice,
            PreferenceChange::AutocompactHideDefer,
        ),
        Setting::TelemetryPanel => switch(now.telemetry_panel, PreferenceChange::TelemetryPanel),
        Setting::AutocompactTtl => [180, 300, 600, 1800, 86_400]
            .into_iter()
            .map(|secs| {
                let label = if secs >= 3_600 {
                    format!("{} h", secs / 3_600)
                } else {
                    format!("{} min", secs / MINUTE)
                };
                (
                    label,
                    PreferenceChange::AutocompactTtl(secs),
                    secs == now.autocompact.provider_ttl_secs,
                )
            })
            .collect(),
        Setting::AutocompactWarmMargin => [5_000, 10_000, 15_000, 25_000, 40_000]
            .into_iter()
            .map(|units| {
                (
                    format!("{}k wt", units / 1_000),
                    PreferenceChange::AutocompactWarmMargin(units),
                    units == now.autocompact.warm_min_savings_eq,
                )
            })
            .collect(),
        Setting::AutocompactColdMargin => [0, 2_000, 5_000, 10_000]
            .into_iter()
            .map(|units| {
                let label = if units == 0 {
                    "0 wt".to_owned()
                } else {
                    format!("{}k wt", units / 1_000)
                };
                (
                    label,
                    PreferenceChange::AutocompactColdMargin(units),
                    units == now.autocompact.cold_min_savings_eq,
                )
            })
            .collect(),
        Setting::AutocompactHorizon => [4, 6, 8, 12, 16]
            .into_iter()
            .map(|turns| {
                (
                    format!("{turns} turns"),
                    PreferenceChange::AutocompactHorizon(turns),
                    turns == now.autocompact.payback_turns,
                )
            })
            .collect(),
        Setting::AutocompactProvider(provider) => {
            let stored = now.autocompact.providers.get(&provider).copied();
            autocompact_mode_choices("inherit".to_owned(), stored, |value| {
                PreferenceChange::AutocompactProvider(provider, value)
            })
        }
        Setting::AutocompactAccount(index) => {
            let Some(account) = now.autocompact_accounts.get(index) else {
                return Vec::new();
            };
            let stored = now.autocompact.accounts.get(account).copied();
            autocompact_mode_choices("inherit".to_owned(), stored, |value| {
                PreferenceChange::AutocompactAccount(account.clone(), value)
            })
        }
        _ => Vec::new(),
    }
}

fn calibration_interval_choices(now: &Preferences) -> Vec<Choice> {
    let stored = now.autocompact.calibration_interval;
    let mut intervals = CalibrationInterval::PRESETS.to_vec();
    if !intervals.contains(&stored) {
        intervals.push(stored);
        intervals.sort_unstable();
    }
    intervals
        .into_iter()
        .map(|interval| {
            (
                interval.label(),
                PreferenceChange::AutocompactCalibrationInterval(interval),
                interval == stored,
            )
        })
        .collect()
}

/// Choices for an optional per-provider or per-account [`AutocompactMode`] override.
fn autocompact_mode_choices(
    inherit_label: String,
    stored: Option<AutocompactMode>,
    make_change: impl Fn(Option<AutocompactMode>) -> PreferenceChange,
) -> Vec<Choice> {
    [
        (inherit_label, None),
        ("native".to_owned(), Some(AutocompactMode::Native)),
        ("observe".to_owned(), Some(AutocompactMode::Observe)),
        ("adaptive".to_owned(), Some(AutocompactMode::Adaptive)),
    ]
    .into_iter()
    .map(|(label, value)| (label, make_change(value), value == stored))
    .collect()
}

fn known_models(now: &Preferences) -> Vec<String> {
    let mut keys: Vec<String> = MODEL_PRESETS.iter().map(|s| (*s).to_owned()).collect();
    let push_unique = |keys: &mut Vec<String>, candidate: &str| {
        if !keys.iter().any(|existing| existing == candidate) {
            keys.push(candidate.to_owned());
        }
    };
    for key in now.observed_models.keys() {
        push_unique(&mut keys, key);
    }
    for report in &now.calibration_reports {
        push_unique(&mut keys, &report.model_key);
    }
    for provider in REFRESHED {
        push_unique(&mut keys, &format!("{provider}/*"));
    }
    for key in now.autocompact.models.keys() {
        push_unique(&mut keys, key);
    }
    keys
}

/// Builds choices for a floating-point [`ModelProfileOverride`] field, keeping any hand-written value.
fn f64_model_choices(
    default_label: String,
    presets: &[f64],
    stored: Option<f64>,
    tol: f64,
    format_val: impl Fn(f64) -> String,
    make_change: impl Fn(Option<f64>) -> PreferenceChange,
) -> Vec<Choice> {
    let mut values: Vec<f64> = presets.to_vec();
    if let Some(custom) = stored
        && !values.iter().any(|&v| (v - custom).abs() < tol)
    {
        values.push(custom);
        values.sort_by(f64::total_cmp);
    }
    let mut choices = vec![(default_label, make_change(None), stored.is_none())];
    for value in values {
        let in_force = stored.is_some_and(|v| (v - value).abs() < tol);
        choices.push((format_val(value), make_change(Some(value)), in_force));
    }
    choices
}

/// Builds choices for an integer [`ModelProfileOverride`] field, keeping any hand-written value.
fn u64_model_choices(
    default_label: String,
    presets: &[u64],
    stored: Option<u64>,
    format_val: impl Fn(u64) -> String,
    make_change: impl Fn(Option<u64>) -> PreferenceChange,
) -> Vec<Choice> {
    let mut values: Vec<u64> = presets.to_vec();
    if let Some(custom) = stored
        && !values.contains(&custom)
    {
        values.push(custom);
        values.sort_unstable();
    }
    let mut choices = vec![(default_label, make_change(None), stored.is_none())];
    for value in values {
        choices.push((
            format_val(value),
            make_change(Some(value)),
            stored == Some(value),
        ));
    }
    choices
}

fn parse_model_key(key: &str) -> (ProviderKind, Option<&str>) {
    match key.split_once('/') {
        Some((prov, model)) if let Ok(kind) = prov.parse::<ProviderKind>() => {
            let model_opt = (!model.is_empty() && model != "*").then_some(model);
            (kind, model_opt)
        }
        _ => (ProviderKind::Claude, Some(key)),
    }
}

fn resolved_model_profile(now: &Preferences, key: &str) -> ModelTelemetryProfile {
    let (provider, model) = parse_model_key(key);
    let base = default_model_profile(provider, model);
    now.autocompact
        .models
        .get(key)
        .map_or(base, |ovr| ovr.apply_to(&base))
}

#[allow(clippy::too_many_lines)]
fn model_choices(setting: Setting, now: &Preferences, model_key: &str) -> Vec<Choice> {
    if setting == Setting::ModelSelect {
        return known_models(now)
            .into_iter()
            .map(|key| {
                let in_force = key == model_key;
                (key.clone(), PreferenceChange::ModelReset(key), in_force)
            })
            .collect();
    }
    let ovr = now.autocompact.models.get(model_key);
    let eff = resolved_model_profile(now, model_key);
    let key = model_key.to_owned();
    let format_k = |tokens: u64| {
        if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
            format!("{}M", tokens / 1_000_000)
        } else if tokens.is_multiple_of(1_000) {
            format!("{}k", tokens / 1_000)
        } else {
            format!("{tokens}")
        }
    };
    let format_ttl = |secs: u64| match secs {
        300 => "5 min".to_owned(),
        1_800 => "30 min".to_owned(),
        3_600 => "1 h".to_owned(),
        86_400 => "24 h".to_owned(),
        _ => format!("{secs}s"),
    };
    match setting {
        Setting::ModelMode => {
            autocompact_mode_choices("inherit".to_owned(), ovr.and_then(|o| o.mode), |v| {
                PreferenceChange::ModelMode(key.clone(), v)
            })
        }
        Setting::ModelContextWindow => u64_model_choices(
            format!("default ({}k)", eff.context_window / 1_000),
            &[100_000, 200_000, 272_000, 400_000, 1_000_000],
            ovr.and_then(|o| o.context_window),
            format_k,
            |v| PreferenceChange::ModelContextWindow(key.clone(), v),
        ),
        Setting::ModelCliff => u64_model_choices(
            eff.long_context_cliff.map_or_else(
                || "default (none)".to_owned(),
                |c| format!("default ({}k)", c / 1_000),
            ),
            &[100_000, 200_000, 272_000, 500_000],
            ovr.and_then(|o| o.long_context_cliff),
            format_k,
            |v| PreferenceChange::ModelCliff(key.clone(), v),
        ),
        Setting::ModelLongContextInputMult => f64_model_choices(
            format!("default ({:.1}x)", eff.long_context_input_mult),
            &[1.0, 1.5, 2.0, 5.0],
            ovr.and_then(|o| o.long_context_input_mult),
            1e-6,
            |v| format!("{v:.1}x"),
            |v| PreferenceChange::ModelLongContextInputMult(key.clone(), v),
        ),
        Setting::ModelLongContextOutputMult => f64_model_choices(
            format!("default ({:.1}x)", eff.long_context_output_mult),
            &[1.0, 1.5, 2.0, 5.0],
            ovr.and_then(|o| o.long_context_output_mult),
            1e-6,
            |v| format!("{v:.1}x"),
            |v| PreferenceChange::ModelLongContextOutputMult(key.clone(), v),
        ),
        Setting::ModelTtl => u64_model_choices(
            format!("default ({})", format_ttl(eff.cache_ttl_secs)),
            &[300, 1_800, 3_600, 86_400],
            ovr.and_then(|o| o.cache_ttl_secs),
            format_ttl,
            |v| PreferenceChange::ModelTtl(key.clone(), v),
        ),
        Setting::ModelMinCache => u64_model_choices(
            format!("default ({} tok)", eff.min_cache_tokens),
            &[1_024, 2_048, 4_096, 8_192],
            ovr.and_then(|o| o.min_cache_tokens),
            |tokens| format!("{tokens} tok"),
            |v| PreferenceChange::ModelMinCache(key.clone(), v),
        ),
        Setting::ModelReadWeight => f64_model_choices(
            format!("default ({:.2}x)", eff.read_weight),
            &[0.05, 0.10, 0.25, 0.50],
            ovr.and_then(|o| o.read_weight),
            1e-6,
            |w| format!("{w:.2}x"),
            |v| PreferenceChange::ModelReadWeight(key.clone(), v),
        ),
        Setting::ModelWriteWeight => f64_model_choices(
            format!("default ({:.2}x)", eff.write_weight),
            &[1.00, 1.25, 2.00, 2.50],
            ovr.and_then(|o| o.write_weight),
            1e-6,
            |w| format!("{w:.2}x"),
            |v| PreferenceChange::ModelWriteWeight(key.clone(), v),
        ),
        Setting::ModelOutputWeight => f64_model_choices(
            format!("default ({:.1}x)", eff.output_weight),
            &[2.0, 4.0, 5.0, 8.0],
            ovr.and_then(|o| o.output_weight),
            1e-6,
            |w| format!("{w:.1}x"),
            |v| PreferenceChange::ModelOutputWeight(key.clone(), v),
        ),
        Setting::ModelInputUsd => f64_model_choices(
            format!("default (${:.2}/M)", eff.input_usd_per_mtok),
            &[0.10, 0.50, 1.25, 2.00, 4.00, 8.00],
            ovr.and_then(|o| o.input_usd_per_mtok),
            1e-6,
            |usd| format!("${usd:.2}/M"),
            |v| PreferenceChange::ModelInputUsd(key.clone(), v),
        ),
        Setting::ModelOutputUsd => f64_model_choices(
            format!("default (${:.2}/M)", eff.output_usd_per_mtok),
            &[0.50, 0.60, 5.00, 10.00, 15.00, 20.00],
            ovr.and_then(|o| o.output_usd_per_mtok),
            1e-6,
            |usd| format!("${usd:.2}/M"),
            |v| PreferenceChange::ModelOutputUsd(key.clone(), v),
        ),
        Setting::ModelWarmMargin => f64_model_choices(
            format!("default ({:.0}k)", eff.warm_min_savings_eq / 1_000.0),
            &[5_000.0, 10_000.0, 15_000.0, 25_000.0, 40_000.0],
            ovr.and_then(|o| o.warm_min_savings_eq),
            1.0,
            |u| format!("{:.0}k wt", u / 1_000.0),
            |v| PreferenceChange::ModelWarmMargin(key.clone(), v),
        ),
        Setting::ModelColdMargin => f64_model_choices(
            format!("default ({:.0}k)", eff.cold_min_savings_eq / 1_000.0),
            &[0.0, 2_000.0, 5_000.0, 10_000.0],
            ovr.and_then(|o| o.cold_min_savings_eq),
            1.0,
            |u| format!("{:.0}k wt", u / 1_000.0),
            |v| PreferenceChange::ModelColdMargin(key.clone(), v),
        ),
        Setting::ModelHorizon => u64_model_choices(
            format!("default ({} turns)", eff.payback_turns),
            &[4, 6, 8, 12, 16],
            ovr.and_then(|o| o.payback_turns),
            |turns| format!("{turns} turns"),
            |v| PreferenceChange::ModelHorizon(key.clone(), v),
        ),
        Setting::ModelReset => vec![
            (
                "keep current".to_owned(),
                PreferenceChange::ModelReset(key.clone()),
                true,
            ),
            (
                "reset to defaults".to_owned(),
                PreferenceChange::ModelReset(key),
                false,
            ),
        ],
        _ => Vec::new(),
    }
}

/// The open list of values of one setting.
#[derive(Debug, Clone)]
struct Chooser {
    setting: Setting,
    choices: Vec<Choice>,
    cursor: usize,
}

/// What a key on this screen asks the event loop to do.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum SettingsEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    Save(PreferenceChange),
    CalibrateAutocompact(AutocompactPreset),
}

/// Chart layout shown inside the full-size BRT forecast modal.
/// Unsaved calibration consequences modal state.
#[derive(Debug, Clone, Default)]
pub(super) struct CalibrationPreviewState {
    pub(super) scroll: usize,
    pub(super) confirm: bool,
}

/// Page step when scrolling the calibration preview modal.
const CALIBRATION_PREVIEW_PAGE: usize = 6;

/// What the user has chosen on the settings screen.
#[derive(Debug, Clone, Default)]
#[allow(clippy::struct_excessive_bools)]
pub(super) struct SettingsState {
    /// Absent until it is read, or when it cannot be.
    preferences: Option<Preferences>,
    tab: Tab,
    line: usize,
    model_cursor: usize,
    statusline_advanced: bool,
    autocompact_advanced: bool,
    preview_modal: bool,
    calibration_preview: Option<CalibrationPreviewState>,
    calibration_max_scroll: Cell<Option<usize>>,
    chooser: Option<Chooser>,
    help: bool,
    notice: Option<String>,
}

/// The place one step from `at` among `count`, wrapping around.
fn stepped(at: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    (at + if forward { 1 } else { count - 1 }) % count
}

impl SettingsState {
    /// Starts the screen over, before the settings are read.
    pub(super) fn open(&mut self) {
        *self = Self::default();
    }

    pub(super) fn show(&mut self, preferences: Preferences) {
        let len = self
            .tab
            .lines_for(
                Some(&preferences),
                self.statusline_advanced,
                self.autocompact_advanced,
            )
            .len();
        self.line = self.line.min(len.saturating_sub(1));
        self.preferences = Some(preferences);
    }

    pub(super) fn visible_settings(&self) -> Vec<Setting> {
        self.tab.lines_for(
            self.preferences.as_ref(),
            self.statusline_advanced,
            self.autocompact_advanced,
        )
    }

    const fn is_model_setting(setting: Setting) -> bool {
        matches!(
            setting,
            Setting::ModelSelect
                | Setting::ModelMode
                | Setting::ModelContextWindow
                | Setting::ModelCliff
                | Setting::ModelLongContextInputMult
                | Setting::ModelLongContextOutputMult
                | Setting::ModelTtl
                | Setting::ModelMinCache
                | Setting::ModelReadWeight
                | Setting::ModelWriteWeight
                | Setting::ModelOutputWeight
                | Setting::ModelInputUsd
                | Setting::ModelOutputUsd
                | Setting::ModelWarmMargin
                | Setting::ModelColdMargin
                | Setting::ModelHorizon
                | Setting::ModelReset
        )
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Returns `true` when `setting` has no effect under the current parent toggle/mode.
    pub(super) fn is_setting_inactive(setting: Setting, now: &Preferences) -> bool {
        match setting {
            Setting::AutocompactPreset
            | Setting::AutocompactCalibrationType
            | Setting::AutocompactCalibrationInterval
            | Setting::AutocompactCalibrate
            | Setting::AutocompactHideDefer
            | Setting::AutocompactTtl
            | Setting::AutocompactWarmMargin
            | Setting::AutocompactColdMargin
            | Setting::AutocompactHorizon => now.autocompact.mode == AutocompactMode::Native,
            Setting::StatuslineDirection
            | Setting::StatuslineStyle
            | Setting::StatuslineColor
            | Setting::StatuslineShowReset
            | Setting::StatuslineTelemetry
            | Setting::StatuslineProvider(_)
            | Setting::StatuslineCompactDiagnostics
            | Setting::StatuslineCompactSavings
            | Setting::StatuslineCompactBreakEven
            | Setting::StatuslineMetricEnabled(_)
            | Setting::StatuslineMetricStyle(_) => !now.statusline.enabled,
            Setting::StatuslineTelemetryDetail | Setting::StatuslineTelemetryStyle => {
                !now.statusline.enabled || !now.statusline.show_telemetry
            }
            _ => false,
        }
    }

    /// Selected `<provider>/<model>` key in the autocompact model editor.
    fn selected_model_key(&self, now: &Preferences) -> String {
        let models = known_models(now);
        models
            .get(self.model_cursor.min(models.len().saturating_sub(1)))
            .cloned()
            .unwrap_or_else(|| MODEL_PRESETS[0].to_owned())
    }

    /// Model key and effective autocompact config, reflecting any highlighted chooser choice.
    pub(super) fn preview_autocompact(&self, now: &Preferences) -> (String, AutocompactSettings) {
        let mut model_key = self.selected_model_key(now);
        let mut preview = now.autocompact.clone();
        if let Some(chooser) = &self.chooser {
            if chooser.setting == Setting::ModelSelect {
                let models = known_models(now);
                if let Some(key) = models.get(chooser.cursor) {
                    model_key.clone_from(key);
                }
            } else if let Some((_, change, _)) = chooser.choices.get(chooser.cursor) {
                let mut temp = AppConfig {
                    autocompact: preview,
                    ..AppConfig::default()
                };
                change.clone().apply(&mut temp);
                preview = temp.autocompact;
            }
        }
        (model_key, preview)
    }

    fn setting_value(&self, setting: Setting, now: &Preferences) -> String {
        match setting {
            Setting::AutocompactCalibrate => {
                let count = now.calibration_reports.len();
                if count > 0 {
                    format!("{count} models")
                } else {
                    "run".to_owned()
                }
            }
            Setting::AutocompactPreview => "open modal".to_owned(),
            Setting::StatuslineAdvanced => {
                if self.statusline_advanced {
                    "▾ hide".to_owned()
                } else {
                    "▸ show".to_owned()
                }
            }
            Setting::AutocompactAdvanced => {
                if self.autocompact_advanced {
                    "▾ hide".to_owned()
                } else {
                    "▸ show".to_owned()
                }
            }
            _ => {
                let choices = if Self::is_model_setting(setting) {
                    let key = self.selected_model_key(now);
                    model_choices(setting, now, &key)
                } else {
                    setting.choices(now)
                };
                choices
                    .into_iter()
                    .find_map(|(label, _, in_force)| in_force.then_some(label))
                    .unwrap_or_default()
            }
        }
    }

    fn handle_calibration_preview_key(&mut self, code: KeyCode) -> SettingsEffect {
        let max_scroll = self.calibration_max_scroll.get();
        let Some(modal) = &mut self.calibration_preview else {
            return SettingsEffect::None;
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.calibration_preview = None;
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                modal.confirm = !modal.confirm;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let next = modal.scroll.saturating_add(1);
                modal.scroll = max_scroll.map_or(next, |max| next.min(max));
            }
            KeyCode::PageDown => {
                let next = modal.scroll.saturating_add(CALIBRATION_PREVIEW_PAGE);
                modal.scroll = max_scroll.map_or(next, |max| next.min(max));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let cur = max_scroll.map_or(modal.scroll, |max| modal.scroll.min(max));
                modal.scroll = cur.saturating_sub(1);
            }
            KeyCode::PageUp => {
                let cur = max_scroll.map_or(modal.scroll, |max| modal.scroll.min(max));
                modal.scroll = cur.saturating_sub(CALIBRATION_PREVIEW_PAGE);
            }
            KeyCode::Home => modal.scroll = 0,
            KeyCode::End => {
                if let Some(max) = max_scroll {
                    modal.scroll = max;
                }
            }
            KeyCode::Enter => {
                let confirm = modal.confirm;
                self.calibration_preview = None;
                if confirm && let Some(preferences) = &self.preferences {
                    return SettingsEffect::CalibrateAutocompact(preferences.autocompact.preset);
                }
            }
            _ => {}
        }
        SettingsEffect::None
    }

    fn handle_chooser_key(&mut self, code: KeyCode) -> SettingsEffect {
        let Some(chooser) = &mut self.chooser else {
            return SettingsEffect::None;
        };
        let count = chooser.choices.len();
        match code {
            KeyCode::Down | KeyCode::Char('j') => {
                chooser.cursor = stepped(chooser.cursor, count, true);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                chooser.cursor = stepped(chooser.cursor, count, false);
            }
            KeyCode::Esc | KeyCode::Char('q') => self.chooser = None,
            KeyCode::Enter => {
                let setting = chooser.setting;
                if setting == Setting::ModelSelect {
                    self.model_cursor = chooser.cursor;
                    self.chooser = None;
                    return SettingsEffect::None;
                }
                // Picking the value in force saves nothing.
                let picked = chooser
                    .choices
                    .get(chooser.cursor)
                    .filter(|(.., in_force)| !in_force)
                    .map(|(_, change, _)| change.clone());
                self.chooser = None;
                if let Some(change) = picked {
                    return SettingsEffect::Save(change);
                }
            }
            _ => {}
        }
        SettingsEffect::None
    }

    /// Handles one key.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> SettingsEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                SettingsEffect::Quit
            } else {
                SettingsEffect::None
            };
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return SettingsEffect::None;
        }
        if self.preview_modal {
            match code {
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => self.preview_modal = false,
                KeyCode::Right | KeyCode::Char('l') => {
                    let count = self
                        .preferences
                        .as_ref()
                        .map_or(0, |prefs| known_models(prefs).len());
                    if count > 0 {
                        self.model_cursor = stepped(self.model_cursor, count, true);
                    }
                }
                KeyCode::Left | KeyCode::Char('h') => {
                    let count = self
                        .preferences
                        .as_ref()
                        .map_or(0, |prefs| known_models(prefs).len());
                    if count > 0 {
                        self.model_cursor = stepped(self.model_cursor, count, false);
                    }
                }
                _ => {}
            }
            return SettingsEffect::None;
        }
        if self.calibration_preview.is_some() {
            return self.handle_calibration_preview_key(code);
        }
        if self.chooser.is_some() {
            return self.handle_chooser_key(code);
        }
        if closes {
            return SettingsEffect::Back;
        }
        match code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Tab | KeyCode::Right => self.switch_tab(true),
            KeyCode::BackTab | KeyCode::Left => self.switch_tab(false),
            KeyCode::Down | KeyCode::Char('j') => {
                let count = self.visible_settings().len();
                self.line = stepped(self.line, count, true);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let count = self.visible_settings().len();
                self.line = stepped(self.line, count, false);
            }
            KeyCode::Enter => return self.activate_selected(),
            _ => {}
        }
        SettingsEffect::None
    }

    fn switch_tab(&mut self, forward: bool) {
        let at = Tab::ALL.iter().position(|tab| *tab == self.tab);
        self.tab = Tab::ALL[stepped(at.unwrap_or_default(), Tab::ALL.len(), forward)];
        self.line = 0;
        self.notice = None;
    }

    fn activate_selected(&mut self) -> SettingsEffect {
        let Some(preferences) = &self.preferences else {
            return SettingsEffect::None;
        };
        let Some(setting) = self.visible_settings().get(self.line).copied() else {
            return SettingsEffect::None;
        };
        match setting {
            Setting::AutocompactCalibrate => {
                self.notice = None;
                self.calibration_max_scroll.set(None);
                self.calibration_preview = Some(CalibrationPreviewState {
                    scroll: 0,
                    confirm: false,
                });
                return SettingsEffect::None;
            }
            Setting::AutocompactPreview => {
                self.preview_modal = true;
                self.notice = None;
                return SettingsEffect::None;
            }
            Setting::StatuslineAdvanced => {
                self.statusline_advanced = !self.statusline_advanced;
                let count = self.visible_settings().len();
                self.line = self.line.min(count.saturating_sub(1));
                self.notice = None;
                return SettingsEffect::None;
            }
            Setting::AutocompactAdvanced => {
                self.autocompact_advanced = !self.autocompact_advanced;
                let count = self.visible_settings().len();
                self.line = self.line.min(count.saturating_sub(1));
                self.notice = None;
                return SettingsEffect::None;
            }
            _ => {}
        }
        let choices = if Self::is_model_setting(setting) {
            let key = self.selected_model_key(preferences);
            model_choices(setting, preferences, &key)
        } else {
            setting.choices(preferences)
        };
        let cursor = choices
            .iter()
            .position(|(.., in_force)| *in_force)
            .unwrap_or_default();
        self.notice = None;
        self.chooser = Some(Chooser {
            setting,
            choices,
            cursor,
        });
        SettingsEffect::None
    }
}
