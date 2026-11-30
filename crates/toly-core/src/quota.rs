use crate::account::{AccountConfig, AccountId, DEFAULT_MODEL_BUCKET, ModelBucket};
use crate::error::CoreError;
use crate::usage::{Metric, MetricRole, PaidUsageOffer};
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Minimum remaining quota percentage.
pub const MIN_REMAINING_PERCENT: u8 = 0;

/// Maximum remaining quota percentage.
pub const MAX_REMAINING_PERCENT: u8 = 100;

/// Default fallback cooldown duration (5 hours) when a CLI omits an explicit reset timestamp.
pub const DEFAULT_FALLBACK_COOLDOWN_SECS: i64 = 5 * 60 * 60;

/// Seconds per minute used for human-readable countdown formatting.
const SECS_PER_MINUTE: i64 = 60;

/// Minutes per hour used for human-readable countdown formatting.
const MINUTES_PER_HOUR: i64 = 60;

/// Formats a positive duration into a compact `XhYYm` or `Ym` countdown.
#[must_use]
pub fn format_countdown(delta: TimeDelta) -> String {
    let total_minutes = (delta.num_seconds() + SECS_PER_MINUTE - 1) / SECS_PER_MINUTE;
    let hours = total_minutes / MINUTES_PER_HOUR;
    let minutes = total_minutes % MINUTES_PER_HOUR;
    if hours > 0 {
        format!("{hours}h{minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}

/// Percentage of quota remaining in a window (`0..=100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub struct RemainingPercent(u8);

impl RemainingPercent {
    /// Returns the raw integer value (`0..=100`).
    #[must_use]
    pub const fn value(self) -> u8 {
        self.0
    }

    /// Returns `true` when zero quota remains.
    #[must_use]
    pub const fn is_exhausted(self) -> bool {
        self.0 == MIN_REMAINING_PERCENT
    }
}

impl TryFrom<u8> for RemainingPercent {
    type Error = CoreError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        if value > MAX_REMAINING_PERCENT {
            return Err(CoreError::InvalidRemainingPercent {
                value,
                min: MIN_REMAINING_PERCENT,
                max: MAX_REMAINING_PERCENT,
            });
        }
        Ok(Self(value))
    }
}

impl From<RemainingPercent> for u8 {
    fn from(percent: RemainingPercent) -> Self {
        percent.0
    }
}

impl fmt::Display for RemainingPercent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}%", self.0)
    }
}

/// Minutes a probe stays "fresh" before its readings are shown as estimates.
pub const FRESH_WINDOW_MINUTES: i64 = 15;

/// How trustworthy a cached quota reading is at a given instant (derived, never persisted).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowState {
    /// Probed recently; the percentage is a live reading.
    Fresh,
    /// Probed a while ago; the percentage is the last known value.
    Stale,
    /// The recorded reset instant has passed; the quota has presumably been restored.
    Reset,
    /// Never probed.
    Unknown,
}

impl WindowState {
    /// Lowercase name used in JSON and text output.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fresh => "fresh",
            Self::Stale => "stale",
            Self::Reset => "reset",
            Self::Unknown => "unknown",
        }
    }
}

/// Derived overall availability and health classification for one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountHealth {
    /// Account is paused from automatic routing.
    Disabled,
    /// Last probe reported missing or expired authentication.
    AuthRequired,
    /// Last probe failed for a non-authentication reason.
    ProbeError,
    /// Requested model bucket is currently under an active cooldown.
    Cooling(Option<TimeDelta>),
    /// Requested model bucket has an exhausted quota window.
    Exhausted,
    /// Default bucket is available, but another sub-model bucket is cooling/exhausted.
    Partial,
    /// No measured quota window is currently active.
    Unknown,
    /// Account is probed, healthy, and has measured quota remaining.
    Ready,
}

impl AccountHealth {
    /// Compact uppercase badge used in CLI tables (`toly ls`).
    ///
    /// `Unknown` and `Partial` render as `READY` in the CLI table because login verification
    /// and per-bucket quota breakdowns have dedicated columns.
    #[must_use]
    pub fn table_badge(self) -> String {
        match self {
            Self::Disabled => "DISABLED".to_owned(),
            Self::AuthRequired => "AUTH".to_owned(),
            Self::ProbeError => "ERROR".to_owned(),
            Self::Cooling(remaining) => {
                let rem = remaining.map_or_else(|| "0m".to_owned(), format_countdown);
                format!("COOLDOWN ({rem})")
            }
            Self::Exhausted => "EXHAUSTED".to_owned(),
            Self::Partial | Self::Unknown | Self::Ready => "READY".to_owned(),
        }
    }

