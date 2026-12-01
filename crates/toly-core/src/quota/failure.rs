//! Why a reading failed.

use serde::{Deserialize, Serialize};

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
