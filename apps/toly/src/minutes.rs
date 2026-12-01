//! Durations the user gives in whole minutes.

use chrono::{DateTime, TimeDelta, Utc};
use std::fmt;
use std::num::NonZeroU64;
use std::str::FromStr;

/// A whole number of minutes, at least one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Minutes(NonZeroU64);

/// Text that is not a number of minutes, or is zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InvalidMinutes(String);

impl fmt::Display for InvalidMinutes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "'{}' is not a whole number of minutes above zero",
            self.0
        )
    }
}

impl std::error::Error for InvalidMinutes {}

impl Minutes {
    /// A number of minutes written in the program itself.
    ///
    /// # Panics
    ///
    /// Panics on zero, which as a constant stops the build.
    pub(crate) const fn declared(minutes: u64) -> Self {
        match NonZeroU64::new(minutes) {
            Some(minutes) => Self(minutes),
            None => panic!("a number of minutes is above zero"),
        }
    }

    /// The number.
    pub(crate) const fn get(self) -> u64 {
        self.0.get()
    }

    /// The moment this long after `start`, if it is one that can be recorded.
    pub(crate) fn after(self, start: DateTime<Utc>) -> Option<DateTime<Utc>> {
        i64::try_from(self.get())
            .ok()
            .and_then(TimeDelta::try_minutes)
            .and_then(|delta| start.checked_add_signed(delta))
    }
}

impl FromStr for Minutes {
    type Err = InvalidMinutes;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        raw.parse()
            .map(Self)
            .map_err(|_| InvalidMinutes(raw.to_owned()))
    }
}

impl fmt::Display for Minutes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_number_above_zero_is_a_number_of_minutes() {
        for bad in ["0", "-1", "1.5", "", "soon"] {
            assert!(bad.parse::<Minutes>().is_err(), "{bad:?}");
        }
        assert_eq!("7".parse::<Minutes>().expect("minutes").get(), 7);
        let endless = Minutes::declared(u64::MAX);
        assert_eq!(endless.after(DateTime::UNIX_EPOCH), None);
    }
}
