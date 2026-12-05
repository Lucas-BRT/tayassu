use crate::atomic::{FileLock, Persistable, StorageFormat};
use crate::error::StoreError;
use crate::refresh_interval::RefreshInterval;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;
use toly_core::{
    AccountConfig, AccountId, AutocompactMode, AutocompactPreset, BrtConfig, ChainName,
    DEFAULT_BRT_PAYBACK_TURNS, FallbackTarget, ModelName, ModelProfileOverride,
    ModelTelemetryProfile, ProviderKind, SelectionPolicy, Shade, default_model_profile,
    model_profile_key,
};

/// Sibling lock filename for configuration read-modify-write operations.
const CONFIG_LOCK_FILE_NAME: &str = "config.lock";

/// Returns `true` for serde defaults where a feature is enabled unless explicitly disabled.
const fn default_true() -> bool {
    true
}

/// How much the terminal interface animates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnimationSetting {
    /// No explicit choice: reduced over SSH, full otherwise.
    #[default]
    Auto,
    Full,
    /// No movement.
    Reduced,
    /// Animations disabled.
    Off,
}

/// Colour theme of the terminal interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeSetting {
    /// Uses the terminal's native background and foreground, adapting accents to `COLORFGBG`.
    #[default]
    #[serde(alias = "native")]
    Auto,
    Dark,
    Light,
}

/// What stands for each account on the terminal interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MascotSetting {
    #[default]
    Armadillo,
    /// No drawing, for terminals that do not render it well: the state in words.
    Text,
}

/// Whether the first run setup of the terminal interface is still to be offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SetupProgress {
    #[default]
    Pending,
    /// It was finished or skipped.
    Done,
}

/// Whether the status line shows quota remaining or quota used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatuslineDirection {
    #[default]
    Remaining,
    Used,
}

impl StatuslineDirection {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Remaining => "remaining",
            Self::Used => "used",
        }
    }
}

impl fmt::Display for StatuslineDirection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for StatuslineDirection {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "remaining" => Ok(Self::Remaining),
            "used" => Ok(Self::Used),
            _ => Err(format!(
                "invalid statusline direction '{raw}'; expected remaining or used"
            )),
        }
    }
}

/// How each quota window is rendered in the status line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatuslineStyle {
    #[default]
    Percent,
    Ascii,
    Blocks,
    Compact,
}

impl StatuslineStyle {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Ascii => "ascii",
            Self::Blocks => "blocks",
            Self::Compact => "compact",
        }
    }
}

impl fmt::Display for StatuslineStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for StatuslineStyle {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "percent" => Ok(Self::Percent),
            "ascii" => Ok(Self::Ascii),
            "blocks" => Ok(Self::Blocks),
            "compact" => Ok(Self::Compact),
            _ => Err(format!(
                "invalid statusline style '{raw}'; expected percent, ascii, blocks or compact"
            )),
        }
    }
}

/// How colors are chosen for the status line indicator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatuslineColor {
    #[default]
    Mascot,
    Theme,
    Fixed,
    None,
}

impl StatuslineColor {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mascot => "mascot",
            Self::Theme => "theme",
            Self::Fixed => "fixed",
            Self::None => "none",
        }
    }
}

impl fmt::Display for StatuslineColor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for StatuslineColor {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mascot" => Ok(Self::Mascot),
            "theme" => Ok(Self::Theme),
            "fixed" => Ok(Self::Fixed),
            "none" => Ok(Self::None),
            _ => Err(format!(
                "invalid statusline color '{raw}'; expected mascot, theme, fixed or none"
            )),
        }
    }
}

/// Which providers receive `toly`'s status line integration when enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct StatuslineProviders {
    pub agy: bool,
    pub claude: bool,
    pub codex: bool,
    pub opencode: bool,
}

impl Default for StatuslineProviders {
    fn default() -> Self {
        Self {
            agy: true,
            claude: true,
            codex: true,
            opencode: true,
        }
    }
}

impl StatuslineProviders {
    /// Whether `provider` is enabled in the status line configuration.
    #[must_use]
    pub const fn enabled_for(self, provider: ProviderKind) -> bool {
        match provider {
            ProviderKind::Agy => self.agy,
            ProviderKind::Claude => self.claude,
            ProviderKind::Codex => self.codex,
            ProviderKind::Opencode => self.opencode,
            ProviderKind::Copilot => false,
        }
    }

    /// Enables or disables `provider` in the status line configuration.
    pub const fn set(&mut self, provider: ProviderKind, enabled: bool) {
        match provider {
            ProviderKind::Agy => self.agy = enabled,
            ProviderKind::Claude => self.claude = enabled,
            ProviderKind::Codex => self.codex = enabled,
            ProviderKind::Opencode => self.opencode = enabled,
            ProviderKind::Copilot => {}
        }
    }
}

/// How much session telemetry appears when `show_telemetry` is enabled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatuslineTelemetryDetail {
    #[default]
    Compact,
    Standard,
    Full,
}

impl StatuslineTelemetryDetail {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Full => "full",
        }
    }
}

impl fmt::Display for StatuslineTelemetryDetail {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for StatuslineTelemetryDetail {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "compact" => Ok(Self::Compact),
            "standard" => Ok(Self::Standard),
            "full" => Ok(Self::Full),
            _ => Err(format!(
                "invalid statusline telemetry detail '{raw}'; expected compact, standard or full"
            )),
        }
    }
}

