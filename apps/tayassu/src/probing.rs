use crate::claude_usage;
use crate::opencode_usage::{self, copilot_probe_mutex};
use crate::quota_rpc;
use crate::spawn::{account_executable, run_bounded_output};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;
use std::io::Write;
use std::process::{Command as ProcessCommand, Stdio};
use std::thread;
use std::time::Duration;
use tayassu_core::{
    AccountConfig, AccountId, AccountStatus, ModelBucket, ProbeFailure, ProviderKind,
};
use tayassu_providers::{AdapterRegistry, ProbeOutput, ProviderError};
use tayassu_store::{RuntimeState, XdgPaths};
use tracing::warn;

/// Default wall-clock timeout applied to non-interactive status/probe subprocesses.
const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Maximum output bytes captured per stream from non-interactive probe subprocesses.
const MAX_PROBE_STREAM_BYTES: u64 = 1024 * 1024;

fn auth_only_replaces_measurements(parsed: &ProbeOutput, status: &AccountStatus) -> bool {
    parsed.windows.iter().all(|w| w.remaining.is_none())
        && parsed.model_buckets.is_empty()
        && parsed.key_budget.is_none()
        && status.windows.iter().any(|w| w.remaining.is_some())
}

fn record_auth_only_failure(
    status: &mut AccountStatus,
    account_id: &AccountId,
    out: &mut Option<&mut dyn Write>,
) {
    let msg = "probe returned auth-only without measurements; keeping prior quota windows";
    status.set_probe_failure(ProbeFailure::other(msg));
    warn!(account = %account_id, "{msg}");
    if let Some(writer) = out.as_deref_mut() {
        let _ = writeln!(writer, "{account_id}: {msg}");
    }
}

fn apply_probe_success(
    status: &mut AccountStatus,
    parsed: ProbeOutput,
    account_id: &AccountId,
    previously_cooling: &BTreeSet<(AccountId, ModelBucket)>,
    probed_at: DateTime<Utc>,
    out: &mut Option<&mut dyn Write>,
    cleared_notifications: &mut Vec<(AccountId, ModelBucket)>,
) {
    let window_count = parsed.windows.len();
    let cooldown_count = parsed.cooldowns.len();
    let assumed_resets: Vec<ModelBucket> = status
        .windows
        .iter()
        .filter(|window| window.has_reset_at(probed_at))
        .map(|window| window.bucket.clone())
        .collect();
    status.last_probed_at = Some(probed_at);
    status.refresh_probe_windows(parsed.windows, parsed.cooldowns, probed_at);
    status.model_buckets = parsed.model_buckets;
    status.key_budget = parsed.key_budget;
    status.clear_probe_failure();
    if let Some(writer) = out.as_deref_mut() {
        for bucket in assumed_resets {
            let still_exhausted = status
                .windows
                .iter()
                .any(|w| w.bucket == bucket && w.is_exhausted_at(probed_at));
            if still_exhausted {
                let _ = writeln!(
                    writer,
                    "{account_id}: estimated reset for '{bucket}' was wrong; provider reports it exhausted"
                );
            }
        }
    }
    for (prev_id, prev_bucket) in previously_cooling {
        if prev_id == account_id && status.active_cooldown(prev_bucket, probed_at).is_none() {
            cleared_notifications.push((account_id.clone(), prev_bucket.clone()));
        }
    }
    if let Some(writer) = out.as_deref_mut() {
        let has_measured_quota = status
            .windows
            .iter()
            .any(|w| w.remaining.is_some() || w.is_unlimited())
            || status.key_budget.is_some();
        if !has_measured_quota && window_count > 0 {
            let _ = writeln!(
                writer,
                "{account_id}: ok ({window_count} windows, {cooldown_count} active cooldowns) (auth only, quota unmeasured)"
            );
        } else {
            let _ = writeln!(
                writer,
                "{account_id}: ok ({window_count} windows, {cooldown_count} active cooldowns)"
            );
        }
    }
}

pub fn probe_accounts(
    targets: &[AccountConfig],
    configured_accounts: &[AccountConfig],
    paths: &XdgPaths,
    state: &mut RuntimeState,
    notify: bool,
    mut out: Option<&mut dyn Write>,
) -> Result<(usize, usize)> {
    let started_at = Utc::now();

    let previously_cooling: BTreeSet<(AccountId, ModelBucket)> = state
        .statuses
        .iter()
        .flat_map(|st| {
            st.cooldowns
                .iter()
                .map(move |cd| (st.account_id.clone(), cd.bucket.clone()))
        })
        .collect();

    let results: Vec<(AccountId, DateTime<Utc>, Result<ProbeOutput>)> = thread::scope(|scope| {
        let handles: Vec<_> = targets
            .iter()
            .map(|account| {
                let worker = scope.spawn(move || {
                    let res = run_single_probe(account, configured_accounts, paths, Utc::now());
                    (Utc::now(), res)
                });
                (account.id.clone(), worker)
            })
            .collect();

        handles
            .into_iter()
            .map(|(id, worker)| match worker.join() {
                Ok((completed_at, res)) => (id, completed_at, res),
                Err(_) => (
                    id,
                    Utc::now(),
                    Err(anyhow::anyhow!("probe worker panicked")),
                ),
            })
            .collect()
    });

    let mut ok_count = 0usize;
    let mut err_count = 0usize;
    let mut auth_failures = 0usize;
    let mut cleared_notifications = Vec::new();

    let (updated_state, ()) = RuntimeState::update_locked(&paths.state_file, |locked_state| {
        for (account_id, completed_at, outcome) in results {
            let status = locked_state.status_for_mut(&account_id);
            if status
                .last_probed_at
                .is_some_and(|last| last > completed_at && last > started_at)
            {
                continue;
            }
            match outcome {
                Ok(parsed) if auth_only_replaces_measurements(&parsed, status) => {
                    err_count += 1;
                    record_auth_only_failure(status, &account_id, &mut out);
                }
                Ok(parsed) => {
                    apply_probe_success(
                        status,
                        parsed,
                        &account_id,
                        &previously_cooling,
                        completed_at,
                        &mut out,
                        &mut cleared_notifications,
                    );
                    ok_count += 1;
                }
                Err(err) => {
                    err_count += 1;
                    let failure = classify_failure(&err);
                    if failure.is_authentication() {
                        auth_failures += 1;
                    }
                    status.set_probe_failure(failure);
                    warn!(account = %account_id, error = %format_args!("{err:#}"), "probe failed");
                    if let Some(writer) = out.as_deref_mut() {
                        let _ = writeln!(writer, "{account_id}: {err:#}");
                    }
                }
            }
        }
    })
    .with_context(|| format!("failed to save {}", paths.state_file.display()))?;

    *state = updated_state;

    if ok_count == 0
        && err_count > 0
        && auth_failures == 0
        && let Some(writer) = out
    {
        let _ = writeln!(
            writer,
            "all probes failed (offline?); keeping cached quota, run `tayassu ls` to review it"
        );
    }

    if notify {
        notify_cleared(&cleared_notifications);
    }

    Ok((ok_count, err_count))
}