    /// Detailed uppercase badge used in the TUI dashboard (`toly dash`).
    #[must_use]
    pub fn dashboard_badge(self) -> String {
        match self {
            Self::Partial => "PARTIAL".to_owned(),
            Self::Unknown => "UNKNOWN".to_owned(),
            other => other.table_badge(),
        }
    }
}

/// Reason prefix marking cooldowns inferred from CLI output rather than reported by a provider.
pub const PASSIVE_COOLDOWN_REASON_PREFIX: &str = "detected-rate-limit";

/// Reason prefix for cooldowns derived from AGY quota probes.
pub const AGY_PROBE_COOLDOWN_REASON_PREFIX: &str = "agy-probe:";

/// Largest difference between two reports of one reset time: sources round it differently.
const SAME_RESET_TOLERANCE: TimeDelta = TimeDelta::minutes(1);

/// Names providers give the five hour window: `agy`, `codex` in minutes, and `OpenCode`
/// Go. The `claude` label is matched by its start.
const FIVE_HOUR_NAMES: [&str; 3] = ["5h", "300m", "rolling"];
/// Names providers give the seven day window.
const WEEK_NAMES: [&str; 3] = ["weekly", "week", "10080m"];
/// Start of the `claude` label of its five hour window.
const CLAUDE_SESSION_PREFIX: &str = "current session";
/// Start of the `claude` labels of its weekly windows.
const CLAUDE_WEEK_PREFIX: &str = "current week";

/// A quota window length that several providers have, whatever each calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowPeriod {
    FiveHours,
    Week,
}

impl WindowPeriod {
    /// Short name shown to the user.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::FiveHours => "5h",
            Self::Week => "week",
        }
    }
}

/// Snapshot of a single rolling or weekly quota window reported by a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaWindow {
    /// Human-readable window label (e.g. `5h`, `weekly`, `claude-5h`).
    pub window_name: String,
    /// Model bucket this window applies to.
    #[serde(default)]
    pub bucket: ModelBucket,
    /// Remaining quota percentage if known.
    pub remaining: Option<RemainingPercent>,
    /// Next reset instant if reported by the provider.
    pub resets_at: Option<DateTime<Utc>>,
}

impl QuotaWindow {
    fn is_same_window(&self, other: &Self) -> bool {
        self.window_name == other.window_name && self.bucket == other.bucket
    }

    /// Whether this reading can only have been taken after `recorded`.
    fn is_after(&self, recorded: &Self, now: DateTime<Utc>) -> bool {
        if recorded.has_reset_at(now) {
            return true;
        }
        let less_left = matches!(
            (self.remaining, recorded.remaining),
            (Some(new), Some(old)) if new.value() < old.value()
        );
        match (self.resets_at, recorded.resets_at) {
            (Some(new), Some(old)) => {
                let later = new - old;
                later > SAME_RESET_TOLERANCE || (later >= -SAME_RESET_TOLERANCE && less_left)
            }
            // Without a recorded reset there is nothing to order the two by but usage.
            _ => less_left,
        }
    }

    /// Returns `true` when the recorded reset instant has already passed at `now`.
    #[must_use]
    pub fn has_reset_at(&self, now: DateTime<Utc>) -> bool {
        self.resets_at.is_some_and(|reset| reset <= now)
    }

    /// Classifies this reading given when its account was last probed.
    #[must_use]
    pub fn state(&self, probed_at: Option<DateTime<Utc>>, now: DateTime<Utc>) -> WindowState {
        if self.has_reset_at(now) {
            return WindowState::Reset;
        }
        match probed_at {
            None => WindowState::Unknown,
            Some(at)
                if now.signed_duration_since(at) < TimeDelta::minutes(FRESH_WINDOW_MINUTES) =>
            {
                WindowState::Fresh
            }
            Some(_) => WindowState::Stale,
        }
    }

    /// Returns `true` when this window represents an unlimited entitlement without percentage quota.
    #[must_use]
    pub fn is_unlimited(&self) -> bool {
        self.window_name == "unlimited" || self.window_name.ends_with("-unlimited")
    }

    /// The known length of this window, if its name tells it.
    #[must_use]
    pub fn period(&self) -> Option<WindowPeriod> {
        let name = self.window_name.to_ascii_lowercase();
        if FIVE_HOUR_NAMES.contains(&name.as_str()) || name.starts_with(CLAUDE_SESSION_PREFIX) {
            Some(WindowPeriod::FiveHours)
        } else if WEEK_NAMES.contains(&name.as_str()) || name.starts_with(CLAUDE_WEEK_PREFIX) {
            Some(WindowPeriod::Week)
        } else {
            None
        }
    }

