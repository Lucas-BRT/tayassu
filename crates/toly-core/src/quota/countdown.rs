//! Time left, in words.

use chrono::TimeDelta;

/// Seconds per minute used for human-readable countdown formatting.
const SECS_PER_MINUTE: i64 = 60;

/// Minutes per hour used for human-readable countdown formatting.
const MINUTES_PER_HOUR: i64 = 60;

/// Formats a positive duration into a compact `XhYYm` or `Ym` countdown.
#[must_use]
pub fn format_countdown(delta: TimeDelta) -> String {
    let total_minutes = (delta.num_seconds() + SECS_PER_MINUTE - 1) / SECS_PER_MINUTE;
    let hours = total_minutes / MINUTES_PER_HOUR;
    let minutes = total_minutes % MINUTES_PER_HOUR;
    if hours > 0 {
        format!("{hours}h{minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}
