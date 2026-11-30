use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

#[cfg(unix)]
use std::io::{BufRead, BufReader};
#[cfg(unix)]
use std::process::{Child, Stdio};
#[cfg(unix)]
use std::sync::mpsc;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Executable file mode for mock CLI scripts in integration tests.
#[cfg(unix)]
const SCRIPT_EXECUTABLE_MODE: u32 = 0o755;

/// Exit status of `toly` after `SIGINT`.
#[cfg(unix)]
const SIGINT_EXIT_CODE: i32 = 130;

/// Isolated test harness executing the compiled `toly` binary against a temp XDG root.
struct TestEnv {
    dir: TempDir,
}

impl TestEnv {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        fs::create_dir_all(dir.path().join("home")).expect("create fake real home");
        Self { dir }
    }

    fn command(&self) -> Command {
        self.command_for(env!("CARGO_BIN_EXE_toly"))
    }

    /// `program` in the isolated environment of the tests.
    fn command_for(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .current_dir(self.dir.path())
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.dir.path().join("home"))
            .env("XDG_CONFIG_HOME", self.dir.path().join("config"))
            .env("XDG_STATE_HOME", self.dir.path().join("state"))
            .env("XDG_DATA_HOME", self.dir.path().join("data"))
            .env("TOLY_NO_UPDATE_CHECK", "1")
            .env_remove("SHELL")
            .env_remove("ZDOTDIR")
            .env_remove("TOLY_COMPLETE")
            .env_remove("RUST_LOG")
            .env_remove("TOLY_HOST_HOME")
            .env_remove("TOLY_HOST_CONFIG_FILE")
            .env_remove("TOLY_HOST_STATE_FILE")
            .env_remove("TOLY_HOST_PROFILES_DIR")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            // Without these, `systemctl --user` cannot reach the developer's user manager.
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        command
    }

    fn run_cli(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("spawn toly")
    }

    fn run_cli_in(&self, cwd: &Path, args: &[&str]) -> Output {
        self.command()
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("spawn toly")
    }

    fn run_ok(&self, args: &[&str]) -> String {
        let output = self.run_cli(args);
        assert!(
            output.status.success(),
            "toly {:?} failed:\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("utf8 stdout")
    }

    #[cfg(unix)]
    fn write_mock_script(&self, name: &str, body: &str) -> String {
        let path = self.dir.path().join(name);
        fs::write(&path, body).expect("write mock script");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_mode(SCRIPT_EXECUTABLE_MODE);
        fs::set_permissions(&path, perms).expect("chmod");
        path.display().to_string()
    }
}

#[test]
fn account_lifecycle_and_aligned_status_table() {
    let env = TestEnv::new();

    let added = env.run_ok(&[
        "add",
        "agy",
        "agy-student",
        "--no-login",
        "--label",
        "Student Plan",
        "--priority",
        "10",
    ]);
    assert!(added.contains("Added account 'agy-student' (agy)"));

    let env_out = env.run_ok(&["where", "--account", "agy-student"]);
    assert!(env_out.contains("env: HOME="));
    assert!(env_out.contains("env: XDG_CONFIG_HOME="));

    let status_out = env.run_ok(&["ls"]);
    assert!(status_out.contains("agy-student        agy        10"));
    assert!(status_out.contains("READY"));

    let removed = env.run_ok(&["rm", "agy-student"]);
    assert!(removed.contains("Removed account 'agy-student'"));
}

#[test]
fn filtered_empty_status_names_the_requested_provider() {
    let env = TestEnv::new();
    env.run_ok(&["add", "agy", "work", "--no-login"]);
    let output = env.run_ok(&["ls", "codex"]);
    assert!(output.contains("No accounts configured for codex"));
    assert!(output.contains("toly add codex"));
}

#[test]
fn setup_without_shell_configuration_does_not_claim_it_is_configured() {
    let env = TestEnv::new();
    let output = env.run_ok(&["setup", "shell"]);
    assert!(output.contains("no supported shell configuration found"));
    assert!(!output.contains("already configured"));
}

#[test]
fn setup_requires_explicit_shell_opt_in() {
    let env = TestEnv::new();
    let rc = env.dir.path().join("home/.bashrc");
    fs::write(&rc, "# original\n").expect("write shell config");
    env.run_ok(&["setup", "--no-systemd"]);
    assert_eq!(
        fs::read_to_string(&rc).expect("read shell config"),
        "# original\n"
    );
    env.run_ok(&["setup", "shell"]);
    assert!(
        fs::read_to_string(rc)
            .expect("read shell config")
            .contains("toly activate bash")
    );
}

#[test]
fn completion_setup_is_idempotent_and_does_not_enable_wrappers() {
    let env = TestEnv::new();
    let rc = env.dir.path().join("home/.bashrc");
    fs::write(&rc, "# original\n").expect("write rc");
    env.run_ok(&["setup", "completion"]);
    env.run_ok(&["setup", "completion"]);
    let contents = fs::read_to_string(&rc).expect("read rc");
    assert_eq!(contents.matches("# toly completion").count(), 1);
    assert!(contents.contains("TOLY_COMPLETE=bash"));
    assert!(!contents.contains("toly activate"));
    let bin = env.dir.path().join("binary");
    fs::write(&bin, "binary").expect("write binary");
    let output = env
        .command()
        .args(["uninstall", "--yes"])
        .env("TOLY_UNINSTALL_BIN", bin)
        .output()
        .expect("uninstall");
    assert!(output.status.success());
    assert_eq!(fs::read_to_string(rc).expect("read rc"), "# original\n");
}

#[test]
fn completion_uninstall_preserves_unrelated_fish_configuration() {
    let env = TestEnv::new();
    let directory = env.dir.path().join("home/.config/fish/conf.d");
    fs::create_dir_all(&directory).expect("create fish config");
    let path = directory.join("toly-completion.fish");
    fs::write(&path, "set -g user_setting yes\n").expect("write user setting");
    env.run_ok(&["setup", "completion"]);
    let bin = env.dir.path().join("binary");
    fs::write(&bin, "binary").expect("write binary");
    let output = env
        .command()
        .args(["uninstall", "--yes"])
        .env("TOLY_UNINSTALL_BIN", bin)
        .output()
        .expect("uninstall");
    assert!(output.status.success());
    assert_eq!(
        fs::read_to_string(path).expect("read user setting"),
        "set -g user_setting yes\n"
    );
}

#[cfg(unix)]
fn test_shell(shell: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let executable = std::env::split_paths(&path)
        .map(|directory| directory.join(shell))
        .find(|candidate| candidate.is_file());
    assert!(
        executable.is_some() || std::env::var_os("TOLY_REQUIRE_TEST_SHELLS").is_none(),
        "{shell} is required for shell integration tests"
    );
    executable
}

