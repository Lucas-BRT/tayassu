//! Persisted session telemetry, observed per-provider/per-model stats, and compaction history.

use crate::atomic::{Persistable, StorageFormat};
use crate::config::AutocompactSettings;
use crate::error::StoreError;
use chrono::{DateTime, FixedOffset, Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use toly_core::{
    AccountId, AccountTelemetrySummary, AutocompactMode, ProviderKind, SessionTelemetrySummary,
    TokenUsage, model_profile_key,
};

/// Current schema version written to `telemetry.json`.
pub const TELEMETRY_SCHEMA_VERSION: u32 = 1;

/// Lock filename sibling to `telemetry.json` guarding concurrent read-modify-write updates.
const TELEMETRY_LOCK_FILE_NAME: &str = "telemetry.lock";

/// Maximum compaction evaluation events retained in `telemetry.json`.
const MAX_COMPACTION_EVENTS: usize = 500;

/// Maximum recorded sessions retained in `telemetry.json` (oldest pruned first).
const MAX_RECORDED_SESSIONS: usize = 1_000;

const fn default_schema_version() -> u32 {
    TELEMETRY_SCHEMA_VERSION
}

/// Persisted telemetry database (`telemetry.json`) for historical reporting and calibration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryStore {
    /// Forward-compatibility schema version.
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    /// Per-session observed snapshots keyed by `<account_id>::<session_id>`.
    #[serde(default)]
    pub sessions: BTreeMap<String, RecordedSessionTelemetry>,
    /// Observed aggregates per `<provider>/<model>` key.
    #[serde(default)]
    pub models: BTreeMap<String, ObservedModelStats>,
    /// Chronological BRT / autocompact evaluation and trigger log.
    #[serde(default)]
    pub compaction_events: Vec<CompactionEventRecord>,
}

impl Default for TelemetryStore {
    fn default() -> Self {
        Self {
            schema_version: TELEMETRY_SCHEMA_VERSION,
            sessions: BTreeMap::new(),
            models: BTreeMap::new(),
            compaction_events: Vec::new(),
        }
    }
}

impl Persistable for TelemetryStore {
    const FORMAT: StorageFormat = StorageFormat::Json;
    const LOCK_FILE_NAME: &'static str = TELEMETRY_LOCK_FILE_NAME;
}

/// Persisted summary of one provider session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordedSessionTelemetry {
    pub account_id: AccountId,
    pub provider: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_activity: Option<DateTime<Utc>>,
    pub turns: u64,
    pub usage: TokenUsage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_hit_percent: Option<f64>,
    pub peak_context_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_context_window: Option<u64>,
    pub compaction_count: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_compactions: Vec<toly_core::telemetry::NativeCompactionObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_ttft_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost_usd: Option<f64>,
    pub updated_at: DateTime<Utc>,
}

/// Observed real-world aggregates for one `<provider>/<model>` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservedModelStats {
    pub provider: ProviderKind,
    pub model: String,
    pub sessions: u64,
    pub turns: u64,
    pub compactions: u64,
    pub total_usage: TokenUsage,
    pub total_reported_cost_usd: f64,
    pub max_context_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_cache_hit_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<DateTime<Utc>>,
}

/// Recorded BRT / autocompact evaluation or trigger event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompactionEventRecord {
    pub timestamp: DateTime<Utc>,
    pub account_id: AccountId,
    pub provider: ProviderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub session_id: String,
    pub mode: AutocompactMode,
    pub context_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// `"compact"`, `"defer"`, `"triggered"`, or `"window-injected"`.
    pub decision: String,
    pub expected_delta_units: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_savings_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub break_even_turns: Option<f64>,
    pub cache_cold: bool,
    pub external_triggered: bool,
}

/// Empirical calibration report row for one `<provider>/<model>` pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCalibrationSummary {
    pub key: String,
    pub provider: ProviderKind,
    pub model: String,
    pub sessions: u64,
    pub median_turns_per_session: u64,
    pub observed_context_window: Option<u64>,
    pub max_context_tokens: u64,
    pub observed_compactions: u64,
    pub brt_compact_recommendations: u64,
    pub brt_triggered_count: u64,
    pub brt_defer_count: u64,
    pub total_estimated_savings_usd: f64,
}

/// Dimension used to aggregate captured telemetry history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TelemetryGroupBy {
    #[default]
    Provider,
    Account,
    Model,
    Day,
    Month,
    Mode,
}

impl TelemetryGroupBy {
    /// All grouping dimensions in tab/cycle order.
    pub const ALL: [Self; 6] = [
        Self::Provider,
        Self::Account,
        Self::Model,
        Self::Day,
        Self::Month,
        Self::Mode,
    ];

    /// Canonical identifier for CLI flags, JSON output, and tab labels.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Account => "account",
            Self::Model => "model",
            Self::Day => "day",
            Self::Month => "month",
            Self::Mode => "mode",
        }
    }

    /// Whether buckets represent chronological dates sorted oldest-to-newest.
    #[must_use]
    pub const fn is_chronological(self) -> bool {
        matches!(self, Self::Day | Self::Month)
    }
}

