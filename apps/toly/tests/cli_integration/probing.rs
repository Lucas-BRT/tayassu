//! Reading quota, by probe and by status line.

use std::fs;
use std::process::Command;

#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::process::{Child, Stdio};
#[cfg(unix)]
use std::sync::mpsc;
#[cfg(unix)]
use std::time::Duration;

use crate::support::*;

/// Longest a test waits for a line before declaring the probe output stalled.
#[cfg(unix)]
const PROBE_LINE_TIMEOUT: Duration = Duration::from_secs(8);

/// A running `toly probe` over a fast account and one blocked until released.
#[cfg(unix)]
struct GatedProbe {
    env: TestEnv,
    child: Child,
    lines: mpsc::Receiver<String>,
}

#[cfg(unix)]
impl GatedProbe {
    /// File whose creation lets the slow provider answer.
    const RELEASE_FILE: &'static str = "release-slow";

    fn start() -> Self {
        let env = TestEnv::new();
        let quota = "printf 'Gemini Models\tWeekly Limit Remaining\t35%%\\n'\n";
        let fast = env.write_mock_script("agy-fast.sh", &format!("#!/bin/sh\n{quota}"));
        // The loop is bounded so a regression cannot leave the script running forever.
        let slow = env.write_mock_script(
            "agy-slow.sh",
            &format!(
                "#!/bin/sh\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 1500 ]; do sleep 0.01; i=$((i+1)); done\n{quota}",
                env.dir.path().join(Self::RELEASE_FILE).display()
            ),
        );
        // The slow account comes first, so configuration order cannot explain the result.
        env.run_ok(&["add", "agy", "slow", "--no-login", "--binary", &slow]);
        env.run_ok(&["add", "agy", "fast", "--no-login", "--binary", &fast]);

        let mut child = env
            .command()
            .arg("probe")
            .stdout(Stdio::piped())
            .spawn()
            .expect("spawn probe");
        let stdout = child.stdout.take().expect("probe stdout");
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self { env, child, lines }
    }

    fn next_line(&self) -> String {
        self.lines
            .recv_timeout(PROBE_LINE_TIMEOUT)
            .expect("probe output line")
    }

    /// Returns the persisted status of `account`, if any.
    fn saved_status(&self, account: &str) -> Option<serde_json::Value> {
        let path = self.env.dir.path().join("state/toly/state.json");
        let raw = fs::read_to_string(path).expect("read state");
        let state: serde_json::Value = serde_json::from_str(&raw).expect("state json");
        state["statuses"]
            .as_array()?
            .iter()
            .find(|status| status["account_id"] == account)
            .cloned()
    }

    /// Asserts that the fast account is reported and saved while the slow one is pending.
    fn assert_fast_confirmed_first(&mut self) {
        let line = self.next_line();
        assert!(line.starts_with("fast: ok"), "{line}");
        assert!(self.child.try_wait().expect("poll probe").is_none());
        let fast = self.saved_status("fast").expect("fast status saved");
        assert!(fast["last_probed_at"].is_string(), "{fast}");
        assert!(
            self.saved_status("slow")
                .is_none_or(|slow| slow["last_probed_at"].is_null())
        );
    }
}

