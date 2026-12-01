//! How the quota of a Codex account is read.

pub mod statusline;

use crate::text::AUTH_REQUIRED_MARKER;
use crate::{ProbeCommand, ProbeOutput, QuotaServer, QuotaSource, StructuredReading, UsageError};
use chrono::{DateTime, Utc};
use toly_core::{AccountConfig, ModelBucket, ProviderKind, QuotaWindow};

/// Reads the quota of a Codex account.
#[derive(Debug, Default, Clone, Copy)]
pub struct CodexUsage;

impl QuotaSource for CodexUsage {
    fn structured_reading(&self) -> Option<StructuredReading> {
        Some(StructuredReading::QuotaServer(QuotaServer::CodexAppServer))
    }

    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec!["login".to_owned(), "status".to_owned()],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        _now: DateTime<Utc>,
    ) -> Result<ProbeOutput, UsageError> {
        let lowered = raw_output.to_ascii_lowercase();
        if lowered.contains("not logged in") || lowered.contains(AUTH_REQUIRED_MARKER) {
            return Err(UsageError::AuthenticationRequired {
                provider: ProviderKind::Codex,
                account_id: account.id.clone(),
            });
        }

        if lowered
            .lines()
            .map(str::trim)
            .any(|line| line == "logged in" || line.starts_with("logged in "))
        {
            return Ok(ProbeOutput {
                windows: vec![QuotaWindow {
                    window_name: "auth".to_owned(),
                    bucket: ModelBucket::default_bucket(),
                    remaining: None,
                    resets_at: None,
                }],
                ..ProbeOutput::default()
            });
        }

        Err(UsageError::ParseUsage {
            provider: ProviderKind::Codex,
            reason: "unrecognized `codex login status` output".to_owned(),
        })
    }
}
