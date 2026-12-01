//! Running an agent in its account.

use std::fs;
use std::path::Path;
use std::process::Command;

#[cfg(unix)]
use std::process::Stdio;

use crate::support::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Fake `agy` or `codex`: a usage probe succeeds while `signed-in` exists, and anything else
/// exits with the status in `login-exit`.
#[cfg(unix)]
const LOGIN_CLI: &str = "#!/bin/sh\n\
case \"$*\" in\n\
  *usage*) [ -e '@ROOT@/signed-in' ] || exit 1; printf 'Gemini Models\\tWeekly Limit Remaining\\t43%%\\n' ;;\n\
  *status*|app-server) exit 1 ;;\n\
  *) exit \"$(cat '@ROOT@/login-exit')\" ;;\n\
esac\n";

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
fn the_project_file_of_the_former_name_applies_until_there_is_a_new_one() {
    let env = TestEnv::new();
    for (id, priority) in [("claude-preferred", "90"), ("claude-first", "1")] {
        env.run_ok(&["add", "claude", id, "--no-login", "--priority", priority]);
    }
    let project = env.dir.path().join("project");
    fs::create_dir_all(&project).expect("project");
    let former = project.join(".tayassu.toml");
    let current = project.join(".toly.toml");
    let preference = "[preferred_accounts]\nclaude = \"claude-preferred\"\n";
    fs::write(&former, preference).expect("former file");
    let chosen = || {
        let output = env.run_cli_in(&project, &["where", "claude"]);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf8")
    };

    assert!(
        chosen().contains("account: claude-preferred"),
        "{}",
        chosen()
    );

    // A change goes to the new name and keeps what the former file said.
    let used = env.run_cli_in(&project, &["use", "--policy", "priority"]);
    assert!(used.status.success(), "{used:?}");
    let written = fs::read_to_string(&current).expect("new file");
    assert!(written.contains("claude-preferred"), "{written}");
    assert!(written.contains("priority"), "{written}");
    assert_eq!(fs::read_to_string(&former).expect("former"), preference);

    fs::write(&current, "").expect("empty new file");
    assert!(chosen().contains("account: claude-first"), "{}", chosen());
}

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
