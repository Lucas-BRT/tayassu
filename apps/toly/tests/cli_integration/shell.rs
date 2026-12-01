//! Shell wrappers and completion.

use std::fs;
use std::process::Command;

use crate::support::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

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