/// Visual style used for the status line telemetry chip (`inherit` follows `style`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StatuslineTelemetryStyle {
    #[default]
    Inherit,
    Percent,
    Ascii,
    Blocks,
    Compact,
}

impl StatuslineTelemetryStyle {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Percent => "percent",
            Self::Ascii => "ascii",
            Self::Blocks => "blocks",
            Self::Compact => "compact",
        }
    }

    /// Resolves `Inherit` against the primary status line `base` style.
    #[must_use]
    pub const fn resolve(self, base: StatuslineStyle) -> StatuslineStyle {
        match self {
            Self::Inherit => base,
            Self::Percent => StatuslineStyle::Percent,
            Self::Ascii => StatuslineStyle::Ascii,
            Self::Blocks => StatuslineStyle::Blocks,
            Self::Compact => StatuslineStyle::Compact,
        }
    }
}

impl fmt::Display for StatuslineTelemetryStyle {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for StatuslineTelemetryStyle {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inherit" => Ok(Self::Inherit),
            "percent" => Ok(Self::Percent),
            "ascii" => Ok(Self::Ascii),
            "blocks" => Ok(Self::Blocks),
            "compact" => Ok(Self::Compact),
            _ => Err(format!(
                "invalid statusline telemetry style '{raw}'; expected inherit, percent, ascii, blocks or compact"
            )),
        }
    }
}

/// Identifier of a single telemetry metric rendered in the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TelemetryMetric {
    Hit,
    Ctx,
    Tokens,
    Cost,
    Ttft,
    Turns,
    CompactWarning,
}

impl TelemetryMetric {
    pub const ALL: [Self; 7] = [
        Self::Hit,
        Self::Ctx,
        Self::Tokens,
        Self::Cost,
        Self::Ttft,
        Self::Turns,
        Self::CompactWarning,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hit => "hit",
            Self::Ctx => "ctx",
            Self::Tokens => "tokens",
            Self::Cost => "cost",
            Self::Ttft => "ttft",
            Self::Turns => "turns",
            Self::CompactWarning => "compact-warning",
        }
    }

    /// Plain-language display label used in settings screens and documentation.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hit => "cache",
            Self::Ctx => "context",
            Self::Tokens => "token breakdown",
            Self::Cost => "cost",
            Self::Ttft => "ttft latency",
            Self::Turns => "turns",
            Self::CompactWarning => "compaction advice",
        }
    }
}

impl fmt::Display for TelemetryMetric {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Visibility and style override for a single status line telemetry metric.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MetricAppearance {
    /// `None` inherits from `show_telemetry` / `telemetry_detail` / `show_compact_warning`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    pub style: StatuslineTelemetryStyle,
}

/// Resolved per-metric visibility and style used when rendering the status line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolvedMetric {
    pub enabled: bool,
    pub style: StatuslineTelemetryStyle,
}

/// Resolved visibility and style for every status line telemetry metric.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolvedTelemetryMetrics {
    pub hit: ResolvedMetric,
    pub ctx: ResolvedMetric,
    pub tokens: ResolvedMetric,
    pub cost: ResolvedMetric,
    pub ttft: ResolvedMetric,
    pub turns: ResolvedMetric,
    pub compact_warning: ResolvedMetric,
}

impl ResolvedTelemetryMetrics {
    /// True if any metric (including `compact_warning`) is enabled.
    #[must_use]
    pub const fn any_enabled(self) -> bool {
        self.any_session_metric_enabled() || self.compact_warning.enabled
    }

    /// True if any session telemetry metric (`hit`, `ctx`, `tokens`, `cost`, `ttft`, `turns`) is enabled.
    #[must_use]
    pub const fn any_session_metric_enabled(self) -> bool {
        self.hit.enabled
            || self.ctx.enabled
            || self.tokens.enabled
            || self.cost.enabled
            || self.ttft.enabled
            || self.turns.enabled
    }
}

/// Per-metric visibility and styling overrides for status line telemetry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StatuslineTelemetryMetrics {
    #[serde(alias = "cache")]
    pub hit: MetricAppearance,
    #[serde(alias = "context")]
    pub ctx: MetricAppearance,
    pub tokens: MetricAppearance,
    pub cost: MetricAppearance,
    pub ttft: MetricAppearance,
    pub turns: MetricAppearance,
    #[serde(alias = "compact_advice")]
    pub compact_warning: MetricAppearance,
}

impl StatuslineTelemetryMetrics {
    /// Returns the configuration entry for `metric`.
    #[must_use]
    pub const fn get(self, metric: TelemetryMetric) -> MetricAppearance {
        match metric {
            TelemetryMetric::Hit => self.hit,
            TelemetryMetric::Ctx => self.ctx,
            TelemetryMetric::Tokens => self.tokens,
            TelemetryMetric::Cost => self.cost,
            TelemetryMetric::Ttft => self.ttft,
            TelemetryMetric::Turns => self.turns,
            TelemetryMetric::CompactWarning => self.compact_warning,
        }
    }

    /// Mutable access to `metric`.
    pub const fn get_mut(&mut self, metric: TelemetryMetric) -> &mut MetricAppearance {
        match metric {
            TelemetryMetric::Hit => &mut self.hit,
            TelemetryMetric::Ctx => &mut self.ctx,
            TelemetryMetric::Tokens => &mut self.tokens,
            TelemetryMetric::Cost => &mut self.cost,
            TelemetryMetric::Ttft => &mut self.ttft,
            TelemetryMetric::Turns => &mut self.turns,
            TelemetryMetric::CompactWarning => &mut self.compact_warning,
        }
    }

