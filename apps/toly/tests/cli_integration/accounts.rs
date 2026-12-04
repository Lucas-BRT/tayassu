//! Adding, listing and removing accounts.

use std::fs;

use crate::support::*;

/// Fake CLI keeping its login under `HOME`: stores `LOGIN_AS` when set, else prints it.
#[cfg(unix)]
const HOME_LOGIN_CLI: &str = "#!/bin/sh\n\
if [ -n \"$LOGIN_AS\" ]; then mkdir -p \"$HOME/.fakecli\" && echo \"$LOGIN_AS\" > \"$HOME/.fakecli/token\"\n\
else cat \"$HOME/.fakecli/token\" 2>/dev/null || echo none; fi\n";

#[cfg(unix)]
#[test]
fn import_leaves_a_login_saved_in_a_kept_profile_unless_told_to_replace_it() {
    let env = TestEnv::new();
    env.write_mock_script("claude", "#!/bin/sh\nexit 0\n");
    let host = env.dir.path().join("home/.claude/.credentials.json");
    fs::create_dir_all(host.parent().expect("parent")).expect("host dir");
    fs::write(&host, "host-login").expect("host login");
    let import = |extra: &[&str]| {
        let path = format!("{}:/usr/bin:/bin", env.dir.path().display());
        let output = env
            .command()
            .env("PATH", path)
            .args(["import", "--provider", "claude"])
            .args(extra)
            .output()
            .expect("spawn toly");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("utf8")
    };
    let saved = env
        .dir
        .path()
        .join("data/toly/profiles/claude/claude-host/.credentials.json");
    let login = || fs::read_to_string(&saved).expect("saved login");

    import(&[]);
    fs::write(&saved, "profile-login").expect("own login");
    // A registered account is only copied over when asked to refresh it.
    import(&[]);
    assert_eq!(login(), "profile-login");
    env.run_ok(&["rm", "claude-host"]);

    for extra in [&[][..], &["--dry-run"], &["--refresh"], &["--move-auth"]] {
        let printed = import(extra);
        assert!(
            printed.contains("Skipping 'claude-host'") && printed.contains("--replace-login"),
            "{extra:?}: {printed}"
        );
        assert_eq!(login(), "profile-login", "{extra:?}");
        assert_eq!(fs::read_to_string(&host).expect("host"), "host-login");
    }
    assert!(!env.run_ok(&["ls"]).contains("claude-host"));

    import(&["--replace-login"]);
    assert_eq!(login(), "host-login");
    env.run_ok(&["rm", "claude-host"]);
    import(&["--replace-login"]);
    assert!(env.run_ok(&["ls"]).contains("claude-host"));
}

#[cfg(unix)]
#[test]
fn a_registered_account_is_refreshed_over_its_saved_login() {
    let env = TestEnv::new();
    env.write_mock_script("claude", "#!/bin/sh\nexit 0\n");
    let host = env.dir.path().join("home/.claude/.credentials.json");
    fs::create_dir_all(host.parent().expect("parent")).expect("host dir");
    fs::write(&host, "host-login").expect("host login");
    let path = format!("{}:/usr/bin:/bin", env.dir.path().display());
    let import = |extra: &[&str]| {
        let output = env
            .command()
            .env("PATH", &path)
            .args(["import", "--provider", "claude"])
            .args(extra)
            .output()
            .expect("spawn toly");
        assert!(output.status.success(), "{output:?}");
    };
    import(&[]);
    fs::write(&host, "newer-host-login").expect("newer");

    import(&["--refresh"]);

    let saved = env
        .dir
        .path()
        .join("data/toly/profiles/claude/claude-host/.credentials.json");
    assert_eq!(
        fs::read_to_string(saved).expect("saved"),
        "newer-host-login"
    );
}

/// A fake `agy` whose login screen is left with a `Ctrl-C` that the terminal also sends
/// to `toly`, then ends as `leaving` says. Its usage query runs `usage`.
#[cfg(unix)]
fn agy_left_by_interrupting(env: &TestEnv, usage: &str, leaving: &str) {
    let script = env.write_mock_script(
        "agy-stub",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n*usage*) {usage};;\n\
             *) kill -INT $PPID; {leaving};;\nesac\n"
        ),
    );
    env.run_ok(&["add", "agy", "solo", "--no-login", "--binary", &script]);
}

