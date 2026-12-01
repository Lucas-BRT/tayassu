//! The quota of an account, its cooldowns and what is recorded about it.

mod budget;
mod cooldown;
mod countdown;
mod failure;
mod health;
mod percent;
mod sessions;
mod status;
mod window;

pub use budget::KeyBudget;
pub use cooldown::{
    AGY_PROBE_COOLDOWN_REASON_PREFIX, CooldownEntry, DEFAULT_FALLBACK_COOLDOWN_SECS,
    PASSIVE_COOLDOWN_REASON_PREFIX,
};
pub use countdown::format_countdown;
pub use failure::{ProbeFailure, ProbeFailureKind};
pub use health::AccountHealth;
pub use percent::{MAX_REMAINING_PERCENT, MIN_REMAINING_PERCENT, RemainingPercent};
pub use sessions::Sessions;
pub use status::{AccountStatus, StatusLookup};
pub use window::{FRESH_WINDOW_MINUTES, QuotaWindow, RESET_LABEL, WindowPeriod, WindowState};
