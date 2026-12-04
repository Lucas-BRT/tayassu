//! End-to-end verification of grouped telemetry analytics, statusline warnings,
//! adaptive autocompact injection, and real PTY (`vt100`) TUI interaction in RAM.

use crate::support::*;
use chrono::{TimeDelta, TimeZone, Utc};
use std::fs;
use toly_core::{
    AccountId, AutocompactMode, ContextOccupancy, ProviderKind, SessionTelemetrySummary, TokenUsage,
};
use toly_store::{
    AppConfig, CompactionEventRecord, TelemetryAggregateReport, TelemetryGroupBy, TelemetryStore,
};

fn write_config(env: &TestEnv, config: &AppConfig) {
    let dir = env.dir.path().join("config/toly");
    fs::create_dir_all(&dir).expect("config dir");
    config
        .save_atomic(&dir.join("config.toml"))
        .expect("write config.toml");
}

fn load_config(env: &TestEnv) -> AppConfig {
    let path = env.dir.path().join("config/toly/config.toml");
    AppConfig::load(&path).expect("load config.toml")
}

fn seed_store(env: &TestEnv) -> TelemetryStore {
    let mut store = TelemetryStore::default();
    let claude_acc: AccountId = "claude-main".parse().expect("id");
    let codex_acc: AccountId = "codex-work".parse().expect("id");
    let day1 = Utc.with_ymd_and_hms(2026, 11, 30, 15, 0, 0).unwrap();
    let day2 = Utc.with_ymd_and_hms(2026, 12, 2, 18, 0, 0).unwrap();

    let mut s1 = SessionTelemetrySummary {
        session_id: "ses-c1".to_owned(),
        model: Some("claude-opus-5-5".to_owned()),
        reported_cost_usd: Some(0.50),
        ..SessionTelemetrySummary::default()
    };
    s1.record_turn(
        Some(day1),
        TokenUsage {
            uncached_input: 10_000,
            cache_read: 500_000,
            cache_write_5m: 50_000,
            output: 5_000,
            ..TokenUsage::default()
        },
        Some(ContextOccupancy {
            context_tokens: 140_000,
            context_window: Some(1_000_000),
        }),
    );
    store.record_session_snapshot(&claude_acc, ProviderKind::Claude, &s1, day1);

    let mut s2 = SessionTelemetrySummary {
        session_id: "ses-x1".to_owned(),
        model: Some("gpt-5.3-codex".to_owned()),
        ..SessionTelemetrySummary::default()
    };
    s2.record_turn(
        Some(day2),
        TokenUsage {
            uncached_input: 20_000,
            cache_read: 400_000,
            cache_write_5m: 20_000,
            output: 4_000,
            ..TokenUsage::default()
        },
        Some(ContextOccupancy {
            context_tokens: 180_000,
            context_window: Some(400_000),
        }),
    );
    store.record_session_snapshot(&codex_acc, ProviderKind::Codex, &s2, day2);

    store.record_compaction_event(CompactionEventRecord {
        timestamp: day1,
        account_id: claude_acc,
        provider: ProviderKind::Claude,
        model: Some("claude-opus-5-5".to_owned()),
        session_id: "ses-c1".to_owned(),
        mode: AutocompactMode::Adaptive,
        context_tokens: 140_000,
        context_window: Some(1_000_000),
        decision: "triggered".to_owned(),
        expected_delta_units: 60_000.0,
        estimated_savings_usd: Some(0.24),
        break_even_turns: Some(4.0),
        cache_cold: false,
        external_triggered: true,
    });
    store.record_compaction_event(CompactionEventRecord {
        timestamp: day2,
        account_id: codex_acc,
        provider: ProviderKind::Codex,
        model: Some("gpt-5.3-codex".to_owned()),
        session_id: "ses-x1".to_owned(),
        mode: AutocompactMode::Observe,
        context_tokens: 180_000,
        context_window: Some(400_000),
        decision: "compact".to_owned(),
        expected_delta_units: 30_000.0,
        estimated_savings_usd: Some(0.06),
        break_even_turns: Some(5.0),
        cache_cold: false,
        external_triggered: false,
    });

    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("state dir");
    let raw = serde_json::to_string_pretty(&store).expect("json store");
    fs::write(state_dir.join("telemetry.json"), raw).expect("write telemetry.json");
    store
}