    /// True if any metric is explicitly enabled.
    #[must_use]
    pub const fn any_enabled(self) -> bool {
        matches!(self.hit.enabled, Some(true))
            || matches!(self.ctx.enabled, Some(true))
            || matches!(self.tokens.enabled, Some(true))
            || matches!(self.cost.enabled, Some(true))
            || matches!(self.ttft.enabled, Some(true))
            || matches!(self.turns.enabled, Some(true))
            || matches!(self.compact_warning.enabled, Some(true))
    }
}

/// Appearance and per-provider toggles of `toly`'s status line bridge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
#[allow(clippy::struct_excessive_bools)]
pub struct StatuslineSettings {
    pub enabled: bool,
    pub direction: StatuslineDirection,
    pub style: StatuslineStyle,
    pub color: StatuslineColor,
    pub show_reset: bool,
    pub show_telemetry: bool,
    #[serde(alias = "show_compact_advice")]
    pub show_compact_warning: bool,
    /// Advanced opt-in: show cache state and why compaction advice was suppressed.
    pub show_compact_diagnostics: bool,
    /// Advanced opt-in: append qualified estimated savings to compaction advice.
    pub show_compact_savings: bool,
    /// Advanced opt-in: append estimated break-even turns to compaction advice.
    pub show_compact_break_even: bool,
    pub telemetry_detail: StatuslineTelemetryDetail,
    pub telemetry_style: StatuslineTelemetryStyle,
    pub telemetry_metrics: StatuslineTelemetryMetrics,
    pub providers: StatuslineProviders,
}

impl StatuslineSettings {
    /// Whether the status line bridge is active for `provider`.
    #[must_use]
    pub const fn enabled_for(self, provider: ProviderKind) -> bool {
        self.enabled && self.providers.enabled_for(provider)
    }

    /// Default visibility of `metric` from `show_telemetry`, `telemetry_detail`, and `show_compact_warning`.
    ///
    /// Diagnostic and breakdown metrics (`tokens`, `ttft`) require explicit per-metric opt-in
    /// (`enabled = Some(true)`), so they inherit `false`.
    #[must_use]
    pub const fn inherited_metric_enabled(self, metric: TelemetryMetric) -> bool {
        match metric {
            TelemetryMetric::Hit | TelemetryMetric::Ctx => self.show_telemetry,
            TelemetryMetric::Cost | TelemetryMetric::Turns => {
                self.show_telemetry
                    && matches!(self.telemetry_detail, StatuslineTelemetryDetail::Full)
            }
            TelemetryMetric::Tokens | TelemetryMetric::Ttft => false,
            TelemetryMetric::CompactWarning => self.show_compact_warning,
        }
    }

    /// Resolves effective per-metric visibility and style, letting explicit per-metric
    /// `enabled: Some(bool)` overrides win over `show_telemetry` and `telemetry_detail`.
    #[must_use]
    pub const fn effective_telemetry_metrics(self) -> ResolvedTelemetryMetrics {
        const fn resolve(appearance: MetricAppearance, fallback: bool) -> ResolvedMetric {
            ResolvedMetric {
                enabled: match appearance.enabled {
                    Some(v) => v,
                    None => fallback,
                },
                style: appearance.style,
            }
        }
        ResolvedTelemetryMetrics {
            hit: resolve(
                self.telemetry_metrics.hit,
                self.inherited_metric_enabled(TelemetryMetric::Hit),
            ),
            ctx: resolve(
                self.telemetry_metrics.ctx,
                self.inherited_metric_enabled(TelemetryMetric::Ctx),
            ),
            tokens: resolve(
                self.telemetry_metrics.tokens,
                self.inherited_metric_enabled(TelemetryMetric::Tokens),
            ),
            cost: resolve(
                self.telemetry_metrics.cost,
                self.inherited_metric_enabled(TelemetryMetric::Cost),
            ),
            ttft: resolve(
                self.telemetry_metrics.ttft,
                self.inherited_metric_enabled(TelemetryMetric::Ttft),
            ),
            turns: resolve(
                self.telemetry_metrics.turns,
                self.inherited_metric_enabled(TelemetryMetric::Turns),
            ),
            compact_warning: resolve(
                self.telemetry_metrics.compact_warning,
                self.inherited_metric_enabled(TelemetryMetric::CompactWarning),
            ),
        }
    }

    /// Whether session telemetry needs to be collected for this status line.
    #[must_use]
    pub const fn collects_session_telemetry(self) -> bool {
        self.effective_telemetry_metrics().any_enabled()
    }
}

/// Whether `value` needs no line in the file.
fn is_unset<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Longest a dashboard reading may age before it is read again, per provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RefreshSettings {
    /// Whether the dashboard refreshes by itself at all.
    pub enabled: bool,
    pub agy: RefreshInterval,
    pub claude: RefreshInterval,
    pub codex: RefreshInterval,
    pub copilot: RefreshInterval,
    pub opencode: RefreshInterval,
}

impl RefreshSettings {
    /// Providers publish no safe polling rate, so the default asks rarely.
    const DEFAULT: RefreshInterval = RefreshInterval::from_mins(5);
    /// The Claude usage endpoint is reported to reject frequent requests.
    const CLAUDE: RefreshInterval = RefreshInterval::from_mins(10);

