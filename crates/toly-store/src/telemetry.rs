//! Persisted session telemetry, observed per-provider/per-model stats, and compaction history.

use crate::atomic::{Persistable, StorageFormat};
use crate::config::AutocompactSettings;
use crate::error::StoreError;
use crate::ledger::LedgerEntry;
use chrono::{DateTime, FixedOffset, Local, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;
use toly_core::{
    AccountId, AccountStatus, AccountTelemetrySummary, AutocompactMode, ContextBandTokens,
    DynamicContextAttribution, PlanKind, ProviderKind, QuotaBurnSample, SessionTelemetrySummary,
    StaticContextOverhead, TelemetryProvenance, TokenUsage, default_model_profile,
    model_profile_key,
};

/// Current schema version written to `telemetry.json`.
pub const TELEMETRY_SCHEMA_VERSION: u32 = 2;

/// Lock filename sibling to `telemetry.json` guarding concurrent read-modify-write updates.
const TELEMETRY_LOCK_FILE_NAME: &str = "telemetry.lock";

/// Maximum compaction evaluation events retained in `telemetry.json`.
const MAX_COMPACTION_EVENTS: usize = 500;

/// Maximum paired quota-burn samples retained in `telemetry.json` (untruncated history lives in the ledger).
const MAX_QUOTA_BURN_SAMPLES: usize = 500;

/// Maximum recorded sessions retained in `telemetry.json` (oldest pruned first).
const MAX_RECORDED_SESSIONS: usize = 1_000;

/// Maximum difference in seconds between two reports of the same quota window reset instant.
const SAME_RESET_TOLERANCE_SECS: i64 = 60;

/// Runtime binary/host context stamped onto newly captured telemetry records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetryCaptureContext {
    /// Version of the running `toly` binary.
    pub toly_version: String,
    /// Optional anonymous host fingerprint for cross-machine dataset merging.
    pub machine_id: Option<String>,
}

/// Last observed quota-window reading and cumulative account counters used to emit
/// paired [`QuotaBurnSample`] deltas without double-counting across polls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountQuotaCheckpoint {
    pub observed_at: DateTime<Utc>,
    pub remaining_pct: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub account_usage: TokenUsage,
    #[serde(default)]
    pub account_turns: u64,
    #[serde(default)]
    pub account_compactions: u64,
    #[serde(default)]
    pub account_cold_misses: u64,
    #[serde(default)]
    pub account_spontaneous_evictions: u64,
    #[serde(default)]
    pub account_context_bands: ContextBandTokens,
    #[serde(default)]
    pub account_reported_cost_usd: f64,
}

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
    /// Per-account/window quota checkpoints used to compute paired [`QuotaBurnSample`] deltas.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub quota_checkpoints: BTreeMap<String, AccountQuotaCheckpoint>,
    /// Recent paired quota-burn observations (capped at [`MAX_QUOTA_BURN_SAMPLES`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quota_burn_samples: Vec<QuotaBurnSample>,
    /// Latest measured static prompt overhead (rules, MCP schemas, skills) per account.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub account_overheads: BTreeMap<AccountId, StaticContextOverhead>,
}

