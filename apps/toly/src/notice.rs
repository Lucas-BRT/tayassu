//! What the user is told whether or not the log is on.

use std::fmt;
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

/// Set for as long as the interface is open, also while it lends the terminal.
static OPEN: AtomicBool = AtomicBool::new(false);

/// Where log lines go. They are dropped while the interface is open: written to the
/// terminal they would be drawn over it, or over the agent it lent the terminal to when a
/// probe in the background fails. What a probe finds is shown by the interface itself.
pub(crate) fn log_writer() -> Box<dyn Write> {
    if OPEN.load(Ordering::SeqCst) {
        Box::new(io::sink())
    } else {
        Box::new(io::stderr())
    }
}

/// Keeps the log off the terminal while it lives.
pub(crate) struct LogMute;

impl LogMute {
    pub(crate) fn start() -> Self {
        OPEN.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for LogMute {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::SeqCst);
    }
}

/// Tells the user something on standard error. Like the log, it stays off the terminal
/// while the dashboard is open.
pub(crate) fn tell(message: impl fmt::Display) {
    let _ = writeln!(log_writer(), "toly: {message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_is_kept_off_the_terminal_only_while_the_interface_is_open() {
        let muted = LogMute::start();
        assert!(OPEN.load(Ordering::SeqCst));
        drop(muted);
        assert!(!OPEN.load(Ordering::SeqCst));
    }
}
