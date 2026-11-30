use crate::claude_usage;
use crate::opencode_usage::{self, copilot_probe_mutex};
use crate::quota_rpc;
use crate::session::{Console, INTERRUPTS};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use std::collections::BTreeSet;
use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;
use toly_core::{AccountConfig, AccountId, AccountStatus, ModelBucket, ProbeFailure};
use toly_providers::process::{Caller, account_executable, prepare_profile, run_bounded_output};
use toly_providers::{
    AdapterRegistry, ProbeOutput, ProviderError, QuotaServer, QuotaSource, StructuredReading,
};
use toly_store::{RuntimeState, XdgPaths};
use tracing::warn;

/// Default wall-clock timeout applied to non-interactive status/probe subprocesses.
const DEFAULT_PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// Maximum output bytes captured per stream from non-interactive probe subprocesses.
const MAX_PROBE_STREAM_BYTES: u64 = 1024 * 1024;

/// Hint printed when every probe failed for reasons unrelated to credentials.
const OFFLINE_HINT: &str =
    "all probes failed (offline?); keeping cached quota, run `toly ls` to review it";

fn auth_only_replaces_measurements(parsed: &ProbeOutput, status: &AccountStatus) -> bool {
    parsed.windows.iter().all(|w| w.remaining.is_none())
        && parsed.model_buckets.is_empty()
        && parsed.key_budget.is_none()
        && status.windows.iter().any(|w| w.remaining.is_some())
}

/// How a finished probe changed the persisted status of its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Fresh quota data was applied.
    Ok,
    /// The failure was recorded and the prior quota windows were kept.
    Failed { authentication: bool },
    /// A newer reading was already persisted, so this result was ignored.
    Superseded,
    /// The probe failed after `Ctrl-C`, so the account was left untouched.
    Interrupted,
}

/// Effects of one applied result, released only after the state has been saved.
#[derive(Debug)]
struct Applied {
    verdict: Verdict,
    report: Vec<String>,
    cleared: Vec<ModelBucket>,
    /// The account as this run measured it; absent when the probe was interrupted.
    measured: Option<AccountStatus>,
}

impl Applied {
    const fn silent(verdict: Verdict) -> Self {
        Self {
            verdict,
            report: Vec::new(),
            cleared: Vec::new(),
            measured: None,
        }
    }

    fn failed(authentication: bool, line: String) -> Self {
        Self {
            verdict: Verdict::Failed { authentication },
            report: vec![line],
            cleared: Vec::new(),
            measured: None,
        }
    }

    /// Returns `status` unless this result left it untouched, and so unmeasured.
    fn measurement(&self, status: AccountStatus) -> Option<AccountStatus> {
        (self.verdict != Verdict::Interrupted).then_some(status)
    }

    fn record_auth_only_failure(status: &mut AccountStatus, account_id: &AccountId) -> Self {
        let msg = "probe returned auth-only without measurements; keeping prior quota windows";
        status.set_probe_failure(ProbeFailure::other(msg));
        warn!(account = %account_id, "{msg}");
        Self::failed(false, format!("{account_id}: {msg}"))
    }

    fn record_failure(
        status: &mut AccountStatus,
        account_id: &AccountId,
        err: &anyhow::Error,
    ) -> Self {
        let failure = classify_failure(err);
        let authentication = failure.is_authentication();
        status.set_probe_failure(failure);
        warn!(account = %account_id, error = %format_args!("{err:#}"), "probe failed");
        Self::failed(authentication, format!("{account_id}: {err:#}"))
    }
}

/// Result sent by a probe worker as soon as its provider answers.
struct FinishedProbe {
    account_id: AccountId,
    completed_at: DateTime<Utc>,
    result: Result<ProbeOutput>,
}

impl FinishedProbe {
    /// Applies this result to `status`, which must be the latest one read under the state lock.
    fn apply(self, status: &mut AccountStatus, batch: &ProbeBatch, interrupted: bool) -> Applied {
        if status
            .last_probed_at
            .is_some_and(|last| last > self.completed_at && last > batch.started_at)
        {
            // The newer reading stays persisted, but it may have been measured before this
            // run started, so this run's own result is still handed on, applied to a copy.
            let mut own = status.clone();
            let applied = self.apply_to(&mut own, batch, interrupted);
            return Applied {
                measured: applied.measurement(own),
                ..Applied::silent(Verdict::Superseded)
            };
        }
        let mut applied = self.apply_to(status, batch, interrupted);
        applied.measured = applied.measurement(status.clone());
        applied
    }