#[cfg(unix)]
#[test]
fn live_probe_updates_buckets_and_routes_per_model_cooldown() {
    let env = TestEnv::new();

    let student_script = env.write_mock_script(
        "mock-agy-student.sh",
        "#!/usr/bin/env bash\ncat <<'EOF'\nQuota:\nGemini Models          Weekly Limit Remaining     43%  2099-12-03 06:02 -03\nGemini Models          Five Hour Limit Remaining  47%  2099-11-26 23:00 -03\nClaude and GPT models  Weekly Limit Remaining     50%  2099-12-03 16:38 -03\nClaude and GPT models  Five Hour Limit Remaining  0%   2099-11-26 21:38 -03\nEOF\n",
    );
    let pro_script = env.write_mock_script(
        "mock-agy-pro.sh",
        "#!/usr/bin/env bash\ncat <<'EOF'\nQuota:\nGemini Models          Weekly Limit Remaining     90%  2099-12-03 06:02 -03\nClaude and GPT models  Five Hour Limit Remaining  80%  2099-11-26 21:38 -03\nEOF\n",
    );

    env.run_ok(&[
        "add",
        "agy",
        "agy-student",
        "--no-login",
        "--priority",
        "10",
        "--binary",
        &student_script,
    ]);
    env.run_ok(&[
        "add",
        "agy",
        "agy-pro",
        "--no-login",
        "--priority",
        "20",
        "--binary",
        &pro_script,
    ]);

    let probe_out = env.run_ok(&["probe"]);
    assert!(probe_out.contains("agy-student: ok (4 windows, 1 active cooldowns)"));
    assert!(probe_out.contains("agy-pro: ok (2 windows, 0 active cooldowns)"));

    let status_out = env.run_ok(&["ls"]);
    assert!(status_out.contains("gemini:43%"));
    assert!(status_out.contains("claude:0%("));

    // Explicit priority policy keeps higher-priority agy-student.
    let gemini_run = env.run_ok(&[
        "run",
        "agy",
        "--model",
        "gemini",
        "--policy",
        "priority",
        "--dry-run",
    ]);
    assert!(gemini_run.contains("account: agy-student"));

    // Default policy is most-quota: agy-pro has more gemini quota left (90% vs 43%).
    let gemini_default = env.run_ok(&["run", "agy", "--model", "gemini", "--dry-run"]);
    assert!(gemini_default.contains("account: agy-pro"));

    // Claude bucket is at 0% on agy-student, so router must fail over to agy-pro.
    let claude_run = env.run_ok(&["run", "agy", "--model", "claude", "--dry-run"]);
    assert!(claude_run.contains("account: agy-pro"));
}

#[cfg(unix)]
#[test]
fn probe_records_the_claude_plan_usage_asked_for_as_data() {
    let env = TestEnv::new();
    let reply = |id: &str, body: &str| {
        format!(
            "read -r line\necho '{{\"type\":\"control_response\",\"response\":{{\"subtype\":\"success\",\"request_id\":\"{id}\",\"response\":{body}}}}}'\n"
        )
    };
    let usage = r#"{"rate_limits_available":true,"rate_limits":{"five_hour":{"utilization":25,"resets_at":"2099-01-01T00:00:00+00:00"},"seven_day":{"utilization":60,"resets_at":null}}}"#;
    let mock_claude = env.write_mock_script(
        "mock-claude.sh",
        &format!(
            "#!/usr/bin/env bash\nif [ \"$1\" = auth ]; then echo '{{\"loggedIn\":true}}'; exit; fi\n{}{}",
            reply("1", "{}"),
            reply("2", usage)
        ),
    );
    env.run_ok(&[
        "add",
        "claude",
        "claude-main",
        "--no-login",
        "--binary",
        &mock_claude,
    ]);

    let probe_out = env.run_ok(&["probe"]);

    assert!(
        probe_out.contains("claude-main: ok (3 windows, 0 active cooldowns)"),
        "{probe_out}"
    );
    let json: serde_json::Value =
        serde_json::from_str(&env.run_ok(&["ls", "--json"])).expect("valid json");
    let text = json.to_string();
    for expected in ["current session", "current week (all models)", "75", "40"] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
}