#[cfg(unix)]
#[test]
fn installed_completion_loads_without_provider_wrappers() {
    for (shell, flags, script) in [
        (
            "bash",
            "-c",
            "source ~/.bashrc && complete -p toly && ! declare -F agy",
        ),
        (
            "zsh",
            "-ic",
            "[[ ${_comps[toly]} == _clap_dynamic_completer_toly ]] && (( ! $+functions[agy] ))",
        ),
        (
            "fish",
            "-c",
            "contains -- setup (complete -C 'toly set' | cut -f1); and not functions -q agy",
        ),
    ] {
        let Some(executable) = test_shell(shell) else {
            continue;
        };
        let env = TestEnv::new();
        let bin = env.dir.path().join("bin");
        fs::create_dir_all(&bin).expect("create bin");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_toly"), bin.join("toly"))
            .expect("link toly");
        let mut setup = env.command();
        let result = setup
            .env("SHELL", shell)
            .args(["setup", "completion"])
            .output()
            .expect("setup completion");
        assert!(result.status.success(), "{shell}: {result:?}");
        let mut run = Command::new(executable);
        run.current_dir(env.dir.path())
            .envs(
                setup
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .args([flags, script]);
        let output = run.output().expect("run configured shell");
        assert!(output.status.success(), "{shell}: {output:?}");
    }
}

#[test]
fn manual_cooldown_routes_run_to_fallback_account() {
    let env = TestEnv::new();

    env.run_ok(&[
        "add",
        "claude",
        "claude-work",
        "--no-login",
        "--priority",
        "10",
    ]);
    env.run_ok(&[
        "add",
        "claude",
        "claude-personal",
        "--no-login",
        "--priority",
        "20",
    ]);

    env.run_ok(&[
        "cooldown",
        "set",
        "claude-work",
        "--minutes",
        "180",
        "--reason",
        "hit-5h-cap",
    ]);

    let dry_run = env.run_ok(&["run", "claude", "--dry-run"]);
    assert!(dry_run.contains("account: claude-personal"));
    assert!(dry_run.contains("CLAUDE_CONFIG_DIR="));

    env.run_ok(&["cooldown", "clear", "claude-work"]);
    let dry_run_after = env.run_ok(&["run", "claude", "--dry-run"]);
    assert!(dry_run_after.contains("account: claude-work"));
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
fn run_injects_isolated_env_into_spawned_copilot_and_codex() {
    let env = TestEnv::new();

    let echo_copilot = env.write_mock_script(
        "mock-copilot.sh",
        "#!/usr/bin/env bash\necho \"COPILOT_HOME=$COPILOT_HOME\"\n",
    );
    let echo_codex = env.write_mock_script(
        "mock-codex.sh",
        "#!/usr/bin/env bash\necho \"CODEX_HOME=$CODEX_HOME\"\n",
    );

    env.run_ok(&[
        "add",
        "copilot",
        "gh-main",
        "--no-login",
        "--binary",
        &echo_copilot,
    ]);
    env.run_ok(&[
        "add",
        "codex",
        "oai-main",
        "--no-login",
        "--binary",
        &echo_codex,
    ]);

    let copilot_out = env.run_ok(&["run", "copilot"]);
    let expected_copilot = Path::new("profiles").join("copilot").join("gh-main");
    assert!(copilot_out.contains(&expected_copilot.display().to_string()));

    let codex_out = env.run_ok(&["run", "codex"]);
    let expected_codex = Path::new("profiles").join("codex").join("oai-main");
    assert!(codex_out.contains(&expected_codex.display().to_string()));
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

    env.run_ok(&["config", "set", "statusline-bridge", "on"]);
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
            .args(["run", "agy"])
            .output()
            .expect("spawn toly");
        assert!(output.status.success(), "{output:?}");
    };

    env.run_ok(&["config", "set", "statusline-bridge", "on"]);
    launch();

    let during = json(&read("during.json"));
    assert_eq!(during["theme"], "dark");
    assert_eq!(during["statusLine"]["stack_with_default"], true);
    assert_eq!(read("shown"), "work | gemini 5h 62% left\n");
    let saved = env.run_ok(&["ls", "--json"]);
    assert!(saved.contains("gemini") && saved.contains("62"), "{saved}");
    assert!(!read("state/toly/state.json").contains("someone@"));

    env.run_ok(&["config", "set", "statusline-bridge", "off"]);
    std::fs::write(&agent, "#!/bin/sh\n").expect("quiet agent");
    launch();

    let after = std::fs::read_to_string(&profile).expect("settings");
    assert_eq!(json(&after), json(r#"{"theme":"dark"}"#));
}

#[cfg(unix)]
#[test]
fn without_a_terminal_paid_usage_is_never_used() {
    let env = TestEnv::new();
    let agent = env.write_mock_script("mock-claude.sh", "#!/bin/sh\ntouch \"$HOME/../ran\"\n");
    env.run_ok(&["add", "claude", "work", "--no-login", "--binary", &agent]);
    let state = env.dir.path().join("state/toly");
    fs::create_dir_all(&state).expect("state dir");
    fs::write(
        state.join("state.json"),
        r#"{"statuses":[{"account_id":"work","last_probed_at":null,
        "windows":[{"window_name":"current session","remaining":0,"resets_at":"2099-01-01T00:00:00Z"}],
        "metrics":[{"scope":"account","period":"month",
        "reading":{"spend":{"used":{"minor":250,"currency":"USD","exponent":2},"limit":null}},
        "role":{"reserve":{"usable":true}}}]}]}"#,
    )
    .expect("state");

    for arguments in [["run", "claude"], ["run", "work"]] {
        let output = env.run_cli(&arguments);

        let error = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{output:?}");
        assert!(error.contains("paid usage"), "{error}");
        assert!(!env.dir.path().join("ran").exists());
    }
    let plan = env.run_ok(&["run", "work", "--dry-run"]);
    assert!(plan.contains("toly asks before launching"), "{plan}");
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
fn run_captures_stderr_rate_limit_and_failover_switches_account() {
    let env = TestEnv::new();

    let rate_limited_script = env.write_mock_script(
        "mock-rate-limited.sh",
        "#!/usr/bin/env bash\necho 'Error 429: usage limit reached, try again in 45 minutes' >&2\nexit 7\n",
    );
    let healthy_script = env.write_mock_script(
        "mock-healthy.sh",
        "#!/usr/bin/env bash\necho 'served-by-fallback'\n",
    );

    env.run_ok(&[
        "add",
        "claude",
        "claude-primary",
        "--no-login",
        "--priority",
        "10",
        "--binary",
        &rate_limited_script,
    ]);
    env.run_ok(&[
        "add",
        "claude",
        "claude-backup",
        "--no-login",
        "--priority",
        "20",
        "--binary",
        &healthy_script,
    ]);

    // Without --failover: command exits non-zero, but cooldown is recorded automatically.
    let first_run = env.run_cli(&["run", "claude", "--no-failover"]);
    assert!(!first_run.status.success());
    let first_stderr = String::from_utf8_lossy(&first_run.stderr);
    assert!(first_stderr.contains("rate limit detected on 'claude-primary'"));

    let status_after = env.run_ok(&["ls"]);
    assert!(status_after.contains("claude-primary"));
    assert!(status_after.contains("COOLDOWN (45m)"));

    env.run_ok(&["disable", "claude-backup"]);
    env.run_ok(&["cooldown", "clear", "claude-primary"]);
    let no_fallback = env.run_cli(&["run", "claude"]);
    assert_eq!(no_fallback.status.code(), Some(7));
    assert!(String::from_utf8_lossy(&no_fallback.stderr).contains("no fallback account"));
    env.run_ok(&["enable", "claude-backup"]);

    // Clear cooldown and verify --failover automatically retries on claude-backup.
    env.run_ok(&["cooldown", "clear", "claude-primary"]);
    let failover_out = env.run_ok(&["run", "claude"]);
    assert!(failover_out.contains("served-by-fallback"));

    let status_final = env.run_ok(&["ls"]);
    assert!(status_final.contains("COOLDOWN (45m)"));
}

#[cfg(unix)]
#[test]
fn import_discovers_filters_and_migrates_update_safely() {
    let env = TestEnv::new();
    let home = env.dir.path().join("home");
    let local_bin = home.join(".local/bin");
    fs::create_dir_all(&local_bin).expect("mkdir local bin");

    for bin_name in ["claude", "codex", "agy"] {
        let bin_path = local_bin.join(bin_name);
        fs::write(&bin_path, "#!/usr/bin/env bash\n").expect("write stub bin");
        let mut perms = fs::metadata(&bin_path).expect("meta").permissions();
        perms.set_mode(SCRIPT_EXECUTABLE_MODE);
        fs::set_permissions(&bin_path, perms).expect("chmod");
    }

    fs::create_dir_all(home.join(".claude")).expect("mkdir .claude");
    fs::write(home.join(".claude/.credentials.json"), "{}").expect("write claude cred");
    fs::create_dir_all(home.join(".codex")).expect("mkdir .codex");
    fs::write(home.join(".codex/auth.json"), "{}").expect("write codex auth");

    // Dry-run excluding agy must list claude and codex without modifying config.toml.
    let dry = env.run_ok(&["import", "--dry-run", "--exclude", "agy"]);
    assert!(dry.contains("[dry-run] claude -> account 'claude-host'"));
    assert!(dry.contains("[dry-run] codex -> account 'codex-host'"));
    assert!(dry.contains(".claude/.credentials.json"));
    assert!(dry.contains("profiles/claude/claude-host/.credentials.json"));
    assert!(dry.contains("copy; keep source"));
    assert!(!dry.contains("agy-host"));
    assert!(!env.dir.path().join("config/toly/config.toml").exists());
    let move_preview = env.run_ok(&["import", "--dry-run", "--provider", "claude", "--move-auth"]);
    assert!(move_preview.contains("copy, then remove source"));
    assert!(home.join(".claude/.credentials.json").is_file());

    // Real import with --provider claude --move-auth moves only .credentials.json.
    let imported = env.run_ok(&["import", "--provider", "claude", "--move-auth"]);
    assert!(imported.contains("Imported 'claude-host' (claude)"));
    assert!(!home.join(".claude/.credentials.json").exists());
    assert!(
        env.dir
            .path()
            .join("data/toly/profiles/claude/claude-host/.credentials.json")
            .is_file()
    );
    let profile_auth = env
        .dir
        .path()
        .join("data/toly/profiles/claude/claude-host/.credentials.json");
    env.run_ok(&["edit", "claude-host", "--priority", "20", "--label", "Work"]);
    env.run_ok(&["disable", "claude-host"]);
    fs::write(home.join(".claude/.credentials.json"), "updated").expect("new host credentials");
    assert!(
        env.run_ok(&["import", "--provider", "claude"])
            .contains("already configured")
    );
    assert_eq!(
        fs::read_to_string(&profile_auth).expect("original auth"),
        "{}"
    );
    env.run_ok(&["import", "--provider", "claude", "--refresh"]);
    assert_eq!(
        fs::read_to_string(&profile_auth).expect("refreshed auth"),
        "updated"
    );
    let status = env.run_ok(&["ls"]);
    assert!(status.contains("claude     20"));
    assert!(status.contains("DISABLED"));
    assert!(status.contains("Work"));
    env.run_ok(&["enable", "claude-host"]);
    assert!(env.run_ok(&["ls"]).contains("READY"));
    fs::remove_file(home.join(".claude/.credentials.json")).expect("remove test credentials");
    // Host binary and codex auth (excluded) remain untouched.
    assert!(local_bin.join("claude").is_file());
    assert!(home.join(".codex/auth.json").is_file());
}

#[test]
fn activate_emits_valid_wrappers_for_bash_and_fish() {
    let env = TestEnv::new();

    let bash_out = env.run_ok(&["activate", "bash"]);
    assert!(bash_out.contains("command toly __has-account agy"));
    assert!(bash_out.contains("command toly __has-account claude"));
    assert!(bash_out.contains("TOLY_COMPLETE=bash"));

    let no_failover = env.run_ok(&["activate", "bash", "--no-failover"]);
    assert!(no_failover.contains("command toly run codex --no-failover -- \"$@\""));

    let fish_out = env.run_ok(&["activate", "fish", "--provider", "copilot"]);
    assert!(fish_out.contains("function copilot --wraps copilot"));
    assert!(!fish_out.contains("function agy"));
}

#[cfg(unix)]
#[test]
fn bash_wrapper_falls_back_without_an_account_and_after_uninstall() {
    let env = TestEnv::new();
    let bin = env.dir.path().join("bin");
    fs::create_dir_all(&bin).expect("create bin");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_toly"), bin.join("toly")).expect("link toly");
    let host = bin.join("agy");
    fs::write(&host, "#!/bin/sh\nprintf 'host:%s\\n' \"$*\"\n").expect("write host");
    fs::set_permissions(&host, fs::Permissions::from_mode(SCRIPT_EXECUTABLE_MODE))
        .expect("chmod host");
    let script = "eval \"$(toly activate bash --provider agy)\"; agy --help; rm \"$BIN_DIR/toly\"; agy after-uninstall";
    let output = env
        .command()
        .get_envs()
        .fold(Command::new("bash"), |mut cmd, (key, value)| {
            if let Some(value) = value {
                cmd.env(key, value);
            } else {
                cmd.env_remove(key);
            }
            cmd
        })
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("BIN_DIR", &bin)
        .args(["-c", script])
        .output()
        .expect("run shell");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "host:--help\nhost:after-uninstall\n"
    );
}

#[cfg(unix)]
#[test]
fn zsh_and_fish_wrappers_fall_back_when_toly_is_removed() {
    for (shell, script) in [
        (
            "zsh",
            "eval \"$(toly activate zsh --provider agy)\"; agy 'hello world'; rm \"$BIN_DIR/toly\"; agy after",
        ),
        (
            "fish",
            "toly activate fish --provider agy | source; agy 'hello world'; rm $BIN_DIR/toly; agy after",
        ),
    ] {
        let Some(executable) = test_shell(shell) else {
            continue;
        };
        let env = TestEnv::new();
        let bin = env.dir.path().join("bin");
        fs::create_dir_all(&bin).expect("create bin");
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_toly"), bin.join("toly"))
            .expect("link toly");
        let host = bin.join("agy");
        fs::write(&host, "#!/bin/sh\nprintf 'host:%s\\n' \"$*\"\n").expect("write host");
        fs::set_permissions(&host, fs::Permissions::from_mode(SCRIPT_EXECUTABLE_MODE))
            .expect("chmod host");
        let output = env
            .command()
            .get_envs()
            .fold(Command::new(executable), |mut cmd, (key, value)| {
                if let Some(value) = value {
                    cmd.env(key, value);
                } else {
                    cmd.env_remove(key);
                }
                cmd
            })
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("BIN_DIR", &bin)
            .args(["-c", script])
            .output()
            .expect("run shell");
        assert!(
            output.status.success(),
            "{shell}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            "host:hello world\nhost:after\n",
            "{shell}"
        );
    }
}

#[test]
fn wrapper_account_check_keeps_disabled_accounts_in_routing() {
    let env = TestEnv::new();
    assert_eq!(env.run_ok(&["__has-account", "agy"]).trim(), "false");
    env.run_ok(&["add", "agy", "work", "--no-login"]);
    assert_eq!(env.run_ok(&["__has-account", "agy"]).trim(), "true");
    env.run_ok(&["disable", "work"]);
    assert_eq!(env.run_ok(&["__has-account", "agy"]).trim(), "true");
    env.run_ok(&["rm", "work"]);
    assert_eq!(env.run_ok(&["__has-account", "agy"]).trim(), "false");
}

#[cfg(unix)]
#[test]
fn bash_wrapper_routes_configured_accounts_and_does_not_bypass_disabled_accounts() {
    let env = TestEnv::new();
    let bin = env.dir.path().join("bin");
    fs::create_dir_all(&bin).expect("create bin");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_toly"), bin.join("toly")).expect("link toly");
    let host = bin.join("agy");
    fs::write(&host, "#!/bin/sh\nprintf 'host invoked\\n'\n").expect("write host");
    fs::set_permissions(&host, fs::Permissions::from_mode(SCRIPT_EXECUTABLE_MODE))
        .expect("chmod host");
    let routed = env.write_mock_script("routed", "#!/bin/sh\nprintf 'routed:%s\\n' \"$*\"\n");
    env.run_ok(&["add", "agy", "work", "--no-login", "--binary", &routed]);
    let run_shell = || {
        env.command()
            .get_envs()
            .fold(Command::new("bash"), |mut cmd, (key, value)| {
                if let Some(value) = value {
                    cmd.env(key, value);
                } else {
                    cmd.env_remove(key);
                }
                cmd
            })
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .args([
                "-c",
                "eval \"$(toly activate bash --provider agy)\"; agy --example",
            ])
            .output()
            .expect("run wrapper")
    };
    let output = run_shell();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "routed:--example\n"
    );
    env.run_ok(&["disable", "work"]);
    let output = run_shell();
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("host invoked"));
}

#[cfg(unix)]
#[test]
fn codex_run_forwards_no_daemon_to_the_configured_provider() {
    let env = TestEnv::new();
    let mock = env.write_mock_script(
        "codex-mock",
        "#!/bin/sh\nprintf 'codex args: %s\\n' \"$*\"\n",
    );
    env.run_ok(&["add", "codex", "work", "--no-login", "--binary", &mock]);
    let output = env.run_ok(&["run", "codex", "--", "--no-daemon"]);
    assert!(output.contains("codex args: --no-daemon"), "{output}");
}

#[cfg(unix)]
#[test]
fn project_policy_resume_memory_and_fallback_chain() {
    let env = TestEnv::new();
    let repo_dir = env.dir.path().join("my-work-repo");
    fs::create_dir_all(&repo_dir).expect("mkdir repo");
    let mock_ok = env.write_mock_script("mock-ok.sh", "#!/usr/bin/env bash\necho ok\n");

    for (id, provider, pri) in [
        ("agy-student", "agy", "10"),
        ("claude-work", "claude", "20"),
        ("claude-personal", "claude", "10"),
    ] {
        env.run_ok(&[
            "add",
            provider,
            id,
            "--no-login",
            "--priority",
            pri,
            "--binary",
            &mock_ok,
        ]);
    }

    fs::write(
        repo_dir.join(".toly.toml"),
        "[preferred_accounts]\nclaude = \"claude-work\"\n",
    )
    .expect("write .toly.toml");

    let project_run = env.run_cli_in(&repo_dir, &["run", "claude", "--dry-run"]);
    assert!(project_run.status.success());
    assert!(String::from_utf8_lossy(&project_run.stdout).contains("account: claude-work"));

    let forced_run = env.run_cli_in(
        &repo_dir,
        &["run", "claude", "--account", "claude-personal"],
    );
    assert!(forced_run.status.success());

    let resume_dry = env.run_cli_in(
        &repo_dir,
        &["run", "claude", "--dry-run", "--", "--continue"],
    );
    assert!(String::from_utf8_lossy(&resume_dry.stdout).contains("account: claude-personal"));

    let cfg_path = env.dir.path().join("config/toly/config.toml");
    let cfg_text = fs::read_to_string(&cfg_path).expect("read config");
    let updated_cfg = cfg_text.replace(
        "[fallback_chains]",
        "[fallback_chains]\nclaude-any = [\"agy:claude\", \"claude:default\"]",
    );
    fs::write(&cfg_path, updated_cfg).expect("write config with chain");

    env.run_ok(&[
        "cooldown",
        "set",
        "agy-student",
        "--model",
        "claude",
        "--minutes",
        "60",
    ]);
    let chain_dry = env.run_ok(&["run", "--chain", "claude-any", "--dry-run"]);
    assert!(chain_dry.contains("account: claude-personal"));
}