fn write_claude_transcript(
    env: &TestEnv,
    account: &str,
    session_name: &str,
    model: &str,
    cache_read: u64,
    uncached_input: u64,
) {
    let dir = env
        .dir
        .path()
        .join("data/toly/profiles/claude")
        .join(account)
        .join("projects/work");
    fs::create_dir_all(&dir).expect("projects dir");
    let ts = (Utc::now() - TimeDelta::seconds(30)).to_rfc3339();
    let line = format!(
        r#"{{"timestamp":"{ts}","message":{{"model":"{model}","usage":{{"input_tokens":{uncached_input},"cache_creation_input_tokens":500,"cache_read_input_tokens":{cache_read},"output_tokens":300,"cache_creation":{{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":500}}}}}}}}"#
    );
    fs::write(
        dir.join(format!("{session_name}.jsonl")),
        format!("{line}\n"),
    )
    .expect("write jsonl");
}

#[test]
fn cli_telemetry_group_by_all_dimensions_and_json_round_trip() {
    let env = TestEnv::new();
    seed_store(&env);

    for (dim, expected_enum, expected_key) in [
        ("provider", TelemetryGroupBy::Provider, "claude"),
        ("account", TelemetryGroupBy::Account, "claude-main"),
        ("model", TelemetryGroupBy::Model, "claude/claude-opus-5-5"),
        ("day", TelemetryGroupBy::Day, "2026-11-30"),
        ("month", TelemetryGroupBy::Month, "2026-11"),
        ("mode", TelemetryGroupBy::Mode, "adaptive"),
    ] {
        let json_out = env.run_ok(&["telemetry", "--group-by", dim, "--json"]);
        let report: TelemetryAggregateReport =
            serde_json::from_str(&json_out).expect("deserialize grouped json in RAM");
        assert_eq!(report.group_by, expected_enum);
        assert!(
            report.groups.iter().any(|g| g.key == expected_key),
            "missing `{expected_key}` in {dim}: {:?}",
            report.groups
        );
        assert!(report.totals.total_saved_usd() > 0.0);

        let table_out = env.run_ok(&["telemetry", "--group-by", dim]);
        assert!(
            table_out.contains(&format!("Grouped by: {dim}")),
            "{table_out}"
        );
        assert!(table_out.contains(expected_key), "{table_out}");
        assert!(table_out.contains("TOTAL"), "{table_out}");
    }
}

#[test]
fn cli_telemetry_group_by_auto_scans_missing_store_from_profile_logs() {
    let env = TestEnv::new();
    env.run_ok(&["add", "claude", "claude-live", "--no-login"]);
    write_claude_transcript(
        &env,
        "claude-live",
        "ses-live",
        "claude-sonnet-5-5",
        80_000,
        1_000,
    );

    let telemetry_file = env.dir.path().join("state/toly/telemetry.json");
    assert!(!telemetry_file.exists());

    let out = env.run_ok(&["telemetry", "--group-by", "model"]);
    assert!(out.contains("claude/claude-sonnet-5-5"), "{out}");
    assert!(out.contains("TOTAL"), "{out}");
    assert!(telemetry_file.exists());
}

use std::fmt::Write as _;

fn write_claude_transcript_turns(
    env: &TestEnv,
    account: &str,
    session_name: &str,
    model: &str,
    turns: &[(u64, u64)],
) {
    let dir = env
        .dir
        .path()
        .join("data/toly/profiles/claude")
        .join(account)
        .join("projects/work");
    fs::create_dir_all(&dir).expect("projects dir");
    let total = turns.len();
    let mut body = String::new();
    for (idx, &(cache_read, uncached_input)) in turns.iter().enumerate() {
        let delta = i64::try_from(total - 1 - idx).unwrap_or(i64::MAX);
        let ts = (Utc::now() - TimeDelta::seconds(30 + delta * 30)).to_rfc3339();
        let _ = writeln!(
            body,
            r#"{{"timestamp":"{ts}","message":{{"model":"{model}","usage":{{"input_tokens":{uncached_input},"cache_creation_input_tokens":500,"cache_read_input_tokens":{cache_read},"output_tokens":300,"cache_creation":{{"ephemeral_1h_input_tokens":0,"ephemeral_5m_input_tokens":500}}}}}}}}"#
        );
    }
    fs::write(dir.join(format!("{session_name}.jsonl")), body).expect("write jsonl");
}