    /// The interval chosen for `provider`, whether or not refreshing is on.
    #[must_use]
    pub const fn chosen(&self, provider: ProviderKind) -> RefreshInterval {
        match provider {
            ProviderKind::Agy => self.agy,
            ProviderKind::Claude => self.claude,
            ProviderKind::Codex => self.codex,
            ProviderKind::Copilot => self.copilot,
            ProviderKind::Opencode => self.opencode,
        }
    }

    /// Chooses the interval of `provider`.
    pub const fn choose(&mut self, provider: ProviderKind, interval: RefreshInterval) {
        match provider {
            ProviderKind::Agy => self.agy = interval,
            ProviderKind::Claude => self.claude = interval,
            ProviderKind::Codex => self.codex = interval,
            ProviderKind::Copilot => self.copilot = interval,
            ProviderKind::Opencode => self.opencode = interval,
        }
    }

    /// How often to refresh an account of `provider`; `None` when it is not refreshed.
    #[must_use]
    pub fn interval(&self, provider: ProviderKind) -> Option<Duration> {
        self.enabled
            .then(|| self.chosen(provider).duration())
            .flatten()
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for RefreshSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            agy: Self::DEFAULT,
            claude: Self::CLAUDE,
            codex: Self::DEFAULT,
            copilot: Self::DEFAULT,
            opencode: Self::DEFAULT,
        }
    }
}

const fn default_ttl_secs() -> u64 {
    300
}

const fn default_warm_min_savings() -> u64 {
    10_000
}

const fn default_cold_min_savings() -> u64 {
    2_000
}

const fn default_payback_turns() -> u64 {
    DEFAULT_BRT_PAYBACK_TURNS
}

/// Seconds in one hour.
const SECS_PER_HOUR: u64 = 3_600;
/// Seconds in one day.
const SECS_PER_DAY: u64 = 86_400;
/// Shortest allowed periodic calibration interval (1 hour) to avoid redundant startup scans.
pub const MIN_CALIBRATION_INTERVAL_SECS: u64 = SECS_PER_HOUR;

/// How autocompact calibration is triggered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CalibrationType {
    /// Only calibrate when the user explicitly runs `[auto-calibrate]` or `toly telemetry calibrate --apply`.
    #[default]
    Manual,
    /// Automatically calibrate when `last_calibrated_at` is older than `calibration_interval`.
    Periodic,
    /// Automatically calibrate on `dash` and `run` startup.
    Auto,
}

impl CalibrationType {
    /// All supported calibration schedules in display order.
    #[must_use]
    pub const fn all() -> [Self; 3] {
        [Self::Manual, Self::Periodic, Self::Auto]
    }

    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Periodic => "periodic",
            Self::Auto => "auto",
        }
    }
}

impl fmt::Display for CalibrationType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CalibrationType {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "manual" => Ok(Self::Manual),
            "periodic" => Ok(Self::Periodic),
            "auto" => Ok(Self::Auto),
            _ => Err(format!(
                "invalid calibration type '{raw}'; expected manual, periodic or auto"
            )),
        }
    }
}

/// Minimum elapsed time between periodic autocompact calibrations, in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct CalibrationInterval(u64);

/// Error returned when a calibration interval is shorter than [`MIN_CALIBRATION_INTERVAL_SECS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid calibration interval {seconds}: must be at least {MIN_CALIBRATION_INTERVAL_SECS} seconds"
)]
pub struct InvalidCalibrationInterval {
    seconds: u64,
}

impl CalibrationInterval {
    /// 24 hours.
    pub const ONE_DAY: Self = Self(SECS_PER_DAY);
    /// 3 days.
    pub const THREE_DAYS: Self = Self(3 * SECS_PER_DAY);
    /// 7 days (default).
    pub const SEVEN_DAYS: Self = Self(7 * SECS_PER_DAY);
    /// 30 days.
    pub const THIRTY_DAYS: Self = Self(30 * SECS_PER_DAY);
    /// Standard presets offered in the Settings UI.
    pub const PRESETS: [Self; 4] = [
        Self::ONE_DAY,
        Self::THREE_DAYS,
        Self::SEVEN_DAYS,
        Self::THIRTY_DAYS,
    ];

    /// Constructs a [`CalibrationInterval`] from whole seconds if it meets the minimum.
    #[must_use]
    pub const fn from_secs(seconds: u64) -> Option<Self> {
        if seconds >= MIN_CALIBRATION_INTERVAL_SECS {
            Some(Self(seconds))
        } else {
            None
        }
    }

    /// Interval length in seconds.
    #[must_use]
    pub const fn as_secs(self) -> u64 {
        self.0
    }

    /// Interval as a [`chrono::TimeDelta`].
    #[must_use]
    pub fn time_delta(self) -> chrono::TimeDelta {
        chrono::TimeDelta::seconds(self.0.cast_signed())
    }

    /// Human-readable compact duration label (e.g. `24h`, `7d`).
    #[must_use]
    pub fn label(self) -> String {
        if self.0 > SECS_PER_DAY && self.0.is_multiple_of(SECS_PER_DAY) {
            format!("{}d", self.0 / SECS_PER_DAY)
        } else if self.0.is_multiple_of(SECS_PER_HOUR) {
            format!("{}h", self.0 / SECS_PER_HOUR)
        } else {
            format!("{}s", self.0)
        }
    }
}