    /// Returns `true` when this window is exhausted and has not reset yet.
    #[must_use]
    pub fn is_exhausted_at(&self, now: DateTime<Utc>) -> bool {
        let exhausted = self.remaining.is_some_and(RemainingPercent::is_exhausted);
        let not_reset = self.resets_at.is_none_or(|reset| reset > now);
        exhausted && not_reset
    }
}

/// Active or historical cooldown recorded for an `(account, bucket)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CooldownEntry {
    /// Model bucket affected by the cooldown.
    pub bucket: ModelBucket,
    /// Instant when the cooldown expires.
    pub resets_at: DateTime<Utc>,
    /// Source or reason for the cooldown (e.g. `manual`, `probe`, `stderr-429`).
    pub reason: String,
}

impl CooldownEntry {
    /// Returns `true` if the cooldown is still active at `now`.
    #[must_use]
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.resets_at > now
    }

    /// Returns the remaining duration until reset, or `None` if already expired.
    #[must_use]
    pub fn remaining(&self, now: DateTime<Utc>) -> Option<TimeDelta> {
        let delta = self.resets_at.signed_duration_since(now);
        if delta > TimeDelta::zero() {
            Some(delta)
        } else {
            None
        }
    }
}

/// Classification of the most recent failed probe for an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProbeFailureKind {
    /// The isolated profile has no valid credentials.
    Authentication,
    /// Any other probe failure (also accepts legacy `"locked"` entries from older `state.json`).
    #[serde(alias = "locked")]
    Other,
}

/// Detail about the most recent failed probe, persisted in `state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeFailure {
    /// Failure category used by the UI.
    pub kind: ProbeFailureKind,
    /// Human-readable failure message.
    pub message: String,
}

impl ProbeFailure {
    /// Creates an authentication failure.
    #[must_use]
    pub fn authentication(message: impl Into<String>) -> Self {
        Self {
            kind: ProbeFailureKind::Authentication,
            message: message.into(),
        }
    }

    /// Creates a non-authentication failure.
    #[must_use]
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            kind: ProbeFailureKind::Other,
            message: message.into(),
        }
    }

    /// Returns `true` when the profile needs a fresh login.
    #[must_use]
    pub const fn is_authentication(&self) -> bool {
        matches!(self.kind, ProbeFailureKind::Authentication)
    }
}

/// A measured `OpenRouter` key budget, kept separate from request quota.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBudget {
    /// USD remaining, formatted as a decimal amount.
    pub remaining_usd: String,
    /// Reset interval when reported by the key service.
    pub reset_interval: Option<String>,
}

impl KeyBudget {
    /// Formats the full budget summary shared by `ls` and `dash` detail views.
    #[must_use]
    pub fn summary_line(&self, stale: bool) -> String {
        let freshness = if stale { " (stale)" } else { "" };
        let interval = self
            .reset_interval
            .as_deref()
            .map_or_else(String::new, |value| format!(" ({value})"));
        format!(
            "OpenRouter budget ${} remaining{interval}{freshness}",
            self.remaining_usd
        )
    }

    /// Formats a compact budget label for summary columns, distinct from request quota.
    #[must_use]
    pub fn compact_label(&self, stale: bool) -> String {
        let freshness = if stale { " stale" } else { "" };
        format!("budget:${}{freshness}", self.remaining_usd)
    }
}

/// Lookup abstraction over account runtime statuses.
pub trait StatusLookup {
    /// Looks up the runtime status for `account_id`, if recorded.
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus>;
}

impl StatusLookup for [AccountStatus] {
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus> {
        self.iter().find(|status| &status.account_id == account_id)
    }
}

impl StatusLookup for Vec<AccountStatus> {
    fn status_for(&self, account_id: &AccountId) -> Option<&AccountStatus> {
        self.as_slice().status_for(account_id)
    }
}

/// Mutable runtime state tracked locally for one account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountStatus {
    /// Account this status belongs to.
    pub account_id: AccountId,
    /// Last time an active probe refreshed this account.
    pub last_probed_at: Option<DateTime<Utc>>,
    /// Latest quota windows observed from probes.
    #[serde(default)]
    pub windows: Vec<QuotaWindow>,
    /// Discovered model IDs and the integration quota bucket that applies to each.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_buckets: BTreeMap<ModelBucket, ModelBucket>,
    /// `OpenRouter` key budget, when provided by the current probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_budget: Option<KeyBudget>,
    /// What the current probe reported beyond [`Self::windows`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<Metric>,
    /// Recorded cooldown entries per model bucket.
    #[serde(default)]
    pub cooldowns: Vec<CooldownEntry>,
    /// Most recent failed probe, cleared on the next successful probe.
    #[serde(default)]
    pub last_probe_error: Option<ProbeFailure>,
    /// Number of concurrent `toly run` sessions currently using this account.
    #[serde(default)]
    pub active_sessions: u32,
    /// Process ids of the sessions counted in [`Self::active_sessions`], used to drop sessions
    /// whose `toly` process was killed without running its destructors.
    #[serde(default)]
    pub session_pids: Vec<u32>,
    /// Optional OS process start-time ticks keyed by PID to detect PID recycling.
    #[serde(
        rename = "session_start_ticks",
        alias = "session_tokens",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub session_tokens: BTreeMap<u32, u64>,
}