#[test]
fn cli_statusline_json_surfaces_compact_warning_and_metric_toggles() {
    let env = TestEnv::new();
    env.run_ok(&["add", "claude", "claude-sl", "--no-login"]);
    env.run_ok(&["config", "set", "statusline-enabled", "on"]);
    env.run_ok(&["config", "set", "statusline-telemetry", "on"]);
    env.run_ok(&["config", "set", "statusline-metric-compact-advice", "on"]);

    let mut cfg = load_config(&env);
    cfg.autocompact.mode = AutocompactMode::Observe;
    cfg.autocompact.hide_defer_advice = true;
    cfg.autocompact.payback_turns = 16;
    write_config(&env, &cfg);

    let read_joined = |env: &TestEnv| -> String {
        let raw = env.run_ok(&["__statusline-json", "claude-sl"]);
        let val: serde_json::Value = serde_json::from_str(&raw).expect("statusline json");
        val["segments"]
            .as_array()
            .expect("segments")
            .iter()
            .filter_map(|seg| seg["text"].as_str())
            .collect::<Vec<_>>()
            .join(" ")
    };

    // 1. Single-turn session lacks conservative history -> compaction advice suppressed by default.
    write_claude_transcript(
        &env,
        "claude-sl",
        "ses-warn",
        "claude-sonnet-5-5",
        249_000,
        1_000,
    );
    let single_turn = read_joined(&env);
    assert!(single_turn.contains("cache "), "{single_turn}");
    assert!(single_turn.contains("context "), "{single_turn}");
    assert!(
        !single_turn.contains("consider compacting"),
        "{single_turn}"
    );
    assert!(!single_turn.contains("compact skipped"), "{single_turn}");

    // 2. Multi-turn session with strong conservative evidence surfaces plain compaction advice only.
    let multi_turns: Vec<(u64, u64)> = (0..12).map(|idx| (25_000 + idx * 25_000, 1_000)).collect();
    write_claude_transcript_turns(
        &env,
        "claude-sl",
        "ses-warn",
        "claude-sonnet-5-5",
        &multi_turns,
    );
    let joined_warn = read_joined(&env);
    assert!(joined_warn.contains("cache "), "{joined_warn}");
    assert!(joined_warn.contains("consider compacting"), "{joined_warn}");
    assert!(!joined_warn.contains("+$"), "{joined_warn}");
    assert!(!joined_warn.contains("N*="), "{joined_warn}");
    assert!(!joined_warn.contains("est. ~"), "{joined_warn}");
    assert!(!joined_warn.contains("break-even ~"), "{joined_warn}");
    assert!(!joined_warn.contains("tokens "), "{joined_warn}");

    // 3. Explicit advanced opt-ins surface savings, break-even, diagnostics, and token breakdown.
    env.run_ok(&["config", "set", "statusline-compact-savings", "on"]);
    env.run_ok(&["config", "set", "statusline-compact-break-even", "on"]);
    env.run_ok(&["config", "set", "statusline-compact-diagnostics", "on"]);
    env.run_ok(&["config", "set", "statusline-metric-tokens", "on"]);
    let advanced = read_joined(&env);
    assert!(
        advanced.contains("consider compacting (est. ~"),
        "{advanced}"
    );
    assert!(advanced.contains("break-even ~"), "{advanced}");
    assert!(advanced.contains("cache warm)"), "{advanced}");
    assert!(advanced.contains("tokens read "), "{advanced}");
    assert!(!advanced.contains("+$"), "{advanced}");

    // 4. Toggle off `cache` (`hit`) metric via alias; compaction advice stays visible.
    env.run_ok(&["config", "set", "statusline-metric-cache", "off"]);
    env.run_ok(&["config", "set", "statusline-compact-diagnostics", "off"]);
    let no_cache = read_joined(&env);
    assert!(!no_cache.contains("cache "), "{no_cache}");
    assert!(no_cache.contains("consider compacting"), "{no_cache}");

    // 5. Low context 30k causes BRT Defer -> hidden cleanly when diagnostics are off.
    write_claude_transcript(
        &env,
        "claude-sl",
        "ses-warn",
        "claude-sonnet-5-5",
        29_000,
        1_000,
    );
    let joined_defer = read_joined(&env);
    assert!(!joined_defer.contains("compact"), "{joined_defer}");
}

