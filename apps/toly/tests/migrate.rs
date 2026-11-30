//! `toly migrate`, run against temporary homes that look like a `tayassu` installation.

#![cfg(unix)]

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// How long to wait for the fake agent to start.
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause between checks while waiting.
const POLL: Duration = Duration::from_millis(20);
/// Probe interval of the old timer fixture.
const OLD_INTERVAL: &str = "OnUnitActiveSec=42m";

/// A temporary home using the default XDG layout.
struct Home(TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(TempDir::new().expect("temp dir"));
        home.write(
            "bin/systemctl",
            "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/../systemctl.log\"\nexit 0\n",
        );
        fs::set_permissions(
            home.path("bin/systemctl"),
            fs::Permissions::from_mode(0o755),
        )
        .expect("chmod");
        home
    }

    /// An installation as `tayassu` left it: one account with a login in its profile.
    fn legacy() -> Self {
        let home = Self::new();
        home.write(
            ".config/tayassu/config.toml",
            "[[accounts]]\nid = \"old\"\nprovider = \"claude\"\nlabel = \"Old\"\n",
        );
        home.write(".local/state/tayassu/state.json", "{}");
        home.write(
            ".local/share/tayassu/profiles/claude/old/.credentials.json",
            "FIXTURE-LOGIN",
        );
        home
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.0.path().join(rel)
    }

    fn write(&self, rel: &str, contents: &str) {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        fs::write(path, contents).expect("write");
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.path(rel)).unwrap_or_else(|error| panic!("{rel}: {error}"))
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_toly"));
        command
            .args(args)
            .env_clear()
            .env("HOME", self.0.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("TOLY_NO_UPDATE_CHECK", "1")
            .current_dir(self.0.path())
            .stdin(Stdio::null());
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().expect("run toly")
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).expect("utf-8")
    }

    fn refused(mut command: Command) -> String {
        let output = command.output().expect("run toly");
        assert!(!output.status.success(), "{output:?}");
        String::from_utf8(output.stderr).expect("utf-8")
    }

    /// Asserts that the old directories are untouched and no new one holds anything.
    fn assert_not_migrated(&self) {
        for dir in [".config", ".local/state", ".local/share"] {
            let old = self.path(&format!("{dir}/tayassu"));
            assert!(
                old.symlink_metadata().expect("old dir").is_dir(),
                "{} was moved",
                old.display()
            );
        }
        for rel in [
            ".config/toly/config.toml",
            ".local/state/toly/state.json",
            ".local/share/toly/profiles",
        ] {
            assert!(!self.path(rel).exists(), "{rel} was created");
        }
    }
}

fn is_link_to(link: &Path, target: &Path) -> bool {
    fs::read_link(link).is_ok_and(|found| found == target)
}

#[test]
fn every_command_but_migrate_waits_for_the_migration() {
    let home = Home::legacy();
    for args in [
        &[][..],
        &["ls"],
        &["add", "claude", "new", "--no-login"],
        &["doctor"],
    ] {
        let error = Home::refused(home.command(args));
        assert!(error.contains("run `toly migrate`"), "{args:?}: {error}");
    }
    home.assert_not_migrated();
}

#[test]
fn a_new_installation_needs_no_migration() {
    let home = Home::new();
    home.ok(&["ls"]);
    assert!(home.ok(&["migrate"]).contains("Nothing to migrate"));
}

#[test]
fn a_dry_run_changes_nothing() {
    let home = Home::legacy();
    let plan = home.ok(&["migrate", "--dry-run"]);
    assert!(plan.contains("[dry-run] move"), "{plan}");
    home.assert_not_migrated();
}

#[test]
fn migrate_moves_the_data_once_and_leaves_links_at_the_old_paths() {
    let home = Home::legacy();
    let login = ".local/share/tayassu/profiles/claude/old/.credentials.json";
    let inode = fs::metadata(home.path(login)).expect("login").ino();
    // An empty directory at a destination does not block the move.
    fs::create_dir_all(home.path(".config/toly")).expect("mkdir");

    home.ok(&["migrate", "--yes"]);

    for dir in [".config", ".local/state", ".local/share"] {
        let (old, new) = (
            home.path(&format!("{dir}/tayassu")),
            home.path(&format!("{dir}/toly")),
        );
        assert!(is_link_to(&old, &new), "{dir}");
    }
    let moved = home.path(".local/share/toly/profiles/claude/old/.credentials.json");
    assert_eq!(fs::metadata(&moved).expect("moved").ino(), inode, "copied");
    assert_eq!(home.read(login), "FIXTURE-LOGIN");
    assert!(home.ok(&["ls"]).contains("old"));
    assert!(home.ok(&["migrate"]).contains("Nothing to migrate"));
}

#[test]
fn migrate_refuses_to_overwrite_new_data() {
    let home = Home::legacy();
    home.write(".config/toly/notes", "mine");
    let error = Home::refused(home.command(&["migrate", "--yes"]));
    assert!(error.contains("already has content"), "{error}");
    assert_eq!(home.read(".config/toly/notes"), "mine");
    assert!(home.path(".config/tayassu/config.toml").is_file());
    assert!(!home.path(".local/share/toly").exists());
}