impl fmt::Display for TelemetryGroupBy {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl FromStr for TelemetryGroupBy {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "provider" => Ok(Self::Provider),
            "account" => Ok(Self::Account),
            "model" => Ok(Self::Model),
            "day" | "date" => Ok(Self::Day),
            "month" => Ok(Self::Month),
            "mode" => Ok(Self::Mode),
            _ => Err(format!(
                "invalid telemetry group-by '{raw}'; expected provider, account, model, day, month or mode"
            )),
        }
    }
}

/// Aggregated captured usage, spend, and savings metrics for one bucket.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetryGroupStats {
    pub key: String,
    pub sessions: u64,
    pub turns: u64,
    pub compactions: u64,
    pub usage: TokenUsage,
    pub peak_context_tokens: u64,
    pub reported_cost_usd: f64,
    pub estimated_cost_usd: f64,
    pub cache_saved_eq_tokens: f64,
    pub cache_saved_usd: f64,
    pub brt_triggered_count: u64,
    pub brt_triggered_saved_eq_tokens: f64,
    pub brt_triggered_saved_usd: f64,
    pub brt_advised_count: u64,
    pub brt_advised_saved_eq_tokens: f64,
    pub brt_advised_saved_usd: f64,
    pub brt_defer_count: u64,
}

impl TelemetryGroupStats {
    fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            ..Self::default()
        }
    }

    /// Realized equivalent context tokens saved across prompt caching and triggered BRT compactions.
    #[must_use]
    pub fn total_saved_eq_tokens(&self) -> f64 {
        self.cache_saved_eq_tokens + self.brt_triggered_saved_eq_tokens
    }

    /// Realized USD saved across prompt caching and triggered BRT compactions.
    #[must_use]
    pub fn total_saved_usd(&self) -> f64 {
        self.cache_saved_usd + self.brt_triggered_saved_usd
    }

    /// Realized savings plus passive BRT `compact` opportunity USD.
    #[must_use]
    pub fn total_potential_saved_usd(&self) -> f64 {
        self.total_saved_usd() + self.brt_advised_saved_usd.max(0.0)
    }

    /// Billed cost when available, otherwise profile-estimated USD spend.
    #[must_use]
    pub fn effective_cost_usd(&self) -> f64 {
        if self.reported_cost_usd > 0.0 {
            self.reported_cost_usd
        } else {
            self.estimated_cost_usd
        }
    }

    /// Cache hit percentage (`0.0..=100.0`) across all turns in this group.
    #[must_use]
    pub fn cache_hit_percent(&self) -> Option<f64> {
        self.usage.cache_hit_percent()
    }

    fn record_session(
        &mut self,
        ses: &RecordedSessionTelemetry,
        autocompact: &AutocompactSettings,
    ) {
        self.sessions = self.sessions.saturating_add(1);
        self.turns = self.turns.saturating_add(ses.turns);
        self.compactions = self.compactions.saturating_add(ses.compaction_count);
        self.usage.add_assign(&ses.usage);
        self.peak_context_tokens = self.peak_context_tokens.max(ses.peak_context_tokens);
        if let Some(cost) = ses.reported_cost_usd {
            self.reported_cost_usd += cost;
        }
        let profile = autocompact.resolve_model_profile(ses.provider, ses.model.as_deref());
        self.estimated_cost_usd += profile.estimated_usd(&ses.usage);
        self.cache_saved_eq_tokens += profile.cache_saved_eq_tokens(&ses.usage);
        self.cache_saved_usd += profile.cache_saved_usd(&ses.usage);
    }

    fn record_event(&mut self, ev: &CompactionEventRecord) {
        let delta = ev.expected_delta_units.max(0.0);
        let usd = ev.estimated_savings_usd.unwrap_or(0.0).max(0.0);
        if ev.decision == "defer" {
            self.brt_defer_count = self.brt_defer_count.saturating_add(1);
        } else if ev.external_triggered || ev.decision == "triggered" {
            self.brt_triggered_count = self.brt_triggered_count.saturating_add(1);
            self.brt_triggered_saved_eq_tokens += delta;
            self.brt_triggered_saved_usd += usd;
        } else if ev.decision == "compact" {
            self.brt_advised_count = self.brt_advised_count.saturating_add(1);
            self.brt_advised_saved_eq_tokens += delta;
            self.brt_advised_saved_usd += usd;
        }
    }
}

/// Complete grouped aggregation report over captured telemetry history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryAggregateReport {
    pub group_by: TelemetryGroupBy,
    pub totals: TelemetryGroupStats,
    pub groups: Vec<TelemetryGroupStats>,
}