#[cfg(unix)]
#[test]
fn cli_run_adaptive_injects_observed_autocompact_window() {
    let env = TestEnv::new();
    let mock = env.write_mock_script(
        "mock-claude.sh",
        "#!/bin/sh\nif [ \"$1\" = '--version' ]; then echo '2.1.335 (Claude Code)'; exit; fi\nprintf 'ARGS: %s\\n' \"$*\"\n",
    );
    env.run_ok(&[
        "add",
        "claude",
        "claude-adapt",
        "--no-login",
        "--binary",
        &mock,
    ]);

    let mut cfg = load_config(&env);
    cfg.autocompact.mode = AutocompactMode::Adaptive;
    cfg.autocompact.payback_turns = 40;
    write_config(&env, &cfg);

    // Observed 200k window on claude/claude-opus-5-5 caps `--autocompact` below 184k (92% of 200k).
    let acc_id: AccountId = "claude-adapt".parse().expect("id");
    let mut store = TelemetryStore::default();
    let mut ses = SessionTelemetrySummary {
        session_id: "ses-obs".to_owned(),
        model: Some("claude-opus-5-5".to_owned()),
        native_compactions: [70_000, 80_000]
            .into_iter()
            .map(
                |residual_tokens| toly_core::telemetry::NativeCompactionObservation {
                    model: "claude-opus-5-5".to_owned(),
                    cli_version: "2.1.335".to_owned(),
                    context_window: 200_000,
                    residual_tokens,
                    turn_growth_tokens: 10_000,
                },
            )
            .collect(),
        ..SessionTelemetrySummary::default()
    };
    ses.record_turn(
        Some(Utc::now()),
        TokenUsage {
            uncached_input: 1_000,
            cache_read: 50_000,
            output: 200,
            ..TokenUsage::default()
        },
        Some(ContextOccupancy {
            context_tokens: 90_000,
            context_window: Some(200_000),
        }),
    );
    store.record_session_snapshot(&acc_id, ProviderKind::Claude, &ses, Utc::now());
    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("state dir");
    fs::write(
        state_dir.join("telemetry.json"),
        serde_json::to_string_pretty(&store).expect("json"),
    )
    .expect("write telemetry.json");

    let out = env.run_ok(&["run", "claude-adapt", "--", "--model", "claude-opus-5-5"]);
    assert!(out.contains("--autocompact "), "{out}");
    let tokens: u64 = out
        .split_whitespace()
        .skip_while(|tok| *tok != "--autocompact")
        .nth(1)
        .and_then(|val| val.parse().ok())
        .expect("autocompact threshold arg");
    assert!(
        (110_000..=184_000).contains(&tokens),
        "expected calibrated 200k window threshold, got {tokens} in `{out}`"
    );
}

#[cfg(unix)]
fn write_codex_rollout(
    env: &TestEnv,
    account: &str,
    session_stem: &str,
    model: &str,
    input_tokens: u64,
) {
    let dir = env
        .dir
        .path()
        .join("data/toly/profiles/codex")
        .join(account)
        .join("sessions/2026/12/02");
    fs::create_dir_all(&dir).expect("codex sessions dir");
    let ts = (Utc::now() - TimeDelta::seconds(30)).to_rfc3339();
    let cached = input_tokens.saturating_sub(20_000);
    let line = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","model":"{model}","info":{{"total_token_usage":{{"total_tokens":{input_tokens}}},"last_token_usage":{{"input_tokens":{input_tokens},"cached_input_tokens":{cached},"cache_write_input_tokens":0,"output_tokens":500}},"model_context_window":400000}}}}}}"#
    );
    fs::write(
        dir.join(format!("{session_stem}.jsonl")),
        format!("{line}\n"),
    )
    .expect("write codex rollout");
}

