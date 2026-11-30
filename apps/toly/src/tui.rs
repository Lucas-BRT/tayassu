//! The `toly dash` terminal interface.

mod accounts;
mod doctor;
mod home;
mod launch;
mod maintenance;
mod options;
mod probe;
mod quota;
mod refresh;
mod routing;
mod run;
mod settings;
#[cfg(test)]
mod snapshots;
mod terminal;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod welcome;

pub(crate) use accounts::{AddPreview, FolderSize};
pub(crate) use maintenance::{ReleaseCheck, UninstallPlan, UpdateOutcome};
pub(crate) use probe::ProbeJob;
pub(crate) use routing::{ChainSummary, Preference, RoutingChange, RoutingView, is_chain_name};
pub(crate) use run::{Host, ReleaseCheckJob, Surroundings, UiOptions, run};
pub(crate) use settings::{PreferenceChange, Preferences};
pub(crate) use terminal::log_writer;

/// Poll interval in milliseconds for live cooldown countdown ticks in the TUI.
pub(super) const EVENT_POLL_MS: u64 = 500;

/// Width of the quota bar, in terminal cells.
pub(super) const QUOTA_BAR_WIDTH: usize = 20;
/// Quota below this percentage is displayed in red.
pub(super) const QUOTA_CRITICAL_PERCENT: u8 = 10;
/// Quota below this percentage is displayed in orange.
pub(super) const QUOTA_LOW_PERCENT: u8 = 25;
