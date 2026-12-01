//! What `claude auth status` says.

use crate::{ProbeCommand, ProbeOutput, QuotaSource, UsageError};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use toly_core::{AccountConfig, ModelBucket, ProviderKind, QuotaWindow};

/// Reads the sign-in state of a Claude Code account.
#[derive(Debug, Default, Clone, Copy)]
pub struct ClaudeUsage;

/// Subset of JSON fields returned by `claude auth status`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeAuthStatus {
    logged_in: bool,
    #[serde(default)]
    login_expires_at: Option<DateTime<Utc>>,
    #[serde(default)]
    plan_tier: Option<String>,
}

impl QuotaSource for ClaudeUsage {
    fn reads_usage_screen(&self) -> bool {
        true
    }

    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec!["auth".to_owned(), "status".to_owned()],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        now: DateTime<Utc>,
    ) -> Result<ProbeOutput, UsageError> {
        let status = raw_output
            .match_indices('{')
            .find_map(|(offset, _)| {
                serde_json::Deserializer::from_str(&raw_output[offset..])
                    .into_iter::<ClaudeAuthStatus>()
                    .next()
                    .and_then(Result::ok)
            })
            .ok_or_else(|| UsageError::ParseUsage {
                provider: ProviderKind::Claude,
                reason: "no auth status JSON found in `claude auth status` output".to_owned(),
            })?;

        if !status.logged_in || status.login_expires_at.is_some_and(|exp| exp <= now) {
            return Err(UsageError::AuthenticationRequired {
                provider: ProviderKind::Claude,
                account_id: account.id.clone(),
            });
        }

        let window_name = status
            .plan_tier
            .as_deref()
            .filter(|tier| !tier.trim().is_empty())
            .map_or_else(
                || "auth".to_owned(),
                |tier| format!("auth:{}", tier.trim().to_ascii_lowercase()),
            );

        Ok(ProbeOutput {
            windows: vec![QuotaWindow {
                window_name,
                bucket: ModelBucket::default_bucket(),
                remaining: None,
                resets_at: status.login_expires_at,
            }],
            ..ProbeOutput::default()
        })
    }
}