#[cfg(unix)]
#[test]
fn cli_run_codex_adaptive_and_observe_resume_without_rpc() {
    let env = TestEnv::new();
    let mock = env.write_mock_script(
        "mock-codex.sh",
        "#!/bin/sh\n\
if [ \"$1\" = \"app-server\" ]; then\n\
  touch \"$0.rpc\"\n\
  exit 1\n\
fi\n\
printf 'CODEX_RESUMED:%s\\n' \"$*\"\n",
    );
    env.run_ok(&["add", "codex", "codex-rpc", "--no-login", "--binary", &mock]);
    write_codex_rollout(&env, "codex-rpc", "ses-codex-1", "gpt-5.3-codex", 300_000);

    // 1. Observe mode evaluates BRT and records advisory without running app-server RPC.
    let mut cfg = load_config(&env);
    cfg.autocompact.mode = AutocompactMode::Observe;
    write_config(&env, &cfg);

    let obs_out = env.run_ok(&["run", "codex-rpc", "--resume", "ses-codex-1"]);
    assert!(obs_out.contains("CODEX_RESUMED:"), "{obs_out}");

    let telemetry_path = env.dir.path().join("state/toly/telemetry.json");
    let store_obs = TelemetryStore::load(&telemetry_path).expect("load telemetry store");
    assert_eq!(store_obs.compaction_events.len(), 1);
    assert_eq!(store_obs.compaction_events[0].decision, "compact");
    assert!(!store_obs.compaction_events[0].external_triggered);

    // Adaptive mode also leaves execution to the provider's native compaction.
    cfg.autocompact.mode = AutocompactMode::Adaptive;
    write_config(&env, &cfg);

    let adapt_out = env.run_ok(&["run", "codex-rpc", "--resume", "ses-codex-1"]);
    assert!(adapt_out.contains("CODEX_RESUMED:"), "{adapt_out}");

    let store_adapt = TelemetryStore::load(&telemetry_path).expect("load telemetry store");
    assert_eq!(store_adapt.compaction_events.len(), 2);
    let last_ev = store_adapt.compaction_events.last().expect("event");
    assert_eq!(last_ev.decision, "compact");
    assert!(!last_ev.external_triggered);
    assert!(!std::path::Path::new(&format!("{mock}.rpc")).exists());
    assert!(
        !adapt_out.contains("model_auto_compact_token_limit"),
        "{adapt_out}"
    );
    assert!(last_ev.estimated_savings_usd.is_some_and(|u| u > 0.0));
}

#[cfg(unix)]
struct PtyDashHarness {
    master: Box<dyn portable_pty::MasterPty + Send>,
    writer: Box<dyn std::io::Write + Send>,
    child: Box<dyn portable_pty::Child + Send + Sync>,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    parser: vt100::Parser,
}

