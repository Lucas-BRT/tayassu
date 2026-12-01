//! The windows a provider limits usage in.

use crate::account::ModelBucket;
use crate::quota::percent::RemainingPercent;
use chrono::{DateTime, TimeDelta, Utc};
use serde::{Deserialize, Serialize};

/// What stands for the quota of a window whose recorded reset has passed.
pub const RESET_LABEL: &str = "reset";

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
    pub(in crate::quota) fn is_same_window(&self, other: &Self) -> bool {
        self.window_name == other.window_name && self.bucket == other.bucket
    }

    /// Whether this reading can only have been taken after `recorded`.
    pub(in crate::quota) fn is_after(&self, recorded: &Self, now: DateTime<Utc>) -> bool {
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