#[cfg(unix)]
#[test]
fn systemd_unit_install_and_doctor_diagnostics() {
    let env = TestEnv::new();
    let mock_ok = env.write_mock_script("mock-ok.sh", "#!/usr/bin/env bash\necho ok\n");
    env.run_ok(&[
        "add",
        "claude",
        "claude-work",
        "--no-login",
        "--binary",
        &mock_ok,
    ]);

    let unit_out = env.run_ok(&["setup", "--interval-minutes", "10"]);
    assert!(unit_out.contains("toly-probe.timer"));
    assert!(
        env.dir
            .path()
            .join("config/systemd/user/toly-probe.service")
            .is_file()
    );

    let cred_file = env
        .dir
        .path()
        .join("data/toly/profiles/claude/claude-work/.credentials.json");
    fs::write(&cred_file, "{}").expect("write cred");
    fs::set_permissions(&cred_file, fs::Permissions::from_mode(0o644)).expect("chmod 644");
    let doctor_out = env.run_ok(&["doctor"]);
    assert!(doctor_out.contains("[OK  ]"));
    assert!(doctor_out.contains("chmod 600"));
}

#[test]
fn dry_run_explains_routing_without_writes_and_reports_next_release() {
    let env = TestEnv::new();
    env.run_ok(&["add", "codex", "work", "--no-login", "--priority", "10"]);
    env.run_ok(&["add", "codex", "personal", "--no-login"]);
    env.run_ok(&["disable", "personal"]);

    let profile_root = env.dir.path().join("data/toly/profiles");
    fs::remove_dir_all(&profile_root).expect("remove test profiles");
    let preview = env.run_ok(&["run", "codex", "--dry-run"]);
    assert!(preview.contains("account: work"));
    assert!(preview.contains("policy: most-quota"));
    assert!(preview.contains("skipped personal (codex:default): disabled"));
    assert!(!profile_root.exists());
    assert!(!env.dir.path().join("state").exists());

    env.run_ok(&["cooldown", "set", "work"]);
    let blocked = env.run_cli(&["run", "codex", "--dry-run"]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("next known availability:"));

    let incompatible = env.run_cli(&["run", "--account", "work", "--no-failover"]);
    assert!(!incompatible.status.success());
    assert!(String::from_utf8_lossy(&incompatible.stderr).contains("cannot be used with"));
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

#[test]
fn shell_completion_reads_current_accounts_providers_and_chains() {
    let env = TestEnv::new();
    env.run_ok(&["add", "codex", "work-codex", "--no-login"]);
    let config = env.dir.path().join("config/toly/config.toml");
    let contents = fs::read_to_string(&config).expect("read config");
    fs::write(
        &config,
        contents.replace(
            "[fallback_chains]",
            "[fallback_chains]\nwork-chain = [\"codex\"]",
        ),
    )
    .expect("add chain");

    for (index, args, expected) in [
        ("1", vec!["act"], "activate"),
        ("2", vec!["run", "co"], "codex"),
        ("4", vec!["auto", "run", "--chain", "wo"], "work-chain"),
        ("3", vec!["run", "--account", "wo"], "work-codex"),
        ("3", vec!["run", "--chain", "wo"], "work-chain"),
        ("2", vec!["run", "--dry"], "--dry-run"),
        ("2", vec!["disable", "wo"], "work-codex"),
    ] {
        let output = env
            .command()
            .env("TOLY_COMPLETE", "bash")
            .env("_CLAP_COMPLETE_INDEX", index)
            .args(["--", "toly"])
            .args(&args)
            .output()
            .expect("get candidates");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if args == ["run", "co"] {
            assert!(!String::from_utf8_lossy(&output.stdout).contains("copilot"));
        }
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(expected),
            "{args:?}"
        );
    }
}

#[test]
fn concurrent_account_registrations_do_not_lose_updates() {
    let env = TestEnv::new();
    let children: Vec<_> = (0..8)
        .map(|index| {
            env.command()
                .args(["add", "codex", &format!("worker-{index}"), "--no-login"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .expect("start registration")
        })
        .collect();
    for mut child in children {
        assert!(child.wait().expect("wait for registration").success());
    }
    let status = env.run_ok(&["ls"]);
    for index in 0..8 {
        assert!(status.contains(&format!("worker-{index}")));
    }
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

#[cfg(unix)]
#[test]
fn opencode_outside_path_works_for_doctor_probe_and_run() {
    let env = TestEnv::new();
    let user_bin = env.dir.path().join("home/.opencode/bin");
    fs::create_dir_all(&user_bin).expect("create provider bin directory");
    let mock = env.write_mock_script(
        "mock-opencode",
        "#!/bin/sh\nif [ \"$1\" = auth ]; then printf 'Google  Google  stored\n'; else printf 'ran opencode\n'; fi\n",
    );
    fs::rename(mock, user_bin.join("opencode")).expect("install mock outside PATH");

    env.run_ok(&["add", "opencode", "opencode-host", "--no-login"]);
    assert!(env.run_ok(&["doctor"]).contains("binary 'opencode' found"));
    assert!(
        env.run_ok(&["probe", "opencode-host"])
            .contains("opencode-host: ok (1 windows")
    );
    assert!(
        env.run_ok(&["run", "opencode", "--dry-run"])
            .contains(".opencode/bin/opencode")
    );
    assert!(env.run_ok(&["run", "opencode"]).contains("ran opencode"));
}

#[cfg(unix)]
#[test]
fn strict_routing_probes_each_profile_and_skips_unknown_or_exhausted_quota() {
    let env = TestEnv::new();
    let mock_codex = env.write_mock_script(
        "codex-quota",
        r#"#!/bin/bash
set -eu
if [[ "${1:-}" == app-server ]]; then
  IFS= read -r initialize
  [[ "$initialize" == *'"method":"initialize"'* ]]
  printf '%s\n' '{"id":1,"result":{}}'
  IFS= read -r initialized
  [[ "$initialized" == *'"method":"initialized"'* ]]
  IFS= read -r quota
  [[ "$quota" == *'"method":"account/rateLimits/read"'* ]]
  case "$CODEX_HOME" in
    */codex-full) used=100 ;;
    */codex-available) used=27 ;;
    *) exit 2 ;;
  esac
  printf '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":%s,"resetsAt":4102444800}}}}\n' "$used"
else
  printf 'ran %s\n' "${CODEX_HOME##*/}"
fi
"#,
    );
    let mock_claude =
        env.write_mock_script("claude-auth", "#!/bin/sh\nprintf '{\"loggedIn\":true}\n'\n");
    for (id, provider, priority, binary) in [
        ("codex-full", "codex", "10", &mock_codex),
        ("codex-available", "codex", "20", &mock_codex),
        ("claude-unknown", "claude", "1", &mock_claude),
    ] {
        env.run_ok(&[
            "add",
            provider,
            id,
            "--no-login",
            "--priority",
            priority,
            "--binary",
            binary,
        ]);
    }
    let config = env.dir.path().join("config/toly/config.toml");
    let contents = fs::read_to_string(&config).expect("read config");
    fs::write(
        &config,
        contents.replace(
            "[fallback_chains]",
            "[fallback_chains]\nauto = [\"claude\", \"codex\"]",
        ),
    )
    .expect("configure chain");

    let launch = env.run_ok(&["run", "--chain", "auto", "--require-quota"]);
    assert!(launch.contains("ran codex-available"));
    let automatic = env.run_ok(&["auto", "run"]);
    assert!(automatic.contains("ran codex-available"));
    fs::write(&config, contents).expect("remove configured chain");
    let automatic = env.run_ok(&["auto", "run"]);
    assert!(automatic.contains("ran codex-available"));
    fs::write(
        &config,
        fs::read_to_string(&config).expect("config").replace(
            "[fallback_chains]",
            "[fallback_chains]\nauto = [\"claude\", \"codex\"]",
        ),
    )
    .expect("restore chain");
    let status = env.run_ok(&["ls"]);
    assert!(status.contains("default:73%"));
    assert!(status.contains("EXHAUSTED"));

    let preview = env.run_ok(&["run", "--chain", "auto", "--require-quota", "--dry-run"]);
    assert!(preview.contains("account: codex-available"));
}

#[cfg(unix)]
#[test]
fn opencode_strict_routing_uses_the_catalog_and_passes_the_measured_model() {
    let env = TestEnv::new();
    let mock_opencode = env.write_mock_script(
        "opencode-catalog",
        r#"#!/bin/sh
case "$1" in
  auth) printf '%s\n' '[{"id":"github-copilot","connections":[{"id":"linked"}]},{"id":"google","connections":[{"id":"unknown"}]}]' ;;
  models) printf '%s\n' 'github-copilot/gpt-test' 'google/gemini-test' ;;
  *) printf '%s\n' "$*" ;;
esac
"#,
    );
    let mock_copilot = env.write_mock_script(
        "copilot-quota",
        r#"#!/bin/bash
IFS= read -r header
IFS= read -r empty
length="${header#Content-Length: }"
IFS= read -r -N "${length//$'\r'/}" request
[[ "$request" == *'account.getQuota'* ]] || exit 2
response='{"jsonrpc":"2.0","id":2,"result":{"quotaSnapshots":{"premium_interactions":{"entitlementRequests":300,"remainingPercentage":42,"resetDate":"2099-01-01T00:00:00Z"}}}}'
printf 'Content-Length: %s\r\n\r\n%s' "${#response}" "$response"
"#,
    );
    env.run_ok(&[
        "add",
        "opencode",
        "open",
        "--no-login",
        "--binary",
        &mock_opencode,
    ]);
    env.run_ok(&[
        "add",
        "copilot",
        "copilot",
        "--no-login",
        "--binary",
        &mock_copilot,
    ]);
    let config = env.dir.path().join("config/toly/config.toml");
    let contents = fs::read_to_string(&config).expect("read config");
    let contents = contents.replace(
        "provider = \"opencode\"",
        "provider = \"opencode\"\nopencode_copilot_account = \"copilot\"",
    );
    fs::write(config, contents).expect("link matching Copilot profile");

    let launch = env.run_ok(&["run", "opencode", "--require-quota"]);
    assert!(launch.contains("--model github-copilot/gpt-test"));
    let models = env.run_ok(&["ls", "opencode", "--list-models"]);
    assert!(models.contains("github-copilot/gpt-test 42% github-copilot"));
    assert!(models.contains("google/gemini-test unknown google"));
    let unavailable = env.run_cli(&[
        "run",
        "opencode",
        "--require-quota",
        "--model",
        "google/gemini-test",
        "--dry-run",
    ]);
    assert!(!unavailable.status.success());
}

#[cfg(unix)]
#[test]
fn setup_reports_timer_status_and_skips_systemctl_when_requested() {
    let env = TestEnv::new();
    let systemctl = env.write_mock_script("systemctl", "#!/bin/sh\nexit 0\n");
    let path = format!("{}:/usr/bin:/bin", env.dir.path().display());
    let run = |args: &[&str]| {
        env.command()
            .env("PATH", &path)
            .args(args)
            .output()
            .expect("run setup")
    };
    let active = run(&["setup"]);
    assert!(active.status.success());
    assert!(String::from_utf8_lossy(&active.stdout).contains("timer is active"));
    fs::write(&systemctl, "#!/bin/sh\necho inactive\nexit 3\n").expect("mock inactive timer");
    let inactive = run(&["setup"]);
    assert!(inactive.status.success());
    assert!(String::from_utf8_lossy(&inactive.stdout).contains("timer is inactive"));
    fs::write(&systemctl, "#!/bin/sh\nexit 1\n").expect("change systemctl");
    let unknown = run(&["setup"]);
    assert!(unknown.status.success());
    assert!(
        String::from_utf8_lossy(&unknown.stdout).contains("timer status could not be confirmed")
    );
    fs::remove_file(systemctl).expect("remove mock systemctl");
    let skipped = run(&["setup", "--no-systemd"]);
    assert!(skipped.status.success());
    assert!(!String::from_utf8_lossy(&skipped.stdout).contains("systemd:"));
}

#[cfg(unix)]
#[test]
fn auto_probe_reports_failed_timer_activation() {
    for (failed_command, message) in [
        ("daemon-reload", "could not reload systemd user units"),
        (
            "enable",
            "could not enable and start the background probe timer",
        ),
    ] {
        let env = TestEnv::new();
        env.write_mock_script(
            "systemctl",
            &format!("#!/bin/sh\ncase \"$2\" in\n is-enabled|{failed_command}) exit 1 ;;\nesac\n"),
        );
        let output = env
            .command()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", env.dir.path().display()),
            )
            .args(["auto", "probe"])
            .output()
            .expect("run auto probe");
        assert!(!output.status.success(), "{failed_command}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
        assert!(!String::from_utf8_lossy(&output.stdout).contains("enabled and started"));
    }
}