impl Default for CalibrationInterval {
    fn default() -> Self {
        Self::SEVEN_DAYS
    }
}

impl TryFrom<u64> for CalibrationInterval {
    type Error = InvalidCalibrationInterval;

    fn try_from(seconds: u64) -> Result<Self, Self::Error> {
        Self::from_secs(seconds).ok_or(InvalidCalibrationInterval { seconds })
    }
}

impl From<CalibrationInterval> for u64 {
    fn from(interval: CalibrationInterval) -> Self {
        interval.0
    }
}

/// Automatic compaction and passive telemetry observation policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutocompactSettings {
    /// Default mode when no provider or account override matches.
    pub mode: AutocompactMode,
    /// User-facing compaction aggressiveness preset (`economic`, `balanced`, `focus`).
    #[serde(default)]
    pub preset: AutocompactPreset,
    /// How autocompact calibration is triggered (`manual`, `periodic`, or `auto`).
    #[serde(default)]
    pub calibration_type: CalibrationType,
    /// Minimum interval between automatic calibrations when `calibration_type = "periodic"`.
    #[serde(default)]
    pub calibration_interval: CalibrationInterval,
    /// Hide `Defer` diagnostics in `toly telemetry` and show only `Compact` advice.
    #[serde(default = "default_true")]
    pub hide_defer_advice: bool,
    /// Provider prompt-cache TTL in seconds (used by BRT cold/warm detection).
    #[serde(default = "default_ttl_secs")]
    pub provider_ttl_secs: u64,
    /// Required net saving (in equivalent input tokens) when cache is warm.
    #[serde(default = "default_warm_min_savings")]
    pub warm_min_savings_eq: u64,
    /// Required net saving (in equivalent input tokens) when cache TTL has expired.
    #[serde(default = "default_cold_min_savings")]
    pub cold_min_savings_eq: u64,
    /// Post-compaction payback horizon (in turns) used for BRT evaluation.
    #[serde(default = "default_payback_turns")]
    pub payback_turns: u64,
    /// Per-provider overrides keyed by canonical provider id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub providers: BTreeMap<ProviderKind, AutocompactMode>,
    /// Per-account overrides keyed by account id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub accounts: BTreeMap<AccountId, AutocompactMode>,
    /// Per-model overrides keyed by `<provider>/<model>` (or `<provider>/*`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub models: BTreeMap<String, ModelProfileOverride>,
}

impl Default for AutocompactSettings {
    fn default() -> Self {
        Self {
            mode: AutocompactMode::default(),
            preset: AutocompactPreset::default(),
            calibration_type: CalibrationType::default(),
            calibration_interval: CalibrationInterval::default(),
            hide_defer_advice: true,
            provider_ttl_secs: default_ttl_secs(),
            warm_min_savings_eq: default_warm_min_savings(),
            cold_min_savings_eq: default_cold_min_savings(),
            payback_turns: default_payback_turns(),
            providers: BTreeMap::new(),
            accounts: BTreeMap::new(),
            models: BTreeMap::new(),
        }
    }
}

impl AutocompactSettings {
    /// Resolves the optional per-model [`AutocompactMode`] override for `(provider, model)`,
    /// checking `<provider>/<model>` first and falling back to `<provider>/*`.
    #[must_use]
    pub fn model_mode(
        &self,
        provider: ProviderKind,
        model: Option<&str>,
    ) -> Option<AutocompactMode> {
        model
            .and_then(|name| self.models.get(&model_profile_key(provider, name)))
            .and_then(|ovr| ovr.mode)
            .or_else(|| {
                self.models
                    .get(&format!("{provider}/*"))
                    .and_then(|ovr| ovr.mode)
            })
    }

    /// Resolves the mode requested for `(provider, account)` inside this config layer.
    #[must_use]
    pub fn mode_for(&self, provider: ProviderKind, account: &AccountId) -> AutocompactMode {
        self.mode_for_model(provider, account, None)
    }

    /// Resolves the mode requested for `(provider, account, model)` inside this config layer.
    #[must_use]
    pub fn mode_for_model(
        &self,
        provider: ProviderKind,
        account: &AccountId,
        model: Option<&str>,
    ) -> AutocompactMode {
        self.accounts
            .get(account)
            .copied()
            .or_else(|| self.model_mode(provider, model))
            .or_else(|| self.providers.get(&provider).copied())
            .unwrap_or(self.mode)
    }

    /// Returns `true` when scheduled calibration should run given `last_calibrated_at` and `now`.
    #[must_use]
    pub fn is_calibration_due(
        &self,
        last_calibrated_at: Option<DateTime<Utc>>,
        now: DateTime<Utc>,
    ) -> bool {
        match self.calibration_type {
            CalibrationType::Manual => false,
            CalibrationType::Auto => true,
            CalibrationType::Periodic => match last_calibrated_at {
                None => true,
                Some(last) => {
                    now.signed_duration_since(last) >= self.calibration_interval.time_delta()
                }
            },
        }
    }