#[test]
fn migrate_refuses_to_run_from_inside_an_account_profile() {
    let home = Home::legacy();
    let mut command = home.command(&["migrate", "--yes"]);
    command.env(
        "CLAUDE_CONFIG_DIR",
        home.path(".local/share/tayassu/profiles/claude/old"),
    );
    let error = Home::refused(command);
    assert!(error.contains("CLAUDE_CONFIG_DIR points inside"), "{error}");
    home.assert_not_migrated();
}

#[test]
fn migrate_refuses_while_a_session_is_live() {
    let home = Home::new();
    home.write(
        "agent",
        "#!/bin/sh\ntouch \"$STARTED\"\nwhile [ ! -e \"$RELEASE\" ]; do sleep 0.05; done\n",
    );
    fs::set_permissions(home.path("agent"), fs::Permissions::from_mode(0o755)).expect("chmod");
    let agent = home.path("agent").display().to_string();
    home.ok(&["add", "claude", "busy", "--no-login", "--binary", &agent]);
    let mut session = home
        .command(&["run", "busy"])
        .env("STARTED", home.path("started"))
        .env("RELEASE", home.path("release"))
        .stdout(Stdio::null())
        .spawn()
        .expect("start session");
    let deadline = Instant::now() + START_TIMEOUT;
    while !home.path("started").exists() {
        assert!(Instant::now() < deadline, "agent did not start");
        thread::sleep(POLL);
    }
    // Make the running installation look like one of the former name.
    for dir in [".config", ".local/state", ".local/share"] {
        fs::rename(
            home.path(&format!("{dir}/toly")),
            home.path(&format!("{dir}/tayassu")),
        )
        .expect("rename to the old layout");
    }

    let error = Home::refused(home.command(&["migrate", "--yes"]));

    fs::write(home.path("release"), "").expect("release");
    session.wait().expect("session ends");
    assert!(error.contains("busy"), "{error}");
    assert!(error.contains("close them first"), "{error}");
    assert!(
        home.path(".config/tayassu")
            .symlink_metadata()
            .expect("old")
            .is_dir()
    );
}

#[test]
fn a_failed_step_undoes_the_earlier_ones() {
    let home = Home::legacy();
    let parent = home.path(".local/share");
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).expect("read only");

    let error = Home::refused(home.command(&["migrate", "--yes"]));

    fs::set_permissions(&parent, fs::Permissions::from_mode(0o700)).expect("restore");
    assert!(error.contains("nothing was migrated"), "{error}");
    home.assert_not_migrated();
}

#[test]
fn migrate_replaces_the_timer_and_the_shell_hooks() {
    let home = Home::legacy();
    home.write(".config/systemd/user/tayassu-probe.service", "[Service]\n");
    home.write(
        ".config/systemd/user/tayassu-probe.timer",
        &format!("[Timer]\n{OLD_INTERVAL}\n"),
    );
    home.write(
        ".bashrc",
        "export A=tayassu\n\n# tayassu activate\neval \"$(TAYASSU_COMPLETE=bash tayassu)\"\n",
    );
    home.write(
        ".config/fish/conf.d/tayassu.fish",
        "# tayassu activate\ntayassu activate fish\n",
    );

    home.ok(&["migrate", "--yes"]);

    let units = ".config/systemd/user";
    assert!(
        home.read(&format!("{units}/toly-probe.timer"))
            .contains(OLD_INTERVAL)
    );
    assert!(home.path(&format!("{units}/toly-probe.service")).is_file());
    assert!(!home.path(&format!("{units}/tayassu-probe.timer")).exists());
    assert!(
        !home
            .path(&format!("{units}/tayassu-probe.service"))
            .exists()
    );
    let log = home.read("systemctl.log");
    assert!(log.contains("disable --now tayassu-probe.timer"), "{log}");
    assert!(log.contains("enable --now toly-probe.timer"), "{log}");
    // Only the marked block changes.
    assert_eq!(
        home.read(".bashrc"),
        "export A=tayassu\n\n# toly activate\neval \"$(TOLY_COMPLETE=bash toly)\"\n"
    );
    assert_eq!(
        home.read(".config/fish/conf.d/toly.fish"),
        "# toly activate\ntoly activate fish\n"
    );
    assert!(!home.path(".config/fish/conf.d/tayassu.fish").exists());
}

#[test]
fn purge_also_removes_the_links_a_migration_left() {
    let home = Home::legacy();
    home.ok(&["migrate", "--yes"]);
    home.write("copy/toly", "not really a binary");
    let mut command = home.command(&["uninstall", "--purge", "--yes"]);
    command.env("TOLY_UNINSTALL_BIN", home.path("copy/toly"));
    let output = command.output().expect("uninstall");
    assert!(output.status.success(), "{output:?}");
    for dir in [".config", ".local/state", ".local/share"] {
        for name in ["tayassu", "toly"] {
            let path = home.path(&format!("{dir}/{name}"));
            assert!(
                path.symlink_metadata().is_err(),
                "{} remains",
                path.display()
            );
        }
    }
}

/// The background update check writes next to the state, which would fill a destination
/// before the move. Unlike the other tests, this one leaves the check enabled.
#[test]
fn the_update_check_does_not_get_in_the_way_of_the_migration() {
    let home = Home::legacy();
    let mut command = home.command(&["migrate", "--yes"]);
    command.env_remove("TOLY_NO_UPDATE_CHECK");
    // No network: if the check were started, it must not reach anything.
    command.env("https_proxy", "http://127.0.0.1:9");
    let output = command.output().expect("run toly");
    assert!(output.status.success(), "{output:?}");
}
