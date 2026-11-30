//! What the user is told whether or not the log is on.

use crate::tui;
use std::fmt;
use std::io::Write;

/// Tells the user something on standard error. Like the log, it stays off the terminal
/// while the dashboard is open.
pub(crate) fn tell(message: impl fmt::Display) {
    let _ = writeln!(tui::log_writer(), "toly: {message}");
}