#[cfg(unix)]
impl PtyDashHarness {
    fn spawn(env: &TestEnv, cols: u16, rows: u16) -> Option<Self> {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        use std::io::Read;
        use std::sync::mpsc;

        let pair = match native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(pair) => pair,
            Err(err) if err.to_string().contains("Permission denied") => return None,
            Err(err) => panic!("openpty failed: {err}"),
        };

        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_toly"));
        cmd.arg("dash");
        cmd.cwd(env.dir.path());
        cmd.env("PATH", "/usr/bin:/bin");
        cmd.env("HOME", env.dir.path().join("home"));
        cmd.env("XDG_CONFIG_HOME", env.dir.path().join("config"));
        cmd.env("XDG_STATE_HOME", env.dir.path().join("state"));
        cmd.env("XDG_DATA_HOME", env.dir.path().join("data"));
        cmd.env("TOLY_NO_UPDATE_CHECK", "1");
        cmd.env("TERM", "xterm-256color");
        cmd.env("LANG", "C.UTF-8");
        for var in [
            "TOLY_HOST_HOME",
            "TOLY_HOST_CONFIG_FILE",
            "TOLY_HOST_STATE_FILE",
            "TOLY_HOST_TELEMETRY_FILE",
            "TOLY_HOST_PROFILES_DIR",
        ] {
            cmd.env_remove(var);
        }

        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer = pair.master.take_writer().expect("pty writer");
        let child = pair.slave.spawn_command(cmd).expect("spawn toly dash");
        drop(pair.slave);

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        Some(Self {
            master: pair.master,
            writer,
            child,
            rx,
            parser: vt100::Parser::new(rows, cols, 0),
        })
    }

    fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).expect("write pty");
        self.writer.flush().expect("flush pty");
    }

    fn wait_all(&mut self, needles: &[&str]) -> String {
        use std::time::{Duration, Instant};

        let deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < deadline {
            while let Ok(bytes) = self.rx.try_recv() {
                self.parser.process(&bytes);
            }
            let screen = self.parser.screen().contents();
            if needles.iter().all(|needle| screen.contains(needle)) {
                return screen;
            }
            if let Ok(bytes) = self.rx.recv_timeout(Duration::from_millis(40)) {
                self.parser.process(&bytes);
            }
        }
        panic!(
            "timed out waiting for {needles:?} in RAM screen:\n{}",
            self.parser.screen().contents()
        );
    }

    fn wait_for(&mut self, needle: &str) -> String {
        self.wait_all(&[needle])
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.master
            .resize(portable_pty::PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("resize pty");
        self.parser.set_size(rows, cols);
    }

    fn finish(mut self) -> portable_pty::ExitStatus {
        drop(self.writer);
        drop(self.master);
        self.child.wait().expect("wait child")
    }
}

#[cfg(unix)]
#[test]
fn pty_vt100_dash_navigates_captured_analytics_resizes_and_opens_settings_in_ram() {
    let env = TestEnv::new();
    env.run_ok(&["add", "claude", "claude-main", "--no-login"]);
    seed_store(&env);

    let Some(mut tui) = PtyDashHarness::spawn(&env, 80, 24) else {
        return;
    };
    tui.wait_for("claude-main");

    // 1. Open Telemetry screen via palette and toggle Live -> Captured.
    tui.send(b"/telemetry\r");
    tui.wait_all(&["Telemetry", "v captured"]);
    tui.send(b"v");
    tui.wait_all(&["CAPTURED", "[provider]", "Est. savings & spend", "v live"]);

    // 2. Cycle group dimensions (g -> account, Tab x2 -> day).
    tui.send(b"g");
    tui.wait_for("[account]");
    tui.send(b"\t\t");
    tui.wait_all(&["[day]", "2026-11-30"]);

    // 3. Resize PTY + vt100 parser to split-pane width (128x38) and wait for wide split render.
    tui.resize(128, 38);
    tui.send(b"r");
    tui.wait_all(&["[2026-11-30]", "Daily trend", "Est. savings & spend"]);

    // 4. Return to Home, open Settings -> autocompact tab -> edit mode, then quit via `/quit`.
    tui.send(b"\x1b");
    tui.wait_all(&["claude-main", "press Tab to search, / for commands"]);
    tui.send(b"/settings\r");
    tui.wait_all(&["Settings", "[interface]"]);
    tui.send(b"\t\t\t");
    tui.wait_all(&["[autocompact]", "[view preview]"]);

    tui.send(b"\r");
    tui.wait_for("adaptive");
    tui.send(b"j\r");
    tui.wait_for("observe");

    tui.send(b"\x1b");
    tui.wait_all(&["claude-main", "press Tab to search, / for commands"]);
    tui.send(b"/quit\r");

    let status = tui.finish();
    assert!(status.success(), "toly dash exited with {status:?}");
    assert_eq!(load_config(&env).autocompact.mode, AutocompactMode::Observe);
}

