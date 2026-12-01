//! What a provider reports about usage beyond the percentage windows that limit it.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

/// An amount of money in the smallest unit of its currency.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    /// The amount in minor units, such as cents.
    pub minor: u64,
    /// Currency code, such as `USD`.
    pub currency: String,
    /// Decimal places of the minor unit.
    pub exponent: u8,
}

impl fmt::Display for Money {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(unit) = 10_u64.checked_pow(self.exponent.into()) else {
            return write!(formatter, "{} {} minor units", self.currency, self.minor);
        };
        write!(formatter, "{} {}", self.currency, self.minor / unit)?;
        if self.exponent > 0 {
            let width = usize::from(self.exponent);
            write!(formatter, ".{:0width$}", self.minor % unit)?;
        }
        Ok(())
    }
}

/// What a metric is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricScope {
    Account,
}

/// The span a metric counts over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricPeriod {
    Month,
}

/// What was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricReading {
    /// Money spent, with the most that may be spent when the provider states one.
    Spend { used: Money, limit: Option<Money> },
    /// Prepaid credits. The balance is in the provider's own unit, which it does not
    /// state.
    Credits {
        balance: Option<String>,
        unlimited: bool,
    },
    /// What was used of a cap, both in the provider's own unit.
    Allowance {
        used: String,
        limit: String,
        resets_at: Option<DateTime<Utc>>,
    },
}

/// How a metric bears on routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricRole {
    /// Pays for use beyond the included limits, at a cost to the user.
    Reserve {
        /// Whether it could pay right now.
        usable: bool,
    },
    /// Bounds what may be spent.
    Cap {
        /// Whether it is used up.
        reached: bool,
    },
}

/// One thing a provider reports about the usage of an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metric {
    pub scope: MetricScope,
    /// Absent when the reading is a current state or the span is not stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<MetricPeriod>,
    pub reading: MetricReading,
    pub role: MetricRole,
}

/// An account whose included limit is used up and that could go on at the user's cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidUsageOffer {
    /// What the reserve read at the last probe.
    pub reading: MetricReading,
    /// When the included limit comes back, if known.
    pub resets_at: Option<DateTime<Utc>>,
}