fn bucket_covers(
    model_buckets: &BTreeMap<ModelBucket, ModelBucket>,
    scope: &ModelBucket,
    target: &ModelBucket,
) -> bool {
    scope == target
        || scope.as_str() == DEFAULT_MODEL_BUCKET
        || model_buckets.get(target) == Some(scope)
}

impl AccountStatus {
    /// Creates an empty runtime status for `account_id`.
    #[must_use]
    pub fn empty(account_id: AccountId) -> Self {
        Self {
            account_id,
            last_probed_at: None,
            windows: Vec::new(),
            model_buckets: BTreeMap::new(),
            key_budget: None,
            metrics: Vec::new(),
            cooldowns: Vec::new(),
            last_probe_error: None,
            active_sessions: 0,
            session_pids: Vec::new(),
            session_tokens: BTreeMap::new(),
        }
    }

    /// Classifies overall account health for `bucket` at `now`.
    #[must_use]
    pub fn classify(
        account: &AccountConfig,
        status: Option<&Self>,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> AccountHealth {
        if !account.enabled {
            return AccountHealth::Disabled;
        }
        if let Some(failure) = status.and_then(|st| st.last_probe_error.as_ref()) {
            return if failure.is_authentication() {
                AccountHealth::AuthRequired
            } else {
                AccountHealth::ProbeError
            };
        }
        if let Some(cd) = status.and_then(|st| st.active_cooldown(bucket, now)) {
            return AccountHealth::Cooling(cd.remaining(now));
        }
        if status.is_some_and(|st| {
            !st.is_available(bucket, now)
                || (account.provider == crate::ProviderKind::Agy
                    && bucket == &ModelBucket::default_bucket()
                    && ["claude", "gemini"].into_iter().all(|family| {
                        family
                            .parse::<ModelBucket>()
                            .is_ok_and(|family| !st.is_available(&family, now))
                    }))
        }) {
            return AccountHealth::Exhausted;
        }
        let has_sub_cooldown = status.is_some_and(|st| {
            st.cooldowns.iter().any(|cd| cd.is_active(now))
                || st.windows.iter().any(|window| window.is_exhausted_at(now))
        });
        if has_sub_cooldown {
            return AccountHealth::Partial;
        }
        if status.is_none_or(|st| {
            st.key_budget.is_none()
                && !st.has_unlimited_quota(bucket)
                && st.windows.iter().all(|window| {
                    window.remaining.is_none() || window.resets_at.is_some_and(|reset| reset <= now)
                })
        }) {
            return AccountHealth::Unknown;
        }
        AccountHealth::Ready
    }

    /// Returns the compact login verification label (`required`, `ok`, `unverified`).
    #[must_use]
    pub fn login_label(status: Option<&Self>) -> &'static str {
        match status {
            Some(st) if st.needs_login() => "required",
            Some(st) if st.last_probe_error.is_none() && st.last_probed_at.is_some() => "ok",
            _ => "unverified",
        }
    }

    /// Returns whether `model` belongs to an authenticated integration or is a free-tier model.
    #[must_use]
    pub fn is_model_visible(&self, model: &ModelBucket) -> bool {
        if model.is_free_variant() {
            return true;
        }
        model.as_str().split_once('/').is_none_or(|(provider, _)| {
            self.windows
                .iter()
                .any(|window| window.window_name == "auth" && window.bucket.as_str() == provider)
        })
    }

    /// Registers a live session owned by process `pid`.
    pub fn add_session(&mut self, pid: u32) {
        self.add_session_with_token(pid, None);
    }

    /// Registers a live session owned by process `pid` with an optional start-time `token`.
    pub fn add_session_with_token(&mut self, pid: u32, token: Option<u64>) {
        if !self.session_pids.contains(&pid) {
            self.session_pids.push(pid);
        }
        if let Some(token) = token {
            self.session_tokens.insert(pid, token);
        }
        self.sync_session_count();
    }

