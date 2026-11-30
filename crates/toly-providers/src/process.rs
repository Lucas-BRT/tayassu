//! Commands of a CLI run on the program's behalf.

/// What running a command needs from the program around it.
pub trait Caller: Sync {
    /// Whether the user asked to stop, so that a command being waited for is ended.
    fn cancelled(&self) -> bool;

    /// Tells the user something that must not go unnoticed.
    fn notice(&self, message: &str);
}
