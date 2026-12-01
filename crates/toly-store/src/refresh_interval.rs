//! How often the quota of an account is read again.

use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Shortest interval between two readings, so that a provider is not flooded.
const MIN_SECONDS: u64 = 60;

/// Either off or long enough to be honoured: at least one minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct RefreshInterval(u64);

/// A number of seconds that is neither off nor long enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error(
    "invalid refresh interval {seconds}: use 0 to turn it off, or at least {MIN_SECONDS} seconds"
)]
pub struct InvalidRefreshInterval {
    seconds: u64,
}

impl RefreshInterval {
    /// The provider is not read automatically.
    pub const OFF: Self = Self(0);

    /// The interval of `seconds`, if it is off or long enough.
    #[must_use]
    pub const fn from_secs(seconds: u64) -> Option<Self> {
        if seconds == 0 || seconds >= MIN_SECONDS {
            Some(Self(seconds))
        } else {
            None
        }
    }

    /// An interval of whole minutes; zero minutes is off.
    #[must_use]
    pub const fn from_mins(minutes: u32) -> Self {
        // Any whole number of minutes is off or long enough.
        Self(minutes as u64 * MIN_SECONDS)
    }

    /// The interval in seconds, zero when off.
    #[must_use]
    pub const fn as_secs(self) -> u64 {
        self.0
    }

    /// The time between two readings; `None` when off.
    #[must_use]
    pub fn duration(self) -> Option<Duration> {
        (self.0 > 0).then(|| Duration::from_secs(self.0))
    }
}

impl TryFrom<u64> for RefreshInterval {
    type Error = InvalidRefreshInterval;

    fn try_from(seconds: u64) -> Result<Self, Self::Error> {
        Self::from_secs(seconds).ok_or(InvalidRefreshInterval { seconds })
    }
}

impl From<RefreshInterval> for u64 {
    fn from(interval: RefreshInterval) -> Self {
        interval.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interval_is_off_or_at_least_a_minute() {
        for short in [1, MIN_SECONDS - 1] {
            assert!(RefreshInterval::try_from(short).is_err(), "{short}");
        }
        assert_eq!(RefreshInterval::from_secs(0), Some(RefreshInterval::OFF));
        assert_eq!(RefreshInterval::OFF.duration(), None);
        assert_eq!(
            RefreshInterval::from_mins(1).duration(),
            Some(Duration::from_secs(MIN_SECONDS))
        );
    }
}