    /// Unregisters the session owned by process `pid`.
    pub fn remove_session(&mut self, pid: u32) {
        self.session_pids.retain(|&owner| owner != pid);
        self.session_tokens.remove(&pid);
        self.sync_session_count();
    }

    /// Returns `true` when the stored count disagrees with the sessions still alive.
    #[must_use]
    pub fn sessions_stale(&self, is_alive: impl Fn(u32) -> bool) -> bool {
        let live = self
            .session_pids
            .iter()
            .filter(|&&pid| is_alive(pid))
            .count();
        u32::try_from(live) != Ok(self.active_sessions)
    }

    /// Drops sessions whose owning process is gone and resyncs the counter.
    pub fn prune_sessions(&mut self, is_alive: impl Fn(u32) -> bool) {
        self.session_pids.retain(|&pid| is_alive(pid));
        self.session_tokens
            .retain(|pid, _| self.session_pids.contains(pid));
        self.sync_session_count();
    }

    /// Checks whether any recorded session is dead or had its PID recycled.
    #[must_use]
    pub fn sessions_stale_with(&self, process_token: impl Fn(u32) -> Option<u64>) -> bool {
        let live = self
            .session_pids
            .iter()
            .filter(|&&pid| self.pid_matches_token(pid, &process_token))
            .count();
        u32::try_from(live) != Ok(self.active_sessions)
    }

    /// Drops sessions whose owning process exited or whose PID was recycled.
    pub fn prune_sessions_with(&mut self, process_token: impl Fn(u32) -> Option<u64>) {
        let tokens = &self.session_tokens;
        self.session_pids.retain(|&pid| match process_token(pid) {
            None => false,
            Some(actual) => tokens.get(&pid).is_none_or(|&expected| actual == expected),
        });
        self.session_tokens
            .retain(|pid, _| self.session_pids.contains(pid));
        self.sync_session_count();
    }

    fn pid_matches_token(&self, pid: u32, process_token: &impl Fn(u32) -> Option<u64>) -> bool {
        match process_token(pid) {
            None => false,
            Some(actual) => self
                .session_tokens
                .get(&pid)
                .is_none_or(|&expected| actual == expected),
        }
    }

    fn sync_session_count(&mut self) {
        self.active_sessions = u32::try_from(self.session_pids.len()).unwrap_or(u32::MAX);
    }

    /// Records a failed probe.
    pub fn set_probe_failure(&mut self, failure: ProbeFailure) {
        self.last_probe_error = Some(failure);
    }

    /// Clears any recorded probe failure after a successful probe.
    pub fn clear_probe_failure(&mut self) {
        self.last_probe_error = None;
    }

    /// Returns whether the last probe explicitly reported missing or expired credentials.
    #[must_use]
    pub fn needs_login(&self) -> bool {
        self.last_probe_error
            .as_ref()
            .is_some_and(ProbeFailure::is_authentication)
    }