impl TelemetryStore {
    /// Loads `telemetry.json` from `path`, returning an empty store if missing.
    ///
    /// # Errors
    /// Returns [`StoreError::Io`] or [`StoreError::StateParse`] on read/parse failures.
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        Self::load_file(path)
    }

    /// Acquires `telemetry.lock`, reloads `telemetry.json`, applies `mutate`, and saves atomically.
    ///
    /// # Errors
    /// Returns [`StoreError`] if locking, loading, or saving fails.
    pub fn update_locked<T, F>(path: &Path, mutate: F) -> Result<(Self, T), StoreError>
    where
        F: FnOnce(&mut Self) -> T,
    {
        Self::update_file_locked(path, mutate)
    }

    /// Upserts all sessions from `summaries` and refreshes [`Self::models`].
    /// Returns `true` when at least one session changed.
    pub fn record_accounts(
        &mut self,
        summaries: &[AccountTelemetrySummary],
        now: DateTime<Utc>,
    ) -> bool {
        let mut changed = false;
        for account in summaries {
            for session in &account.recent_sessions {
                if self.upsert_session(&account.account_id, account.provider, session, now) {
                    changed = true;
                }
            }
        }
        if changed {
            self.prune_sessions();
            self.rebuild_model_stats();
        }
        changed
    }

    /// Upserts a single session snapshot and refreshes [`Self::models`] if it changed.
    pub fn record_session_snapshot(
        &mut self,
        account_id: &AccountId,
        provider: ProviderKind,
        session: &SessionTelemetrySummary,
        now: DateTime<Utc>,
    ) -> bool {
        let changed = self.upsert_session(account_id, provider, session, now);
        if changed {
            self.prune_sessions();
            self.rebuild_model_stats();
        }
        changed
    }

    /// Appends one BRT/autocompact event, keeping at most [`MAX_COMPACTION_EVENTS`].
    pub fn record_compaction_event(&mut self, event: CompactionEventRecord) {
        self.compaction_events.push(event);
        if self.compaction_events.len() > MAX_COMPACTION_EVENTS {
            let excess = self.compaction_events.len() - MAX_COMPACTION_EVENTS;
            self.compaction_events.drain(..excess);
        }
    }

    /// Recomputes [`Self::models`] from [`Self::sessions`] grouped by `(provider, model)`.
    pub fn rebuild_model_stats(&mut self) {
        let mut grouped: BTreeMap<String, ObservedModelStats> = BTreeMap::new();
        for ses in self.sessions.values() {
            let model_name = ses.model.as_deref().unwrap_or("default");
            let key = model_profile_key(ses.provider, model_name);
            let entry = grouped.entry(key).or_insert_with(|| ObservedModelStats {
                provider: ses.provider,
                model: model_name.to_owned(),
                sessions: 0,
                turns: 0,
                compactions: 0,
                total_usage: TokenUsage::default(),
                total_reported_cost_usd: 0.0,
                max_context_tokens: 0,
                observed_context_window: None,
                avg_cache_hit_percent: None,
                last_seen: None,
            });
            entry.sessions = entry.sessions.saturating_add(1);
            entry.turns = entry.turns.saturating_add(ses.turns);
            entry.compactions = entry.compactions.saturating_add(ses.compaction_count);
            entry.total_usage.add_assign(&ses.usage);
            if let Some(cost) = ses.reported_cost_usd {
                entry.total_reported_cost_usd += cost;
            }
            entry.max_context_tokens = entry.max_context_tokens.max(ses.peak_context_tokens);
            if let Some(win) = ses.reported_context_window {
                entry.observed_context_window = Some(
                    entry
                        .observed_context_window
                        .map_or(win, |prev| prev.max(win)),
                );
            }
            if let Some(ts) = ses.last_activity {
                entry.last_seen = Some(entry.last_seen.map_or(ts, |prev| prev.max(ts)));
            }
            entry.avg_cache_hit_percent = entry.total_usage.cache_hit_percent();
        }
        self.models = grouped;
    }

    /// Returns confirmed post-compaction readings for one provider and model.
    pub fn native_compaction_observations<'a>(
        &'a self,
        provider: ProviderKind,
        model: &'a str,
    ) -> impl Iterator<Item = &'a toly_core::telemetry::NativeCompactionObservation> + Clone {
        self.sessions
            .values()
            .filter(move |session| session.provider == provider)
            .flat_map(|session| &session.native_compactions)
            .filter(move |sample| sample.model.eq_ignore_ascii_case(model))
    }

    /// Aggregates session medians and BRT evaluation counts per `<provider>/<model>` key.
    #[must_use]
    pub fn calibration_report(&self) -> BTreeMap<String, ModelCalibrationSummary> {
        let mut turns_by_key: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for ses in self.sessions.values() {
            let model_name = ses.model.as_deref().unwrap_or("default");
            let key = model_profile_key(ses.provider, model_name);
            turns_by_key.entry(key).or_default().push(ses.turns);
        }

        let mut report: BTreeMap<String, ModelCalibrationSummary> = self
            .models
            .iter()
            .map(|(key, stats)| {
                let median_turns = turns_by_key.get_mut(key).map_or(0, |vec| median_u64(vec));
                (
                    key.clone(),
                    ModelCalibrationSummary {
                        key: key.clone(),
                        provider: stats.provider,
                        model: stats.model.clone(),
                        sessions: stats.sessions,
                        median_turns_per_session: median_turns,
                        observed_context_window: stats.observed_context_window,
                        max_context_tokens: stats.max_context_tokens,
                        observed_compactions: stats.compactions,
                        brt_compact_recommendations: 0,
                        brt_triggered_count: 0,
                        brt_defer_count: 0,
                        total_estimated_savings_usd: 0.0,
                    },
                )
            })
            .collect();

        for ev in &self.compaction_events {
            let model_name = ev.model.as_deref().unwrap_or("default");
            let key = model_profile_key(ev.provider, model_name);
            let row = report
                .entry(key.clone())
                .or_insert_with(|| ModelCalibrationSummary {
                    key,
                    provider: ev.provider,
                    model: model_name.to_owned(),
                    sessions: 0,
                    median_turns_per_session: 0,
                    observed_context_window: ev.context_window,
                    max_context_tokens: ev.context_tokens,
                    observed_compactions: 0,
                    brt_compact_recommendations: 0,
                    brt_triggered_count: 0,
                    brt_defer_count: 0,
                    total_estimated_savings_usd: 0.0,
                });
            if ev.decision == "defer" {
                row.brt_defer_count = row.brt_defer_count.saturating_add(1);
            } else if ev.decision == "compact" || ev.decision == "triggered" {
                row.brt_compact_recommendations = row.brt_compact_recommendations.saturating_add(1);
            }
            if ev.external_triggered {
                row.brt_triggered_count = row.brt_triggered_count.saturating_add(1);
            }
            if let Some(usd) = ev.estimated_savings_usd {
                row.total_estimated_savings_usd += usd;
            }
        }

        report
    }

    /// Aggregates captured sessions and compaction events grouped by `group_by` in local time.
    #[must_use]
    pub fn summarize_local(
        &self,
        group_by: TelemetryGroupBy,
        autocompact: &AutocompactSettings,
    ) -> TelemetryAggregateReport {
        let offset = Local::now().offset().local_minus_utc();
        self.summarize_by(group_by, autocompact, offset)
    }

    /// Aggregates captured sessions and compaction events grouped by `group_by` using `utc_offset_secs`.
    #[must_use]
    pub fn summarize_by(
        &self,
        group_by: TelemetryGroupBy,
        autocompact: &AutocompactSettings,
        utc_offset_secs: i32,
    ) -> TelemetryAggregateReport {
        self.summarize_filtered_by(group_by, None, autocompact, utc_offset_secs)
    }

    /// Computes a daily chronological series in local time restricted to items matching `(filter_by, filter_key)`.
    #[must_use]
    pub fn group_daily_series_local(
        &self,
        filter_by: TelemetryGroupBy,
        filter_key: &str,
        autocompact: &AutocompactSettings,
    ) -> TelemetryAggregateReport {
        let offset = Local::now().offset().local_minus_utc();
        self.group_daily_series(filter_by, filter_key, autocompact, offset)
    }

    /// Computes a daily chronological series restricted to items matching `(filter_by, filter_key)`.
    #[must_use]
    pub fn group_daily_series(
        &self,
        filter_by: TelemetryGroupBy,
        filter_key: &str,
        autocompact: &AutocompactSettings,
        utc_offset_secs: i32,
    ) -> TelemetryAggregateReport {
        self.summarize_filtered_by(
            TelemetryGroupBy::Day,
            Some((filter_by, filter_key)),
            autocompact,
            utc_offset_secs,
        )
    }

    fn summarize_filtered_by(
        &self,
        group_by: TelemetryGroupBy,
        filter: Option<(TelemetryGroupBy, &str)>,
        autocompact: &AutocompactSettings,
        utc_offset_secs: i32,
    ) -> TelemetryAggregateReport {
        let offset = FixedOffset::east_opt(utc_offset_secs)
            .unwrap_or_else(|| FixedOffset::east_opt(0).expect("utc offset"));
        let mut session_modes: BTreeMap<(String, String), AutocompactMode> = BTreeMap::new();
        for ev in &self.compaction_events {
            session_modes.insert(
                (ev.account_id.as_str().to_owned(), ev.session_id.clone()),
                ev.mode,
            );
        }

        let mut totals = TelemetryGroupStats::new("total");
        let mut buckets: BTreeMap<String, TelemetryGroupStats> = BTreeMap::new();

        for ses in self.sessions.values() {
            if let Some((f_dim, f_key)) = filter
                && session_group_key(ses, f_dim, &session_modes, autocompact, offset) != f_key
            {
                continue;
            }
            let key = session_group_key(ses, group_by, &session_modes, autocompact, offset);
            totals.record_session(ses, autocompact);
            buckets
                .entry(key.clone())
                .or_insert_with(|| TelemetryGroupStats::new(key))
                .record_session(ses, autocompact);
        }

        for ev in &self.compaction_events {
            if let Some((f_dim, f_key)) = filter
                && event_group_key(ev, f_dim, offset) != f_key
            {
                continue;
            }
            let key = event_group_key(ev, group_by, offset);
            totals.record_event(ev);
            buckets
                .entry(key.clone())
                .or_insert_with(|| TelemetryGroupStats::new(key))
                .record_event(ev);
        }

        let mut groups: Vec<TelemetryGroupStats> = buckets.into_values().collect();
        if group_by.is_chronological() {
            groups.sort_by(|a, b| a.key.cmp(&b.key));
        } else {
            groups.sort_by(|a, b| {
                b.total_saved_usd()
                    .total_cmp(&a.total_saved_usd())
                    .then_with(|| b.turns.cmp(&a.turns))
                    .then_with(|| a.key.cmp(&b.key))
            });
        }

        TelemetryAggregateReport {
            group_by,
            totals,
            groups,
        }
    }

    fn upsert_session(
        &mut self,
        account_id: &AccountId,
        provider: ProviderKind,
        session: &SessionTelemetrySummary,
        now: DateTime<Utc>,
    ) -> bool {
        if session.turns == 0 && session.latest_context.is_none() {
            return false;
        }
        let key = format!("{}::{}", account_id.as_str(), session.session_id);
        let observed_peak = session
            .turn_history
            .iter()
            .filter_map(|pt| pt.context.map(|ctx| ctx.context_tokens))
            .chain(session.latest_context.map(|ctx| ctx.context_tokens))
            .max()
            .unwrap_or(0);
        let reported_window = session
            .latest_context
            .and_then(|ctx| ctx.context_window)
            .or_else(|| {
                session
                    .turn_history
                    .iter()
                    .rev()
                    .find_map(|pt| pt.context.and_then(|ctx| ctx.context_window))
            });
        let compactions = session.compaction_count() as u64;
        let hit_pct = session.usage.cache_hit_percent();

        if let Some(existing) = self.sessions.get_mut(&key) {
            let new_peak = existing.peak_context_tokens.max(observed_peak);
            let new_compactions = existing.compaction_count.max(compactions);
            let new_window = reported_window.or(existing.reported_context_window);
            let refresh_compactions = session.turns >= existing.turns
                && !session.native_compactions.is_empty()
                && existing.native_compactions != session.native_compactions;
            let unchanged = !refresh_compactions
                && existing.turns == session.turns
                && existing.usage == session.usage
                && existing.peak_context_tokens == new_peak
                && existing.compaction_count == new_compactions
                && existing.reported_context_window == new_window
                && existing.model == session.model
                && existing.reported_cost_usd == session.reported_cost_usd;
            if unchanged {
                return false;
            }
            existing.model.clone_from(&session.model);
            existing.last_activity = session.last_activity.or(existing.last_activity);
            existing.turns = existing.turns.max(session.turns);
            existing.usage = session.usage;
            existing.cache_hit_percent = hit_pct;
            existing.peak_context_tokens = new_peak;
            existing.reported_context_window = new_window;
            existing.compaction_count = new_compactions;
            if refresh_compactions {
                existing
                    .native_compactions
                    .clone_from(&session.native_compactions);
            }
            existing.avg_ttft_ms = session.avg_ttft_ms.or(existing.avg_ttft_ms);
            existing.reported_cost_usd = session.reported_cost_usd.or(existing.reported_cost_usd);
            existing.updated_at = now;
            return true;
        }

        self.sessions.insert(
            key,
            RecordedSessionTelemetry {
                account_id: account_id.clone(),
                provider,
                model: session.model.clone(),
                session_id: session.session_id.clone(),
                last_activity: session.last_activity,
                turns: session.turns,
                usage: session.usage,
                cache_hit_percent: hit_pct,
                peak_context_tokens: observed_peak,
                reported_context_window: reported_window,
                compaction_count: compactions,
                native_compactions: session.native_compactions.clone(),
                avg_ttft_ms: session.avg_ttft_ms,
                reported_cost_usd: session.reported_cost_usd,
                updated_at: now,
            },
        );
        true
    }

    fn prune_sessions(&mut self) {
        if self.sessions.len() <= MAX_RECORDED_SESSIONS {
            return;
        }
        let mut by_age: Vec<(String, DateTime<Utc>)> = self
            .sessions
            .iter()
            .map(|(k, v)| (k.clone(), v.last_activity.unwrap_or(v.updated_at)))
            .collect();
        by_age.sort_by_key(|(_, ts)| *ts);
        let remove_count = by_age.len() - MAX_RECORDED_SESSIONS;
        for (key, _) in by_age.into_iter().take(remove_count) {
            self.sessions.remove(&key);
        }
    }
}