#[cfg(unix)]
#[test]
fn the_status_line_bridge_keeps_the_users_line_and_records_what_moved_forward() {
    let env = TestEnv::new();
    let agent = env.write_mock_script(
        "mock-claude.sh",
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > \"$HOME/../agent-args\"\n",
    );
    env.run_ok(&["add", "claude", "work", "--no-login", "--binary", &agent]);
    let settings = env.dir.path().join("home/.claude/settings.json");
    std::fs::create_dir_all(settings.parent().expect("parent")).expect("dir");
    std::fs::write(
        &settings,
        r#"{"statusLine":{"type":"command","command":"printf 'mine: '; wc -c","padding":2}}"#,
    )
    .expect("settings");
    let launched =
        || std::fs::read_to_string(env.dir.path().join("agent-args")).expect("agent arguments");

    env.run_ok(&["run", "claude", "--", "hello"]);
    assert_eq!(launched(), "hello\n", "off by default");

    env.run_ok(&["config", "set", "statusline-enabled", "on"]);
    env.run_ok(&["run", "claude", "--", "hello"]);
    let arguments = launched();
    let lines: Vec<_> = arguments.lines().collect();
    assert_eq!((lines[0], lines[2]), ("--settings", "hello"), "{arguments}");
    let added: serde_json::Value = serde_json::from_str(lines[1]).expect("json");
    assert_eq!(added["statusLine"]["padding"], 2);
    let command = added["statusLine"]["command"].as_str().expect("command");

    env.run_ok(&["run", "claude", "--", "--settings={}"]);
    assert_eq!(launched(), "--settings={}\n", "the user's settings win");

    let input = r#"{"cwd":"/nowhere","rate_limits":{"five_hour":{"used_percentage":30,"resets_at":4102444800}}}"#;
    let status_line = || {
        let mut shell = env.command_for("/bin/sh");
        let mut child = shell
            .env("NO_COLOR", "1")
            .args(["-c", command])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("spawn status line");
        let mut stdin = child.stdin.take().expect("stdin");
        std::io::Write::write_all(&mut stdin, input.as_bytes()).expect("input");
        drop(stdin);
        let output = child.wait_with_output().expect("output");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf8")
    };
    // The user's command got the whole input, and only its output is shown.
    assert_eq!(status_line().trim(), format!("mine: {}", input.len()));
    let saved = env.run_ok(&["ls", "--json"]);
    assert!(
        saved.contains("current session") && saved.contains("70"),
        "{saved}"
    );

    std::fs::remove_file(&settings).expect("remove");
    assert_eq!(status_line(), "work | 5h 70% left\n");
}

