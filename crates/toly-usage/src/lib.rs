//! Reads how much of each account's plan is left, in the way each provider allows.

mod agy;
mod claude;
mod codex;
mod collect;
mod copilot;
mod error;
mod opencode;
mod rpc;
mod snapshot;
mod source;
#[cfg(test)]
mod tests;
mod text;
mod wait;

pub use agy::AGY_PROBE_TIMEOUT_SECS;
pub use agy::report::parse_agy_statusline;
pub use agy::statusline::AgyStatusLine;
pub use claude::statusline::parse_claude_statusline;
pub use codex::statusline::{CodexStatusLine, parse_codex_statusline};
pub use collect::read_account;
pub use error::UsageError;
pub use opencode::statusline::OpencodeStatusLine;
pub use snapshot::parse_quota_snapshot;
pub use source::{
    ProbeCommand, ProbeOutput, QuotaServer, QuotaSource, StructuredReading, quota_source,
};