    /// Builds a [`BrtConfig`] from these persisted thresholds.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn brt_config(&self) -> BrtConfig {
        BrtConfig {
            provider_ttl_secs: self.provider_ttl_secs,
            warm_min_savings_eq: self.warm_min_savings_eq as f64,
            cold_min_savings_eq: self.cold_min_savings_eq as f64,
            ..BrtConfig::default()
        }
    }

    /// Resolves the effective [`ModelTelemetryProfile`] for `(provider, model)` by
    /// merging researched defaults with global thresholds and any per-model override.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn resolve_model_profile(
        &self,
        provider: ProviderKind,
        model: Option<&str>,
    ) -> ModelTelemetryProfile {
        let mut profile = default_model_profile(provider, model);
        let defaults = Self::default();
        if self.provider_ttl_secs != defaults.provider_ttl_secs {
            profile.cache_ttl_secs = self.provider_ttl_secs;
        }
        if self.warm_min_savings_eq != defaults.warm_min_savings_eq {
            profile.warm_min_savings_eq = self.warm_min_savings_eq as f64;
        }
        if self.cold_min_savings_eq != defaults.cold_min_savings_eq {
            profile.cold_min_savings_eq = self.cold_min_savings_eq as f64;
        }
        if self.payback_turns != defaults.payback_turns {
            profile.payback_turns = self.payback_turns;
        }
        if let Some(provider_ovr) = self.models.get(&format!("{provider}/*")) {
            profile = provider_ovr.apply_to(&profile);
        }
        if let Some(model_name) = model
            && let Some(model_ovr) = self.models.get(&model_profile_key(provider, model_name))
        {
            profile = model_ovr.apply_to(&profile);
        }
        profile
    }

    /// Resolves `(provider, model)` incorporating real `observed` window telemetry whenever
    /// the user has not explicitly overridden `context_window` in `config.toml`.
    /// Returns `(profile, used_observed_window)`.
    #[must_use]
    pub fn resolve_model_profile_with_observed(
        &self,
        provider: ProviderKind,
        model: Option<&str>,
        observed: Option<&crate::telemetry::ObservedModelStats>,
    ) -> (ModelTelemetryProfile, bool) {
        let mut profile = self.resolve_model_profile(provider, model);
        let has_manual_window = self
            .models
            .get(&format!("{provider}/*"))
            .and_then(|o| o.context_window)
            .is_some()
            || model
                .and_then(|name| self.models.get(&model_profile_key(provider, name)))
                .and_then(|o| o.context_window)
                .is_some();
        if !has_manual_window
            && let Some(obs_win) = observed.and_then(|s| s.observed_context_window)
            && obs_win > 0
        {
            profile.context_window = obs_win;
            return (profile, true);
        }
        (profile, false)
    }
}

/// Effective autocompact resolution with winning source diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedAutocompact {
    pub requested: AutocompactMode,
    pub effective: AutocompactMode,
    pub source: &'static str,
}

/// Resolves autocompact mode across global, project, and CLI layers while preventing
/// a project `.toly.toml` from escalating above the user's permitted mode.
#[must_use]
pub fn resolve_autocompact_mode(
    global: &AutocompactSettings,
    project: Option<&AutocompactSettings>,
    cli_override: Option<AutocompactMode>,
    provider: ProviderKind,
    account: &AccountId,
) -> ResolvedAutocompact {
    resolve_autocompact_mode_for_model(global, project, cli_override, provider, account, None)
}

/// Resolves autocompact mode across global, project, and CLI layers for an optional `model`
/// while preventing a project `.toly.toml` from escalating above the user's permitted mode.
#[must_use]
pub fn resolve_autocompact_mode_for_model(
    global: &AutocompactSettings,
    project: Option<&AutocompactSettings>,
    cli_override: Option<AutocompactMode>,
    provider: ProviderKind,
    account: &AccountId,
    model: Option<&str>,
) -> ResolvedAutocompact {
    let (user_mode, user_source) = if let Some(mode) = global.accounts.get(account).copied() {
        (mode, "global.account")
    } else if let Some(mode) = global.model_mode(provider, model) {
        (mode, "global.model")
    } else if let Some(mode) = global.providers.get(&provider).copied() {
        (mode, "global.provider")
    } else if global.mode != AutocompactMode::default() {
        (global.mode, "global.default")
    } else {
        (AutocompactMode::default(), "built-in default")
    };

    if let Some(cli) = cli_override {
        return ResolvedAutocompact {
            requested: cli,
            effective: cli,
            source: "cli",
        };
    }

    if let Some(proj) = project {
        let (proj_mode, proj_source) = if let Some(mode) = proj.accounts.get(account).copied() {
            (mode, "project.account")
        } else if let Some(mode) = proj.model_mode(provider, model) {
            (mode, "project.model")
        } else if let Some(mode) = proj.providers.get(&provider).copied() {
            (mode, "project.provider")
        } else if proj.mode != AutocompactMode::default() {
            (proj.mode, "project.default")
        } else {
            return ResolvedAutocompact {
                requested: user_mode,
                effective: user_mode,
                source: user_source,
            };
        };
        let effective = proj_mode.capped_by(user_mode);
        return ResolvedAutocompact {
            requested: proj_mode,
            effective,
            source: if effective == proj_mode {
                proj_source
            } else {
                user_source
            },
        };
    }

    ResolvedAutocompact {
        requested: user_mode,
        effective: user_mode,
        source: user_source,
    }
}

/// Default public Carcara endpoint for opt-in anonymized quota telemetry sharing.
pub const DEFAULT_TELEMETRY_ENDPOINT: &str = "https://carcara.69.62.96.65.sslip.io";