#[cfg(unix)]
#[test]
fn auto_probe_installs_and_enables_timer_without_overwriting_existing_units() {
    let env = TestEnv::new();
    env.write_mock_script(
        "systemctl",
        "#!/bin/sh\ncase \"$*\" in *is-enabled*) exit 1;; esac\nexit 0\n",
    );
    let path = format!("{}:/usr/bin:/bin", env.dir.path().display());
    let run = || {
        env.command()
            .env("PATH", &path)
            .args(["auto", "probe"])
            .output()
            .expect("run auto probe")
    };
    let first = run();
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let timer = env.dir.path().join("config/systemd/user/toly-probe.timer");
    assert!(timer.exists());
    fs::write(&timer, "custom timer").expect("customize timer");
    let second = run();
    assert!(
        second.status.success(),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fs::read_to_string(timer).expect("read timer"),
        "custom timer"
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

#[test]
fn bare_command_lists_accounts_and_json_is_machine_readable() {
    let env = TestEnv::new();
    env.run_ok(&["add", "claude", "--no-login"]);
    env.run_ok(&["add", "claude", "--no-login"]);

    let bare = env.run_ok(&[]);
    assert!(bare.contains("claude-2"));

    let json = env.run_ok(&["ls", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid json");
    assert_eq!(parsed["accounts"].as_array().map(Vec::len), Some(2));
}

#[test]
fn use_and_config_persist_routing_settings() {
    let env = TestEnv::new();
    let repo = env.dir.path().join("repo");
    fs::create_dir_all(&repo).expect("mkdir repo");
    env.run_ok(&["add", "claude", "work", "--no-login"]);

    let out = env.run_cli_in(&repo, &["use", "work", "--policy", "priority"]);
    assert!(out.status.success());
    let project = fs::read_to_string(repo.join(".toly.toml")).expect("project file");
    assert!(project.contains("claude = \"work\""));
    assert!(project.contains("default_policy = \"priority\""));

    env.run_ok(&["config", "set", "default-policy", "soonest-reset"]);
    assert_eq!(
        env.run_ok(&["config", "get", "default-policy"]).trim(),
        "soonest-reset"
    );
}

#[cfg(unix)]
#[test]
fn cached_window_past_its_reset_is_shown_as_reset_and_routable() {
    let env = TestEnv::new();
    let script = env.write_mock_script(
        "mock-agy-old.sh",
        "#!/usr/bin/env bash\ncat <<'EOF'\nQuota:\nGemini Models          Five Hour Limit Remaining  0%  2000-01-01 00:00 -03\nEOF\n",
    );
    env.run_ok(&["add", "agy", "old", "--binary", &script, "--no-login"]);
    env.run_ok(&["probe"]);

    let table = env.run_ok(&["ls"]);
    assert!(table.contains("gemini:reset✓"), "{table}");
    assert!(table.contains("READY"));
    assert!(!table.contains("EXHAUSTED"));

    let json = env.run_ok(&["ls", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(parsed["quota"][0]["state"], "reset");

    let routed = env.run_ok(&["where", "agy", "--model", "gemini"]);
    assert!(routed.contains("account: old"));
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
fn uninstall_removes_hooks_units_and_binary_while_keeping_data_unless_purged() {
    let env = TestEnv::new();
    let home = env.dir.path().join("home");
    fs::write(home.join(".bashrc"), "export KEEP=1\n").expect("write bashrc");
    env.run_ok(&["add", "claude", "work", "--no-login"]);
    env.run_ok(&["setup", "--interval-minutes", "15"]);
    env.run_ok(&["setup", "shell"]);

    let fake_bin = env.dir.path().join("toly-copy");
    fs::write(&fake_bin, "bin").expect("write fake bin");

    let dry = env
        .command()
        .args(["uninstall", "--dry-run"])
        .env("TOLY_UNINSTALL_BIN", &fake_bin)
        .output()
        .expect("dry uninstall");
    assert!(dry.status.success());
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    assert!(dry_out.contains("[dry-run] shell:"));
    assert!(dry_out.contains("[dry-run] binary:"));
    assert!(fake_bin.exists());

    let run = env
        .command()
        .args(["uninstall", "--yes"])
        .env("TOLY_UNINSTALL_BIN", &fake_bin)
        .output()
        .expect("uninstall");
    assert!(
        run.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert!(!fake_bin.exists());
    assert_eq!(
        fs::read_to_string(home.join(".bashrc")).expect("read bashrc"),
        "export KEEP=1\n"
    );
    assert!(
        !env.dir
            .path()
            .join("config/systemd/user/toly-probe.timer")
            .exists()
    );
    assert!(env.dir.path().join("config/toly/config.toml").exists());

    let purge = env
        .command()
        .args(["uninstall", "--yes", "--purge"])
        .env("TOLY_UNINSTALL_BIN", &fake_bin)
        .output()
        .expect("purge");
    assert!(purge.status.success());
    assert!(!env.dir.path().join("config/toly").exists());
    assert!(!env.dir.path().join("data/toly").exists());
}

#[test]
fn agy_uses_isolated_file_token_storage_and_accepts_legacy_config_key() {
    let env = TestEnv::new();
    let config = env.dir.path().join("config/toly");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("config.toml"),
        r#"
[[accounts]]
id = "legacy"
provider = "agy"
label = "Legacy"
agy_private_keyring = true
"#,
    )
    .unwrap();

    let legacy_dry = env.run_ok(&["run", "agy", "--account", "legacy", "--dry-run"]);
    assert!(legacy_dry.contains("env: AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1"));
    assert!(!legacy_dry.contains("private Antigravity keyring"));

    env.run_ok(&["add", "agy", "agy-fresh", "--no-login"]);
    let fresh_dry = env.run_ok(&["run", "agy", "--account", "agy-fresh", "--dry-run"]);
    assert!(fresh_dry.contains("env: AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1"));
}

#[test]
fn add_clears_stale_auth_artifacts_for_every_provider() {
    let env = TestEnv::new();
    let profiles = env.dir.path().join("data/toly/profiles");

    let stale_cases = [
        (
            "agy",
            "agy-reused",
            "home/.local/share/keyrings/login.keyring",
            "home/.gemini/antigravity-cli/settings.json",
        ),
        (
            "claude",
            "claude-reused",
            ".credentials.json",
            "settings.json",
        ),
        ("codex", "codex-reused", "auth.json", "config.toml"),
        ("copilot", "copilot-reused", "hosts.json", "mcp-config.json"),
        (
            "opencode",
            "opencode-reused",
            "home/.local/share/opencode/auth.json",
            "home/.config/opencode/opencode.json",
        ),
    ];

    for (provider, id, auth_rel, keep_rel) in stale_cases {
        let root = profiles.join(provider).join(id);
        let auth_path = root.join(auth_rel);
        let keep_path = root.join(keep_rel);
        fs::create_dir_all(auth_path.parent().unwrap()).unwrap();
        fs::create_dir_all(keep_path.parent().unwrap()).unwrap();
        fs::write(&auth_path, "stale-secret").unwrap();
        fs::write(&keep_path, "keep-me").unwrap();

        let refused = env.run_cli(&["add", provider, id, "--no-login"]);
        let error = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "{refused:?}");
        assert!(error.contains("--replace-login"), "{error}");
        assert_eq!(fs::read_to_string(&auth_path).unwrap(), "stale-secret");

        env.run_ok(&["add", provider, id, "--no-login", "--replace-login"]);

        assert!(
            !auth_path.exists(),
            "{provider} auth file {auth_rel} should be cleared by `toly add`"
        );
        assert!(
            keep_path.is_file(),
            "{provider} non-auth file {keep_rel} should be preserved"
        );
    }
}

#[cfg(unix)]
#[test]
fn run_strips_ambient_host_auth_env_vars() {
    let env = TestEnv::new();
    let script = env.write_mock_script(
        "dump-env.sh",
        "#!/usr/bin/env bash\nprintf 'GH=%s|GITHUB=%s|COPILOT=%s|OPENAI=%s|ANTHROPIC=%s|GKC=%s\\n' \"$GH_TOKEN\" \"$GITHUB_TOKEN\" \"$COPILOT_GITHUB_TOKEN\" \"$OPENAI_API_KEY\" \"$ANTHROPIC_API_KEY\" \"$GNOME_KEYRING_CONTROL\"\n",
    );

    env.run_ok(&["add", "copilot", "cop", "--no-login", "--binary", &script]);
    env.run_ok(&["add", "codex", "cdx", "--no-login", "--binary", &script]);
    env.run_ok(&["add", "claude", "cld", "--no-login", "--binary", &script]);

    let run_with_host_tokens = |provider: &str, account: &str| {
        let output = env
            .command()
            .env("GH_TOKEN", "host-gh")
            .env("GITHUB_TOKEN", "host-github")
            .env("COPILOT_GITHUB_TOKEN", "host-copilot")
            .env("OPENAI_API_KEY", "host-openai")
            .env("ANTHROPIC_API_KEY", "host-anthropic")
            .env("GNOME_KEYRING_CONTROL", "/tmp/host-keyring")
            .args(["run", provider, "--account", account])
            .output()
            .expect("run provider");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf8")
    };

    let cop = run_with_host_tokens("copilot", "cop");
    assert!(cop.contains("GH=|GITHUB=|COPILOT=|"), "{cop}");
    assert!(cop.contains("|GKC=\n"), "{cop}");

    let cdx = run_with_host_tokens("codex", "cdx");
    assert!(cdx.contains("|OPENAI=|"), "{cdx}");

    let cld = run_with_host_tokens("claude", "cld");
    assert!(cld.contains("|ANTHROPIC=|"), "{cld}");
}

#[test]
fn run_and_where_support_positional_account_and_validate_provider() {
    let env = TestEnv::new();
    let echo = env.write_mock_script("echo-args.sh", "#!/bin/sh\nprintf 'args:%s\\n' \"$*\"\n");

    env.run_ok(&["add", "agy", "agy-marilia", "--no-login", "--binary", &echo]);
    env.run_ok(&["add", "claude", "claude-work", "--no-login"]);

    let by_provider_and_account = env.run_ok(&["run", "agy", "agy-marilia", "--dry-run"]);
    assert!(by_provider_and_account.contains("account: agy-marilia"));
    assert!(by_provider_and_account.contains("selection: explicit account"));

    let by_account_only = env.run_ok(&["run", "agy-marilia", "--dry-run"]);
    assert!(by_account_only.contains("account: agy-marilia"));

    let where_out = env.run_ok(&["where", "agy", "agy-marilia"]);
    assert!(where_out.contains("account: agy-marilia"));
    assert!(
        env.run_ok(&["where", "agy-marilia"])
            .contains("account: agy-marilia")
    );

    let forwarded = env.run_ok(&["run", "agy", "agy-marilia", "--", "--flag", "val"]);
    assert_eq!(forwarded, "args:--flag val\n");

    let mismatch_pos = env.run_cli(&["run", "agy", "claude-work", "--dry-run"]);
    assert!(!mismatch_pos.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch_pos.stderr)
            .contains("account 'claude-work' belongs to claude, not agy")
    );

    let mismatch_flag = env.run_cli(&["run", "agy", "--account", "claude-work", "--dry-run"]);
    assert!(!mismatch_flag.status.success());
    assert!(
        String::from_utf8_lossy(&mismatch_flag.stderr)
            .contains("account 'claude-work' belongs to claude, not agy")
    );

    let bad_flag_combo = env.run_cli(&["run", "agy-marilia", "--no-failover"]);
    assert!(!bad_flag_combo.status.success());
}

#[cfg(unix)]
#[test]
fn shell_completion_filters_by_provider_state_and_models() {
    let env = TestEnv::new();
    let mock_agy = env.write_mock_script(
        "mock-agy.sh",
        "#!/usr/bin/env bash\ncat <<'EOF'\nQuota:\nGemini Models          Weekly Limit Remaining     80%  2099-12-03 06:02 -03\nClaude and GPT models  Five Hour Limit Remaining  60%  2099-11-26 21:38 -03\nEOF\n",
    );

    env.run_ok(&[
        "add",
        "agy",
        "agy-lucas",
        "--no-login",
        "--binary",
        &mock_agy,
    ]);
    env.run_ok(&[
        "add",
        "agy",
        "agy-marilia",
        "--no-login",
        "--binary",
        &mock_agy,
    ]);
    env.run_ok(&["add", "claude", "claude-host", "--no-login"]);
    env.run_ok(&["disable", "claude-host"]);
    env.run_ok(&["probe", "agy"]);

    let complete = |index: &str, args: &[&str]| {
        let output = env
            .command()
            .env("TOLY_COMPLETE", "bash")
            .env("_CLAP_COMPLETE_INDEX", index)
            .args(["--", "toly"])
            .args(args)
            .output()
            .expect("run completion");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).expect("utf8")
    };

    // Positional account completion after `run agy` only lists agy accounts.
    let agy_pos = complete("3", &["run", "agy", ""]);
    assert!(agy_pos.contains("agy-lucas"), "{agy_pos}");
    assert!(agy_pos.contains("agy-marilia"), "{agy_pos}");
    assert!(!agy_pos.contains("claude-host"), "{agy_pos}");

    // `--account` after `run agy` is also filtered to agy accounts.
    let agy_flag = complete("4", &["run", "agy", "--account", ""]);
    assert!(agy_flag.contains("agy-lucas"), "{agy_flag}");
    assert!(agy_flag.contains("agy-marilia"), "{agy_flag}");
    assert!(!agy_flag.contains("claude-host"), "{agy_flag}");

    // First positional after `run` includes both enabled providers and direct accounts.
    let run_first = complete("2", &["run", ""]);
    assert!(
        run_first.contains("agy\n") || run_first.contains("agy"),
        "{run_first}"
    );
    assert!(run_first.contains("agy-marilia"), "{run_first}");

    // `--model` after `run agy` suggests buckets discovered by probing agy.
    let agy_models = complete("4", &["run", "agy", "--model", ""]);
    assert!(agy_models.contains("gemini"), "{agy_models}");
    assert!(agy_models.contains("claude"), "{agy_models}");

    // `enable` only offers disabled accounts; `disable` only offers enabled accounts.
    let enable_out = complete("2", &["enable", ""]);
    assert!(enable_out.contains("claude-host"), "{enable_out}");
    assert!(!enable_out.contains("agy-lucas"), "{enable_out}");

    let disable_out = complete("2", &["disable", ""]);
    assert!(disable_out.contains("agy-lucas"), "{disable_out}");
    assert!(!disable_out.contains("claude-host"), "{disable_out}");

    // `probe` completes both accounts and providers.
    let probe_out = complete("2", &["probe", ""]);
    assert!(probe_out.contains("agy-lucas"), "{probe_out}");
    assert!(
        probe_out.contains("agy\n") || probe_out.lines().any(|l| l == "agy"),
        "{probe_out}"
    );
}

#[test]
fn rm_purge_deletes_profile_and_doctor_warns_on_orphans() {
    let env = TestEnv::new();
    let mock = env.write_mock_script("mock-claude.sh", "#!/bin/sh\nexit 0\n");

    env.run_ok(&["add", "claude", "keep-me", "--no-login", "--binary", &mock]);
    env.run_ok(&["add", "claude", "purge-me", "--no-login", "--binary", &mock]);
    env.run_ok(&["add", "claude", "active", "--no-login", "--binary", &mock]);

    let kept_profile = env.dir.path().join("data/toly/profiles/claude/keep-me");
    let purged_profile = env.dir.path().join("data/toly/profiles/claude/purge-me");
    assert!(kept_profile.is_dir());
    assert!(purged_profile.is_dir());

    let rm_keep = env.run_ok(&["rm", "keep-me"]);
    assert!(rm_keep.contains("pass --purge to delete"), "{rm_keep}");
    assert!(kept_profile.is_dir());

    let rm_purge = env.run_ok(&["rm", "purge-me", "--purge"]);
    assert!(rm_purge.contains("deleted"), "{rm_purge}");
    assert!(!purged_profile.exists());

    let doctor = env.run_ok(&["doctor"]);
    assert!(doctor.contains("orphaned profile directory"), "{doctor}");
    assert!(doctor.contains("keep-me"), "{doctor}");
    assert!(!doctor.contains("purge-me"), "{doctor}");
}

#[test]
fn ls_accepts_legacy_locked_probe_error_from_older_state_json() {
    let env = TestEnv::new();
    env.run_ok(&["add", "agy", "agy-locked", "--no-login"]);

    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).unwrap();
    fs::write(
        state_dir.join("state.json"),
        r#"{
  "statuses": [
    {
      "account_id": "agy-locked",
      "last_probed_at": null,
      "windows": [],
      "cooldowns": [],
      "last_probe_error": {
        "kind": "locked",
        "message": "legacy locked keyring entry"
      }
    }
  ]
}"#,
    )
    .unwrap();

    let table = env.run_ok(&["ls"]);
    assert!(table.contains("ERROR"), "{table}");
    assert!(table.contains("toly probe agy-locked"), "{table}");
}

#[cfg(unix)]
#[test]
fn nested_fake_home_preserves_host_routing_injects_gh_token_and_cleans_removed_state() {
    let env = TestEnv::new();
    let home = env.dir.path().join("home");
    let local_bin = home.join(".local/bin");
    fs::create_dir_all(&local_bin).expect("mkdir .local/bin");

    // Host `gh` CLI returning an authenticated token when queried against the real host HOME.
    let gh_path = local_bin.join("gh");
    fs::write(
        &gh_path,
        format!(
            "#!/usr/bin/env bash\nif [[ \"$1\" == \"auth\" && \"$2\" == \"token\" && \"$HOME\" == \"{}\" ]]; then\n  printf 'gho_host_secret_token\\n'\n  exit 0\nfi\nexit 1\n",
            home.display()
        ),
    )
    .expect("write mock gh");
    fs::set_permissions(&gh_path, fs::Permissions::from_mode(SCRIPT_EXECUTABLE_MODE))
        .expect("chmod gh");

    // Mock `agy` agent running inside FakeHome that calls nested `toly __has-account` and prints GH_TOKEN.
    let toly_bin = env!("CARGO_BIN_EXE_toly");
    let mock_agy = env.write_mock_script(
        "nested-agy.sh",
        &format!(
            "#!/usr/bin/env bash\nset -eu\nhas_acc=$(\"{toly_bin}\" __has-account agy)\nprintf 'HAS=%s|GH=%s|HOME=%s\\n' \"$has_acc\" \"${{GH_TOKEN:-}}\" \"$HOME\"\n"
        ),
    );

    env.run_ok(&[
        "add",
        "agy",
        "agy-shared",
        "--no-login",
        "--binary",
        &mock_agy,
    ]);
    let out_exec = env
        .command()
        .env("PATH", format!("{}:/usr/bin:/bin", local_bin.display()))
        .args(["run", "agy", "--account", "agy-shared"])
        .output()
        .expect("run agy");
    assert!(out_exec.status.success(), "{out_exec:?}");
    let out = String::from_utf8(out_exec.stdout).expect("utf8");
    assert!(out.contains("HAS=true|GH=gho_host_secret_token|"), "{out}");

    // `cooldown clear` on an unknown account must fail without polluting state.json.
    let bad_clear = env.run_cli(&["cooldown", "clear", "ghost-account"]);
    assert!(!bad_clear.status.success());
    let state_path = env.dir.path().join("state/toly/state.json");
    let state_before_rm = fs::read_to_string(&state_path).expect("read state");
    assert!(!state_before_rm.contains("ghost-account"));
    assert!(state_before_rm.contains("agy-shared"));

    // `rm` removes orphaned status and cwd entries from state.json.
    env.run_ok(&["rm", "agy-shared", "--purge"]);
    let state_after_rm = fs::read_to_string(&state_path).expect("read state after rm");
    assert!(!state_after_rm.contains("agy-shared"), "{state_after_rm}");
}

#[cfg(unix)]
#[test]
fn next_command_repairs_a_probe_service_pointing_at_a_replaced_binary() {
    let env = TestEnv::new();
    let log = env.dir.path().join("systemctl.log");
    env.write_mock_script(
        "systemctl",
        &format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()),
    );
    let exe = fs::canonicalize(env!("CARGO_BIN_EXE_toly")).expect("resolve binary");
    let units = env.dir.path().join("config/systemd/user");
    fs::create_dir_all(&units).expect("create unit dir");
    let service = units.join("toly-probe.service");
    let broken = format!(
        "[Service]\nExecStart=\"{} (deleted)\" probe --notify\n",
        exe.display()
    );
    fs::write(&service, &broken).expect("write broken service");
    let run = |args: &[&str]| {
        let output = env
            .command()
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", env.dir.path().display()),
            )
            .args(args)
            .output()
            .expect("run toly");
        assert!(output.status.success(), "{args:?}: {output:?}");
    };

    run(&["uninstall", "--dry-run"]);
    assert_eq!(fs::read_to_string(&service).expect("read"), broken);

    run(&["ls"]);
    assert_eq!(
        fs::read_to_string(&service).expect("read"),
        broken.replace(" (deleted)", "")
    );
    assert_eq!(
        fs::read_to_string(&log).expect("systemctl log"),
        "--user daemon-reload\n--user try-restart toly-probe.timer\n"
    );
}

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

