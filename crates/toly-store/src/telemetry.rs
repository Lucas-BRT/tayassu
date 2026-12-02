//! Persisted session telemetry, observed per-provider/per-model stats, and compaction history.

use crate::atomic::{Persistable, StorageFormat};
use crate::error::StoreError;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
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
            let unchanged = existing.turns == session.turns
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
}