/// The two ways the login screen can end after the press: with the status a shell gives
/// an interrupted command, or ended by the signal itself.
#[cfg(unix)]
const LEAVING_WAYS: [&str; 2] = ["exit 130", "kill -INT $$; sleep 1"];

#[cfg(unix)]
#[test]
fn leaving_the_login_with_a_signal_still_reads_the_quota() {
    for leaving in LEAVING_WAYS {
        let env = TestEnv::new();
        agy_left_by_interrupting(
            &env,
            "printf 'Gemini Models\\tWeekly Limit Remaining\\t90%%\\t2030-12-03T11:01:24Z\\n'",
            leaving,
        );

        let login = env.run_cli(&["login", "solo"]);

        assert!(login.status.success(), "{leaving}: {login:?}");
        let table = env.run_ok(&["ls"]);
        assert!(table.contains("gemini:90%"), "{leaving}: {table}");
    }
}

#[cfg(unix)]
#[test]
fn leaving_the_login_signed_out_still_ends_as_interrupted() {
    for leaving in LEAVING_WAYS {
        let env = TestEnv::new();
        agy_left_by_interrupting(&env, "echo 'not signed in' >&2; exit 1", leaving);

        let login = env.run_cli(&["login", "solo"]);

        assert_eq!(
            login.status.code(),
            Some(SIGINT_EXIT_CODE),
            "{leaving}: {login:?}"
        );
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
    assert!(table.contains("gemini:reset"), "{table}");
    assert!(table.is_ascii(), "{table}");
    assert!(table.contains("READY"));
    assert!(!table.contains("EXHAUSTED"));

    let json = env.run_ok(&["ls", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&json).expect("json");
    assert_eq!(parsed["quota"][0]["state"], "reset");

    let routed = env.run_ok(&["where", "agy", "--model", "gemini"]);
    assert!(routed.contains("account: old"));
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

#[cfg(unix)]
#[test]
fn share_flag_links_declared_paths_only_where_home_is_replaced() {
    let env = TestEnv::new();
    let cli = env.write_mock_script("fakecli", HOME_LOGIN_CLI);
    fs::create_dir_all(env.dir.path().join("home/.fakecli")).expect("mkdir");
    fs::write(env.dir.path().join("home/.fakecli/token"), "host\n").expect("host login");

    env.run_ok(&[
        "add",
        "agy",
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
        "[[accounts]]\nid = \"old\"\nprovider = \"codex\"\nlabel = \"Old\"\n",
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

#[cfg(unix)]
#[test]
fn rm_purge_is_retryable_after_delete_failure_and_preserves_live_session_guard() {
    use std::os::unix::fs::PermissionsExt;

    let env = TestEnv::new();
    let started = env.dir.path().join("started");
    let release = env.dir.path().join("release");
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
    let locked_dir = profile.join("locked-subdir");
    fs::create_dir_all(&locked_dir).expect("mkdir locked-subdir");
    fs::write(locked_dir.join("keep"), "data").expect("write locked file");
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o500)).expect("chmod 500");

    // 1. Failing profile deletion leaves account registered so `rm --purge` stays retryable.
    let first_attempt = env.run_cli(&["rm", "work", "--purge"]);
    if first_attempt.status.success() {
        // Running with elevated privileges (e.g. CAP_DAC_OVERRIDE) bypasses chmod 0500.
        return;
    }
    let err = String::from_utf8_lossy(&first_attempt.stderr);
    assert!(err.contains("failed to delete profile directory"), "{err}");
    assert!(env.run_ok(&["ls"]).contains("work"));
    assert!(profile.is_dir());

    // 2. While a live session is active on that still-registered account, retry is refused.
    let mut run = env
        .command()
        .args(["run", "--account", "work"])
        .spawn()
        .expect("spawn run");
    wait_until("the agent to start", || started.exists());

    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o700)).expect("chmod 700");
    let guarded = env.run_cli(&["rm", "work", "--purge"]);
    assert!(!guarded.status.success(), "{guarded:?}");
    let guarded_err = String::from_utf8_lossy(&guarded.stderr);
    assert!(
        guarded_err.contains(&format!(
            "account 'work' has 1 active session(s) (toly PID {})",
            run.id()
        )),
        "{guarded_err}"
    );
    assert!(profile.is_dir());

    // 3. Once the live session exits, retrying `rm --purge` completes cleanly.
    fs::write(&release, "").expect("release agent");
    assert!(run.wait().expect("wait for run").success());
    let retried = env.run_ok(&["rm", "work", "--purge"]);
    assert!(retried.contains("deleted"), "{retried}");
    assert!(!profile.exists());
    assert!(!env.run_ok(&["ls"]).contains("work"));
}

#[test]
fn doctor_is_usable_on_corrupted_state_while_rm_purge_stays_guarded() {
    let env = TestEnv::new();
    let mock = env.write_mock_script("mock-claude.sh", "#!/bin/sh\nexit 0\n");
    env.run_ok(&["add", "claude", "work", "--no-login", "--binary", &mock]);

    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("state dir");
    fs::write(state_dir.join("state.json"), "{corrupted-json").expect("corrupt state");
    fs::write(state_dir.join("telemetry.json"), "{corrupted-telemetry").expect("corrupt telemetry");

    // `doctor` must still run account checks and report both corrupted files cleanly.
    let doctor = env.run_cli(&["doctor"]);
    assert!(!doctor.status.success(), "{doctor:?}");
    let stdout = String::from_utf8_lossy(&doctor.stdout);
    assert!(stdout.contains("[OK  ] work"), "{stdout}");
    assert!(stdout.contains("[ERR ] state"), "{stdout}");
    assert!(stdout.contains("state.json"), "{stdout}");
    assert!(stdout.contains("[ERR ] telemetry"), "{stdout}");
    assert!(stdout.contains("telemetry.json"), "{stdout}");

    // Corrupted `state.json` must NOT bypass live session guards on `rm --purge`.
    let rm = env.run_cli(&["rm", "work", "--purge"]);
    assert!(!rm.status.success(), "{rm:?}");
    assert!(
        env.dir
            .path()
            .join("data/toly/profiles/claude/work")
            .is_dir()
    );
}

#[test]
fn doctor_reports_corrupted_config_and_state_together() {
    let env = TestEnv::new();
    let config_dir = env.dir.path().join("config/toly");
    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&config_dir).expect("config dir");
    fs::create_dir_all(&state_dir).expect("state dir");
    fs::write(config_dir.join("config.toml"), "[[accounts]\nbroken = [").expect("corrupt config");
    fs::write(state_dir.join("state.json"), "{broken-state").expect("corrupt state");

    let doctor = env.run_cli(&["doctor"]);
    assert!(!doctor.status.success(), "{doctor:?}");
    let stdout = String::from_utf8_lossy(&doctor.stdout);
    assert!(stdout.contains("[ERR ] config"), "{stdout}");
    assert!(stdout.contains("config.toml"), "{stdout}");
    assert!(stdout.contains("[ERR ] state"), "{stdout}");
    assert!(stdout.contains("state.json"), "{stdout}");
}

#[test]
fn add_and_edit_share_between_accounts_flag_persists_atomic_policy() {
    let env = TestEnv::new();
    env.run_ok(&[
        "add",
        "claude",
        "claude-scoped",
        "--no-login",
        "--share-between-accounts",
        "mcp,permissions",
    ]);
    let cfg =
        toly_store::AppConfig::load(&env.dir.path().join("config/toly/config.toml")).expect("cfg");
    let acc = cfg
        .find_account(&"claude-scoped".parse().expect("id"))
        .expect("account");
    assert_eq!(acc.share_between_accounts.to_string(), "mcp,permissions");

    env.run_ok(&["edit", "claude-scoped", "--share-between-accounts", "none"]);
    let cfg =
        toly_store::AppConfig::load(&env.dir.path().join("config/toly/config.toml")).expect("cfg");
    let acc = cfg
        .find_account(&"claude-scoped".parse().expect("id"))
        .expect("account");
    assert_eq!(acc.share_between_accounts.to_string(), "none");
}