/// Release channel checked and installed by `toly update`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    /// Tagged stable releases published from `main`.
    #[default]
    Stable,
    /// Rolling preview builds published automatically from `develop`.
    Preview,
}

impl UpdateChannel {
    /// Canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Preview => "preview",
        }
    }
}

impl fmt::Display for UpdateChannel {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for UpdateChannel {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" => Ok(Self::Stable),
            "preview" | "dev" => Ok(Self::Preview),
            _ => Err(format!(
                "invalid update channel '{raw}'; expected stable or preview"
            )),
        }
    }
}

/// Top-level user configuration persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct AppConfig {
    /// Default routing policy when `--policy` is not passed on the CLI.
    #[serde(default)]
    pub default_policy: SelectionPolicy,
    /// Whether background update checks and terminal notices are enabled.
    #[serde(default = "default_true")]
    pub update_check: bool,
    /// Release channel tracked by `toly update` (`stable` or `preview`).
    #[serde(default, skip_serializing_if = "is_unset")]
    pub update_channel: UpdateChannel,
    /// Animation level of the terminal interface.
    #[serde(default)]
    pub animations: AnimationSetting,
    /// Colour theme of the terminal interface.
    #[serde(default)]
    pub theme: ThemeSetting,
    /// Whether the armadillo is drawn.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub mascot: MascotSetting,
    /// The first run setup of the terminal interface.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub setup: SetupProgress,
    /// Whether the terminal interface captures the mouse. Off by default, since capturing
    /// it takes over the terminal's own text selection.
    #[serde(default)]
    pub mouse: bool,
    /// Automatic refresh of the dashboard.
    #[serde(default, skip_serializing_if = "RefreshSettings::is_default")]
    pub refresh: RefreshSettings,
    /// Whether sessions toly launches report their quota through the status line. Off
    /// by default, since it replaces the status line command for those sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub statusline_bridge: bool,
    /// Visual style, colors and per-provider toggles for the status line indicator.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub statusline: StatuslineSettings,
    /// Automatic compaction and passive telemetry observation policy.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub autocompact: AutocompactSettings,
    /// Optional side-by-side telemetry panel next to quota in Account Details.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub telemetry_panel: bool,
    /// Opt-in sharing of anonymized numeric quota-drop samples to the public Carcara server.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub telemetry_share: bool,
    /// Optional custom endpoint for opt-in telemetry sharing (defaults to `DEFAULT_TELEMETRY_ENDPOINT`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub telemetry_endpoint: Option<String>,
    /// Named cross-provider fallback chains (e.g. `claude = ["agy:claude", "claude:default"]`).
    #[serde(default)]
    pub fallback_chains: BTreeMap<ChainName, Vec<FallbackTarget>>,
    /// The names one model has in each CLI, one model per entry, used to carry a model
    /// over when a run moves to another provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_equivalents: Vec<BTreeMap<ProviderKind, ModelName>>,
    /// Configured subscription accounts.
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            default_policy: SelectionPolicy::default(),
            update_check: true,
            update_channel: UpdateChannel::default(),
            animations: AnimationSetting::default(),
            theme: ThemeSetting::default(),
            mascot: MascotSetting::default(),
            setup: SetupProgress::default(),
            mouse: false,
            statusline_bridge: false,
            statusline: StatuslineSettings::default(),
            autocompact: AutocompactSettings::default(),
            telemetry_panel: false,
            telemetry_share: false,
            telemetry_endpoint: None,
            refresh: RefreshSettings::default(),
            fallback_chains: BTreeMap::new(),
            model_equivalents: Vec::new(),
            accounts: Vec::new(),
        }
    }
}

impl Persistable for AppConfig {
    const FORMAT: StorageFormat = StorageFormat::Toml;
    const LOCK_FILE_NAME: &'static str = CONFIG_LOCK_FILE_NAME;
}