    fn apply_to(
        self,
        status: &mut AccountStatus,
        batch: &ProbeBatch,
        interrupted: bool,
    ) -> Applied {
        match self.result {
            Ok(parsed) if !auth_only_replaces_measurements(&parsed, status) => {
                batch.apply_success(status, parsed, &self.account_id, self.completed_at)
            }
            // `Ctrl-C` also stops the provider processes; that says nothing about the account.
            _ if interrupted => Applied::silent(Verdict::Interrupted),
            Ok(_) => Applied::record_auth_only_failure(status, &self.account_id),
            Err(err) => Applied::record_failure(status, &self.account_id, &err),
        }
    }
}

/// Facts captured before any worker starts, shared by every result of one probe run.
struct ProbeBatch {
    started_at: DateTime<Utc>,
    previously_cooling: BTreeSet<(AccountId, ModelBucket)>,
}

impl ProbeBatch {
    fn start(state: &RuntimeState) -> Self {
        Self {
            started_at: Utc::now(),
            previously_cooling: state
                .statuses
                .iter()
                .flat_map(|st| {
                    st.cooldowns
                        .iter()
                        .map(move |cd| (st.account_id.clone(), cd.bucket.clone()))
                })
                .collect(),
        }
    }

    fn apply_success(
        &self,
        status: &mut AccountStatus,
        parsed: ProbeOutput,
        account_id: &AccountId,
        probed_at: DateTime<Utc>,
    ) -> Applied {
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
        status.metrics = parsed.metrics;
        status.clear_probe_failure();

        let mut report = Vec::new();
        for bucket in assumed_resets {
            let still_exhausted = status
                .windows
                .iter()
                .any(|w| w.bucket == bucket && w.is_exhausted_at(probed_at));
            if still_exhausted {
                report.push(format!(
                    "{account_id}: estimated reset for '{bucket}' was wrong; provider reports it exhausted"
                ));
            }
        }
        let cleared = self
            .previously_cooling
            .iter()
            .filter(|(id, bucket)| {
                id == account_id && status.active_cooldown(bucket, probed_at).is_none()
            })
            .map(|(_, bucket)| bucket.clone())
            .collect();
        let has_measured_quota = status
            .windows
            .iter()
            .any(|w| w.remaining.is_some() || w.is_unlimited())
            || status.key_budget.is_some();
        let unmeasured = if !has_measured_quota && window_count > 0 {
            " (auth only, quota unmeasured)"
        } else {
            ""
        };
        report.push(format!(
            "{account_id}: ok ({window_count} windows, {cooldown_count} active cooldowns){unmeasured}"
        ));
        Applied {
            verdict: Verdict::Ok,
            report,
            cleared,
            measured: None,
        }
    }
}

/// Final counts of a probe run.
#[derive(Debug, Default)]
struct Tally {
    ok: usize,
    failed: usize,
    authentication_failures: usize,
    interrupted: usize,
}

impl Tally {
    fn count(&mut self, verdict: Verdict) {
        match verdict {
            Verdict::Ok => self.ok += 1,
            Verdict::Failed { authentication } => {
                self.failed += 1;
                self.authentication_failures += usize::from(authentication);
            }
            Verdict::Superseded => {}
            Verdict::Interrupted => self.interrupted += 1,
        }
    }

    /// Whether every failure looks unrelated to credentials, as when the network is down.
    const fn looks_offline(&self) -> bool {
        self.ok == 0 && self.failed > 0 && self.authentication_failures == 0
    }
}

/// Host effects needed by a probe run, so tests can control completion order.
trait ProbeBackend: Sync {
    /// Queries the provider behind `account`; called from a dedicated worker thread.
    fn probe(&self, account: &AccountConfig) -> Result<ProbeOutput>;

    /// Returns whether `Ctrl-C` was received.
    fn interrupted(&self) -> bool;

    /// Announces that a cooldown seen before this run is gone.
    fn notify_cleared(&self, account_id: &AccountId, bucket: &ModelBucket);
}

