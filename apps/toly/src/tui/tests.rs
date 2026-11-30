use super::probe::{PendingProbe, sync_dashboard_state};
use crate::probing::ProbeProgress;
use chrono::Utc;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use toly_core::AccountId;
use toly_store::RuntimeState;

/// Upper bound on the gated probe, so a regression fails instead of hanging.
const PROBE_GATE_TIMEOUT: Duration = Duration::from_secs(10);

#[test]
fn the_interface_shows_each_probe_result_before_the_run_finishes() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let state_file = dir.path().join("state.json");
    let account_id: AccountId = "fast".parse().expect("account id");
    let (reported_sender, reported) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    let worker_state_file = state_file.clone();
    let worker_account = account_id.clone();
    let probe = Arc::new(
        move |state: &mut RuntimeState, on_result: &mut dyn FnMut(&ProbeProgress<'_>)| {
            let (saved, ()) = RuntimeState::update_locked(&worker_state_file, |saved| {
                saved.status_for_mut(&worker_account).last_probed_at = Some(Utc::now());
            })?;
            *state = saved;
            on_result(&ProbeProgress {
                account_id: &worker_account,
                completed: 1,
                total: 2,
                state,
                measured: None,
            });
            reported_sender.send(()).expect("report");
            gate.lock()
                .expect("gate lock")
                .recv_timeout(PROBE_GATE_TIMEOUT)?;
            Ok("Probe complete".to_owned())
        },
    );
    let mut runtime_state = RuntimeState::default();
    let mut pending = Some(PendingProbe::start(probe, runtime_state.clone()));
    let mut last_seen_mtime = None;
    let mut status = String::new();
    reported
        .recv_timeout(PROBE_GATE_TIMEOUT)
        .expect("first result");

    sync_dashboard_state(
        &mut pending,
        &mut runtime_state,
        &state_file,
        &mut last_seen_mtime,
        &mut status,
    );

    assert!(runtime_state.status_for(&account_id).is_some());
    let running = pending.as_ref().expect("probe still running");
    assert_eq!(
        running.status_line('*'),
        "* Probing accounts (1/2, last: fast)"
    );

    release.send(()).expect("release probe");
    let deadline = std::time::Instant::now() + PROBE_GATE_TIMEOUT;
    while pending.is_some() {
        assert!(std::time::Instant::now() < deadline, "probe did not finish");
        sync_dashboard_state(
            &mut pending,
            &mut runtime_state,
            &state_file,
            &mut last_seen_mtime,
            &mut status,
        );
        std::thread::yield_now();
    }
    assert_eq!(status, "Probe complete");
}
