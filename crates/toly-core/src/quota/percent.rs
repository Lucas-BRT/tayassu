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