#[test]
fn cli_telemetry_calibrate_rejects_missing_account_before_apply() {
    let env = TestEnv::new();
    env.run_ok(&["add", "claude", "claude-main", "--no-login"]);

    let mut cfg = load_config(&env);
    cfg.autocompact.preset = toly_core::AutocompactPreset::Economic;
    write_config(&env, &cfg);

    let output = env.run_cli(&[
        "telemetry",
        "--calibrate",
        "--account",
        "nonexistent",
        "--preset",
        "focus",
        "--apply",
    ]);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("account 'nonexistent' not found"),
        "{stderr}"
    );

    // Neither config preset nor state.json `last_calibrated_at` was modified.
    assert_eq!(
        load_config(&env).autocompact.preset,
        toly_core::AutocompactPreset::Economic
    );
    let state_path = env.dir.path().join("state/toly/state.json");
    let state = toly_store::RuntimeState::load(&state_path).expect("load state");
    assert!(state.last_calibrated_at.is_none());
}

#[test]
fn cli_telemetry_calibrate_preserves_manual_overrides_on_low_data() {
    let env = TestEnv::new();
    env.run_ok(&["add", "claude", "claude-low", "--no-login"]);
    write_claude_transcript(
        &env,
        "claude-low",
        "ses-1",
        "claude-opus-4-6",
        20_000,
        1_000,
    );

    let mut cfg = load_config(&env);
    let manual = toly_core::ModelProfileOverride {
        mode: Some(AutocompactMode::Observe),
        warm_trigger_tokens: Some(95_000),
        cold_trigger_tokens: Some(85_000),
        auto_calibrated: false,
        ..toly_core::ModelProfileOverride::default()
    };
    cfg.autocompact
        .models
        .insert("claude/claude-opus-4-6".to_owned(), manual.clone());
    write_config(&env, &cfg);

    let out = env.run_ok(&["telemetry", "--calibrate", "--apply"]);
    assert!(out.contains("native (low data)"), "{out}");

    let reloaded = load_config(&env);
    assert_eq!(
        reloaded.autocompact.models.get("claude/claude-opus-4-6"),
        Some(&manual)
    );
}

#[test]
fn cli_telemetry_recovers_queued_ledger_entries_after_transient_failure() {
    let env = TestEnv::new();
    let mock = env.write_mock_script("mock-claude.sh", "#!/bin/sh\nexit 0\n");
    env.run_ok(&[
        "add",
        "claude",
        "claude-led",
        "--no-login",
        "--binary",
        &mock,
    ]);
    write_claude_transcript(
        &env,
        "claude-led",
        "ses-led",
        "claude-sonnet-4-6",
        40_000,
        1_000,
    );

    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("state dir");
    let ledger_dir = state_dir.join("telemetry-ledger");
    fs::write(&ledger_dir, b"blocker").expect("block ledger dir");

    // 1. First telemetry collection fails to write ledger and queues the entry in `telemetry.json`.
    let _ = env.run_ok(&["telemetry"]);
    let telemetry_file = state_dir.join("telemetry.json");
    let store_queued = TelemetryStore::load(&telemetry_file).expect("load telemetry.json");
    assert_ne!(store_queued.pending_ledger_entries.len(), 0);

    // 2. Doctor flags the queued recovery backlog as a warning.
    let doctor = env.run_ok(&["doctor"]);
    assert!(doctor.contains("awaiting recovery flush"), "{doctor}");

    // 3. Remove blocker and run telemetry again: queued entries flush to `telemetry-ledger/`.
    fs::remove_file(&ledger_dir).expect("remove blocker");
    let _ = env.run_ok(&["telemetry"]);
    let store_recovered = TelemetryStore::load(&telemetry_file).expect("reload telemetry.json");
    assert_eq!(store_recovered.pending_ledger_entries.len(), 0);
    let ledger = toly_store::TelemetryLedger::for_telemetry_file(&telemetry_file);
    assert_ne!(ledger.read_all().expect("read ledger").len(), 0);
}