    /// Returns whether automatic routing can use this account and model.
    #[must_use]
    pub fn can_route(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> bool {
        !self.needs_login() && self.is_available(bucket, now)
    }

    fn covers(&self, scope: &ModelBucket, target: &ModelBucket) -> bool {
        bucket_covers(&self.model_buckets, scope, target)
    }

    /// Returns the active cooldown blocking `bucket` (or the default bucket) at `now`.
    #[must_use]
    pub fn active_cooldown(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<&CooldownEntry> {
        self.cooldowns
            .iter()
            .filter(|entry| entry.is_active(now))
            .filter(|entry| self.covers(&entry.bucket, bucket))
            .max_by_key(|entry| entry.resets_at)
    }

    /// Returns `true` if no active cooldown or exhausted window blocks `bucket` at `now`.
    #[must_use]
    pub fn is_available(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> bool {
        if self.active_cooldown(bucket, now).is_some() {
            return false;
        }
        !self
            .windows
            .iter()
            .any(|window| self.covers(&window.bucket, bucket) && window.is_exhausted_at(now))
    }

    /// The paid usage that could serve `bucket` now: only when an included limit is
    /// used up, never for an account that needs a login or that something other than a
    /// detected rate limit has put on hold.
    #[must_use]
    pub fn paid_usage_offer(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<PaidUsageOffer> {
        let used_up = self
            .windows
            .iter()
            .any(|window| self.covers(&window.bucket, bucket) && window.is_exhausted_at(now));
        let held = self.cooldowns.iter().any(|entry| {
            entry.is_active(now)
                && self.covers(&entry.bucket, bucket)
                && !entry.reason.starts_with(PASSIVE_COOLDOWN_REASON_PREFIX)
        });
        if !used_up || held || self.needs_login() {
            return None;
        }
        self.metrics.iter().find_map(|metric| {
            let MetricRole::Reserve { usable: true } = metric.role else {
                return None;
            };
            Some(PaidUsageOffer {
                reading: metric.reading.clone(),
                resets_at: self.next_available_at(bucket, now),
            })
        })
    }

    /// Returns the time at which all currently blocking limits will have lifted, if known.
    #[must_use]
    pub fn next_available_at(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<DateTime<Utc>> {
        let mut latest = self
            .active_cooldown(bucket, now)
            .map(|entry| entry.resets_at);
        for window in self
            .windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket) && window.is_exhausted_at(now))
        {
            let reset = window.resets_at?;
            latest = Some(latest.map_or(reset, |known| known.max(reset)));
        }
        latest
    }

    /// Returns `true` when `bucket` is covered by an unlimited entitlement window.
    #[must_use]
    pub fn has_unlimited_quota(&self, bucket: &ModelBucket) -> bool {
        self.windows
            .iter()
            .any(|window| self.covers(&window.bucket, bucket) && window.is_unlimited())
    }

    /// Returns `true` when authentication was confirmed without a probe failure.
    #[must_use]
    pub fn has_confirmed_auth(&self) -> bool {
        self.last_probe_error.is_none()
            && (self.last_probed_at.is_some()
                || self
                    .windows
                    .iter()
                    .any(|window| window.window_name == "auth"))
    }

    /// Returns the sortable quota rank for `bucket`, ranking unlimited entitlements above `100%`.
    #[must_use]
    pub fn quota_rank(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> Option<u8> {
        if self.has_unlimited_quota(bucket) {
            Some(u8::MAX)
        } else {
            self.lowest_remaining_percent(bucket, now)
                .map(RemainingPercent::value)
        }
    }

    /// Returns the minimum known remaining percentage across windows covering `bucket`.
    #[must_use]
    pub fn lowest_remaining_percent(
        &self,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
    ) -> Option<RemainingPercent> {
        self.windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket))
            .filter(|window| window.resets_at.is_none_or(|reset| reset > now))
            .filter_map(|window| window.remaining)
            .min()
    }

    /// Worst reading state across windows covering `bucket` (`Reset` > `Stale` > `Unknown` > `Fresh`).
    #[must_use]
    pub fn bucket_state(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> Option<WindowState> {
        let probed_at = self.last_probed_at;
        let states: Vec<_> = self
            .windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket))
            .map(|window| window.state(probed_at, now))
            .collect();
        [
            WindowState::Reset,
            WindowState::Stale,
            WindowState::Unknown,
            WindowState::Fresh,
        ]
        .into_iter()
        .find(|candidate| states.contains(candidate))
    }

    /// Compact quota text for `bucket`: `43%`, `~43%` (stale), `reset✓`, `unlimited`, or `unknown`.
    #[must_use]
    pub fn quota_label(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> String {
        match self.bucket_state(bucket, now) {
            Some(WindowState::Reset) => "reset✓".to_owned(),
            state => self.lowest_remaining_percent(bucket, now).map_or_else(
                || {
                    if self.has_unlimited_quota(bucket) {
                        "unlimited".to_owned()
                    } else {
                        "unknown".to_owned()
                    }
                },
                |pct| match state {
                    Some(WindowState::Fresh) => pct.to_string(),
                    _ => format!("~{pct}"),
                },
            ),
        }
    }

    /// Returns the earliest known reset timestamp among windows covering `bucket`.
    #[must_use]
    pub fn soonest_reset(&self, bucket: &ModelBucket, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.windows
            .iter()
            .filter(|window| self.covers(&window.bucket, bucket))
            .filter(|window| window.remaining.is_some())
            .filter_map(|window| window.resets_at)
            .filter(|reset| *reset > now)
            .min()
    }

    /// Replaces or inserts a cooldown entry for its model bucket.
    pub fn set_cooldown(&mut self, entry: CooldownEntry) {
        self.cooldowns
            .retain(|existing| existing.bucket != entry.bucket);
        self.cooldowns.push(entry);
    }

    /// Copies from `other` the rate limits detected by agent runs, keeping the later reset.
    pub fn adopt_passive_cooldowns(&mut self, other: &Self) {
        for entry in &other.cooldowns {
            let is_news = entry.reason.starts_with(PASSIVE_COOLDOWN_REASON_PREFIX)
                && !self.cooldowns.iter().any(|known| {
                    known.bucket == entry.bucket && known.resets_at >= entry.resets_at
                });
            if is_news {
                self.set_cooldown(entry.clone());
            }
        }
    }

    /// Removes any recorded cooldown for `bucket`. Returns `true` if an entry was removed.
    pub fn clear_cooldown(&mut self, bucket: &ModelBucket) -> bool {
        let before = self.cooldowns.len();
        self.cooldowns.retain(|entry| &entry.bucket != bucket);
        self.cooldowns.len() < before
    }

    /// Reconciles probe-derived cooldowns with a new successful provider snapshot.
    pub fn refresh_probe_windows(
        &mut self,
        windows: Vec<QuotaWindow>,
        cooldowns: Vec<CooldownEntry>,
        now: DateTime<Utc>,
    ) {
        self.windows = windows;
        self.prune_expired(now);
        self.cooldowns
            .retain(|entry| !entry.reason.starts_with(AGY_PROBE_COOLDOWN_REASON_PREFIX));
        self.clear_contradicted_passive_cooldowns();
        for cooldown in cooldowns {
            match self
                .cooldowns
                .iter_mut()
                .find(|entry| entry.bucket == cooldown.bucket)
            {
                None => self.cooldowns.push(cooldown),
                Some(entry)
                    if entry.reason.starts_with(AGY_PROBE_COOLDOWN_REASON_PREFIX)
                        && entry.resets_at < cooldown.resets_at =>
                {
                    *entry = cooldown;
                }
                Some(_) => {}
            }
        }
    }

    /// Takes in readings that carry no time of their own and so may be old.
    ///
    /// A reading is used only if it moved forward from the recorded window: the recorded
    /// one has reset, the reading resets later, or it has less left before the same
    /// reset. Other windows are kept. The probe time moves only when nothing recorded
    /// was left unread, so that those windows are still probed. Returns whether anything
    /// changed.
    pub fn advance_windows(&mut self, readings: Vec<QuotaWindow>, now: DateTime<Utc>) -> bool {
        let covers_all = self.windows.iter().all(|window| {
            readings
                .iter()
                .any(|reading| reading.is_same_window(window))
        });
        let mut advanced = false;
        for reading in readings {
            if reading.has_reset_at(now) {
                continue;
            }
            match self
                .windows
                .iter_mut()
                .find(|window| reading.is_same_window(window))
            {
                None => self.windows.push(reading),
                Some(window) if reading.is_after(window, now) => *window = reading,
                Some(_) => continue,
            }
            advanced = true;
        }
        if advanced {
            if covers_all {
                self.last_probed_at = Some(now);
                // Only a signed-in session reports new usage.
                self.clear_probe_failure();
            }
            self.clear_contradicted_passive_cooldowns();
        }
        advanced
    }

    /// Removes passively detected cooldowns contradicted by fresh windows that still show quota.
    pub fn clear_contradicted_passive_cooldowns(&mut self) {
        let windows = &self.windows;
        let model_buckets = &self.model_buckets;
        self.cooldowns.retain(|entry| {
            if !entry.reason.starts_with(PASSIVE_COOLDOWN_REASON_PREFIX) {
                return true;
            }
            let covering = windows
                .iter()
                .filter(|window| bucket_covers(model_buckets, &window.bucket, &entry.bucket))
                .filter_map(|window| window.remaining);
            // Keep the cooldown unless every covering window reports quota left.
            let mut seen = false;
            for remaining in covering {
                seen = true;
                if remaining.is_exhausted() {
                    return true;
                }
            }
            !seen
        });
    }

    /// Drops cooldown entries that have already expired at `now`.
    pub fn prune_expired(&mut self, now: DateTime<Utc>) {
        self.cooldowns.retain(|entry| entry.is_active(now));
    }
}

#[cfg(test)]
mod window_period_tests {
    use super::*;

    #[test]
    fn each_provider_name_of_a_window_length_is_recognized() {
        let period = |name: &str| {
            QuotaWindow {
                window_name: name.to_owned(),
                bucket: ModelBucket::default_bucket(),
                remaining: None,
                resets_at: None,
            }
            .period()
        };
        for name in ["5h", "300m", "current session", "rolling"] {
            assert_eq!(period(name), Some(WindowPeriod::FiveHours), "{name}");
        }
        for name in ["weekly", "10080m", "current week (opus only)"] {
            assert_eq!(period(name), Some(WindowPeriod::Week), "{name}");
        }
        // The length of these is not told by the name.
        for name in ["monthly", "primary", "chat", "auth"] {
            assert_eq!(period(name), None, "{name}");
        }
    }
}

#[cfg(test)]
mod advance_tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).expect("time")
    }

    fn window(name: &str, left: u8, resets_in: Option<i64>) -> QuotaWindow {
        QuotaWindow {
            window_name: name.to_owned(),
            bucket: ModelBucket::default_bucket(),
            remaining: Some(RemainingPercent::try_from(left).expect("percent")),
            resets_at: resets_in.map(|seconds| now() + TimeDelta::seconds(seconds)),
        }
    }

    fn recorded(windows: Vec<QuotaWindow>) -> AccountStatus {
        let mut status = AccountStatus::empty("work".parse().expect("id"));
        status.windows = windows;
        status
    }

    #[test]
    fn an_undated_reading_is_used_only_when_it_moved_forward() {
        let mut status = recorded(vec![
            window("session", 50, Some(3600)),
            window("opus", 70, Some(9000)),
        ]);
        let before = status.clone();

        // The same, more left, an earlier window and one already reset: all may be old.
        for stale in [
            window("session", 50, Some(3600)),
            window("session", 60, Some(3630)),
            window("session", 10, Some(600)),
            window("session", 10, Some(-1)),
        ] {
            assert!(!status.advance_windows(vec![stale], now()));
        }
        assert_eq!(status, before);

        let used = window("session", 40, Some(3570));
        assert!(status.advance_windows(vec![used.clone()], now()));
        assert_eq!(status.windows[0], used);
        assert!(status.advance_windows(vec![window("session", 100, Some(21_600))], now()));
        assert_eq!(status.windows[1], window("opus", 70, Some(9000)));
        // `opus` was not read, so the account is still due for a probe.
        assert_eq!(status.last_probed_at, None);
    }

    #[test]
    fn a_reading_of_every_recorded_window_counts_as_a_probe() {
        let mut status = recorded(vec![window("session", 5, Some(-1))]);
        status.set_probe_failure(ProbeFailure::other("offline"));

        assert!(status.advance_windows(vec![window("session", 100, Some(3600))], now()));

        assert_eq!(status.last_probed_at, Some(now()));
        assert_eq!(status.last_probe_error, None);
        status.windows = vec![window("session", 30, None)];
        assert!(!status.advance_windows(vec![window("session", 30, Some(60))], now()));
        assert!(status.advance_windows(vec![window("session", 29, Some(60))], now()));
    }
}

