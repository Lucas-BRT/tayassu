//! One reading of one account: which of the ways its provider offers is tried, in order.

use crate::opencode::{self, copilot_probe_mutex};
use crate::{claude, rpc};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use std::path::Path;
use std::process::Command as ProcessCommand;
use std::time::Duration;
use toly_core::{AccountConfig, ModelBucket};
use toly_providers::process::{Caller, account_executable, prepare_profile, run_bounded_output};
use toly_providers::{
    AdapterRegistry, ProbeOutput, ProviderError, QuotaServer, QuotaSource, StructuredReading,
};
use toly_store::XdgPaths;
use tracing::warn;

/// Default wall-clock timeout applied to non-interactive status/probe subprocesses.
const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Maximum output bytes captured per stream from non-interactive probe subprocesses.
const MAX_PROBE_STREAM_BYTES: u64 = 1024 * 1024;

/// Reads the quota and the sign-in state of `account` from its provider.
///
/// # Errors
///
/// Fails if the profile cannot be prepared, the provider has no way to be read, or what it
/// answers cannot be understood.
pub fn read_account(
    account: &AccountConfig,
    configured_accounts: &[AccountConfig],
    paths: &XdgPaths,
    now: DateTime<Utc>,
    caller: &dyn Caller,
) -> Result<ProbeOutput> {
    let adapter = AdapterRegistry.adapter_for(account.provider);
    let source = adapter.quota_source();
    let mutex = source
        .is_some_and(QuotaSource::probes_one_at_a_time)
        .then(|| copilot_probe_mutex(&account.id));
    let _lock = mutex.as_ref().map(|mutex| {
        mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });

    let env_profile = prepare_profile(account, &paths.profiles_dir, &paths.home_dir, caller)?;

    let executable = account_executable(account, &paths.home_dir);
    let Some(source) = source else {
        return Err(ProviderError::ProbeNotImplemented {
            provider: account.provider,
        }
        .into());
    };
    match source.structured_reading() {
        Some(StructuredReading::ModelCatalog) => {
            match opencode::probe(
                account,
                &executable,
                &env_profile,
                configured_accounts,
                paths,
                caller,
            ) {
                Ok(probe) if !probe.windows.is_empty() || !probe.model_buckets.is_empty() => {
                    return Ok(probe);
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::debug!(account = %account.id, %error, "structured OpenCode probe unavailable");
                }
            }
        }
        Some(StructuredReading::QuotaServer(server)) => {
            if let Some(probe) = server_reading(account, &executable, &env_profile, server)? {
                return Ok(probe);
            }
        }
        None => {}
    }

    if let Some(local_result) = source.probe_local(account, &env_profile, now) {
        return local_result.map_err(Into::into);
    }

    let Some(spec) = source.probe_command() else {
        return source
            .parse_usage_output(account, "", now)
            .map_err(Into::into);
    };

    let output = probe_process(account, &executable, &env_profile, &spec.args, caller)?;
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        combined.push('\n');
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }

    let parsed = source.parse_usage_output(account, &combined, now);
    let reported_auth_failure = source.failed_status_may_ask_for_login()
        && matches!(parsed, Err(ProviderError::AuthenticationRequired { .. }));
    if !output.status.success() && !reported_auth_failure {
        bail!(
            "probe '{}' exited with {}",
            executable.display(),
            output.status
        );
    }
    let mut parsed = parsed?;
    if source.reads_usage_screen() {
        match claude::read(&executable, &env_profile, now) {
            Ok(usage) => {
                parsed.windows.extend(usage.windows);
                parsed.metrics = usage.metrics;
            }
            Err(error) => {
                warn!(account = %account.id, %error, "Claude plan usage unavailable; auth confirmed without quota windows");
            }
        }
    }
    Ok(parsed)
}

/// The reading of a CLI's quota server; `None` when the server cannot answer, so that the
/// status command is tried.
fn server_reading(
    account: &AccountConfig,
    executable: &Path,
    env_profile: &toly_providers::ProfileEnvironment,
    server: QuotaServer,
) -> Result<Option<ProbeOutput>> {
    let mut command = ProcessCommand::new(executable);
    env_profile.apply_to_command(&mut command);
    let snapshot = match rpc::read_quota(command, server) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::debug!(account = %account.id, %error, "quota RPC unavailable; checking authentication");
            return Ok(None);
        }
    };
    let mut probe = toly_providers::parse_quota_snapshot(account.provider, &snapshot)?;
    if probe.windows.is_empty() {
        probe.windows.push(toly_core::QuotaWindow {
            window_name: "auth".to_owned(),
            bucket: ModelBucket::default_bucket(),
            remaining: None,
            resets_at: None,
        });
    }
    Ok(Some(probe))
}

fn probe_process(
    account: &AccountConfig,
    executable: &std::path::Path,
    env_profile: &toly_providers::ProfileEnvironment,
    args: &[String],
    caller: &dyn Caller,
) -> Result<std::process::Output> {
    let mut cmd = ProcessCommand::new(executable);
    cmd.args(args);
    env_profile.apply_to_command(&mut cmd);

    run_bounded_output(
        &mut cmd,
        DEFAULT_PROBE_TIMEOUT,
        MAX_PROBE_STREAM_BYTES,
        &format!("{} probe", account.provider),
        caller,
    )
    .with_context(|| {
        format!(
            "failed to run probe '{}' for account '{}'",
            executable.display(),
            account.id
        )
    })
}