/// Poll step and bound while waiting for another process in the session tests.
#[cfg(unix)]
const SESSION_POLL_INTERVAL: Duration = Duration::from_millis(10);
#[cfg(unix)]
const SESSION_POLL_ATTEMPTS: u32 = 800;

/// Waits until `ready` holds, failing the test after the bounded number of polls.
#[cfg(unix)]
fn wait_until(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..SESSION_POLL_ATTEMPTS {
        if ready() {
            return;
        }
        std::thread::sleep(SESSION_POLL_INTERVAL);
    }
    panic!("timed out waiting for {what}");
}

#[cfg(unix)]
#[test]
fn rm_is_refused_while_an_agent_session_is_running() {
    let env = TestEnv::new();
    let started = env.dir.path().join("started");
    let release = env.dir.path().join("release");
    // The loop is bounded so a failing test cannot leave the agent running forever.
    let agent = env.write_mock_script(
        "agent.sh",
        &format!(
            "#!/bin/sh\n: > '{}'\ni=0\nwhile [ ! -e '{}' ] && [ $i -lt 1500 ]; do sleep 0.01; i=$((i+1)); done\n",
            started.display(),
            release.display()
        ),
    );
    env.run_ok(&["add", "codex", "work", "--no-login", "--binary", &agent]);
    let profile = env.dir.path().join("data/toly/profiles/codex/work");

    let mut run = env
        .command()
        .args(["run", "--account", "work"])
        .spawn()
        .expect("spawn run");
    wait_until("the agent to start", || started.exists());

    for args in [&["rm", "work"][..], &["rm", "work", "--purge"]] {
        let output = env.run_cli(args);
        assert!(!output.status.success(), "{args:?}: {output:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!(
                "account 'work' has 1 active session(s) (toly PID {})",
                run.id()
            )),
            "{stderr}"
        );
        assert!(profile.is_dir());
        assert!(env.run_ok(&["ls"]).contains("work"));
    }

    fs::write(&release, "").expect("release agent");
    assert!(run.wait().expect("wait for run").success());
    env.run_ok(&["rm", "work", "--purge"]);
    assert!(!profile.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn rm_ignores_dead_and_pid_recycled_sessions() {
    /// A PID above the Linux `PID_MAX_LIMIT`, so never alive.
    const DEAD_PID: u32 = 4_999_999;
    /// A start time that cannot match the live test process.
    const OTHER_START_TICKS: u64 = 1;
    let env = TestEnv::new();
    env.run_ok(&["add", "codex", "work", "--no-login"]);
    let recycled = std::process::id();
    let state = serde_json::json!({
        "statuses": [{
            "account_id": "work",
            "last_probed_at": null,
            "active_sessions": 2,
            "session_pids": [DEAD_PID, recycled],
            "session_start_ticks": { recycled.to_string(): OTHER_START_TICKS },
        }]
    });
    let state_path = env.dir.path().join("state/toly/state.json");
    fs::create_dir_all(state_path.parent().expect("state dir")).expect("create state dir");
    fs::write(&state_path, state.to_string()).expect("write state");

    env.run_ok(&["rm", "work", "--purge"]);

    assert!(
        !fs::read_to_string(state_path)
            .expect("state")
            .contains("work")
    );
}

/// A `run` that selected an account before `rm` finished must not recreate or use it.
#[cfg(target_os = "linux")]
#[test]
fn run_racing_a_removal_does_not_launch_or_recreate_the_profile() {
    let env = TestEnv::new();
    let launched = env.dir.path().join("launched");
    let agent = env.write_mock_script(
        "agent.sh",
        &format!("#!/bin/sh\n: > '{}'\n", launched.display()),
    );
    env.run_ok(&["add", "codex", "work", "--no-login", "--binary", &agent]);
    let profile = env.dir.path().join("data/toly/profiles/codex/work");
    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("create state dir");

    // Stand in for `rm`: hold the state lock while `run` starts with the old configuration.
    let lock = fs::File::create(state_dir.join("state.lock")).expect("create lock");
    lock.lock().expect("lock state");
    let run = env
        .command()
        .args(["run", "--account", "work"])
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn run");
    let waiter = format!(" {} ", run.id());
    wait_until("run to block on the state lock", || {
        fs::read_to_string("/proc/locks")
            .expect("read /proc/locks")
            .lines()
            .any(|line| line.contains("->") && line.contains(&waiter))
    });
    fs::write(env.dir.path().join("config/toly/config.toml"), "").expect("remove account");
    fs::remove_dir_all(&profile).expect("purge profile");
    lock.unlock().expect("unlock state");

    let output = run.wait_with_output().expect("wait for run");
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("was removed before the session started"),
        "{stderr}"
    );
    assert!(!launched.exists());
    assert!(!profile.exists());
}

/// Exit status of the fake agent that hits a rate limit.
#[cfg(unix)]
const RATE_LIMITED_EXIT_CODE: i32 = 7;