fn resolve_group_key(
    dim: TelemetryGroupBy,
    provider: ProviderKind,
    account_id: &AccountId,
    model: Option<&str>,
    mode: AutocompactMode,
    timestamp: DateTime<Utc>,
    offset: FixedOffset,
) -> String {
    match dim {
        TelemetryGroupBy::Provider => provider.as_str().to_owned(),
        TelemetryGroupBy::Account => account_id.as_str().to_owned(),
        TelemetryGroupBy::Model => model_profile_key(provider, model.unwrap_or("default")),
        TelemetryGroupBy::Day => timestamp
            .with_timezone(&offset)
            .format("%Y-%m-%d")
            .to_string(),
        TelemetryGroupBy::Month => timestamp.with_timezone(&offset).format("%Y-%m").to_string(),
        TelemetryGroupBy::Mode => mode.as_str().to_owned(),
    }
}

fn session_group_key(
    ses: &RecordedSessionTelemetry,
    dim: TelemetryGroupBy,
    session_modes: &BTreeMap<(String, String), AutocompactMode>,
    autocompact: &AutocompactSettings,
    offset: FixedOffset,
) -> String {
    let mode = session_modes
        .get(&(ses.account_id.as_str().to_owned(), ses.session_id.clone()))
        .copied()
        .unwrap_or_else(|| autocompact.mode_for(ses.provider, &ses.account_id));
    let ts = ses.last_activity.unwrap_or(ses.updated_at);
    resolve_group_key(
        dim,
        ses.provider,
        &ses.account_id,
        ses.model.as_deref(),
        mode,
        ts,
        offset,
    )
}

