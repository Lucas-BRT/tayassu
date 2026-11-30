//! What every provider has, and the optional capabilities where one departs from running
//! its CLI inside an isolated profile.
//!
//! A capability is exposed as an `Option`, so a provider never fakes one, and no provider
//! refers to another. These traits describe behaviour; the application runs the processes.

use crate::adapter::{ProbeCommand, ProbeOutput};
use crate::error::ProviderError;
use crate::isolation::ProfileEnvironment;
use crate::translation::ArgDialect;
use chrono::{DateTime, Utc};
use toly_core::{AccountConfig, ModelBucket, ProviderKind};

/// The part of a provider that all of them have.
pub trait Provider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// How signing in departs from running the login command in the profile.
    fn auth_flow(&self) -> Option<&dyn AuthFlow> {
        None
    }

    /// How the quota and sign-in state of an account are read.
    fn quota_source(&self) -> Option<&dyn QuotaSource> {
        None
    }

    /// How the CLI words its arguments, to carry a run over from or to another CLI.
    fn arg_dialect(&self) -> Option<&'static dyn ArgDialect> {
        None
    }

    /// What a launch needs beyond running the executable in the profile.
    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        None
    }
}

/// A token a tool of the real host can hand to the provider's CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostToken {
    /// Variable in which the CLI receives the token.
    pub variable: &'static str,
    /// Variables of which any non-empty one makes the token unnecessary.
    pub unless_set: &'static [&'static str],
    /// Host program that prints the token.
    pub program: &'static str,
    pub args: &'static [&'static str],
}

/// Commands that move credentials from the host CLI to the one in a profile, as the first
/// prints them and the second reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialTransfer {
    pub export_args: &'static [&'static str],
    pub import_args: &'static [&'static str],
}

/// Departures from the plain interactive login.
pub trait AuthFlow {
    /// Whether the login command stays open after signing in, so that the user leaves it
    /// with `Ctrl-C`: an interrupted login then counts if a probe confirms it.
    fn login_is_left_by_interrupting(&self) -> bool {
        false
    }

    /// The token given to the CLI when it signs in or runs.
    fn host_token(&self) -> Option<HostToken> {
        None
    }

    /// How `import` brings over credentials that copying files does not.
    fn credential_transfer(&self) -> Option<CredentialTransfer> {
        None
    }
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
    ) -> Option<Result<ProbeOutput, ProviderError>> {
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
    ) -> Result<ProbeOutput, ProviderError>;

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

/// Departures from the plain launch.
pub trait LaunchRules {
    /// The model that makes the CLI draw on `bucket`, when the bucket calls for one.
    fn model_for_bucket(&self, _bucket: &ModelBucket) -> Option<String> {
        None
    }

    /// Index among the user's arguments at which the model option goes.
    fn model_option_index(&self, _args: &[String]) -> usize {
        0
    }

    /// The product name, if the CLI may run with the host's own configuration while no
    /// account of this provider exists.
    fn host_configuration_name(&self) -> Option<&'static str> {
        None
    }

    /// Puts the profile in order right before the CLI starts with `args`.
    fn before_launch(&self, _profile: &ProfileEnvironment, _args: &[String]) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::AdapterRegistry;

    #[test]
    fn only_the_providers_with_a_departure_expose_a_capability() {
        for kind in ProviderKind::ALL {
            let adapter = AdapterRegistry.adapter_for(kind);
            assert_eq!(adapter.kind(), kind);
            let auth = matches!(kind, ProviderKind::Agy | ProviderKind::Opencode);
            assert_eq!(adapter.auth_flow().is_some(), auth, "{kind}");
            let launch = !matches!(kind, ProviderKind::Copilot | ProviderKind::Custom);
            assert_eq!(adapter.launch_rules().is_some(), launch, "{kind}");
        }
    }

    #[test]
    fn every_provider_but_the_custom_one_has_a_quota_source() {
        for kind in ProviderKind::ALL {
            let adapter = AdapterRegistry.adapter_for(kind);
            let source = adapter.quota_source();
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

    #[test]
    fn each_provider_picks_the_model_of_a_quota_bucket_its_own_way() {
        let model = |kind: ProviderKind, bucket: &str| {
            let bucket: ModelBucket = bucket.parse().expect("bucket");
            AdapterRegistry
                .adapter_for(kind)
                .launch_rules()
                .and_then(|rules| rules.model_for_bucket(&bucket))
        };
        for alias in ["opus", "sonnet", "haiku"] {
            assert_eq!(model(ProviderKind::Claude, alias).as_deref(), Some(alias));
        }
        assert_eq!(model(ProviderKind::Claude, "default"), None);
        assert_eq!(model(ProviderKind::Agy, "default"), None);
        assert_eq!(model(ProviderKind::Codex, "opus"), None);
        assert_eq!(
            model(ProviderKind::Opencode, "google/gemini-test").as_deref(),
            Some("google/gemini-test")
        );

        let opencode = AdapterRegistry.adapter_for(ProviderKind::Opencode);
        let rules = opencode.launch_rules().expect("launch rules");
        for (args, index) in [(vec!["run", "task"], 1), (vec!["--print"], 0), (vec![], 0)] {
            let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
            assert_eq!(rules.model_option_index(&args), index, "{args:?}");
        }
    }
}
