//! What every provider has, and the optional capabilities where one departs from running
//! its CLI inside an isolated profile.
//!
//! A capability is exposed as an `Option`, so a provider never fakes one, and no provider
//! refers to another. These traits describe behaviour; the application runs the processes.

use crate::ProviderError;
use crate::isolation::ProfileEnvironment;
use crate::process::Caller;
use crate::translation::ArgDialect;
use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};
use toly_core::{ModelBucket, ProviderKind, SessionId, StageResult};

/// The part of a provider that all of them have.
pub trait Provider: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// How signing in departs from running the login command in the profile.
    fn auth_flow(&self) -> Option<&dyn AuthFlow> {
        None
    }

    /// How the CLI words its arguments, to carry a run over from or to another CLI.
    fn arg_dialect(&self) -> &'static dyn ArgDialect;

    /// What a launch needs beyond running the executable in the profile.
    fn launch_rules(&self) -> Option<&dyn LaunchRules> {
        None
    }

    /// How resumable sessions are listed for this provider.
    fn session_catalog(&self) -> Option<&dyn SessionCatalog> {
        None
    }

    /// Optional external compaction trigger for adaptive session management.
    fn compaction_control(&self) -> Option<&dyn CompactionControl> {
        None
    }

    /// Optional non-interactive stage runner for `toly task`.
    fn headless_adapter(&self) -> Option<&dyn HeadlessAdapter> {
        None
    }
}

/// Sandbox profile requested for a headless task stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessPermissionProfile {
    ReadOnly,
    WorkspaceWrite,
}

/// Inputs required to build a single non-interactive stage invocation.
#[derive(Debug, Clone)]
pub struct HeadlessStageSpec {
    pub prompt: String,
    pub worktree: PathBuf,
    pub schema_json: String,
    pub schema_path: PathBuf,
    pub permission_profile: HeadlessPermissionProfile,
    pub network: bool,
    pub max_cost_usd: Option<f64>,
}

/// CLI arguments produced by a [`HeadlessAdapter`] for one stage attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadlessCommand {
    pub args: Vec<String>,
}

/// Optional capability for providers that support structured non-interactive `toly task` stages.
pub trait HeadlessAdapter: Send + Sync {
    /// Builds CLI arguments enforcing `stage` permissions and structured JSON output.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::UnsupportedTaskOption`] when a requested constraint cannot be enforced.
    fn headless_command(&self, stage: &HeadlessStageSpec)
    -> Result<HeadlessCommand, ProviderError>;

    /// Extracts and validates [`StageResult`] from captured `stdout`.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::InvalidStageReply`] if output is not valid or fails schema bounds.
    fn parse_stage_reply(&self, stdout: &str) -> Result<StageResult, ProviderError>;
}

/// Parameters for triggering compaction on an existing provider session.
pub struct CompactionRequest<'a> {
    pub executable: &'a Path,
    pub profile: &'a ProfileEnvironment,
    pub session_id: &'a SessionId,
    pub caller: &'a dyn Caller,
}

/// Outcome of requesting external compaction on a provider session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionOutcome {
    /// Compaction was accepted/triggered by the provider interface.
    Triggered,
    /// Provider or current session state does not support external compaction.
    NotSupported { reason: &'static str },
}

/// Optional capability for triggering context compaction at a safe boundary.
pub trait CompactionControl: Send + Sync {
    /// Whether this provider exposes a non-interactive compaction interface.
    fn supports_external_compaction(&self) -> bool;

    /// Whether this provider supports compaction over a live control socket during a session.
    fn supports_live_socket_compaction(&self) -> bool {
        false
    }

    /// Requests compaction for `request.session_id`.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError`] if invoking the provider's compaction interface fails.
    fn trigger_compaction(
        &self,
        request: &CompactionRequest<'_>,
    ) -> Result<CompactionOutcome, ProviderError>;

    /// Requests compaction only over an active control socket (never spawns a new CLI).
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError`] if communicating with the live control socket fails.
    fn trigger_live_compaction(
        &self,
        _request: &CompactionRequest<'_>,
    ) -> Result<CompactionOutcome, ProviderError> {
        Ok(CompactionOutcome::NotSupported {
            reason: "provider has no live control socket compaction",
        })
    }
}

/// Parameters for listing resumable sessions of one account profile.
pub struct SessionQuery<'a> {
    pub executable: &'a Path,
    pub profile: &'a ProfileEnvironment,
    pub directory: Option<&'a Path>,
    pub limit: usize,
    pub caller: &'a dyn Caller,
}

/// Live activity state of a discovered provider session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SessionState {
    /// Confirmed open or locked by a live process or lock file.
    Active,
    /// Heuristic match: a live interactive process exists in this profile and
    /// this session was recently active without a recorded end event.
    LikelyActive,
    /// Saved on disk with no active process detected.
    #[default]
    Saved,
}

impl SessionState {
    /// Canonical lowercase label (`active`, `recent`, `open`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::LikelyActive => "recent",
            Self::Saved => "open",
        }
    }
}

/// One resumable session discovered in an account profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSession {
    pub id: SessionId,
    pub title: Option<String>,
    pub directory: Option<PathBuf>,
    pub updated_at: DateTime<Utc>,
    /// Whether this session is confirmed active, heuristically recent, or saved.
    pub state: SessionState,
}

/// Optional capability for listing a provider's saved/open sessions.
pub trait SessionCatalog: Send + Sync {
    /// Lists up to `query.limit` sessions, newest first.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError`] on I/O, command, or parse failure.
    fn list_sessions(
        &self,
        query: &SessionQuery<'_>,
    ) -> Result<Vec<ProviderSession>, ProviderError>;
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

/// A run that ended in a detected limit, to ask the CLI about.
pub struct FailedRun<'a> {
    pub executable: &'a Path,
    pub profile: &'a ProfileEnvironment,
    /// Where the CLI ran.
    pub directory: &'a Path,
    /// Taken right before the CLI started.
    pub started_at: DateTime<Utc>,
    pub caller: &'a dyn Caller,
}

/// Departures from the plain launch.
pub trait LaunchRules {
    /// The model the failed `run` used, for a CLI that records it and whose arguments
    /// need not name it.
    fn failed_model(&self, _run: &FailedRun<'_>) -> Option<ModelBucket> {
        None
    }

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

    /// Whether a native threshold can be passed without overriding user configuration.
    fn allows_autocompact_override(&self, _profile: &ProfileEnvironment, _cwd: &Path) -> bool {
        false
    }

    /// Returns an explicit model from native profile configuration when the CLI names none.
    fn autocompact_profile_model(&self, _profile: &ProfileEnvironment) -> Option<String> {
        None
    }

    /// Whether a resumed launch can apply new native settings without replacing a live session.
    fn allows_autocompact_resume(&self, _profile: &ProfileEnvironment, _args: &[String]) -> bool {
        true
    }

    /// Optional CLI flags setting a native auto-compaction context window when adaptive BRT is active.
    fn autocompact_window_args(
        &self,
        _existing_args: &[String],
        _target_tokens: u64,
    ) -> Vec<String> {
        Vec::new()
    }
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
            let launch = kind != ProviderKind::Copilot;
            assert_eq!(adapter.launch_rules().is_some(), launch, "{kind}");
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
