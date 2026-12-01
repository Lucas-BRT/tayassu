//! How much of a limit is left.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Minimum remaining quota percentage.
pub const MIN_REMAINING_PERCENT: u8 = 0;

/// Maximum remaining quota percentage.
pub const MAX_REMAINING_PERCENT: u8 = 100;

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

    /// The percentage a provider reported with a fraction, rounded up so that a small
    /// remainder does not read as exhausted. `None` outside `0..=100`.
    #[must_use]
    pub fn rounded_up(percent: f64) -> Option<Self> {
        let allowed = f64::from(MIN_REMAINING_PERCENT)..=f64::from(MAX_REMAINING_PERCENT);
        if !allowed.contains(&percent) {
            return None;
        }
        (MIN_REMAINING_PERCENT..=MAX_REMAINING_PERCENT)
            .find(|whole| f64::from(*whole) >= percent)
            .map(Self)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fraction_of_a_percent_is_rounded_up_within_the_range() {
        for (reported, whole) in [
            (0.0, Some(0)),
            (0.01, Some(1)),
            (42.0, Some(42)),
            (42.5, Some(43)),
            (99.1, Some(100)),
            (100.0, Some(100)),
            (-0.5, None),
            (100.5, None),
            (f64::NAN, None),
            (f64::INFINITY, None),
        ] {
            let rounded = RemainingPercent::rounded_up(reported).map(RemainingPercent::value);
            assert_eq!(rounded, whole, "{reported}");
        }
    }
}
