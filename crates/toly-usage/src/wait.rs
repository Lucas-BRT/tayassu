//! Waiting for what a CLI answers while the user may ask to stop.

use crate::UsageError;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};
use toly_providers::process::Caller;

/// How often a wait looks whether the user asked to stop.
const CANCEL_POLL: Duration = Duration::from_millis(25);

/// The next value of `receiver` within `wait`, or how that wait ended without one.
///
/// # Errors
///
/// Fails as interrupted, naming `label`, once `caller` is cancelled.
pub(crate) fn receive<T>(
    receiver: &Receiver<T>,
    wait: Duration,
    label: &str,
    caller: &dyn Caller,
) -> Result<Result<T, RecvTimeoutError>, UsageError> {
    let start = Instant::now();
    loop {
        if caller.cancelled() {
            return Err(UsageError::interrupted(label));
        }
        let left = wait.saturating_sub(start.elapsed());
        match receiver.recv_timeout(left.min(CANCEL_POLL)) {
            Err(RecvTimeoutError::Timeout) if left > CANCEL_POLL => {}
            ended => return Ok(ended),
        }
    }
}