impl AppConfig {
    /// Effective status line settings, honouring legacy `statusline_bridge = true`.
    #[must_use]
    pub fn effective_telemetry_endpoint(&self) -> &str {
        self.telemetry_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_TELEMETRY_ENDPOINT)
    }

    #[must_use]
    pub const fn effective_statusline(&self) -> StatuslineSettings {
        StatuslineSettings {
            enabled: self.statusline.enabled || self.statusline_bridge,
            ..self.statusline
        }
    }

    /// Enables or disables the status line bridge across both `statusline` and legacy
    /// `statusline_bridge`.
    pub const fn set_statusline_enabled(&mut self, enabled: bool) {
        self.statusline.enabled = enabled;
        self.statusline_bridge = enabled;
    }

    /// The name on `to` of the model `from` calls `model`, from the first entry that
    /// names it on both.
    #[must_use]
    pub fn model_equivalent(
        &self,
        from: ProviderKind,
        model: &str,
        to: ProviderKind,
    ) -> Option<&ModelName> {
        self.model_equivalents
            .iter()
            .filter(|names| names.get(&from).is_some_and(|name| name.as_str() == model))
            .find_map(|names| names.get(&to))
    }

    /// Loads `config.toml` from `path`, returning an empty default config if the file does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Io`] or [`StoreError::ConfigParse`] on read/parse failures.
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        Self::load_file(path)
    }

    /// Atomically writes this configuration to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ConfigSerialize`] or [`StoreError::Io`].
    pub fn save_atomic(&self, path: &Path) -> Result<(), StoreError> {
        self.save_file_atomic(path)
    }

    /// Loads the latest config and runs an operation while holding its exclusive lock.
    ///
    /// # Errors
    ///
    /// Returns lock, load or operation errors.
    pub fn with_current_locked<T, E>(
        path: &Path,
        operation: impl FnOnce(Self) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        let _lock = FileLock::acquire(path.with_file_name(CONFIG_LOCK_FILE_NAME))?;
        operation(Self::load(path)?)
    }

    /// Acquires `config.lock`, loads `config.toml`, applies `mutate`, and saves atomically.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if locking, loading, or saving fails.
    pub fn update_locked<T, F>(path: &Path, mutate: F) -> Result<(Self, T), StoreError>
    where
        F: FnOnce(&mut Self) -> T,
    {
        Self::update_file_locked(path, mutate)
    }

    /// Returns the first unused account id for `provider` (`claude`, `claude-2`, `claude-3`, ...).
    ///
    /// # Panics
    ///
    /// Never in practice: the candidate sequence is unbounded and ids are short valid slugs.
    #[must_use]
    pub fn next_free_id(&self, provider: ProviderKind) -> AccountId {
        let base = provider.as_str();
        (1_u32..)
            .map(|n| {
                if n == 1 {
                    base.to_owned()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find_map(|candidate| {
                candidate
                    .parse::<AccountId>()
                    .ok()
                    .filter(|id| self.find_account(id).is_none())
            })
            .expect("unbounded candidate sequence yields a free id")
    }

    /// Looks up a configured account by `id`.
    #[must_use]
    pub fn find_account(&self, id: &AccountId) -> Option<&AccountConfig> {
        self.accounts.iter().find(|account| &account.id == id)
    }

    /// Looks up a configured account for editing.
    pub fn find_account_mut(&mut self, id: &AccountId) -> Option<&mut AccountConfig> {
        self.accounts.iter_mut().find(|account| &account.id == id)
    }

    /// Inserts or replaces an account configuration by its [`AccountId`].
    ///
    /// A replaced account keeps its position and, unless `account` sets them, its
    /// connection time and shade: replacing is not connecting again.
    pub fn upsert_account(&mut self, mut account: AccountConfig) {
        match self.find_account_mut(&account.id) {
            Some(existing) => {
                account.connected_at = account.connected_at.or(existing.connected_at);
                account.shade = account.shade.or(existing.shade);
                *existing = account;
            }
            None => self.accounts.push(account),
        }
    }

    /// Registers a new account as connected at `now`, giving it the least used shade of its
    /// provider. `shades_in` says how many shades each provider has.
    ///
    /// An id that is already registered is only replaced, as by [`Self::upsert_account`].
    pub fn connect_account(
        &mut self,
        mut account: AccountConfig,
        now: DateTime<Utc>,
        shades_in: impl Fn(ProviderKind) -> usize,
    ) {
        self.assign_missing_shades(&shades_in);
        if self.find_account(&account.id).is_none() {
            account.connected_at = Some(now);
            account.shade = Some(self.least_used_shade(account.provider, &shades_in));
        }
        self.upsert_account(account);
    }

    /// Accounts from the first connected to the last. The first is the main one.
    ///
    /// Accounts without a connection time predate that record and come first, in file order,
    /// the closest there is to the order in which they were connected.
    #[must_use]
    pub fn accounts_by_connection(&self) -> Vec<&AccountConfig> {
        let mut accounts: Vec<_> = self.accounts.iter().collect();
        accounts.sort_by_key(|account| account.connected_at);
        accounts
    }

    /// Gives every account without a shade one, in connection order, so that it no longer
    /// depends on which other accounts exist.
    pub fn assign_missing_shades(&mut self, shades_in: impl Fn(ProviderKind) -> usize) {
        let mut order: Vec<_> = (0..self.accounts.len()).collect();
        order.sort_by_key(|&index| self.accounts[index].connected_at);
        for index in order {
            if self.accounts[index].shade.is_none() {
                let shade = self.least_used_shade(self.accounts[index].provider, &shades_in);
                self.accounts[index].shade = Some(shade);
            }
        }
    }

    /// The lowest of the shades worn by the fewest companions of `provider`. The main
    /// account does not use one up: it keeps the natural coat.
    fn least_used_shade(
        &self,
        provider: ProviderKind,
        shades_in: impl Fn(ProviderKind) -> usize,
    ) -> Shade {
        let main = self.accounts_by_connection().first().map(|main| &main.id);
        let wearers = |shade: u8| {
            self.accounts
                .iter()
                .filter(|account| {
                    Some(&account.id) != main
                        && account.provider == provider
                        && account.shade == Some(Shade::new(shade))
                })
                .count()
        };
        let shades = u8::try_from(shades_in(provider)).unwrap_or(u8::MAX);
        Shade::new(
            (0..shades)
                .min_by_key(|&shade| wearers(shade))
                .unwrap_or_default(),
        )
    }

    /// Removes an account configuration by `id`. Returns `true` if removed.
    ///
    /// Shades are settled first, so the remaining accounts keep theirs.
    pub fn remove_account(
        &mut self,
        id: &AccountId,
        shades_in: impl Fn(ProviderKind) -> usize,
    ) -> bool {
        self.assign_missing_shades(shades_in);
        let before = self.accounts.len();
        self.accounts.retain(|existing| &existing.id != id);
        self.accounts.len() < before
    }
}

#[cfg(test)]
mod tests;