#[cfg(test)]
mod paid_usage_tests {
    use super::*;
    use crate::usage::{MetricPeriod, MetricReading, MetricScope, Money};

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).expect("time")
    }

    /// An account with `percent` of its plan left and paid usage `usable` or not.
    fn account(percent: u8, usable: bool) -> AccountStatus {
        let mut status = AccountStatus::empty("work".parse().expect("id"));
        status.windows = vec![QuotaWindow {
            window_name: "current session".to_owned(),
            bucket: ModelBucket::default_bucket(),
            remaining: Some(RemainingPercent::try_from(percent).expect("percent")),
            resets_at: Some(now() + TimeDelta::hours(1)),
        }];
        status.metrics = vec![Metric {
            scope: MetricScope::Account,
            period: Some(MetricPeriod::Month),
            reading: MetricReading::Spend {
                used: Money {
                    minor: 205,
                    currency: "USD".to_owned(),
                    exponent: 2,
                },
                limit: None,
            },
            role: MetricRole::Reserve { usable },
        }];
        status
    }

    fn offered(status: &AccountStatus) -> bool {
        status
            .paid_usage_offer(&ModelBucket::default_bucket(), now())
            .is_some()
    }

    fn cooldown(reason: &str) -> CooldownEntry {
        CooldownEntry {
            bucket: ModelBucket::default_bucket(),
            resets_at: now() + TimeDelta::hours(2),
            reason: reason.to_owned(),
        }
    }

    #[test]
    fn paid_usage_is_offered_only_once_the_included_limit_is_used_up() {
        let offer = account(0, true)
            .paid_usage_offer(&ModelBucket::default_bucket(), now())
            .expect("offer");
        let MetricReading::Spend { used, .. } = offer.reading else {
            panic!("not a spend reading");
        };
        assert_eq!(used.to_string(), "USD 2.05");
        assert_eq!(offer.resets_at, Some(now() + TimeDelta::hours(1)));
        assert!(!offered(&account(1, true)));
        assert!(!offered(&account(0, false)));
    }

    #[test]
    fn a_login_or_a_hold_of_the_users_rules_it_out() {
        let mut limited = account(0, true);
        limited.cooldowns = vec![cooldown("detected-rate-limit:claude")];
        assert!(offered(&limited));

        limited.cooldowns.push(cooldown("saving it for later"));
        assert!(!offered(&limited));

        let mut signed_out = account(0, true);
        signed_out.set_probe_failure(ProbeFailure::authentication("expired"));
        assert!(!offered(&signed_out));
    }
}