fn classify_failure(err: &anyhow::Error) -> ProbeFailure {
    if matches!(
        err.downcast_ref::<ProviderError>(),
        Some(ProviderError::AuthenticationRequired { .. })
    ) {
        ProbeFailure::authentication(err.to_string())
    } else {
        ProbeFailure::other(format!("{err:#}"))
    }
}

fn notify_cleared(cleared: &[(AccountId, ModelBucket)]) {
    for (account_id, bucket) in cleared {
        send_desktop_notification(
            "tayassu: cooldown cleared",
            &format!("Account '{account_id}' (bucket '{bucket}') is ready again."),
        );
    }
}

fn send_desktop_notification(title: &str, body: &str) {
    let _ = ProcessCommand::new("notify-send")
        .arg(title)
        .arg(body)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(crate) fn run_single_probe(
    account: &AccountConfig,
    configured_accounts: &[AccountConfig],
    paths: &XdgPaths,
    now: DateTime<Utc>,
) -> Result<ProbeOutput> {
    let copilot_mutex =
        (account.provider == ProviderKind::Copilot).then(|| copilot_probe_mutex(&account.id));
    let _copilot_lock = copilot_mutex.as_ref().map(|mutex| {
        mutex
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });

    let adapter = AdapterRegistry.adapter_for(account.provider);
    let env_profile = crate::spawn::prepare_profile(account, paths)?;

    let executable = account_executable(account, &paths.home_dir);
    if account.provider == ProviderKind::Opencode {
        match opencode_usage::probe(
            account,
            &executable,
            &env_profile,
            configured_accounts,
            paths,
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
    if matches!(
        account.provider,
        ProviderKind::Codex | ProviderKind::Copilot
    ) {
        let mut command = ProcessCommand::new(&executable);
        env_profile.apply_to_command(&mut command);
        match quota_rpc::read_quota(command, account.provider) {
            Ok(snapshot) => {
                let mut probe =
                    tayassu_providers::parse_quota_snapshot(account.provider, &snapshot)?;
                if probe.windows.is_empty() {
                    probe.windows.push(tayassu_core::QuotaWindow {
                        window_name: "auth".to_owned(),
                        bucket: ModelBucket::default_bucket(),
                        remaining: None,
                        resets_at: None,
                    });
                }
                return Ok(probe);
            }
            Err(error) => {
                tracing::debug!(account = %account.id, %error, "quota RPC unavailable; checking authentication");
            }
        }
    }

    if let Some(local_result) = adapter.probe_local(account, &env_profile, now) {
        return local_result.map_err(Into::into);
    }

    let Some(spec) = adapter.probe_command() else {
        return adapter
            .parse_usage_output(account, "", now)
            .map_err(Into::into);
    };

    let output = probe_process(account, &executable, &env_profile, &spec.args)?;
    let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
    if !output.stderr.is_empty() {
        combined.push('\n');
        combined.push_str(&String::from_utf8_lossy(&output.stderr));
    }

    let parsed = adapter.parse_usage_output(account, &combined, now);
    let reported_auth_failure = account.provider != ProviderKind::Opencode
        && matches!(parsed, Err(ProviderError::AuthenticationRequired { .. }));
    if !output.status.success() && !reported_auth_failure {
        bail!(
            "probe '{}' exited with {}",
            executable.display(),
            output.status
        );
    }
    let mut parsed = parsed?;
    if account.provider == ProviderKind::Claude {
        match claude_usage::probe(&executable, &env_profile, now) {
            Ok(windows) => parsed.windows.extend(windows),
            Err(error) => {
                warn!(account = %account.id, %error, "Claude plan usage unavailable; auth confirmed without quota windows");
            }
        }
    }
    Ok(parsed)
}

fn probe_process(
    account: &AccountConfig,
    executable: &std::path::Path,
    env_profile: &tayassu_providers::ProfileEnvironment,
    args: &[String],
) -> Result<std::process::Output> {
    let mut cmd = ProcessCommand::new(executable);
    cmd.args(args);
    env_profile.apply_to_command(&mut cmd);

    run_bounded_output(
        &mut cmd,
        DEFAULT_PROBE_TIMEOUT,
        MAX_PROBE_STREAM_BYTES,
        &format!("{} probe", account.provider),
    )
    .with_context(|| {
        format!(
            "failed to run probe '{}' for account '{}'",
            executable.display(),
            account.id
        )
    })
}
