//! Setting toly up, importing, updating its units and uninstalling.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

#[cfg(unix)]
use std::process::{Child, Stdio};

use crate::support::*;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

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
