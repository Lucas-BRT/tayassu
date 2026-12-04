//! Reads how much of each account's plan is left, in the way each provider allows.

mod agy;
mod claude;
mod codex;
mod collect;
mod copilot;
mod error;
mod opencode;
mod opencode_telemetry;
pub mod overhead;
mod rpc;
mod snapshot;
mod source;
pub mod telemetry;
#[cfg(test)]
mod tests;
mod text;
mod wait;

pub use agy::report::parse_agy_statusline;
pub use agy::statusline::AgyStatusLine;
pub use claude::statusline::parse_claude_statusline;
pub use codex::statusline::{CodexStatusLine, parse_codex_statusline};
pub use collect::read_account;
pub use error::UsageError;
pub use opencode::statusline::OpencodeStatusLine;
pub use overhead::scan_static_overhead;
pub use snapshot::parse_quota_snapshot;
pub use source::{
    ProbeCommand, ProbeOutput, QuotaServer, QuotaSource, StructuredReading, quota_source,
};
pub use telemetry::{
    DEFAULT_MAX_TELEMETRY_SESSIONS, collect_account_telemetry, parse_agy_transcript_bytes,
    parse_claude_transcript_bytes, parse_codex_rollout_bytes, parse_copilot_events_bytes,
    parse_opencode_export_bytes, summarize_by_provider,
};
