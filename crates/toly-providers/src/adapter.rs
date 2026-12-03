//! The contract of a provider adapter and the registry of the adapters.

mod agy;
mod claude;
mod codex;
mod copilot;
mod opencode;
mod rate_limit;
mod spec;

pub use agy::AgyAdapter;
pub use claude::{CLAUDE_CONFIG_DIR_ENV, ClaudeAdapter};
pub use codex::{CODEX_HOME_ENV, CodexAdapter};
pub use copilot::{COPILOT_HOME_ENV, CopilotAdapter};
pub use opencode::OpencodeAdapter;
pub use spec::{AllowlistSpec, HostMigrationSpec, ProviderSpec};

use crate::adapter::rate_limit::{
    RATE_LIMIT_MARKERS, is_marker_adjacent_to_error_keyword, mentions_status_429,
    parse_retry_after_secs,
};
use crate::error::ProviderError;
use crate::isolation::{DEFAULT_SHARED_HOME_LINKS, IsolationStrategy, ProfileEnvironment};
use crate::process::run_bounded_output;
use crate::provider::{CompactionOutcome, CompactionRequest, Provider};
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::time::Duration;
use toly_core::{
    AccountConfig, CooldownEntry, DEFAULT_FALLBACK_COOLDOWN_SECS, ModelBucket, ProviderKind,
    RelativeLink, Sharing,
};

/// Env var pointing to the desktop GNOME keyring control socket.
pub(super) const ENV_GNOME_KEYRING_CONTROL: &str = "GNOME_KEYRING_CONTROL";

/// Env var pointing to the desktop D-Bus session bus used by Secret Service keyrings.
pub(super) const ENV_DBUS_SESSION_BUS_ADDRESS: &str = "DBUS_SESSION_BUS_ADDRESS";

/// Invalid D-Bus address used when `isolate_keyring` cuts Secret Service access.
pub(super) const ISOLATED_DBUS_ADDRESS: &str = "disabled:";

/// Contract implemented by each AI CLI provider adapter.
pub trait ProviderAdapter: Provider {
    /// Static metadata specification for this provider.
    fn spec(&self) -> &'static ProviderSpec;

    /// Isolation strategy used for accounts of this provider.
    fn isolation(&self, account: &AccountConfig) -> IsolationStrategy {
        if let Some(var_name) = self.spec().native_env_var {
            IsolationStrategy::NativeEnvVar { var_name }
        } else {
            let provider_links = match account.sharing {
                Sharing::Legacy => self.spec().extra_home_links,
                Sharing::Allowlist => self.spec().allowlist.home_links,
            };
            IsolationStrategy::FakeHome {
                shared_links: resolved_shared_links(account, provider_links),
            }
        }
    }

    /// Arguments passed to the CLI executable for interactive account login.
    fn login_args(&self) -> Vec<String> {
        self.spec()
            .login_args
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect()
    }

    /// Arguments passed to the CLI executable to self-update in the real host `$HOME`.
    fn update_args(&self) -> Option<Vec<String>> {
        self.spec()
            .update_args
            .map(|args| args.iter().map(|arg| (*arg).to_owned()).collect())
    }