/// Codex stand-in whose behaviour is driven by files in the test directory.
///
/// `used-<account>` holds the used percentage reported by the quota server; without that file
/// the probe fails. `on-probe-<account>` is sourced before the quota server answers and
/// `on-launch-<account>` while the agent runs. Probes and agent launches are appended to
/// `probes.log` and `launches.log`.
#[cfg(unix)]
const SCRIPTED_QUOTA_CLI: &str = r#"#!/bin/bash
root='@ROOT@'
account="${CODEX_HOME##*/}"
if [[ "${1:-}" == app-server ]]; then
  echo "$account" >> "$root/probes.log"
  IFS= read -r _
  printf '%s\n' '{"id":1,"result":{}}'
  IFS= read -r _
  IFS= read -r _
  [[ -e "$root/on-probe-$account" ]] && . "$root/on-probe-$account"
  [[ -e "$root/used-$account" ]] || exit 2
  printf '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":%s,"resetsAt":4102444800}}}}\n' "$(< "$root/used-$account")"
elif [[ $# -eq 0 || "$1" == --* || "$1" == resume ]]; then
  echo "$account" >> "$root/launches.log"
  [[ -e "$root/on-launch-$account" ]] && . "$root/on-launch-$account"
  exit 0
else
  exit 1
fi
"#;

/// Codex accounts in decreasing order of remaining quota, so `first` is selected first.
/// `first` hits a rate limit as soon as it runs.
#[cfg(unix)]
struct QuotaFailover {
    env: TestEnv,
}

#[cfg(unix)]
impl QuotaFailover {
    /// Account ids paired with the used percentage their probes report at first.
    const ACCOUNTS: [(&'static str, u8); 3] = [("first", 10), ("second", 40), ("third", 70)];
    /// Used percentage of an exhausted account.
    const EXHAUSTED: u8 = 100;

    fn new(accounts: usize) -> Self {
        let env = TestEnv::new();
        let root = env.dir.path().display().to_string();
        let cli = env.write_mock_script("codex", &SCRIPTED_QUOTA_CLI.replace("@ROOT@", &root));
        let fixture = Self { env };
        for (id, used) in Self::ACCOUNTS.into_iter().take(accounts) {
            fixture
                .env
                .run_ok(&["add", "codex", id, "--no-login", "--binary", &cli]);
            fixture.set_used(id, used);
        }
        fixture.on_first_launch("");
        fixture
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.env.dir.path().join(name)
    }

    fn write(&self, name: &str, contents: &str) {
        fs::write(self.path(name), contents).expect("write fixture file");
    }

    fn set_used(&self, account: &str, used: u8) {
        self.write(&format!("used-{account}"), &used.to_string());
    }

    /// Runs `script` while `first` is working, right before it reports the rate limit.
    fn on_first_launch(&self, script: &str) {
        self.write(
            "on-launch-first",
            &format!(
                "{script}\necho 'Error 429: usage limit reached, try again in 45 minutes' >&2\nexit {RATE_LIMITED_EXIT_CODE}\n"
            ),
        );
    }

    /// Runs `script` inside the quota probes of `account` made after an agent was launched.
    fn on_failover_probe(&self, account: &str, script: &str) {
        self.write(
            &format!("on-probe-{account}"),
            &format!("if [[ -e \"$root/launches.log\" ]]; then\n{script}\nfi\n"),
        );
    }

    fn lines(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.path(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn launches(&self) -> Vec<String> {
        self.lines("launches.log")
    }

    fn probes_of(&self, account: &str) -> usize {
        self.lines("probes.log")
            .iter()
            .filter(|line| *line == account)
            .count()
    }

    fn run(&self) -> Output {
        self.env.run_cli(&["run", "codex", "--require-quota"])
    }

    /// Asserts that the run ended with the first agent's status and launched nothing else.
    fn assert_no_fallback(&self, output: &Output) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(self.launches(), ["first"], "{stderr}");
        assert_eq!(
            output.status.code(),
            Some(RATE_LIMITED_EXIT_CODE),
            "{stderr}"
        );
        assert!(stderr.contains("no fallback account"), "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn failover_skips_an_account_that_lost_its_quota_during_the_first_run() {
    let fixture = QuotaFailover::new(2);
    fixture.on_first_launch(&format!(
        "echo {} > \"$root/used-second\"",
        QuotaFailover::EXHAUSTED
    ));

    let output = fixture.run();

    fixture.assert_no_fallback(&output);
}

#[cfg(unix)]
#[test]
fn failover_probes_the_remaining_accounts_again_and_skips_one_whose_probe_fails() {
    let fixture = QuotaFailover::new(3);
    fixture.on_first_launch("rm \"$root/used-second\"");

    let output = fixture.run();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.launches(), ["first", "third"]);
    // The account that already failed cannot be chosen, so it is not probed again.
    for (account, probes) in [("first", 1), ("second", 2), ("third", 2)] {
        assert_eq!(fixture.probes_of(account), probes, "{account}");
    }
}

#[cfg(unix)]
#[test]
fn failover_keeps_the_agent_exit_code_when_the_refresh_cannot_be_saved() {
    let fixture = QuotaFailover::new(2);
    // A directory in place of the state file makes saving the probe result fail.
    fixture.on_failover_probe(
        "second",
        "mv \"$root/state/toly/state.json\" \"$root/state.backup\"\nmkdir \"$root/state/toly/state.json\"",
    );

    let output = fixture.run();

    fixture.assert_no_fallback(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to refresh quota"), "{stderr}");
}

/// Sends `SIGINT` to `toly` from inside a probe that then answers successfully.
#[cfg(unix)]
const INTERRUPT_DURING_PROBE: &str = "kill -INT $PPID\nsleep 0.2";

#[cfg(unix)]
#[test]
fn interrupt_during_the_first_quota_refresh_launches_no_agent() {
    let fixture = QuotaFailover::new(2);
    fixture.write("on-probe-second", INTERRUPT_DURING_PROBE);

    let output = fixture.run();

    assert_eq!(output.status.code(), Some(SIGINT_EXIT_CODE), "{output:?}");
    assert_eq!(fixture.launches(), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn interrupt_during_the_failover_quota_refresh_launches_no_agent() {
    let fixture = QuotaFailover::new(2);
    fixture.on_failover_probe("second", INTERRUPT_DURING_PROBE);

    let output = fixture.run();

    assert_eq!(output.status.code(), Some(SIGINT_EXIT_CODE), "{output:?}");
    assert_eq!(fixture.launches(), ["first"]);
}

/// A background probe may finish after this run's refresh started although it queried the
/// provider before, so only the run's own result may decide.
#[cfg(unix)]
#[test]
fn failover_ignores_a_newer_reading_saved_by_another_process() {
    for own_result in [
        "echo 100 > \"$root/used-second\"",
        "rm \"$root/used-second\"",
    ] {
        let fixture = QuotaFailover::new(2);
        let other_reading = r#"{"statuses":[{"account_id":"second","last_probed_at":"2099-01-01T00:00:00Z","windows":[{"window_name":"primary","bucket":"default","remaining":90,"resets_at":null}]}]}"#;
        fixture.on_failover_probe(
            "second",
            &format!("echo '{other_reading}' > \"$root/state/toly/state.json\"\n{own_result}"),
        );

        let output = fixture.run();

        fixture.assert_no_fallback(&output);
        // The newer reading itself is still what stays persisted.
        let state = fs::read_to_string(fixture.path("state/toly/state.json")).expect("state");
        assert!(state.contains("2099-01-01T00:00:00Z"), "{state}");
    }
}

#[cfg(unix)]
#[test]
fn failover_does_not_recreate_an_account_removed_during_the_first_run() {
    let fixture = QuotaFailover::new(2);
    fixture.on_first_launch(&format!(
        "'{}' rm second --purge >&2",
        env!("CARGO_BIN_EXE_toly")
    ));

    let output = fixture.run();

    fixture.assert_no_fallback(&output);
    assert_eq!(fixture.probes_of("second"), 1);
    assert!(!fixture.path("data/toly/profiles/codex/second").exists());
}

#[cfg(unix)]
#[test]
fn resuming_on_a_disabled_account_requires_a_new_measurement() {
    let fixture = QuotaFailover::new(1);
    fixture.write("on-launch-first", "");
    let resume = ["run", "codex", "--require-quota", "--", "resume", "--last"];
    assert!(fixture.run().status.success());
    fixture.env.run_ok(&["disable", "first"]);

    fixture.env.run_ok(&resume);
    assert_eq!(fixture.probes_of("first"), 2);

    fixture.set_used("first", QuotaFailover::EXHAUSTED);
    let output = fixture.env.run_cli(&resume);

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fixture.launches(), ["first", "first"]);
}

#[cfg(unix)]
#[test]
fn quota_is_not_probed_without_require_quota_or_for_a_dry_run() {
    let fixture = QuotaFailover::new(2);
    // Accounts without a recorded reading are routable only without `--require-quota`.
    let output = fixture.env.run_cli(&["run", "codex"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.launches(), ["first", "second"]);
    let dry_run = fixture
        .env
        .run_cli(&["run", "codex", "--require-quota", "--dry-run"]);
    assert!(!dry_run.status.success(), "{dry_run:?}");
    assert_eq!(fixture.lines("probes.log"), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn auto_run_refreshes_once_and_does_not_fail_over() {
    let fixture = QuotaFailover::new(2);

    let output = fixture.env.run_cli(&["auto", "run"]);

    assert_eq!(output.status.code(), Some(RATE_LIMITED_EXIT_CODE));
    assert_eq!(fixture.launches(), ["first"]);
    for account in ["first", "second"] {
        assert_eq!(fixture.probes_of(account), 1, "{account}");
    }
}

/// Fake `systemctl` that logs each call and sources `on-disable` when the timer is disabled.
#[cfg(unix)]
const SCRIPTED_SYSTEMCTL: &str = r#"#!/bin/sh
root='@ROOT@'
echo "$*" >> "$root/systemctl.log"
case "$*" in
  *disable*) if [ -e "$root/on-disable" ]; then . "$root/on-disable"; fi ;;
esac
"#;

/// A complete fake installation: shell hook, completion, probe units, a disposable binary
/// and Codex accounts whose agents run until released.
#[cfg(unix)]
struct PurgeFixture {
    env: TestEnv,
}

#[cfg(unix)]
impl PurgeFixture {
    const ACCOUNTS: [&'static str; 3] = ["busy", "idle", "other"];
    /// Disposable file that stands in for the installed binary.
    const BINARY: &'static str = "toly-copy";

    fn new() -> Self {
        let env = TestEnv::new();
        let root = env.dir.path().display().to_string();
        env.write_mock_script("systemctl", &SCRIPTED_SYSTEMCTL.replace("@ROOT@", &root));
        // The loop is bounded so a failing test cannot leave an agent running forever.
        let agent = env.write_mock_script(
            "agent.sh",
            &format!(
                "#!/bin/sh\n: > '{root}'/started-\"${{CODEX_HOME##*/}}\"\ni=0\nwhile [ ! -e '{root}/release' ] && [ $i -lt 1500 ]; do sleep 0.01; i=$((i+1)); done\n"
            ),
        );
        let fixture = Self { env };
        fixture.write(Self::BINARY, "bin");
        fixture.write("home/.bashrc", "export KEEP=1\n");
        for id in Self::ACCOUNTS {
            fixture.run_ok(&["add", "codex", id, "--no-login", "--binary", &agent]);
        }
        fixture.run_ok(&["setup", "--interval-minutes", "15"]);
        fixture.run_ok(&["setup", "shell"]);
        fixture.run_ok(&["setup", "completion"]);
        fixture.write("systemctl.log", "");
        fixture
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.env.dir.path().join(name)
    }

    fn write(&self, name: &str, contents: &str) {
        fs::write(self.path(name), contents).expect("write fixture file");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.path(name)).expect("read fixture file")
    }

    fn command(&self) -> Command {
        let mut command = self.env.command();
        command
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.env.dir.path().display()),
            )
            .env("TOLY_UNINSTALL_BIN", self.path(Self::BINARY));
        command
    }

    fn run_cli(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("spawn toly")
    }

    fn run_ok(&self, args: &[&str]) {
        let output = self.run_cli(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    }

    fn start_session(&self, account: &str) -> Child {
        let child = self
            .command()
            .args(["run", "--account", account])
            .spawn()
            .expect("spawn run");
        let started = self.path(&format!("started-{account}"));
        wait_until("the agent to start", || started.exists());
        child
    }

    fn finish_sessions(&self, sessions: Vec<Child>) {
        self.write("release", "");
        for mut session in sessions {
            assert!(session.wait().expect("wait for run").success());
        }
    }

    /// Contents of every file a purge may delete or rewrite; also asserts the profiles exist.
    fn installation(&self) -> Vec<String> {
        for id in Self::ACCOUNTS {
            let profile = self.path(&format!("data/toly/profiles/codex/{id}"));
            assert!(profile.is_dir(), "{}", profile.display());
        }
        [
            Self::BINARY,
            "home/.bashrc",
            "config/systemd/user/toly-probe.service",
            "config/systemd/user/toly-probe.timer",
            "config/toly/config.toml",
        ]
        .into_iter()
        .map(|name| self.read(name))
        .collect()
    }

    fn assert_refused(&self, output: &Output, sessions: &[(&str, u32)]) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{output:?}");
        assert!(stderr.contains("nothing was removed"), "{stderr}");
        for (account, pid) in sessions {
            let expected = format!("account '{account}' has 1 active session(s) (toly PID {pid})");
            assert!(stderr.contains(&expected), "{stderr}");
        }
        assert!(!stderr.contains("'idle'"), "{stderr}");
        assert_eq!(self.read("systemctl.log"), "", "{stderr}");
    }
}

#[cfg(unix)]
#[test]
fn uninstall_purge_is_refused_while_agent_sessions_are_running() {
    let fixture = PurgeFixture::new();
    let sessions = vec![
        fixture.start_session("busy"),
        fixture.start_session("other"),
    ];
    let live = [("busy", sessions[0].id()), ("other", sessions[1].id())];
    let before = fixture.installation();

    for args in [
        &["uninstall", "--purge", "--yes"][..],
        &["uninstall", "--purge", "-y"],
        &["uninstall", "--purge"],
    ] {
        let output = fixture.run_cli(args);

        fixture.assert_refused(&output, &live);
        // Refused before asking for a confirmation that could not be honoured.
        assert!(!String::from_utf8_lossy(&output.stdout).contains("[y/N]"));
        assert_eq!(fixture.installation(), before, "{args:?}");
    }

    fixture.finish_sessions(sessions);
    fixture.run_ok(&["uninstall", "--purge", "--yes"]);
    for removed in [
        PurgeFixture::BINARY,
        "config/toly",
        "state/toly",
        "data/toly",
    ] {
        assert!(!fixture.path(removed).exists(), "{removed}");
    }
}

/// The confirmation prompt can stay open indefinitely, so the first check is not enough.
#[cfg(unix)]
#[test]
fn uninstall_purge_checks_sessions_again_after_the_confirmation() {
    use std::io::{Read as _, Write as _};
    /// End of the confirmation prompt, which has no newline.
    const PROMPT_END: &[u8] = b"[y/N] ";

    let fixture = PurgeFixture::new();
    let before = fixture.installation();
    let mut uninstall = fixture
        .command()
        .args(["uninstall", "--purge"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn uninstall");
    let stdout = uninstall.stdout.as_mut().expect("uninstall stdout");
    let mut printed = Vec::new();
    while !printed.ends_with(PROMPT_END) {
        let mut byte = [0];
        stdout.read_exact(&mut byte).expect("read up to the prompt");
        printed.extend(byte);
    }

    let session = fixture.start_session("busy");
    uninstall
        .stdin
        .take()
        .expect("uninstall stdin")
        .write_all(b"y\n")
        .expect("confirm");
    let output = uninstall.wait_with_output().expect("wait for uninstall");

    fixture.assert_refused(&output, &[("busy", session.id())]);
    assert_eq!(fixture.installation(), before);
    fixture.finish_sessions(vec![session]);
}

/// A `run` that starts once the purge is deleting must wait, then find no account.
#[cfg(target_os = "linux")]
#[test]
fn run_starting_during_a_purge_does_not_launch_an_agent() {
    let fixture = PurgeFixture::new();
    let root = fixture.env.dir.path().display().to_string();
    // Disabling the timer happens mid-purge: start a `run` there and let it reach the state
    // lock (or, if nothing holds it, launch its agent) before the purge continues.
    fixture.write(
        "on-disable",
        &format!(
            "'{exe}' run --account busy </dev/null >/dev/null 2>'{root}/run.err' &\n\
             pid=$!\ni=0\n\
             while [ ! -e '{root}/started-busy' ] && ! grep -q -- \"->.* $pid \" /proc/locks && [ $i -lt 500 ]; do sleep 0.01; i=$((i+1)); done\n",
            exe = env!("CARGO_BIN_EXE_toly"),
        ),
    );

    fixture.run_ok(&["uninstall", "--purge", "--yes"]);

    wait_until("the late run to be refused", || {
        fs::read_to_string(fixture.path("run.err"))
            .is_ok_and(|err| err.contains("was removed before the session started"))
    });
    assert!(!fixture.path("started-busy").exists());
    assert!(!fixture.path("config/toly").exists());
    assert!(!fixture.path("data/toly").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn uninstall_purge_ignores_dead_and_pid_recycled_sessions() {
    /// A PID above the Linux `PID_MAX_LIMIT`, so never alive.
    const DEAD_PID: u32 = 4_999_999;
    /// A start time that cannot match the live test process.
    const OTHER_START_TICKS: u64 = 1;
    let fixture = PurgeFixture::new();
    let recycled = std::process::id();
    let state = serde_json::json!({
        "statuses": [{
            "account_id": "busy",
            "last_probed_at": null,
            "active_sessions": 2,
            "session_pids": [DEAD_PID, recycled],
            "session_start_ticks": { recycled.to_string(): OTHER_START_TICKS },
        }]
    });
    fs::create_dir_all(fixture.path("state/toly")).expect("create state dir");
    fixture.write("state/toly/state.json", &state.to_string());

    fixture.run_ok(&["uninstall", "--purge", "--yes"]);

    assert!(!fixture.path("data/toly").exists());
}

/// Reset instant far enough ahead for its cooldown to stay active.
const FAR_RESET: &str = "2099-01-01T00:00:00+00:00";

/// Claude accounts covering every reason to be skipped, plus an account of another provider.
/// Configuration order is the order of the explanation.
fn env_with_every_skip_reason() -> TestEnv {
    let env = TestEnv::new();
    for (provider, id, priority) in [
        ("claude", "chosen", "10"),
        ("claude", "spare", "20"),
        ("claude", "off", "30"),
        ("claude", "signed-out", "40"),
        ("claude", "cooling", "50"),
        ("claude", "spent", "60"),
        ("codex", "other", "70"),
    ] {
        env.run_ok(&["add", provider, id, "--no-login", "--priority", priority]);
    }
    env.run_ok(&["disable", "off"]);
    let state = serde_json::json!({ "statuses": [
        {
            "account_id": "signed-out",
            "last_probed_at": null,
            "last_probe_error": { "kind": "authentication", "message": "not logged in" },
        },
        {
            "account_id": "cooling",
            "last_probed_at": null,
            "cooldowns": [{ "bucket": "default", "resets_at": FAR_RESET, "reason": "manual" }],
        },
        {
            "account_id": "spent",
            "last_probed_at": null,
            "windows": [
                { "window_name": "weekly", "bucket": "default", "remaining": 0, "resets_at": null },
            ],
        },
    ]});
    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("create state dir");
    fs::write(state_dir.join("state.json"), state.to_string()).expect("write state");
    env
}

#[test]
fn dry_run_prints_the_whole_routing_explanation() {
    let env = env_with_every_skip_reason();
    let profile = env.dir.path().join("data/toly/profiles/claude/chosen");

    let output = env.run_ok(&[
        "run",
        "claude",
        "--policy",
        "priority",
        "--dry-run",
        "--",
        "--verbose",
    ]);

    let explanation = format!(
        "account: chosen
policy: priority
selection: highest-ranked available account
skipped spare (claude:default): eligible; selection precedence or policy favored the chosen account
skipped off (claude:default): disabled
skipped signed-out (claude:default): login required (toly login signed-out)
skipped cooling (claude:default): blocked until {FAR_RESET}
skipped spent (claude:default): quota exhausted; reset time unknown
skipped other: outside routing targets
target: claude:default
executable: "
    );
    assert!(output.starts_with(&explanation), "{output}");
    assert!(
        output.contains(&format!("env: CLAUDE_CONFIG_DIR={}\n", profile.display())),
        "{output}"
    );
    assert!(output.ends_with("args: [\"--verbose\"]\n"), "{output}");
}

#[test]
fn dry_run_explains_chains_preferences_and_forced_accounts() {
    let env = env_with_every_skip_reason();
    let config = env.dir.path().join("config/toly/config.toml");
    let raw = fs::read_to_string(&config).expect("read config");
    assert!(raw.contains("[fallback_chains]"), "{raw}");
    fs::write(
        &config,
        raw.replace(
            "[fallback_chains]",
            "[fallback_chains]\nmine = [\"claude:default\", \"claude:opus\"]",
        ),
    )
    .expect("write chain");
    fs::write(
        env.dir.path().join(".toly.toml"),
        "[preferred_accounts]\nclaude = \"spare\"\n",
    )
    .expect("write project config");

    let output = env.run_ok(&[
        "run",
        "--chain",
        "mine",
        "--policy",
        "priority",
        "--dry-run",
    ]);

    assert!(
        output.starts_with(
            "account: chosen
policy: priority
selection: first available fallback target, ranked by policy
chain: mine
project preference for claude: spare
skipped spare (claude:default): eligible; selection precedence or policy favored the chosen account
skipped spare (claude:opus): eligible; selection precedence or policy favored the chosen account
skipped off (claude:default): disabled
skipped off (claude:opus): disabled
"
        ),
        "{output}"
    );

    let forced = env.run_ok(&["run", "--account", "spare", "--dry-run"]);
    assert!(
        forced.starts_with(
            "account: spare
policy: most-quota
selection: explicit account
project preference for claude: spare
skipped chosen (claude:default): eligible; selection precedence or policy favored the chosen account
"
        ),
        "{forced}"
    );
}

#[test]
fn routing_failure_lists_every_reason_and_the_next_release() {
    let env = env_with_every_skip_reason();
    env.run_ok(&["disable", "chosen"]);
    env.run_ok(&["disable", "spare"]);

    let output = env.run_cli(&["run", "claude", "--dry-run"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = format!(
        "chosen (claude:default): disabled; spare (claude:default): disabled; off (claude:default): disabled; signed-out (claude:default): login required (toly login signed-out); cooling (claude:default): blocked until {FAR_RESET}; spent (claude:default): quota exhausted; reset time unknown; next known availability: {FAR_RESET}; inspect with `toly ls claude` and `toly doctor`"
    );
    assert!(stderr.contains(&expected), "{stderr}");
}

#[cfg(unix)]
#[test]
fn run_exits_with_the_status_of_the_agent() {
    /// Exit status of a fake agent that fails.
    const AGENT_FAILURE_CODE: i32 = 7;
    /// Status of `toly` when a signal ends the agent, which then has no code.
    const KILLED_AGENT_CODE: i32 = 1;
    let env = TestEnv::new();
    let agent = env.write_mock_script("agent.sh", "#!/bin/sh\nexit 0\n");
    env.run_ok(&["add", "codex", "work", "--no-login", "--binary", &agent]);

    for (body, expected) in [
        ("exit 0".to_owned(), 0),
        (format!("exit {AGENT_FAILURE_CODE}"), AGENT_FAILURE_CODE),
        ("kill -KILL $$".to_owned(), KILLED_AGENT_CODE),
    ] {
        env.write_mock_script("agent.sh", &format!("#!/bin/sh\n{body}\n"));
        // `auto run` is covered by `auto_run_refreshes_once_and_does_not_fail_over`.
        for args in [&["run", "codex"][..], &["run", "--account", "work"]] {
            let output = env.run_cli(args);
            assert_eq!(output.status.code(), Some(expected), "{body} {output:?}");
        }
    }
}

/// A terminal sends `Ctrl-C` to its whole foreground group: `toly` and the agent.
#[cfg(unix)]
#[test]
fn ctrl_c_during_an_agent_ends_the_cli_after_the_agent() {
    use std::os::unix::process::CommandExt as _;
    /// Exit status of a fake agent that fails.
    const AGENT_FAILURE_CODE: i32 = 7;

    // An agent that ends cleanly still leaves the CLI interrupted; a failure wins.
    for (agent_code, expected) in [
        (0, SIGINT_EXIT_CODE),
        (AGENT_FAILURE_CODE, AGENT_FAILURE_CODE),
    ] {
        let env = TestEnv::new();
        let started = env.dir.path().join("started");
        // The loop is bounded so a failing test cannot leave the agent running forever.
        let agent = env.write_mock_script(
            "agent.sh",
            &format!(
                "#!/bin/sh\ntrap 'exit {agent_code}' INT\n: > '{}'\ni=0\nwhile [ $i -lt 1500 ]; do sleep 0.01; i=$((i+1)); done\n",
                started.display()
            ),
        );
        env.run_ok(&["add", "codex", "work", "--no-login", "--binary", &agent]);
        let mut run = env
            .command()
            .args(["run", "--account", "work"])
            .process_group(0)
            .spawn()
            .expect("spawn run");
        wait_until("the agent to start", || started.exists());

        let signalled = Command::new("kill")
            .args(["-INT", "--", &format!("-{}", run.id())])
            .status()
            .expect("send SIGINT to the group");
        assert!(signalled.success());

        let status = run.wait().expect("wait for run");
        assert_eq!(status.code(), Some(expected), "agent exit {agent_code}");
        let state =
            fs::read_to_string(env.dir.path().join("state/toly/state.json")).expect("read state");
        assert!(state.contains("\"active_sessions\": 0"), "{state}");
    }
}

#[test]
fn add_records_the_connection_and_later_commands_keep_it() {
    let env = TestEnv::new();
    for id in ["first", "second", "third"] {
        env.run_ok(&["add", "codex", id, "--no-login"]);
    }
    let config = env.dir.path().join("config/toly/config.toml");
    let record = |id: &str| {
        let raw = fs::read_to_string(&config).expect("read config");
        let section = raw
            .split("[[accounts]]")
            .find(|section| section.contains(&format!("id = \"{id}\"")))
            .unwrap_or_else(|| panic!("no account {id}: {raw}"))
            .to_owned();
        section
            .lines()
            .filter(|line| line.starts_with("connected_at = ") || line.starts_with("shade = "))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let third = record("third");
    assert_eq!(third.len(), 2, "{third:?}");
    // `second` and `third` are companions of `first`, so they wear different shades.
    assert_eq!(record("second")[1], "shade = 0");
    assert_eq!(third[1], "shade = 1");

    env.run_ok(&["edit", "third", "--priority", "1"]);
    env.run_ok(&["disable", "third"]);
    env.run_ok(&["rm", "second"]);

    assert_eq!(record("third"), third);
}

/// Fake CLI keeping its login under `HOME`: stores `LOGIN_AS` when set, else prints it.
#[cfg(unix)]
const HOME_LOGIN_CLI: &str = "#!/bin/sh\n\
if [ -n \"$LOGIN_AS\" ]; then mkdir -p \"$HOME/.fakecli\" && echo \"$LOGIN_AS\" > \"$HOME/.fakecli/token\"\n\
else cat \"$HOME/.fakecli/token\" 2>/dev/null || echo none; fi\n";

#[cfg(unix)]
#[test]
fn new_custom_accounts_keep_logins_apart_from_each_other_and_the_host() {
    let env = TestEnv::new();
    let cli = env.write_mock_script("fakecli", HOME_LOGIN_CLI);
    let host_token = env.dir.path().join("home/.fakecli/token");
    fs::create_dir_all(host_token.parent().expect("parent")).expect("mkdir");
    fs::write(&host_token, "host\n").expect("host login");
    for id in ["a", "b"] {
        let added = env.run_ok(&[
            "add",
            "custom",
            id,
            "--no-login",
            "--binary",
            &cli,
            "--login-path",
            ".fakecli",
        ]);
        assert!(added.contains("note: only the paths given"), "{added}");
    }
    assert!(env.run_ok(&["run", "a"]).contains("none"));

    let login = env
        .command()
        .env("LOGIN_AS", "first")
        .args(["login", "a"])
        .output()
        .expect("login");
    assert!(login.status.success(), "{login:?}");

    assert!(env.run_ok(&["run", "a"]).contains("first"));
    assert!(env.run_ok(&["run", "b"]).contains("none"));
    assert_eq!(fs::read_to_string(host_token).expect("host"), "host\n");
}

#[cfg(unix)]
#[test]
fn custom_accounts_require_the_login_path_unless_tooling_is_isolated() {
    let env = TestEnv::new();
    let missing = env.run_cli(&["add", "custom", "a", "--no-login"]);
    assert!(!missing.status.success());
    let error = String::from_utf8_lossy(&missing.stderr);
    assert!(error.contains("need --login-path"), "{error}");
    let known = env.run_cli(&["add", "claude", "c", "--no-login", "--login-path", ".x"]);
    assert!(!known.status.success());
    assert!(!env.run_ok(&["ls"]).contains("claude"));
    env.run_ok(&["add", "custom", "b", "--no-login", "--isolate-tools"]);
}

#[cfg(unix)]
#[test]
fn share_flag_links_declared_paths_only_where_home_is_replaced() {
    let env = TestEnv::new();
    let cli = env.write_mock_script("fakecli", HOME_LOGIN_CLI);
    fs::create_dir_all(env.dir.path().join("home/.fakecli")).expect("mkdir");
    fs::write(env.dir.path().join("home/.fakecli/token"), "host\n").expect("host login");

    env.run_ok(&[
        "add",
        "custom",
        "shared",
        "--isolate-tools",
        "--no-login",
        "--binary",
        &cli,
        "--share",
        ".fakecli",
    ]);
    assert!(env.run_ok(&["run", "shared"]).contains("host"));

    let native = env.run_cli(&["add", "claude", "c", "--no-login", "--share", ".x"]);
    assert!(!native.status.success());
    let exposing = env.run_cli(&[
        "add",
        "opencode",
        "o",
        "--no-login",
        "--share",
        ".local/share",
    ]);
    assert!(!exposing.status.success());
    let error = String::from_utf8_lossy(&exposing.stderr);
    assert!(error.contains("would expose a login"), "{error}");
    assert!(!env.run_ok(&["ls"]).contains("opencode"));
}

#[test]
fn new_accounts_persist_allowlist_sharing_and_old_entries_stay_unchanged() {
    let env = TestEnv::new();
    let config_dir = env.dir.path().join("config/toly");
    fs::create_dir_all(&config_dir).expect("mkdir");
    fs::write(
        config_dir.join("config.toml"),
        "[[accounts]]\nid = \"old\"\nprovider = \"custom\"\nlabel = \"Old\"\n",
    )
    .expect("old config");

    env.run_ok(&["add", "claude", "fresh", "--no-login"]);

    let saved = fs::read_to_string(config_dir.join("config.toml")).expect("saved");
    let accounts: Vec<&str> = saved.split("[[accounts]]").skip(1).collect();
    let entry = |id: &str| {
        *accounts
            .iter()
            .find(|entry| entry.contains(&format!("id = \"{id}\"")))
            .expect("entry")
    };
    assert!(!entry("old").contains("sharing"), "{saved}");
    assert!(entry("old").contains("mirror_home = true"), "{saved}");
    assert!(
        entry("fresh").contains("sharing = \"allowlist\""),
        "{saved}"
    );
    assert!(entry("fresh").contains("mirror_home = false"), "{saved}");

    let report = env.run_cli(&["doctor"]);
    let report = String::from_utf8_lossy(&report.stdout);
    let warned: Vec<&str> = report
        .lines()
        .filter(|line| line.contains("created without `sharing"))
        .collect();
    assert_eq!(warned.len(), 1, "{report}");
    assert!(warned[0].contains(" old "), "{report}");
}

/// Fake `agy` or `codex`: a usage probe succeeds while `signed-in` exists, and anything else
/// exits with the status in `login-exit`.
#[cfg(unix)]
const LOGIN_CLI: &str = "#!/bin/sh\n\
case \"$*\" in\n\
  *usage*) [ -e '@ROOT@/signed-in' ] || exit 1; printf 'Gemini Models\\tWeekly Limit Remaining\\t43%%\\n' ;;\n\
  *status*|app-server) exit 1 ;;\n\
  *) exit \"$(cat '@ROOT@/login-exit')\" ;;\n\
esac\n";

/// The `agy` login stays open after signing in, so the user leaves it with `Ctrl-C`.
#[cfg(unix)]
#[test]
fn an_interrupted_login_counts_only_for_agy_and_only_when_a_probe_confirms_it() {
    /// Exit status of a login that was interrupted.
    const INTERRUPTED: &str = "130";
    /// Exit status of a login that failed on its own.
    const FAILED: &str = "1";
    let env = TestEnv::new();
    let root = env.dir.path().display().to_string();
    let cli = env.write_mock_script("cli.sh", &LOGIN_CLI.replace("@ROOT@", &root));
    for provider in ["agy", "codex"] {
        env.run_ok(&["add", provider, provider, "--no-login", "--binary", &cli]);
    }
    let signed_in = env.dir.path().join("signed-in");

    for (provider, exit, confirmed, succeeds) in [
        ("agy", INTERRUPTED, true, true),
        ("agy", INTERRUPTED, false, false),
        ("agy", FAILED, true, false),
        ("codex", INTERRUPTED, true, false),
    ] {
        fs::write(env.dir.path().join("login-exit"), exit).expect("set login exit");
        if confirmed {
            fs::write(&signed_in, "").expect("sign in");
        } else {
            let _ = fs::remove_file(&signed_in);
        }

        let output = env.run_cli(&["login", provider]);

        let case = format!("{provider} {exit} {confirmed}: {output:?}");
        assert_eq!(output.status.success(), succeeds, "{case}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Only `agy` is probed after a failed login.
        assert_eq!(
            stdout.contains(&format!("{provider}: ")),
            provider == "agy",
            "{case}"
        );
        if !succeeds {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains(&format!("exited with status {exit}")),
                "{case}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn opencode_without_an_account_runs_with_the_host_configuration() {
    /// Exit status of the fake host `opencode`.
    const HOST_EXIT_CODE: i32 = 5;
    let env = TestEnv::new();
    env.write_mock_script(
        "opencode",
        &format!("#!/bin/sh\necho \"host $HOME $*\"\nexit {HOST_EXIT_CODE}\n"),
    );
    let path = format!("{}:/usr/bin:/bin", env.dir.path().display());
    let run = |args: &[&str]| {
        env.command()
            .env("PATH", &path)
            .args(args)
            .output()
            .expect("run toly")
    };

    let preview = run(&["run", "opencode", "--dry-run"]);
    assert_eq!(
        String::from_utf8_lossy(&preview.stdout),
        format!(
            "selection: native OpenCode configuration\nexecutable: {}\n",
            env.dir.path().join("opencode").display()
        )
    );
    let launched = run(&["run", "opencode", "--", "--print"]);
    assert_eq!(launched.status.code(), Some(HOST_EXIT_CODE), "{launched:?}");
    assert_eq!(
        String::from_utf8_lossy(&launched.stdout),
        format!("host {} --print\n", env.dir.path().join("home").display())
    );
    // Other providers need an account.
    let other = run(&["run", "claude"]);
    assert!(!other.status.success(), "{other:?}");
}

#[cfg(unix)]
#[test]
fn import_pipes_opencode_credentials_into_the_new_profile() {
    let env = TestEnv::new();
    let home = env.dir.path().join("home");
    fs::create_dir_all(home.join(".local/bin")).expect("mkdir bin");
    fs::create_dir_all(home.join(".local/share/opencode")).expect("mkdir data");
    fs::write(home.join(".local/share/opencode/auth.json"), "{}").expect("host auth");
    let cli = env.write_mock_script(
        "home/.local/bin/opencode",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  'auth export') [ \"$HOME\" = '{home}' ] && [ ! -e \"$HOME/broken\" ] && echo exported-credentials ;;\n  'auth import') cat > \"$XDG_DATA_HOME/imported\" ;;\nesac\n",
            home = home.display()
        ),
    );
    assert!(Path::new(&cli).is_file());

    let imported = env.run_ok(&["import", "--provider", "opencode"]);

    assert!(
        imported.contains("  credentials: exported from host and imported\n"),
        "{imported}"
    );
    let received = env
        .dir
        .path()
        .join("data/toly/profiles/opencode/opencode-host/home/.local/share/imported");
    assert_eq!(
        fs::read_to_string(received).expect("imported credentials"),
        "exported-credentials\n"
    );

    fs::write(home.join("broken"), "").expect("break export");
    let failed = env.run_cli(&["import", "--provider", "opencode", "--refresh"]);
    assert!(failed.status.success(), "{failed:?}");
    assert!(!String::from_utf8_lossy(&failed.stdout).contains("credentials: exported"));
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(
        stderr.contains("opencode credential transfer failed"),
        "{stderr}"
    );
    assert!(
        stderr.contains("`opencode auth export` exited with"),
        "{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn required_quota_passes_agy_the_model_of_the_measured_family() {
    let env = TestEnv::new();
    let root = env.dir.path().display().to_string();
    let cli = env.write_mock_script(
        "agy.sh",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *usage*) printf '%s Models\\tWeekly Limit Remaining\\t43%%\\n' \"$(cat '{root}/family')\" ;;\n  *) echo \"agent $*\" ;;\nesac\n"
        ),
    );
    env.run_ok(&["add", "agy", "work", "--no-login", "--binary", &cli]);

    for (family, model) in [
        ("Gemini", "gemini-4-carbon-medium"),
        ("Claude", "claude-sonnet-5-5-medium"),
    ] {
        fs::write(env.dir.path().join("family"), family).expect("set family");

        let launched = env.run_ok(&["run", "agy", "--require-quota", "--", "-p", "hi"]);

        assert!(
            launched.contains(&format!("agent --model {model} -p hi\n")),
            "{launched}"
        );
        let conflict = env.run_cli(&["run", "agy", "--require-quota", "--", "-m", "other"]);
        assert!(!conflict.status.success(), "{conflict:?}");
        assert!(
            String::from_utf8_lossy(&conflict.stderr).contains("an explicit agent model conflicts"),
            "{conflict:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn use_leaves_a_project_file_that_toly_ignores_as_it_is() {
    use std::os::unix::fs::PermissionsExt;
    let env = TestEnv::new();
    env.run_ok(&["add", "codex", "work", "--no-login"]);
    let project = env.dir.path().join("project");
    fs::create_dir_all(project.join(".git")).expect("project");
    let file = project.join(".toly.toml");
    fs::write(&file, "# anyone may write this\n").expect("file");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o666)).expect("mode");

    let output = env
        .command()
        .args(["use", "--policy", "priority"])
        .current_dir(&project)
        .output()
        .expect("run use");

    let error = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{output:?}");
    assert!(error.contains("toly ignores the .toly.toml"), "{error}");
    assert_eq!(
        fs::read_to_string(&file).expect("file"),
        "# anyone may write this\n"
    );
}
