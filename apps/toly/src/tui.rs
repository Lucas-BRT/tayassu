//! The `toly dash` terminal interface.

mod home;
mod probe;
mod quota;
mod run;
#[cfg(test)]
mod snapshots;
mod state;
mod terminal;
#[cfg(test)]
mod tests;
mod theme;
mod view;

pub(crate) use home::Departure;
pub(crate) use run::{Surroundings, UiOptions, run};

/// Poll interval in milliseconds for live cooldown countdown ticks in the TUI.
pub(super) const EVENT_POLL_MS: u64 = 500;

/// Compact header height in terminal rows.
pub(super) const HEADER_HEIGHT: u16 = 3;

/// Width of the quota bar, in terminal cells.
pub(super) const QUOTA_BAR_WIDTH: usize = 10;
/// Maximum number of expanded entries, keeping other accounts visible.
pub(super) const QUOTA_PAGE_SIZE: usize = 5;
/// Maximum number of bucket summary lines shown on unselected rows.
pub(super) const MAX_SUMMARY_BUCKET_LINES: usize = 2;
/// Quota below this percentage is displayed in red.
pub(super) const QUOTA_CRITICAL_PERCENT: u8 = 10;
/// Quota below this percentage is displayed in orange.
pub(super) const QUOTA_LOW_PERCENT: u8 = 25;

/// Footer help bar height in terminal rows.
pub(super) const FOOTER_HEIGHT: u16 = 1;

/// Column widths in the main accounts table.
pub(super) const COL_ACCOUNT_WIDTH: u16 = 14;
pub(super) const COL_PROVIDER_WIDTH: u16 = 8;
pub(super) const COL_PRIORITY_WIDTH: u16 = 3;
pub(super) const COL_SESSIONS_WIDTH: u16 = 4;
pub(super) const COL_STATE_WIDTH: u16 = 14;
/// Minimum quota column width, used on narrow terminals.
pub(super) const COL_QUOTA_MIN_WIDTH: u16 = 12;
/// Minimum label column width; zero lets it collapse before the quota column clips.
pub(super) const COL_LABEL_MIN_WIDTH: u16 = 0;
/// Horizontal padding added to the widest quota cell.
pub(super) const COL_CELL_PADDING: u16 = 2;
/// Space ratatui inserts between table columns.
pub(super) const COLUMN_SPACING: u16 = 1;
/// Table borders (2) plus the selection symbol (2).
pub(super) const TABLE_CHROME_WIDTH: u16 = 4;
/// Header text for the quota column.
pub(super) const COL_QUOTA_HEADER: &str = "QUOTA";
