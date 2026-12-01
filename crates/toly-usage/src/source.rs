//! What reading an account is made of, and who reads each provider.

use crate::UsageError;
use crate::agy::AgyUsage;
use crate::claude::status::ClaudeUsage;
use crate::codex::CodexUsage;
use crate::copilot::CopilotUsage;
use crate::opencode::OpencodeUsage;
use chrono::{DateTime, Utc};
use toly_core::{AccountConfig, CooldownEntry, ModelBucket, ProviderKind, QuotaWindow};
use toly_providers::ProfileEnvironment;

/// Command arguments used to probe usage or auth status non-interactively for a provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeCommand {
    /// Arguments passed to the account executable.
    pub args: Vec<String>,
}

/// Structured result produced by probing a provider's usage or auth state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProbeOutput {
    /// Quota or auth windows reported by the provider.
    pub windows: Vec<QuotaWindow>,
    /// Cooldown entries derived from the probe output.
    pub cooldowns: Vec<CooldownEntry>,
    /// Discovered model IDs and their shared quota buckets.
    pub model_buckets: std::collections::BTreeMap<ModelBucket, ModelBucket>,
    /// Current `OpenRouter` key budget if provided.
    pub key_budget: Option<toly_core::KeyBudget>,
    /// What else the provider reported about usage.
    pub metrics: Vec<toly_core::Metric>,
}

/// The protocol of a quota server a CLI can run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaServer {
    CodexAppServer,
    CopilotServer,
}

/// A structured reading tried before the status command, which remains the fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuredReading {
    /// The connections and model catalog the CLI lists, with the quotas behind them.
    ModelCatalog,
    QuotaServer(QuotaServer),
}

/// How the quota and sign-in state of an account are read. A reading is tried in this
/// order: the structured one, the local one, then the status command.
pub trait QuotaSource {
    /// The structured reading of this CLI.
    fn structured_reading(&self) -> Option<StructuredReading> {
        None
    }

    /// Reads the profile without running the CLI, for a CLI with no status command.
    fn probe_local(
        &self,
        _account: &AccountConfig,
        _env: &ProfileEnvironment,
        _now: DateTime<Utc>,
    ) -> Option<Result<ProbeOutput, UsageError>> {
        None
    }

    /// The command that reports usage or the sign-in state.
    fn probe_command(&self) -> Option<ProbeCommand> {
        None
    }

    /// Parses the output of [`Self::probe_command`].
    ///
    /// # Errors
    ///
    /// Returns an error when the output says that a login is needed or cannot be read.
    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        now: DateTime<Utc>,
    ) -> Result<ProbeOutput, UsageError>;

    /// Whether a status command that fails is still believed when its output says that a
    /// login is needed.
    fn failed_status_may_ask_for_login(&self) -> bool {
        true
    }

    /// Whether plan windows are read from the CLI's usage screen once the status command
    /// has confirmed the login.
    fn reads_usage_screen(&self) -> bool {
        false
    }

    /// Whether two probes of one account must not run at the same time.
    fn probes_one_at_a_time(&self) -> bool {
        false
    }
}

/// How accounts of `kind` are read, if there is a way.
#[must_use]
pub fn quota_source(kind: ProviderKind) -> Option<&'static dyn QuotaSource> {
    match kind {
        ProviderKind::Agy => Some(&AgyUsage),
        ProviderKind::Claude => Some(&ClaudeUsage),
        ProviderKind::Codex => Some(&CodexUsage),
        ProviderKind::Copilot => Some(&CopilotUsage),
        ProviderKind::Opencode => Some(&OpencodeUsage),
        ProviderKind::Custom => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_but_the_custom_one_has_a_quota_source() {
        for kind in ProviderKind::ALL {
            let source = quota_source(kind);
            assert_eq!(source.is_some(), kind != ProviderKind::Custom, "{kind}");
            let Some(source) = source else {
                continue;
            };
            let structured = match kind {
                ProviderKind::Codex => {
                    Some(StructuredReading::QuotaServer(QuotaServer::CodexAppServer))
                }
                ProviderKind::Copilot => {
                    Some(StructuredReading::QuotaServer(QuotaServer::CopilotServer))
                }
                ProviderKind::Opencode => Some(StructuredReading::ModelCatalog),
                _ => None,
            };
            assert_eq!(source.structured_reading(), structured, "{kind}");
            assert_eq!(
                source.failed_status_may_ask_for_login(),
                kind != ProviderKind::Opencode,
                "{kind}"
            );
            assert_eq!(
                source.reads_usage_screen(),
                kind == ProviderKind::Claude,
                "{kind}"
            );
            assert_eq!(
                source.probes_one_at_a_time(),
                kind == ProviderKind::Copilot,
                "{kind}"
            );
        }
    }
}
