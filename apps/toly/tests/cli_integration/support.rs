//! What the tests of several subjects use.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// Executable file mode for mock CLI scripts in integration tests.
#[cfg(unix)]
pub(crate) const SCRIPT_EXECUTABLE_MODE: u32 = 0o755;

/// Exit status of `toly` after `SIGINT`.
#[cfg(unix)]
pub(crate) const SIGINT_EXIT_CODE: i32 = 130;

/// Isolated test harness executing the compiled `toly` binary against a temp XDG root.
pub(crate) struct TestEnv {
    pub(crate) dir: TempDir,
}

impl TestEnv {
    pub(crate) fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        fs::create_dir_all(dir.path().join("home")).expect("create fake real home");
        Self { dir }
    }

    pub(crate) fn command(&self) -> Command {
        self.command_for(env!("CARGO_BIN_EXE_toly"))
    }

    /// `program` in the isolated environment of the tests.
    pub(crate) fn command_for(&self, program: &str) -> Command {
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
            .env_remove("TOLY_HOST_TELEMETRY_FILE")
            .env_remove("TOLY_HOST_PROFILES_DIR")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            // Without these, `systemctl --user` cannot reach the developer's user manager.
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        command
    }

    pub(crate) fn run_cli(&self, args: &[&str]) -> Output {
        self.command().args(args).output().expect("spawn toly")
    }

    pub(crate) fn run_cli_in(&self, cwd: &Path, args: &[&str]) -> Output {
        self.command()
            .current_dir(cwd)
            .args(args)
            .output()
            .expect("spawn toly")
    }

    pub(crate) fn run_ok(&self, args: &[&str]) -> String {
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
    pub(crate) fn write_mock_script(&self, name: &str, body: &str) -> String {
        let path = self.dir.path().join(name);
        fs::write(&path, body).expect("write mock script");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_mode(SCRIPT_EXECUTABLE_MODE);
        fs::set_permissions(&path, perms).expect("chmod");
        path.display().to_string()
    }
}

/// Poll step and bound while waiting for another process in the session tests.
#[cfg(unix)]
pub(crate) const SESSION_POLL_INTERVAL: Duration = Duration::from_millis(10);

#[cfg(unix)]
pub(crate) const SESSION_POLL_ATTEMPTS: u32 = 800;

/// Waits until `ready` holds, failing the test after the bounded number of polls.
#[cfg(unix)]
pub(crate) fn wait_until(what: &str, ready: impl Fn() -> bool) {
    for _ in 0..SESSION_POLL_ATTEMPTS {
        if ready() {
            return;
        }
        std::thread::sleep(SESSION_POLL_INTERVAL);
    }
    panic!("timed out waiting for {what}");
}