#[cfg(unix)]
#[test]
fn the_agy_status_line_bridge_lives_in_the_profile_only_while_wanted() {
    let env = TestEnv::new();
    // Runs the installed status line the way `agy` does, inside the launch environment.
    let agent = env.write_mock_script(
        "mock-agy.sh",
        r#"#!/bin/sh
cp "$HOME/.gemini/antigravity-cli/settings.json" "$TOLY_HOST_HOME/../during.json"
command=$(sed -n 's/.*"command": "\(.*\)",\{0,1\}$/\1/p' "$TOLY_HOST_HOME/../during.json")
printf '%s' '{"email":"someone@example.com","quota":{"gemini-5h":{"remaining_fraction":0.62,"reset_time":"2099-01-01T00:00:00Z"}}}' |
    sh -c "$command" > "$TOLY_HOST_HOME/../shown"
"#,
    );
    env.run_ok(&["add", "agy", "work", "--no-login", "--binary", &agent]);
    let profile = env
        .dir
        .path()
        .join("data/toly/profiles/agy/work/home/.gemini/antigravity-cli/settings.json");
    std::fs::create_dir_all(profile.parent().expect("parent")).expect("dir");
    std::fs::write(&profile, r#"{"theme":"dark"}"#).expect("settings");
    let read = |name: &str| std::fs::read_to_string(env.dir.path().join(name)).expect(name);
    let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).expect("json");
    let launch = || {
        let output = env
            .command()
            .env("GH_TOKEN", "unused")
            .env("NO_COLOR", "1")
            .args(["run", "agy"])
            .output()
            .expect("spawn toly");
        assert!(output.status.success(), "{output:?}");
    };

    env.run_ok(&["config", "set", "statusline-enabled", "on"]);
    launch();

    let during = json(&read("during.json"));
    assert_eq!(during["theme"], "dark");
    assert_eq!(during["statusLine"]["stack_with_default"], true);
    assert_eq!(read("shown"), "work | gemini 5h 62% left\n");
    let saved = env.run_ok(&["ls", "--json"]);
    assert!(saved.contains("gemini") && saved.contains("62"), "{saved}");
    assert!(!read("state/toly/state.json").contains("someone@"));

    env.run_ok(&["config", "set", "statusline-enabled", "off"]);
    std::fs::write(&agent, "#!/bin/sh\n").expect("quiet agent");
    launch();

    let after = std::fs::read_to_string(&profile).expect("settings");
    assert_eq!(json(&after), json(r#"{"theme":"dark"}"#));
}

#[cfg(unix)]
#[test]
fn probe_supports_claude_codex_copilot_and_opencode_in_parallel() {
    let env = TestEnv::new();

    let mock_claude = env.write_mock_script(
        "mock-claude.sh",
        "#!/usr/bin/env bash\necho '{\"loggedIn\":true,\"planTier\":\"pro\",\"loginExpiresAt\":\"2099-12-06T03:29:58.541Z\"}'\n",
    );
    let mock_codex = env.write_mock_script(
        "mock-codex.sh",
        "#!/usr/bin/env bash\necho 'Logged in using ChatGPT'\n",
    );
    let mock_opencode = env.write_mock_script(
        "mock-opencode.sh",
        "#!/usr/bin/env bash\ncat <<'EOF'\nGitHub Copilot  GitHub Copilot              stored\nGoogle          Google                      stored\nEOF\n",
    );

    env.run_ok(&[
        "add",
        "claude",
        "claude-main",
        "--no-login",
        "--binary",
        &mock_claude,
    ]);
    env.run_ok(&[
        "add",
        "codex",
        "codex-main",
        "--no-login",
        "--binary",
        &mock_codex,
    ]);
    env.run_ok(&[
        "add",
        "opencode",
        "opencode-main",
        "--no-login",
        "--binary",
        &mock_opencode,
    ]);
    env.run_ok(&["add", "copilot", "copilot-main", "--no-login"]);

    let copilot_cfg = env
        .dir
        .path()
        .join("data")
        .join("toly")
        .join("profiles")
        .join("copilot")
        .join("copilot-main")
        .join("config.json");
    fs::write(copilot_cfg, "{}").expect("seed copilot config");

    let probe_out = env.run_ok(&["probe"]);
    assert!(probe_out.contains("claude-main: ok (1 windows, 0 active cooldowns)"));
    assert!(probe_out.contains("codex-main: ok (1 windows, 0 active cooldowns)"));
    assert!(probe_out.contains("opencode-main: ok (2 windows, 0 active cooldowns)"));
    assert!(
        probe_out.contains("unable to verify Copilot authentication for account 'copilot-main'")
    );

    let status_out = env.run_ok(&["ls"]);
    assert!(status_out.contains("claude-main"));
    assert!(status_out.contains("LOGIN"));
    assert!(status_out.contains("ok            unknown"));
    assert!(status_out.contains("LAST PROBE (UTC)"));
}

/// A failing probe is something Toly logs, and its report says it without the log.
#[cfg(unix)]
#[test]
fn log_lines_appear_only_when_rust_log_asks_for_them() {
    let env = TestEnv::new();
    let failing = env.write_mock_script("mock-failing.sh", "#!/usr/bin/env bash\nexit 9\n");
    env.run_ok(&["add", "claude", "work", "--no-login", "--binary", &failing]);

    let quiet = env.run_cli(&["probe"]);
    let stderr = String::from_utf8_lossy(&quiet.stderr);
    assert!(!stderr.contains("WARN"), "{stderr}");
    let report = String::from_utf8_lossy(&quiet.stdout);
    assert!(report.contains("work: "), "{report}");

    let asked = env
        .command()
        .arg("probe")
        .env("RUST_LOG", "warn")
        .output()
        .expect("run toly");
    let stderr = String::from_utf8_lossy(&asked.stderr);
    assert!(stderr.contains("probe failed"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn failed_probe_does_not_report_login_ok_or_lose_the_account_id() {
    let env = TestEnv::new();
    let mock = env.write_mock_script(
        "codex.sh",
        "#!/bin/sh
printf 'Logged in using ChatGPT\n'
exit 7
",
    );
    env.run_ok(&["add", "codex", "work", "--no-login", "--binary", &mock]);
    let probe = env.run_ok(&["probe", "work"]);
    assert!(probe.contains("exit status: 7"));
    let status = env.run_ok(&["ls"]);
    assert!(status.contains("ERROR"));
    assert!(status.contains("unverified"));
    assert!(status.contains("toly doctor, then toly probe work"));

    env.write_mock_script(
        "codex.sh",
        "#!/bin/sh
printf 'Not logged in\n' >&2
exit 1
",
    );
    env.run_ok(&["probe", "work"]);
    let status = env.run_ok(&["ls"]);
    assert!(status.contains("AUTH"));
    assert!(status.contains("toly login work"));
    let automatic = env.run_cli(&["run", "codex", "--dry-run"]);
    assert!(!automatic.status.success());
    assert!(String::from_utf8_lossy(&automatic.stderr).contains("login required"));
    assert!(
        env.run_ok(&["run", "--account", "work", "--dry-run"])
            .contains("explicit account")
    );
}

#[cfg(unix)]
#[test]
fn agy_disabled_window_clears_previous_probe_cooldown_and_keeps_other_quota() {
    let env = TestEnv::new();
    let mock = env.write_mock_script(
        "agy.sh",
        "#!/bin/sh\nprintf 'Claude and GPT models\tFHour Limit Remaining\t0%%\t2099-01-01T00:00:00Z\n'\n",
    );
    env.run_ok(&["add", "agy", "agy-host", "--no-login", "--binary", &mock]);
    env.run_ok(&["probe", "agy-host"]);
    assert!(
        !env.run_cli(&["run", "agy", "--model", "claude", "--dry-run"])
            .status
            .success()
    );

    env.write_mock_script(
        "agy.sh",
        "#!/bin/sh\nprintf 'Claude and GPT models\tFHour Limit Remaining\tdisabled\nClaude and GPT models\tWeekly Limit Remaining\t35%%\n'\n",
    );
    assert!(env.run_ok(&["probe", "agy-host"]).contains("ok (1 windows"));
    assert!(env.run_ok(&["ls"]).contains("claude:35%"));
    assert!(
        env.run_ok(&["run", "agy", "--model", "claude", "--dry-run"])
            .contains("account: agy-host")
    );
}

#[test]
fn shared_token_does_not_confirm_two_copilot_profiles() {
    let env = TestEnv::new();
    let ids = ["copilot-work", "copilot-personal"];
    for id in ids {
        env.run_ok(&["add", "copilot", id, "--no-login", "--binary", "/bin/false"]);
    }
    let output = env
        .command()
        .env("GH_TOKEN", "synthetic")
        .arg("probe")
        .output()
        .expect("probe");
    assert!(output.status.success());
    let report = String::from_utf8(output.stdout).expect("text report");
    for id in ids {
        assert!(
            report.contains(&format!("account '{id}' (copilot) is not logged in")),
            "{report}"
        );
    }
}

#[cfg(unix)]
#[test]
fn failed_probe_keeps_cached_windows() {
    let env = TestEnv::new();
    let ok = env.write_mock_script(
        "mock-agy-ok.sh",
        "#!/usr/bin/env bash\ncat <<'EOF'\nQuota:\nGemini Models          Weekly Limit Remaining  43%  2099-12-03 06:02 -03\nEOF\n",
    );
    env.run_ok(&["add", "agy", "cached", "--binary", &ok, "--no-login"]);
    env.run_ok(&["probe"]);

    let broken = env.write_mock_script("mock-agy-broken.sh", "#!/usr/bin/env bash\nexit 1\n");
    let config = env.dir.path().join("config/toly/config.toml");
    let raw = fs::read_to_string(&config).expect("config");
    fs::write(&config, raw.replace(&ok, &broken)).expect("rewrite config");

    let out = env.run_ok(&["probe"]);
    assert!(out.contains("all probes failed"), "{out}");
    assert!(env.run_ok(&["ls"]).contains("gemini:43%"));
}

#[cfg(unix)]
#[test]
fn probe_confirms_a_fast_account_while_a_slow_one_is_pending() {
    let mut probe = GatedProbe::start();
    probe.assert_fast_confirmed_first();

    fs::write(probe.env.dir.path().join(GatedProbe::RELEASE_FILE), "").expect("release");

    let line = probe.next_line();
    assert!(line.starts_with("slow: ok"), "{line}");
    assert!(probe.child.wait().expect("wait for probe").success());
    let slow = probe.saved_status("slow").expect("slow status saved");
    assert!(slow["last_probed_at"].is_string(), "{slow}");
}

#[cfg(unix)]
#[test]
fn interrupting_probe_keeps_confirmed_results_and_records_no_false_failure() {
    let mut probe = GatedProbe::start();
    probe.assert_fast_confirmed_first();

    let signalled = Command::new("kill")
        .args(["-INT", &probe.child.id().to_string()])
        .status()
        .expect("send SIGINT");
    assert!(signalled.success());

    assert_eq!(
        probe.child.wait().expect("wait for probe").code(),
        Some(SIGINT_EXIT_CODE)
    );
    let fast = probe.saved_status("fast").expect("fast status kept");
    assert!(fast["last_probed_at"].is_string(), "{fast}");
    assert!(
        probe.saved_status("slow").is_none_or(
            |slow| slow["last_probe_error"].is_null() && slow["last_probed_at"].is_null()
        )
    );
}