/// Backend running the real provider CLIs.
struct HostBackend<'a> {
    configured_accounts: &'a [AccountConfig],
    paths: &'a XdgPaths,
    notify: bool,
}

impl ProbeBackend for HostBackend<'_> {
    fn probe(&self, account: &AccountConfig) -> Result<ProbeOutput> {
        run_single_probe(
            account,
            self.configured_accounts,
            self.paths,
            Utc::now(),
            &Console,
        )
    }

    fn interrupted(&self) -> bool {
        INTERRUPTS.pending()
    }

    fn notify_cleared(&self, account_id: &AccountId, bucket: &ModelBucket) {
        if self.notify {
            send_desktop_notification(
                "toly: cooldown cleared",
                &format!("Account '{account_id}' (bucket '{bucket}') is ready again."),
            );
        }
    }
}

/// One probe result that has just been handled, in completion order.
pub struct ProbeProgress<'a> {
    /// Account whose provider answered.
    pub account_id: &'a AccountId,
    /// Results handled so far, including this one.
    pub completed: usize,
    /// Accounts being probed in this run.
    pub total: usize,
    /// Latest successfully saved state.
    pub state: &'a RuntimeState,
    /// This account as measured by this run, even when `state` keeps another process's
    /// newer reading. Absent if the probe was interrupted or its result was not saved.
    pub measured: Option<&'a AccountStatus>,
}

/// Probes `targets` in parallel and returns the `(ok, failed)` counts once all have finished.
///
/// Each result is saved to `state.json`, written to `out` and passed to `on_result` as soon as
/// its provider answers, in completion order. `state` follows the latest successful save.
///
/// # Errors
///
/// Fails, after every worker has finished, if any result could not be saved or if a probe
/// failed after `Ctrl-C`. Results saved before that stay on disk.
pub fn probe_accounts(
    targets: &[AccountConfig],
    configured_accounts: &[AccountConfig],
    paths: &XdgPaths,
    state: &mut RuntimeState,
    notify: bool,
    out: Option<&mut dyn Write>,
    on_result: &mut dyn FnMut(&ProbeProgress<'_>),
) -> Result<(usize, usize)> {
    let backend = HostBackend {
        configured_accounts,
        paths,
        notify,
    };
    probe_with(&backend, targets, &paths.state_file, state, out, on_result)
}

fn probe_with<B: ProbeBackend>(
    backend: &B,
    targets: &[AccountConfig],
    state_file: &Path,
    state: &mut RuntimeState,
    mut out: Option<&mut dyn Write>,
    on_result: &mut dyn FnMut(&ProbeProgress<'_>),
) -> Result<(usize, usize)> {
    let batch = ProbeBatch::start(state);
    let mut tally = Tally::default();
    let mut save_error = None;

    thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        for account in targets {
            let sender = sender.clone();
            scope.spawn(move || {
                // A panic must still produce a result, or the account would go unreported
                // until every other worker had finished.
                let result = panic::catch_unwind(AssertUnwindSafe(|| backend.probe(account)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("probe worker panicked")));
                // Sending only fails if the receiver is gone, leaving nobody to report to.
                let _ = sender.send(FinishedProbe {
                    account_id: account.id.clone(),
                    completed_at: Utc::now(),
                    result,
                });
            });
        }
        drop(sender);

        for (completed, finished) in (1..).zip(receiver) {
            let account_id = finished.account_id.clone();
            let interrupted = backend.interrupted();
            let saved = RuntimeState::update_locked(state_file, |locked_state| {
                finished.apply(
                    locked_state.status_for_mut(&account_id),
                    &batch,
                    interrupted,
                )
            });
            let applied = match saved {
                Ok((updated_state, applied)) => {
                    *state = updated_state;
                    tally.count(applied.verdict);
                    // The lock is released by now, so a blocked reader cannot stall writers.
                    write_report(&mut out, &applied.report);
                    Some(applied)
                }
                Err(error) => {
                    // Keep draining: a later save may succeed, and its result is still valid.
                    write_report(
                        &mut out,
                        &[format!("{account_id}: probe result was not saved: {error}")],
                    );
                    save_error.get_or_insert(error);
                    None
                }
            };
            on_result(&ProbeProgress {
                account_id: &account_id,
                completed,
                total: targets.len(),
                state,
                measured: applied
                    .as_ref()
                    .and_then(|applied| applied.measured.as_ref()),
            });
            if let Some(applied) = applied.filter(|applied| !applied.cleared.is_empty()) {
                // A slow notification daemon must not delay the remaining results.
                scope.spawn(move || {
                    for bucket in &applied.cleared {
                        backend.notify_cleared(&account_id, bucket);
                    }
                });
            }
        }
    });

    if let Some(error) = save_error {
        return Err(error).with_context(|| format!("failed to save {}", state_file.display()));
    }
    if tally.interrupted > 0 {
        bail!(
            "probe interrupted; discarded {} unfinished result(s)",
            tally.interrupted
        );
    }
    if tally.looks_offline() {
        write_report(&mut out, &[OFFLINE_HINT.to_owned()]);
    }

    Ok((tally.ok, tally.failed))
}

