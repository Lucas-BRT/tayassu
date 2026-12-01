//! The state of an account in a word.

use crate::quota::countdown::format_countdown;
use chrono::TimeDelta;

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