impl Default for TelemetryStore {
    fn default() -> Self {
        Self {
            schema_version: TELEMETRY_SCHEMA_VERSION,
            sessions: BTreeMap::new(),
            models: BTreeMap::new(),
            compaction_events: Vec::new(),
            quota_checkpoints: BTreeMap::new(),
            quota_burn_samples: Vec::new(),
            account_overheads: BTreeMap::new(),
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
    pub toly_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_version: Option<String>,
    #[serde(default)]
    pub parser_revision: u16,
    #[serde(default)]
    pub plan_kind: PlanKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<DateTime<Utc>>,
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
    #[serde(default)]
    pub cold_miss_turns: u64,
    #[serde(default)]
    pub spontaneous_eviction_turns: u64,
    #[serde(default)]
    pub context_bands: ContextBandTokens,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_compactions: Vec<toly_core::telemetry::NativeCompactionObservation>,
    #[serde(default, skip_serializing_if = "DynamicContextAttribution::is_empty")]
    pub attribution: DynamicContextAttribution,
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
        let empty = BTreeMap::new();
        let capture = TelemetryCaptureContext::default();
        self.record_accounts_with_quotas(summaries, &empty, &capture, now)
            .0
    }

    /// Upserts sessions with full provenance and pairs live quota window transitions with
    /// exact account token deltas, returning `(changed, new_ledger_entries)`.
    pub fn record_accounts_with_quotas(
        &mut self,
        summaries: &[AccountTelemetrySummary],
        statuses: &BTreeMap<AccountId, AccountStatus>,
        capture: &TelemetryCaptureContext,
        now: DateTime<Utc>,
    ) -> (bool, Vec<LedgerEntry>) {
        self.schema_version = TELEMETRY_SCHEMA_VERSION;
        let mut changed = false;
        let mut ledger_entries = Vec::new();
        for account in summaries {
            if !account.static_overhead.is_empty()
                && self.account_overheads.get(&account.account_id) != Some(&account.static_overhead)
            {
                self.account_overheads
                    .insert(account.account_id.clone(), account.static_overhead.clone());
                changed = true;
                let latest_session = account.recent_sessions.first();
                let provenance = TelemetryProvenance {
                    toly_version: capture.toly_version.clone(),
                    harness_version: latest_session.and_then(|s| s.harness_version.clone()),
                    parser_revision: latest_session.map_or(0, |s| s.parser_revision),
                    machine_id: capture.machine_id.clone(),
                    plan_kind: PlanKind::infer(
                        account.provider,
                        account.reported_cost_usd.is_some(),
                    ),
                    captured_at: now,
                };
                ledger_entries.push(LedgerEntry::OverheadSnapshot {
                    provenance,
                    account_id: account.account_id.clone(),
                    provider: account.provider,
                    overhead: account.static_overhead.clone(),
                });
            }
            for session in &account.recent_sessions {
                if let Some(recorded) = self.upsert_session(
                    &account.account_id,
                    account.provider,
                    session,
                    capture,
                    now,
                ) {
                    changed = true;
                    let provenance = TelemetryProvenance {
                        toly_version: capture.toly_version.clone(),
                        harness_version: recorded.harness_version.clone(),
                        parser_revision: recorded.parser_revision,
                        machine_id: capture.machine_id.clone(),
                        plan_kind: recorded.plan_kind,
                        captured_at: now,
                    };
                    ledger_entries.push(LedgerEntry::SessionSnapshot {
                        provenance,
                        session: recorded,
                    });
                }
            }
        }
        if changed {
            self.prune_sessions();
            self.rebuild_model_stats();
        }
        for account in summaries {
            if let Some(status) = statuses.get(&account.account_id) {
                let (cp_changed, samples) =
                    self.record_quota_transitions(account, status, capture, now);
                if cp_changed {
                    changed = true;
                }
                for sample in samples {
                    self.push_quota_burn_sample(sample.clone());
                    ledger_entries.push(LedgerEntry::QuotaBurn(sample));
                }
            }
        }
        (changed, ledger_entries)
    }

    /// Upserts a single session snapshot and refreshes [`Self::models`] if it changed.
    pub fn record_session_snapshot(
        &mut self,
        account_id: &AccountId,
        provider: ProviderKind,
        session: &SessionTelemetrySummary,
        now: DateTime<Utc>,
    ) -> bool {
        let capture = TelemetryCaptureContext::default();
        let changed = self
            .upsert_session(account_id, provider, session, &capture, now)
            .is_some();
        if changed {
            self.prune_sessions();
            self.rebuild_model_stats();
        }
        changed
    }

    fn push_quota_burn_sample(&mut self, sample: QuotaBurnSample) {
        self.quota_burn_samples.push(sample);
        if self.quota_burn_samples.len() > MAX_QUOTA_BURN_SAMPLES {
            let excess = self.quota_burn_samples.len() - MAX_QUOTA_BURN_SAMPLES;
            self.quota_burn_samples.drain(..excess);
        }
    }

    fn record_quota_transitions(
        &mut self,
        account: &AccountTelemetrySummary,
        status: &AccountStatus,
        capture: &TelemetryCaptureContext,
        now: DateTime<Utc>,
    ) -> (bool, Vec<QuotaBurnSample>) {
        let mut changed = false;
        let mut emitted = Vec::new();
        let totals = self.account_cumulative_totals(&account.account_id);
        let latest_model = account
            .recent_sessions
            .first()
            .and_then(|s| s.model.clone());
        let latest_harness = account
            .recent_sessions
            .first()
            .and_then(|s| s.harness_version.clone());
        let latest_parser_rev = account
            .recent_sessions
            .first()
            .map_or(0, |s| s.parser_revision);
        let plan_kind = PlanKind::infer(account.provider, account.reported_cost_usd.is_some());

        for window in &status.windows {
            let Some(remaining) = window.remaining else {
                continue;
            };
            let cur_pct = remaining.value();
            let cp_key = format!(
                "{}::{}::{}",
                account.account_id.as_str(),
                window.window_name,
                window.bucket.as_str()
            );
            let next_cp = AccountQuotaCheckpoint {
                observed_at: now,
                remaining_pct: cur_pct,
                resets_at: window.resets_at,
                account_usage: totals.usage,
                account_turns: totals.turns,
                account_compactions: totals.compactions,
                account_cold_misses: totals.cold_misses,
                account_spontaneous_evictions: totals.spontaneous_evictions,
                account_context_bands: totals.context_bands,
                account_reported_cost_usd: totals.reported_cost_usd,
            };

            let Some(prev) = self.quota_checkpoints.get(&cp_key).cloned() else {
                self.quota_checkpoints.insert(cp_key, next_cp);
                changed = true;
                continue;
            };

            let same_window = resets_match(prev.resets_at, window.resets_at);
            if !same_window || cur_pct > prev.remaining_pct {
                // Quota window reset: advance checkpoint cleanly without emitting a sample.
                self.quota_checkpoints.insert(cp_key, next_cp);
                changed = true;
                continue;
            }
            if cur_pct == prev.remaining_pct {
                continue;
            }

            let tokens_delta = totals.usage.saturating_sub(&prev.account_usage);
            let turns_delta = totals.turns.saturating_sub(prev.account_turns);
            if tokens_delta.total_tokens() > 0 {
                let cost_delta = totals.reported_cost_usd - prev.account_reported_cost_usd;
                let sample = QuotaBurnSample {
                    provenance: TelemetryProvenance {
                        toly_version: capture.toly_version.clone(),
                        harness_version: latest_harness.clone(),
                        parser_revision: latest_parser_rev,
                        machine_id: capture.machine_id.clone(),
                        plan_kind,
                        captured_at: now,
                    },
                    timestamp_start: prev.observed_at,
                    timestamp_end: now,
                    account_id: account.account_id.clone(),
                    provider: account.provider,
                    model: latest_model.clone(),
                    window_name: window.window_name.clone(),
                    bucket: window.bucket.clone(),
                    window_resets_at: window.resets_at,
                    quota_before_pct: prev.remaining_pct,
                    quota_after_pct: cur_pct,
                    quota_delta_pct: prev.remaining_pct.saturating_sub(cur_pct),
                    tokens_delta,
                    turns_delta,
                    context_bands: totals
                        .context_bands
                        .saturating_sub(&prev.account_context_bands),
                    peak_context_tokens: totals.peak_context_tokens,
                    cold_miss_turns: totals.cold_misses.saturating_sub(prev.account_cold_misses),
                    spontaneous_eviction_turns: totals
                        .spontaneous_evictions
                        .saturating_sub(prev.account_spontaneous_evictions),
                    compactions_in_interval: totals
                        .compactions
                        .saturating_sub(prev.account_compactions),
                    reported_cost_usd_delta: (cost_delta > 0.0).then_some(cost_delta),
                };
                emitted.push(sample);
            }
            self.quota_checkpoints.insert(cp_key, next_cp);
            changed = true;
        }

        (changed, emitted)
    }

    fn account_cumulative_totals(&self, account_id: &AccountId) -> AccountCumulativeTotals {
        let mut out = AccountCumulativeTotals::default();
        for ses in self.sessions.values() {
            if &ses.account_id != account_id {
                continue;
            }
            out.usage.add_assign(&ses.usage);
            out.turns = out.turns.saturating_add(ses.turns);
            out.compactions = out.compactions.saturating_add(ses.compaction_count);
            out.cold_misses = out.cold_misses.saturating_add(ses.cold_miss_turns);
            out.spontaneous_evictions = out
                .spontaneous_evictions
                .saturating_add(ses.spontaneous_eviction_turns);
            out.context_bands.add_assign(&ses.context_bands);
            out.peak_context_tokens = out.peak_context_tokens.max(ses.peak_context_tokens);
            if let Some(cost) = ses.reported_cost_usd {
                out.reported_cost_usd += cost;
            }
        }
        out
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
        capture: &TelemetryCaptureContext,
        now: DateTime<Utc>,
    ) -> Option<RecordedSessionTelemetry> {
        if session.turns == 0 && session.latest_context.is_none() {
            return None;
        }
        let key = format!("{}::{}", account_id.as_str(), session.session_id);
        let incoming =
            RecordedSessionTelemetry::from_summary(account_id, provider, session, capture, now);
        if let Some(existing) = self.sessions.get_mut(&key) {
            return existing
                .merge_from(&incoming, now)
                .then(|| existing.clone());
        }
        self.sessions.insert(key, incoming.clone());
        Some(incoming)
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

impl RecordedSessionTelemetry {
    fn from_summary(
        account_id: &AccountId,
        provider: ProviderKind,
        session: &SessionTelemetrySummary,
        capture: &TelemetryCaptureContext,
        now: DateTime<Utc>,
    ) -> Self {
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
        let profile = default_model_profile(provider, session.model.as_deref());
        let (cold_miss_turns, spontaneous_eviction_turns) =
            session.cache_miss_counts(profile.cache_ttl_secs);
        Self {
            account_id: account_id.clone(),
            provider,
            model: session.model.clone(),
            session_id: session.session_id.clone(),
            toly_version: (!capture.toly_version.is_empty()).then(|| capture.toly_version.clone()),
            harness_version: session.harness_version.clone(),
            parser_revision: session.parser_revision,
            plan_kind: PlanKind::infer(provider, session.reported_cost_usd.is_some()),
            started_at: session.started_at,
            last_activity: session.last_activity,
            turns: session.turns,
            usage: session.usage,
            cache_hit_percent: session.usage.cache_hit_percent(),
            peak_context_tokens: observed_peak,
            reported_context_window: reported_window,
            compaction_count: session.compaction_count() as u64,
            cold_miss_turns,
            spontaneous_eviction_turns,
            context_bands: session.context_band_tokens(),
            native_compactions: session.native_compactions.clone(),
            attribution: session.attribution.clone(),
            avg_ttft_ms: session.avg_ttft_ms,
            reported_cost_usd: session.reported_cost_usd,
            updated_at: now,
        }
    }

    fn merge_from(&mut self, incoming: &Self, now: DateTime<Utc>) -> bool {
        let parser_upgraded = incoming.parser_revision > self.parser_revision;
        let new_peak = if parser_upgraded {
            incoming.peak_context_tokens
        } else {
            self.peak_context_tokens.max(incoming.peak_context_tokens)
        };
        let new_compactions = if parser_upgraded {
            incoming.compaction_count
        } else {
            self.compaction_count.max(incoming.compaction_count)
        };
        let new_window = incoming
            .reported_context_window
            .or(self.reported_context_window);
        let refresh_compactions = (parser_upgraded || incoming.turns >= self.turns)
            && !incoming.native_compactions.is_empty()
            && self.native_compactions != incoming.native_compactions;
        let unchanged = !parser_upgraded
            && !refresh_compactions
            && self.turns == incoming.turns
            && self.usage == incoming.usage
            && self.peak_context_tokens == new_peak
            && self.compaction_count == new_compactions
            && self.reported_context_window == new_window
            && self.model == incoming.model
            && self.reported_cost_usd == incoming.reported_cost_usd
            && self.cold_miss_turns == incoming.cold_miss_turns
            && self.spontaneous_eviction_turns == incoming.spontaneous_eviction_turns
            && self.context_bands == incoming.context_bands
            && self.attribution == incoming.attribution;
        if unchanged {
            return false;
        }
        self.model.clone_from(&incoming.model);
        if incoming.toly_version.is_some() {
            self.toly_version.clone_from(&incoming.toly_version);
        }
        if incoming.harness_version.is_some() {
            self.harness_version.clone_from(&incoming.harness_version);
        }
        self.parser_revision = self.parser_revision.max(incoming.parser_revision);
        self.plan_kind = incoming.plan_kind;
        self.started_at = self.started_at.or(incoming.started_at);
        self.last_activity = incoming.last_activity.or(self.last_activity);
        self.turns = if parser_upgraded {
            incoming.turns
        } else {
            self.turns.max(incoming.turns)
        };
        self.usage = incoming.usage;
        self.cache_hit_percent = incoming.cache_hit_percent;
        self.peak_context_tokens = new_peak;
        self.reported_context_window = new_window;
        self.compaction_count = new_compactions;
        self.cold_miss_turns = incoming.cold_miss_turns;
        self.spontaneous_eviction_turns = incoming.spontaneous_eviction_turns;
        self.context_bands = incoming.context_bands;
        if !incoming.attribution.is_empty() || parser_upgraded {
            self.attribution.clone_from(&incoming.attribution);
        }
        if refresh_compactions {
            self.native_compactions
                .clone_from(&incoming.native_compactions);
        }
        self.avg_ttft_ms = incoming.avg_ttft_ms.or(self.avg_ttft_ms);
        self.reported_cost_usd = incoming.reported_cost_usd.or(self.reported_cost_usd);
        self.updated_at = now;
        true
    }
}

#[derive(Default)]
struct AccountCumulativeTotals {
    usage: TokenUsage,
    turns: u64,
    compactions: u64,
    cold_misses: u64,
    spontaneous_evictions: u64,
    context_bands: ContextBandTokens,
    peak_context_tokens: u64,
    reported_cost_usd: f64,
}

fn resets_match(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> bool {
    match (a, b) {
        (Some(ta), Some(tb)) => (ta - tb).num_seconds().abs() <= SAME_RESET_TOLERANCE_SECS,
        (None, None) => true,
        _ => false,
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

    fn quota_fixture_account(
        account_id: &AccountId,
        t0: DateTime<Utc>,
        turns: u64,
        cache_read_per_turn: u64,
    ) -> AccountTelemetrySummary {
        use chrono::TimeDelta;
        use toly_core::CURRENT_PARSER_REVISION;

        let mut ses = SessionTelemetrySummary {
            session_id: "ses-q".to_owned(),
            model: Some("claude-sonnet-5-5".to_owned()),
            harness_version: Some("2.1.332".to_owned()),
            parser_revision: CURRENT_PARSER_REVISION,
            ..SessionTelemetrySummary::default()
        };
        for i in 0..turns {
            ses.record_turn(
                Some(t0 + TimeDelta::seconds(i64::try_from(i * 10).unwrap_or(0))),
                TokenUsage {
                    uncached_input: 500,
                    cache_read: cache_read_per_turn,
                    output: 200,
                    ..TokenUsage::default()
                },
                Some(ContextOccupancy {
                    context_tokens: 150_000,
                    context_window: Some(1_000_000),
                }),
            );
        }
        AccountTelemetrySummary {
            account_id: account_id.clone(),
            provider: ProviderKind::Claude,
            sessions_scanned: 1,
            turns: ses.turns,
            usage: ses.usage,
            latest_context: ses.latest_context,
            avg_ttft_ms: None,
            reported_cost_usd: None,
            last_activity: ses.last_activity,
            recent_sessions: vec![ses],
            static_overhead: StaticContextOverhead::default(),
        }
    }

    fn quota_fixture_status(
        account_id: &AccountId,
        pct: u8,
        reset: DateTime<Utc>,
    ) -> BTreeMap<AccountId, AccountStatus> {
        use toly_core::{ModelBucket, QuotaWindow, RemainingPercent};

        let mut map = BTreeMap::new();
        let mut status = AccountStatus::empty(account_id.clone());
        status.windows.push(QuotaWindow {
            window_name: "5h".to_owned(),
            bucket: ModelBucket::default_bucket(),
            remaining: Some(RemainingPercent::try_from(pct).expect("pct")),
            resets_at: Some(reset),
        });
        map.insert(account_id.clone(), status);
        map
    }

    #[test]
    fn record_accounts_with_quotas_emits_burn_sample_and_handles_window_reset() {
        use chrono::TimeDelta;

        let mut store = TelemetryStore::default();
        let account_id: AccountId = "claude-pro".parse().expect("account");
        let t0 = Utc::now();
        let resets_at = t0 + TimeDelta::hours(4);
        let capture = TelemetryCaptureContext {
            toly_version: "0.7.0".to_owned(),
            machine_id: TelemetryProvenance::machine_fingerprint("test-box"),
        };

        // First observation seeds the checkpoint (no burn sample yet).
        let (changed1, entries1) = store.record_accounts_with_quotas(
            &[quota_fixture_account(&account_id, t0, 2, 100_000)],
            &quota_fixture_status(&account_id, 90, resets_at),
            &capture,
            t0,
        );
        assert!(changed1);
        assert_eq!(store.quota_burn_samples.len(), 0);
        assert_eq!(entries1.len(), 1);

        // Second observation drops remaining quota from 90% -> 84% after 4 more turns.
        let (changed2, entries2) = store.record_accounts_with_quotas(
            &[quota_fixture_account(&account_id, t0, 6, 100_000)],
            &quota_fixture_status(&account_id, 84, resets_at),
            &capture,
            t0 + TimeDelta::minutes(5),
        );
        assert!(changed2);
        assert_eq!(store.quota_burn_samples.len(), 1);
        let sample = &store.quota_burn_samples[0];
        assert_eq!(sample.quota_before_pct, 90);
        assert_eq!(sample.quota_after_pct, 84);
        assert_eq!(sample.quota_delta_pct, 6);
        assert_eq!(sample.turns_delta, 4);
        assert_eq!(sample.tokens_delta.cache_read, 400_000);
        assert_eq!(sample.context_bands.band_100k_200k, 402_000);
        assert_eq!(sample.provenance.toly_version, "0.7.0");
        assert_eq!(
            sample.provenance.harness_version.as_deref(),
            Some("2.1.332")
        );
        assert!(
            entries2
                .iter()
                .any(|e| matches!(e, LedgerEntry::QuotaBurn(_)))
        );

        // Window resets to 100% with new reset time: must NOT emit a bogus burn sample.
        let (_, entries3) = store.record_accounts_with_quotas(
            &[quota_fixture_account(&account_id, t0, 7, 100_000)],
            &quota_fixture_status(&account_id, 100, resets_at + TimeDelta::hours(5)),
            &capture,
            t0 + TimeDelta::hours(5),
        );
        assert_eq!(store.quota_burn_samples.len(), 1);
        assert!(
            !entries3
                .iter()
                .any(|e| matches!(e, LedgerEntry::QuotaBurn(_)))
        );
    }

    #[test]
    fn parser_revision_upgrade_self_heals_inflated_legacy_session() {
        use toly_core::CURRENT_PARSER_REVISION;

        let mut store = TelemetryStore::default();
        let account_id: AccountId = "claude-main".parse().expect("account");
        let now = Utc::now();

        // Seed legacy revision-0 session with inflated 10 turns.
        let legacy = SessionTelemetrySummary {
            session_id: "ses-legacy".to_owned(),
            model: Some("claude-sonnet-5-5".to_owned()),
            parser_revision: 0,
            turns: 10,
            usage: TokenUsage {
                cache_read: 500_000,
                ..TokenUsage::default()
            },
            ..SessionTelemetrySummary::default()
        };
        assert!(store.record_session_snapshot(&account_id, ProviderKind::Claude, &legacy, now));
        assert_eq!(store.sessions.values().next().unwrap().turns, 10);

        // Upgraded parser revision replaces inflated counts with true deduplicated 4 turns.
        let clean = SessionTelemetrySummary {
            session_id: "ses-legacy".to_owned(),
            model: Some("claude-sonnet-5-5".to_owned()),
            parser_revision: CURRENT_PARSER_REVISION,
            turns: 4,
            usage: TokenUsage {
                cache_read: 200_000,
                ..TokenUsage::default()
            },
            ..SessionTelemetrySummary::default()
        };
        assert!(store.record_session_snapshot(&account_id, ProviderKind::Claude, &clean, now));
        let healed = store.sessions.values().next().unwrap();
        assert_eq!(healed.turns, 4);
        assert_eq!(healed.usage.cache_read, 200_000);
        assert_eq!(healed.parser_revision, CURRENT_PARSER_REVISION);
    }
}