/// Writes report lines and flushes them so each result is visible immediately.
fn write_report(out: &mut Option<&mut dyn Write>, lines: &[String]) {
    if let Some(writer) = out.as_deref_mut() {
        for line in lines {
            let _ = writeln!(writer, "{line}");
        }
        let _ = writer.flush();
    }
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
            match opencode_usage::probe(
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
        match claude_usage::read(&executable, &env_profile, now) {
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
    let snapshot = match quota_rpc::read_quota(command, server) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    use tempfile::TempDir;
    use toly_core::ProviderKind;
    use toly_core::{CooldownEntry, QuotaWindow, RemainingPercent};

    /// Upper bound on a gated fake probe, so a regression fails instead of hanging.
    const GATE_TIMEOUT: Duration = Duration::from_secs(10);
    /// Quota stored before a run.
    const PRIOR_PERCENT: u8 = 40;
    /// Quota returned by a fake probe.
    const FRESH_PERCENT: u8 = 90;
    /// How far ahead a concurrently saved reading is stamped.
    const NEWER_READING_LEAD: TimeDelta = TimeDelta::hours(1);
    /// Distance of fixture cooldown resets from now.
    const COOLDOWN_OFFSET: TimeDelta = TimeDelta::hours(1);

    /// What a fake provider answers once its gate is released.
    enum Reply {
        Quota(u8),
        AuthOnly,
        Error,
        Panic,
    }

    /// Backend whose probes block until the test releases each of them.
    #[derive(Default)]
    struct GatedBackend {
        gates: BTreeMap<AccountId, Mutex<mpsc::Receiver<Reply>>>,
        interrupted: AtomicBool,
        notified: Mutex<Vec<(AccountId, ModelBucket)>>,
    }

    impl ProbeBackend for GatedBackend {
        fn probe(&self, account: &AccountConfig) -> Result<ProbeOutput> {
            let reply = self.gates[&account.id]
                .lock()
                .expect("gate lock")
                .recv_timeout(GATE_TIMEOUT)
                .context("gate was never released")?;
            match reply {
                Reply::Quota(percent) => Ok(output(Some(percent))),
                Reply::AuthOnly => Ok(output(None)),
                Reply::Error => bail!("provider unavailable"),
                Reply::Panic => panic!("fake provider panic"),
            }
        }

        fn interrupted(&self) -> bool {
            self.interrupted.load(Ordering::SeqCst)
        }

        fn notify_cleared(&self, account_id: &AccountId, bucket: &ModelBucket) {
            self.notified
                .lock()
                .expect("notification lock")
                .push((account_id.clone(), bucket.clone()));
        }
    }

    /// Report sink that runs a hook on the receiver thread for every completed line.
    struct LineHook<F: FnMut(&str)> {
        pending: Vec<u8>,
        lines: Vec<String>,
        hook: F,
    }

    impl<F: FnMut(&str)> LineHook<F> {
        fn new(hook: F) -> Self {
            Self {
                pending: Vec::new(),
                lines: Vec::new(),
                hook,
            }
        }

        /// Account ids in the order their lines arrived.
        fn reported_ids(&self) -> Vec<&str> {
            self.lines
                .iter()
                .filter_map(|line| line.split_once(':').map(|(id, _)| id))
                .collect()
        }
    }

    impl<F: FnMut(&str)> Write for LineHook<F> {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            for &byte in buf {
                if byte == b'\n' {
                    let line = String::from_utf8_lossy(&self.pending).into_owned();
                    self.pending.clear();
                    (self.hook)(&line);
                    self.lines.push(line);
                } else {
                    self.pending.push(byte);
                }
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Temporary state file, targets and the gates controlling each fake probe.
    struct Fixture {
        dir: TempDir,
        targets: Vec<AccountConfig>,
        backend: GatedBackend,
        gates: BTreeMap<&'static str, mpsc::Sender<Reply>>,
    }

    impl Fixture {
        fn new(names: &[&'static str]) -> Self {
            let mut backend = GatedBackend::default();
            let mut gates = BTreeMap::new();
            let targets = names
                .iter()
                .map(|&name| {
                    let (sender, receiver) = mpsc::channel();
                    gates.insert(name, sender);
                    backend.gates.insert(id(name), Mutex::new(receiver));
                    AccountConfig::new(id(name), ProviderKind::Agy, name)
                })
                .collect();
            Self {
                dir: TempDir::new().expect("temp dir"),
                targets,
                backend,
                gates,
            }
        }

        fn state_file(&self) -> std::path::PathBuf {
            self.dir.path().join("state.json")
        }

        fn seed(&self, mutate: impl FnOnce(&mut RuntimeState)) -> RuntimeState {
            RuntimeState::update_locked(&self.state_file(), mutate)
                .expect("seed state")
                .0
        }

        fn load(&self) -> RuntimeState {
            RuntimeState::load(&self.state_file()).expect("load state")
        }
    }

    fn release(gates: &BTreeMap<&'static str, mpsc::Sender<Reply>>, name: &str, reply: Reply) {
        gates[name].send(reply).expect("release gate");
    }

    fn id(name: &str) -> AccountId {
        name.parse().expect("account id")
    }

    fn window(percent: Option<u8>) -> QuotaWindow {
        QuotaWindow {
            window_name: "weekly".to_owned(),
            bucket: ModelBucket::default_bucket(),
            remaining: percent.map(|value| RemainingPercent::try_from(value).expect("percent")),
            resets_at: None,
        }
    }

    fn output(percent: Option<u8>) -> ProbeOutput {
        ProbeOutput {
            windows: vec![window(percent)],
            ..ProbeOutput::default()
        }
    }

    fn remaining(state: &RuntimeState, name: &str) -> Option<u8> {
        state.status_for(&id(name))?.windows[0]
            .remaining
            .map(RemainingPercent::value)
    }

    fn seed_prior_windows(state: &mut RuntimeState, names: &[&str]) {
        for name in names {
            state.status_for_mut(&id(name)).windows = vec![window(Some(PRIOR_PERCENT))];
        }
    }

    fn cooldown(bucket: &str, resets_at: DateTime<Utc>) -> CooldownEntry {
        CooldownEntry {
            bucket: bucket.parse().expect("bucket"),
            resets_at,
            reason: "fixture".to_owned(),
        }
    }

    #[test]
    fn fast_result_is_saved_and_reported_while_another_is_pending() {
        let fixture = Fixture::new(&["slow", "fast"]);
        let mut state = RuntimeState::default();
        let state_file = fixture.state_file();
        let gates = &fixture.gates;
        release(gates, "fast", Reply::Quota(FRESH_PERCENT));
        let mut out = LineHook::new(|line| {
            if line.starts_with("fast: ok") {
                let saved = RuntimeState::load(&state_file).expect("load state");
                assert_eq!(remaining(&saved, "fast"), Some(FRESH_PERCENT));
                assert!(saved.status_for(&id("slow")).is_none());
                release(gates, "slow", Reply::Quota(FRESH_PERCENT));
            }
        });

        let counts = probe_with(
            &fixture.backend,
            &fixture.targets,
            &state_file,
            &mut state,
            Some(&mut out),
            &mut |_| {},
        )
        .expect("probe");

        assert_eq!(counts, (2, 0));
        assert_eq!(out.reported_ids(), ["fast", "slow"]);
        assert_eq!(remaining(&state, "slow"), Some(FRESH_PERCENT));
    }

    #[test]
    fn failures_and_panics_are_reported_in_completion_order_and_keep_prior_windows() {
        let fixture = Fixture::new(&["healthy", "auth-only", "error", "panic"]);
        let mut state = fixture.seed(|st| seed_prior_windows(st, &["auth-only", "error", "panic"]));
        let state_file = fixture.state_file();
        let gates = &fixture.gates;
        release(gates, "panic", Reply::Panic);
        let mut out = LineHook::new(|line| match line.split(':').next() {
            Some("panic") => release(gates, "error", Reply::Error),
            Some("error") => release(gates, "auth-only", Reply::AuthOnly),
            Some("auth-only") => release(gates, "healthy", Reply::Quota(FRESH_PERCENT)),
            _ => {}
        });

        let counts = probe_with(
            &fixture.backend,
            &fixture.targets,
            &state_file,
            &mut state,
            Some(&mut out),
            &mut |_| {},
        )
        .expect("probe");

        assert_eq!(counts, (1, 3));
        assert_eq!(
            out.reported_ids(),
            ["panic", "error", "auth-only", "healthy"]
        );
        assert!(out.lines[0].contains("probe worker panicked"));
        let saved = fixture.load();
        for name in ["auth-only", "error", "panic"] {
            assert_eq!(remaining(&saved, name), Some(PRIOR_PERCENT), "{name}");
            let status = saved.status_for(&id(name)).expect("status");
            assert!(status.last_probe_error.is_some(), "{name}");
        }
        assert_eq!(state, saved);
    }

    #[test]
    fn progress_carries_the_saved_state_while_other_accounts_are_pending() {
        let fixture = Fixture::new(&["slow", "fast"]);
        let mut state = RuntimeState::default();
        let gates = &fixture.gates;
        release(gates, "fast", Reply::Quota(FRESH_PERCENT));
        let mut seen = Vec::new();

        probe_with(
            &fixture.backend,
            &fixture.targets,
            &fixture.state_file(),
            &mut state,
            None,
            &mut |progress| {
                seen.push((
                    progress.account_id.clone(),
                    progress.completed,
                    progress.total,
                    progress.state.statuses.len(),
                ));
                if progress.completed == 1 {
                    assert_eq!(*progress.state, fixture.load());
                    release(gates, "slow", Reply::Quota(FRESH_PERCENT));
                }
            },
        )
        .expect("probe");

        assert_eq!(seen, [(id("fast"), 1, 2, 1), (id("slow"), 2, 2, 2)]);
    }

    #[test]
    fn newer_reading_saved_by_another_process_is_not_overwritten() {
        let fixture = Fixture::new(&["first", "stale"]);
        let mut state = RuntimeState::default();
        let state_file = fixture.state_file();
        let gates = &fixture.gates;
        release(gates, "first", Reply::Quota(FRESH_PERCENT));
        let mut out = LineHook::new(|line| {
            if line.starts_with("first: ok") {
                RuntimeState::update_locked(&state_file, |st| {
                    let status = st.status_for_mut(&id("stale"));
                    status.windows = vec![window(Some(PRIOR_PERCENT))];
                    status.last_probed_at = Some(Utc::now() + NEWER_READING_LEAD);
                })
                .expect("save newer reading");
                release(gates, "stale", Reply::Quota(FRESH_PERCENT));
            }
        });

        let mut measured = RuntimeState::default();

        let counts = probe_with(
            &fixture.backend,
            &fixture.targets,
            &state_file,
            &mut state,
            Some(&mut out),
            &mut |progress| measured.statuses.extend(progress.measured.cloned()),
        )
        .expect("probe");

        assert_eq!(counts, (1, 0));
        assert_eq!(out.reported_ids(), ["first"]);
        // Routing gets what this run measured, not the other process's reading.
        assert_eq!(remaining(&measured, "stale"), Some(FRESH_PERCENT));
        assert_eq!(remaining(&state, "stale"), Some(PRIOR_PERCENT));
        assert_eq!(remaining(&fixture.load(), "stale"), Some(PRIOR_PERCENT));
    }

    #[test]
    fn cleared_cooldowns_are_notified_once_each() {
        let fixture = Fixture::new(&["cleared", "cooling"]);
        let now = Utc::now();
        let mut state = fixture.seed(|st| {
            let status = st.status_for_mut(&id("cleared"));
            status.set_cooldown(cooldown("alpha", now - COOLDOWN_OFFSET));
            status.set_cooldown(cooldown("beta", now - COOLDOWN_OFFSET));
            st.status_for_mut(&id("cooling"))
                .set_cooldown(cooldown("alpha", now + COOLDOWN_OFFSET));
        });
        release(&fixture.gates, "cleared", Reply::Quota(FRESH_PERCENT));
        release(&fixture.gates, "cooling", Reply::Quota(FRESH_PERCENT));

        probe_with(
            &fixture.backend,
            &fixture.targets,
            &fixture.state_file(),
            &mut state,
            None,
            &mut |_| {},
        )
        .expect("probe");

        let mut notified = fixture.backend.notified.lock().expect("lock").clone();
        notified.sort();
        assert_eq!(
            notified,
            [
                (id("cleared"), "alpha".parse().expect("bucket")),
                (id("cleared"), "beta".parse().expect("bucket")),
            ]
        );
    }

    #[test]
    fn failed_save_is_reported_and_other_results_are_still_saved() {
        let fixture = Fixture::new(&["before", "unsaved", "after"]);
        let mut state = fixture.seed(|st| {
            st.status_for_mut(&id("unsaved"))
                .set_cooldown(cooldown("alpha", Utc::now() - COOLDOWN_OFFSET));
        });
        let state_file = fixture.state_file();
        let backup = fixture.dir.path().join("state.backup");
        let gates = &fixture.gates;
        release(gates, "before", Reply::Quota(FRESH_PERCENT));
        let mut out = LineHook::new(|line| match line.split(':').next() {
            Some("before") => {
                // A directory in place of the state file makes the next load fail.
                fs::rename(&state_file, &backup).expect("set state aside");
                fs::create_dir(&state_file).expect("block state path");
                release(gates, "unsaved", Reply::Quota(FRESH_PERCENT));
            }
            Some("unsaved") => {
                fs::remove_dir(&state_file).expect("unblock state path");
                fs::rename(&backup, &state_file).expect("restore state");
                release(gates, "after", Reply::Quota(FRESH_PERCENT));
            }
            _ => {}
        });

        let error = probe_with(
            &fixture.backend,
            &fixture.targets,
            &state_file,
            &mut state,
            Some(&mut out),
            &mut |_| {},
        )
        .expect_err("a lost result must fail the run");

        assert!(error.to_string().contains("failed to save"), "{error:#}");
        assert_eq!(out.reported_ids(), ["before", "unsaved", "after"]);
        assert!(out.lines[1].contains("was not saved"), "{:?}", out.lines);
        let saved = fixture.load();
        for name in ["before", "after"] {
            assert_eq!(remaining(&saved, name), Some(FRESH_PERCENT), "{name}");
        }
        let unsaved = saved.status_for(&id("unsaved")).expect("seeded status");
        assert_eq!(unsaved.windows, Vec::new());
        assert_eq!(*fixture.backend.notified.lock().expect("lock"), Vec::new());
        assert_eq!(state, saved);
    }

    #[test]
    fn interrupt_keeps_saved_results_and_leaves_stopped_accounts_untouched() {
        let fixture = Fixture::new(&["done", "stopped", "stopped-auth"]);
        let mut state = fixture.seed(|st| seed_prior_windows(st, &["stopped", "stopped-auth"]));
        let before = state.clone();
        let state_file = fixture.state_file();
        let gates = &fixture.gates;
        let backend = &fixture.backend;
        release(gates, "done", Reply::Quota(FRESH_PERCENT));
        let mut out = LineHook::new(|line| {
            if line.starts_with("done: ok") {
                backend.interrupted.store(true, Ordering::SeqCst);
                release(gates, "stopped", Reply::Error);
                release(gates, "stopped-auth", Reply::AuthOnly);
            }
        });

        let error = probe_with(
            backend,
            &fixture.targets,
            &state_file,
            &mut state,
            Some(&mut out),
            &mut |_| {},
        )
        .expect_err("an interrupted run must not look complete");

        assert!(error.to_string().contains("interrupted"), "{error:#}");
        assert_eq!(out.reported_ids(), ["done"]);
        let saved = fixture.load();
        assert_eq!(remaining(&saved, "done"), Some(FRESH_PERCENT));
        for name in ["stopped", "stopped-auth"] {
            assert_eq!(saved.status_for(&id(name)), before.status_for(&id(name)));
        }
    }
}