fn event_group_key(
    ev: &CompactionEventRecord,
    dim: TelemetryGroupBy,
    offset: FixedOffset,
) -> String {
    resolve_group_key(
        dim,
        ev.provider,
        &ev.account_id,
        ev.model.as_deref(),
        ev.mode,
        ev.timestamp,
        offset,
    )
}

fn median_u64(values: &mut [u64]) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        u64::midpoint(values[mid - 1], values[mid])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_core::ContextOccupancy;

    #[test]
    fn records_sessions_and_separates_same_model_by_provider() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("telemetry.json");
        let now = Utc::now();

        let claude_id: AccountId = "claude-main".parse().expect("id");
        let agy_id: AccountId = "agy-main".parse().expect("id");

        let mut s1 = SessionTelemetrySummary {
            session_id: "ses-1".to_owned(),
            model: Some("claude-opus-5-5".to_owned()),
            reported_cost_usd: Some(0.42),
            ..SessionTelemetrySummary::default()
        };
        s1.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 1_000,
                cache_read: 9_000,
                output: 200,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 90_000,
                context_window: Some(1_000_000),
            }),
        );

        let mut s2 = SessionTelemetrySummary {
            session_id: "ses-2".to_owned(),
            model: Some("claude-opus-5-5".to_owned()),
            reported_cost_usd: Some(0.18),
            ..SessionTelemetrySummary::default()
        };
        s2.record_turn(
            Some(now),
            TokenUsage {
                uncached_input: 2_000,
                cache_read: 8_000,
                output: 100,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 45_000,
                context_window: Some(200_000),
            }),
        );

        let summaries = vec![
            AccountTelemetrySummary {
                recent_sessions: vec![s1],
                ..AccountTelemetrySummary::empty(claude_id, ProviderKind::Claude)
            },
            AccountTelemetrySummary {
                recent_sessions: vec![s2],
                ..AccountTelemetrySummary::empty(agy_id, ProviderKind::Agy)
            },
        ];

        let (_, changed) =
            TelemetryStore::update_locked(&path, |store| store.record_accounts(&summaries, now))
                .expect("update_locked");
        assert!(changed);

        let loaded = TelemetryStore::load(&path).expect("load");
        assert_eq!(loaded.sessions.len(), 2);
        assert_eq!(loaded.models.len(), 2);
        let claude_stats = loaded
            .models
            .get("claude/claude-opus-5-5")
            .expect("claude stats");
        assert_eq!(claude_stats.max_context_tokens, 90_000);
        assert_eq!(claude_stats.observed_context_window, Some(1_000_000));
        let agy_stats = loaded.models.get("agy/claude-opus-5-5").expect("agy stats");
        assert_eq!(agy_stats.max_context_tokens, 45_000);
        assert_eq!(agy_stats.observed_context_window, Some(200_000));
    }

    #[test]
    fn caps_compaction_events_at_max_limit() {
        let mut store = TelemetryStore::default();
        let id: AccountId = "claude-main".parse().expect("id");
        let now = Utc::now();
        for idx in 0..550 {
            store.record_compaction_event(CompactionEventRecord {
                timestamp: now,
                account_id: id.clone(),
                provider: ProviderKind::Claude,
                model: Some("claude-opus-5-5".to_owned()),
                session_id: format!("ses-{idx}"),
                mode: AutocompactMode::Observe,
                context_tokens: 80_000,
                context_window: Some(200_000),
                decision: "compact".to_owned(),
                expected_delta_units: 15_000.0,
                estimated_savings_usd: Some(0.06),
                break_even_turns: Some(5.0),
                cache_cold: false,
                external_triggered: false,
            });
        }
        assert_eq!(store.compaction_events.len(), MAX_COMPACTION_EVENTS);
        assert_eq!(store.compaction_events[0].session_id, "ses-50");
    }

    #[test]
    fn calibration_report_aggregates_medians_and_events() {
        let mut store = TelemetryStore::default();
        let id: AccountId = "claude-main".parse().expect("id");
        let now = Utc::now();

        for (sid, turns) in [("s1", 4), ("s2", 10), ("s3", 20)] {
            let mut ses = SessionTelemetrySummary {
                session_id: sid.to_owned(),
                model: Some("claude-opus-5-5".to_owned()),
                ..SessionTelemetrySummary::default()
            };
            for _ in 0..turns {
                ses.record_turn(
                    Some(now),
                    TokenUsage {
                        uncached_input: 1_000,
                        cache_read: 4_000,
                        output: 100,
                        ..TokenUsage::default()
                    },
                    Some(ContextOccupancy {
                        context_tokens: 40_000,
                        context_window: Some(200_000),
                    }),
                );
            }
            store.record_session_snapshot(&id, ProviderKind::Claude, &ses, now);
        }

        for (decision, triggered, savings) in [
            ("triggered", true, Some(0.10)),
            ("compact", false, Some(0.05)),
            ("defer", false, None),
        ] {
            store.record_compaction_event(CompactionEventRecord {
                timestamp: now,
                account_id: id.clone(),
                provider: ProviderKind::Claude,
                model: Some("claude-opus-5-5".to_owned()),
                session_id: "s1".to_owned(),
                mode: AutocompactMode::Adaptive,
                context_tokens: 60_000,
                context_window: Some(200_000),
                decision: decision.to_owned(),
                expected_delta_units: 10_000.0,
                estimated_savings_usd: savings,
                break_even_turns: Some(6.0),
                cache_cold: false,
                external_triggered: triggered,
            });
        }

        let report = store.calibration_report();
        let row = report
            .get("claude/claude-opus-5-5")
            .expect("calibration row");
        assert_eq!(row.sessions, 3);
        assert_eq!(row.median_turns_per_session, 10);
        assert_eq!(row.observed_context_window, Some(200_000));
        assert_eq!(row.brt_compact_recommendations, 2);
        assert_eq!(row.brt_triggered_count, 1);
        assert_eq!(row.brt_defer_count, 1);
        assert!((row.total_estimated_savings_usd - 0.15).abs() < 1e-9);
    }

    fn sample_analytics_store() -> TelemetryStore {
        use chrono::TimeZone;

        let mut store = TelemetryStore::default();
        let claude_acc: AccountId = "claude-work".parse().expect("id");
        let codex_acc: AccountId = "codex-main".parse().expect("id");
        let day1 = Utc.with_ymd_and_hms(2026, 11, 30, 15, 0, 0).unwrap();
        let day2 = Utc.with_ymd_and_hms(2026, 12, 2, 18, 0, 0).unwrap();

        let mut s1 = SessionTelemetrySummary {
            session_id: "ses-c".to_owned(),
            model: Some("claude-opus-5-5".to_owned()),
            reported_cost_usd: Some(0.50),
            ..SessionTelemetrySummary::default()
        };
        s1.record_turn(
            Some(day1),
            TokenUsage {
                uncached_input: 10_000,
                cache_read: 500_000,
                cache_write_5m: 50_000,
                output: 5_000,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 140_000,
                context_window: Some(1_000_000),
            }),
        );
        store.record_session_snapshot(&claude_acc, ProviderKind::Claude, &s1, day1);

        let mut s2 = SessionTelemetrySummary {
            session_id: "ses-x".to_owned(),
            model: Some("gpt-5.3-codex".to_owned()),
            reported_cost_usd: None,
            ..SessionTelemetrySummary::default()
        };
        s2.record_turn(
            Some(day2),
            TokenUsage {
                uncached_input: 20_000,
                cache_read: 400_000,
                cache_write_5m: 20_000,
                output: 4_000,
                ..TokenUsage::default()
            },
            Some(ContextOccupancy {
                context_tokens: 180_000,
                context_window: Some(400_000),
            }),
        );
        store.record_session_snapshot(&codex_acc, ProviderKind::Codex, &s2, day2);

        for (ts, acc, prov, model, sid, mode, decision, delta, usd, triggered) in [
            (
                day1,
                claude_acc,
                ProviderKind::Claude,
                "claude-opus-5-5",
                "ses-c",
                AutocompactMode::Adaptive,
                "triggered",
                60_000.0,
                0.24,
                true,
            ),
            (
                day2,
                codex_acc,
                ProviderKind::Codex,
                "gpt-5.3-codex",
                "ses-x",
                AutocompactMode::Observe,
                "compact",
                30_000.0,
                0.06,
                false,
            ),
        ] {
            store.record_compaction_event(CompactionEventRecord {
                timestamp: ts,
                account_id: acc,
                provider: prov,
                model: Some(model.to_owned()),
                session_id: sid.to_owned(),
                mode,
                context_tokens: 140_000,
                context_window: Some(400_000),
                decision: decision.to_owned(),
                expected_delta_units: delta,
                estimated_savings_usd: Some(usd),
                break_even_turns: Some(4.0),
                cache_cold: false,
                external_triggered: triggered,
            });
        }
        store
    }

    #[test]
    fn summarize_by_groups_and_builds_daily_series_across_all_dimensions() {
        use crate::config::AutocompactSettings;

        let store = sample_analytics_store();

        let cfg = AutocompactSettings::default();
        let by_provider = store.summarize_by(TelemetryGroupBy::Provider, &cfg, 0);
        assert_eq!(by_provider.groups.len(), 2);
        assert!(by_provider.totals.cache_saved_eq_tokens > 800_000.0);
        assert!((by_provider.totals.brt_triggered_saved_usd - 0.24).abs() < 1e-9);
        assert!((by_provider.totals.brt_advised_saved_usd - 0.06).abs() < 1e-9);

        let by_account = store.summarize_by(TelemetryGroupBy::Account, &cfg, 0);
        assert!(by_account.groups.iter().any(|g| g.key == "claude-work"));
        assert!(by_account.groups.iter().any(|g| g.key == "codex-main"));

        let by_model = store.summarize_by(TelemetryGroupBy::Model, &cfg, 0);
        assert!(
            by_model
                .groups
                .iter()
                .any(|g| g.key == "claude/claude-opus-5-5")
        );
        assert!(
            by_model
                .groups
                .iter()
                .any(|g| g.key == "codex/gpt-5.3-codex")
        );

        let by_day = store.summarize_by(TelemetryGroupBy::Day, &cfg, 0);
        let day_keys: Vec<_> = by_day.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(day_keys, vec!["2026-11-30", "2026-12-02"]);

        let by_month = store.summarize_by(TelemetryGroupBy::Month, &cfg, 0);
        let month_keys: Vec<_> = by_month.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(month_keys, vec!["2026-11", "2026-12"]);

        let by_mode = store.summarize_by(TelemetryGroupBy::Mode, &cfg, 0);
        assert!(by_mode.groups.iter().any(|g| g.key == "adaptive"));
        assert!(by_mode.groups.iter().any(|g| g.key == "observe"));

        let claude_daily = store.group_daily_series(TelemetryGroupBy::Provider, "claude", &cfg, 0);
        assert_eq!(claude_daily.groups.len(), 1);
        assert_eq!(claude_daily.groups[0].key, "2026-11-30");
    }

    #[test]
    fn concurrent_locked_updates_preserve_all_sessions_and_compaction_events() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("telemetry.json");
        let now = Utc::now();

        std::thread::scope(|scope| {
            for worker in 0..4 {
                let path = &path;
                scope.spawn(move || {
                    let account_id: AccountId = format!("acc-{worker}").parse().expect("id");
                    let mut ses = SessionTelemetrySummary {
                        session_id: format!("ses-{worker}"),
                        model: Some("claude-sonnet-5-5".to_owned()),
                        ..SessionTelemetrySummary::default()
                    };
                    ses.record_turn(
                        Some(now),
                        TokenUsage {
                            uncached_input: 1_000,
                            cache_read: 9_000,
                            output: 200,
                            ..TokenUsage::default()
                        },
                        Some(ContextOccupancy {
                            context_tokens: 50_000,
                            context_window: Some(200_000),
                        }),
                    );
                    TelemetryStore::update_locked(path, |store| {
                        store.record_session_snapshot(&account_id, ProviderKind::Claude, &ses, now);
                        store.record_compaction_event(CompactionEventRecord {
                            timestamp: now,
                            account_id: account_id.clone(),
                            provider: ProviderKind::Claude,
                            model: Some("claude-sonnet-5-5".to_owned()),
                            session_id: format!("ses-{worker}"),
                            mode: AutocompactMode::Observe,
                            context_tokens: 50_000,
                            context_window: Some(200_000),
                            decision: "defer".to_owned(),
                            expected_delta_units: 1_000.0,
                            estimated_savings_usd: None,
                            break_even_turns: Some(12.0),
                            cache_cold: false,
                            external_triggered: false,
                        });
                    })
                    .expect("locked update");
                });
            }
        });

        let loaded = TelemetryStore::load(&path).expect("reload");
        assert_eq!(loaded.sessions.len(), 4);
        assert_eq!(loaded.compaction_events.len(), 4);
    }
}