    /// Ambient host environment variables removed before launching this provider's CLI.
    fn stripped_env_vars(&self) -> &'static [&'static str] {
        self.spec().stripped_env_vars
    }

    /// Account-aware ambient host environment variables removed before launching `account`.
    fn stripped_env_vars_for(&self, _account: &AccountConfig) -> Vec<&'static str> {
        self.stripped_env_vars().to_vec()
    }

    /// Extra environment variables injected into isolated profiles for this provider.
    fn extra_env_vars(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    /// Relative auth files or directories under [`ProfileEnvironment::state_root`] cleared when
    /// creating a fresh profile with `toly add`.
    fn auth_paths(&self) -> &'static [&'static str] {
        self.spec().auth_paths
    }

    /// Whether [`Self::clear_auth`] would delete anything of `profile`. A link or an
    /// empty directory in place of a login holds nothing of its own.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if an auth path cannot be inspected.
    fn holds_login(&self, profile: &ProfileEnvironment) -> Result<bool, ProviderError> {
        let state_root = profile.state_root();
        for relative in self.auth_paths() {
            let path = state_root.join(relative);
            let held = match path.symlink_metadata() {
                Ok(meta) if meta.is_dir() => {
                    fs::read_dir(&path).map(|mut entries| entries.next().is_some())
                }
                Ok(meta) => Ok(meta.is_file()),
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
                Err(err) => Err(err),
            };
            if held.map_err(|source| ProviderError::Io { path, source })? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Removes any pre-existing auth artifacts for this provider from `profile` so a newly added
    /// account always starts logged out.
    ///
    /// # Errors
    ///
    /// Returns [`ProviderError::Io`] if an existing auth file or directory cannot be removed.
    fn clear_auth(&self, profile: &ProfileEnvironment) -> Result<(), ProviderError> {
        let state_root = profile.state_root();
        for relative in self.auth_paths() {
            let path = state_root.join(relative);
            match path.symlink_metadata() {
                Ok(meta) if meta.file_type().is_dir() => {
                    fs::remove_dir_all(&path)
                        .map_err(|source| ProviderError::Io { path, source })?;
                }
                Ok(_) => {
                    fs::remove_file(&path).map_err(|source| ProviderError::Io { path, source })?;
                }
                Err(err) if err.kind() == ErrorKind::NotFound => {}
                Err(source) => return Err(ProviderError::Io { path, source }),
            }
        }
        Ok(())
    }

    /// Builds the concrete [`ProfileEnvironment`] for `account` under `profiles_root`.
    fn build_environment(
        &self,
        account: &AccountConfig,
        profiles_root: &Path,
    ) -> ProfileEnvironment {
        let spec = self.spec();
        let profile_dir = profiles_root
            .join(self.kind().as_str())
            .join(account.id.as_str());
        spec.apply_sharing(
            account,
            ProfileEnvironment::new(profile_dir, self.isolation(account))
                .with_env(self.extra_env_vars().iter().copied())
                .with_removed_env(self.stripped_env_vars_for(account)),
        )
    }

    /// Passively inspects CLI output for rate-limit signals and builds a cooldown entry.
    fn detect_rate_limit(
        &self,
        _account: &AccountConfig,
        bucket: &ModelBucket,
        output: &str,
        now: DateTime<Utc>,
    ) -> Option<CooldownEntry> {
        let lowered = output.to_ascii_lowercase();
        let has_status_429 = mentions_status_429(&lowered);
        let has_rate_limit_marker = RATE_LIMIT_MARKERS
            .iter()
            .any(|marker| is_marker_adjacent_to_error_keyword(&lowered, marker));

        if !has_status_429 && !has_rate_limit_marker {
            return None;
        }

        let duration_secs = lowered
            .lines()
            .find_map(parse_retry_after_secs)
            .unwrap_or(DEFAULT_FALLBACK_COOLDOWN_SECS);
        let bucket = if self.kind() == ProviderKind::Agy
            && bucket == &ModelBucket::default_bucket()
            && lowered.contains("third-party quota reached")
        {
            "claude".parse().ok()?
        } else {
            bucket.clone()
        };
        Some(CooldownEntry {
            bucket,
            resets_at: now + TimeDelta::seconds(duration_secs),
            reason: format!("detected-rate-limit:{}", self.kind()),
            ran_model: None,
        })
    }
}

/// Registry resolving a [`ProviderKind`] to its concrete [`ProviderAdapter`].
#[derive(Debug, Default, Clone, Copy)]
pub struct AdapterRegistry;

impl AdapterRegistry {
    /// Returns the adapter responsible for `kind`.
    #[must_use]
    pub fn adapter_for(self, kind: ProviderKind) -> Box<dyn ProviderAdapter> {
        match kind {
            ProviderKind::Agy => Box::new(AgyAdapter),
            ProviderKind::Claude => Box::new(ClaudeAdapter),
            ProviderKind::Codex => Box::new(CodexAdapter),
            ProviderKind::Copilot => Box::new(CopilotAdapter),
            ProviderKind::Opencode => Box::new(OpencodeAdapter),
        }
    }
}

/// Combines default shared home links, provider-specific links, and user-configured links without
/// dropping defaults when `account.shared_home_links` is populated.
fn resolved_shared_links(
    account: &AccountConfig,
    extra_defaults: &[&'static str],
) -> Vec<RelativeLink> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let tooling = if account.isolates_tools() {
        &[]
    } else {
        DEFAULT_SHARED_HOME_LINKS
    };
    for link in tooling
        .iter()
        .chain(extra_defaults.iter())
        .map(|path| RelativeLink::declared(path))
        .chain(account.shared_home_links.iter().cloned())
    {
        if seen.insert(link.clone()) {
            out.push(link);
        }
    }
    out
}

/// Wall-clock timeout for CLI-invoked external compaction (`agy`, `opencode`).
const CLI_COMPACTION_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum stdout/stderr bytes captured from a CLI compaction command.
const CLI_COMPACTION_MAX_BYTES: u64 = 64 * 1024;

/// Runs a bounded CLI compaction command inside `request.profile`.
pub(super) fn run_cli_compaction(
    request: &CompactionRequest<'_>,
    args: &[&str],
    label: &str,
    failure_reason: &'static str,
) -> CompactionOutcome {
    let mut cmd = Command::new(request.executable);
    cmd.args(args);
    request.profile.apply_to_command(&mut cmd);
    match run_bounded_output(
        &mut cmd,
        CLI_COMPACTION_TIMEOUT,
        CLI_COMPACTION_MAX_BYTES,
        label,
        request.caller,
    ) {
        Ok(output) if output.status.success() => CompactionOutcome::Triggered,
        Ok(_) | Err(_) => CompactionOutcome::NotSupported {
            reason: failure_reason,
        },
    }
}

#[cfg(test)]
mod tests;
