//! What a provider reports about usage beyond the percentage windows that limit it.

use serde::{Deserialize, Serialize};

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
}

/// One thing a provider reports about the usage of an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Metric {
    pub scope: MetricScope,
    pub period: MetricPeriod,
    pub reading: MetricReading,
    pub role: MetricRole,
}
