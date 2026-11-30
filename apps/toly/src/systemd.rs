use anyhow::{Context, Result};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use toly_store::write_atomic;

/// Service unit filename installed under `$XDG_CONFIG_HOME/systemd/user/`.
pub const SYSTEMD_SERVICE_NAME: &str = "toly-probe.service";

/// Timer unit filename installed under `$XDG_CONFIG_HOME/systemd/user/`.
pub const SYSTEMD_TIMER_NAME: &str = "toly-probe.timer";

/// Default background probe interval in minutes.
pub const DEFAULT_PROBE_INTERVAL_MINUTES: u64 = 15;

/// Delay after timer activation before the first background probe runs.
const FIRST_PROBE_DELAY_MINUTES: u64 = 2;

/// Timer directive holding the user's probe interval.
const INTERVAL_DIRECTIVE: &str = "OnUnitActiveSec=";

/// First-run directive of the current timer template.
const FIRST_RUN_DIRECTIVE: &str = "OnActiveSec=";

/// First-run directive written by releases up to v0.6.0.
const LEGACY_FIRST_RUN_DIRECTIVE: &str = "OnBootSec=";

/// Service directive naming the probe executable.
const EXEC_START_DIRECTIVE: &str = "ExecStart=";

/// Arguments following the executable in the probe service.
const PROBE_ARGS: &str = " probe --notify";

/// Suffix Linux adds to `current_exe()` once the running binary has been replaced.
const REPLACED_EXE_SUFFIX: &str = " (deleted)";

/// The `systemctl` program used to apply user unit changes.
#[derive(Debug, Clone)]
pub struct Systemctl {
    program: PathBuf,
}

impl Default for Systemctl {
    fn default() -> Self {
        Self::new(PathBuf::from("systemctl"))
    }
}

impl Systemctl {
    /// Uses `program` as `systemctl`.
    #[must_use]
    pub const fn new(program: PathBuf) -> Self {
        Self { program }
    }

    /// Runs `systemctl --user <args>` quietly, returning whether it succeeded.
    pub fn user(&self, args: &[&str]) -> bool {
        Command::new(&self.program)
            .arg("--user")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Enables and starts the probe timer, returning whether it succeeded.
    #[must_use]
    pub fn enable_probe_timer(&self) -> bool {
        self.user(&["enable", "--now", SYSTEMD_TIMER_NAME])
    }

    /// How to enable the probe timer by hand.
    #[must_use]
    pub fn enable_instructions() -> String {
        format!(
            "enable it with: systemctl --user daemon-reload && systemctl --user enable --now {SYSTEMD_TIMER_NAME}"
        )
    }

    /// Best-effort reload followed by a restart of the probe timer if it is active.
    ///
    /// A reload alone leaves an already elapsed timer without a next trigger; `try-restart`
    /// re-arms it and leaves inactive timers alone. Returns manual instructions on failure.
    #[must_use]
    pub fn apply_probe_units(&self) -> Option<String> {
        let applied =
            self.user(&["daemon-reload"]) && self.user(&["try-restart", SYSTEMD_TIMER_NAME]);
        (!applied).then(|| {
            format!(
                "could not apply the units; run: systemctl --user daemon-reload && systemctl --user try-restart {SYSTEMD_TIMER_NAME}"
            )
        })
    }
}

/// Generator for `systemd --user` background probe units.
#[derive(Debug, Clone)]
pub struct SystemdUnits {
    binary_path: PathBuf,
    interval_minutes: u64,
}

impl SystemdUnits {
    /// Creates a unit generator for `binary_path` running every `interval_minutes`.
    #[must_use]
    pub const fn new(binary_path: PathBuf, interval_minutes: u64) -> Self {
        Self {
            binary_path,
            interval_minutes,
        }
    }

    /// Renders `(service_unit, timer_unit)` contents with systemd-escaped executable path.
    #[must_use]
    pub fn render(&self) -> (String, String) {
        let escaped = escape_systemd_arg(&self.binary_path.display().to_string());
        let service = format!(
            "[Unit]\n\
             Description=Refresh toly AI CLI account quotas and cooldowns\n\
             After=network-online.target\n\
             \n\
             [Service]\n\
             Type=oneshot\n\
             {EXEC_START_DIRECTIVE}{escaped}{PROBE_ARGS}\n"
        );
        let timer = format!(
            "[Unit]\n\
             Description=Periodic toly quota probe timer\n\
             \n\
             [Timer]\n\
             {FIRST_RUN_DIRECTIVE}{FIRST_PROBE_DELAY_MINUTES}m\n\
             {INTERVAL_DIRECTIVE}{}m\n\
             Persistent=true\n\
             \n\
             [Install]\n\
             WantedBy=timers.target\n",
            self.interval_minutes
        );
        (service, timer)
    }

    /// Returns `true` if both unit files already exist in `systemd_user_dir` with matching contents.
    #[must_use]
    pub fn is_up_to_date_in(&self, systemd_user_dir: &Path) -> bool {
        let (expected_svc, expected_tmr) = self.render();
        let svc_ok = fs::read_to_string(systemd_user_dir.join(SYSTEMD_SERVICE_NAME))
            .is_ok_and(|cur| cur == expected_svc);
        let tmr_ok = fs::read_to_string(systemd_user_dir.join(SYSTEMD_TIMER_NAME))
            .is_ok_and(|cur| cur == expected_tmr);
        svc_ok && tmr_ok
    }

    /// Writes both unit files atomically into `systemd_user_dir`.
    ///
    /// # Errors
    ///
    /// Returns an error if creating the directory or writing either unit file fails.
    pub fn install_to(&self, systemd_user_dir: &Path) -> Result<(PathBuf, PathBuf)> {
        let (service_body, timer_body) = self.render();
        let service_path = systemd_user_dir.join(SYSTEMD_SERVICE_NAME);
        let timer_path = systemd_user_dir.join(SYSTEMD_TIMER_NAME);

        write_atomic(&service_path, service_body.as_bytes())
            .with_context(|| format!("failed to write {}", service_path.display()))?;
        write_atomic(&timer_path, timer_body.as_bytes())
            .with_context(|| format!("failed to write {}", timer_path.display()))?;

        Ok((service_path, timer_path))
    }

    /// Rewrites installed units for `binary_path`, keeping the user's probe interval.
    ///
    /// Unreadable or hand-edited files are left untouched and reported, except for an
    /// `ExecStart` pointing at the replaced `binary_path`. A missing unit of the pair is
    /// recreated. Changed units are applied through `systemctl`.
    ///
    /// # Errors
    ///
    /// Returns an error if a unit file cannot be written.
    pub fn refresh_in(
        systemd_user_dir: &Path,
        binary_path: &Path,
        systemctl: &Systemctl,
    ) -> Result<Vec<String>> {
        let defaults = Self::new(binary_path.to_path_buf(), DEFAULT_PROBE_INTERVAL_MINUTES);
        let (default_service, default_timer) = defaults.render();
        let service = UnitRefresh::plan(
            systemd_user_dir.join(SYSTEMD_SERVICE_NAME),
            default_service.clone(),
            |current| {
                if Self::is_generated_service(current) {
                    Some(default_service.clone())
                } else {
                    Self::repair_exec_start(current, binary_path)
                }
            },
        );
        let timer = UnitRefresh::plan(
            systemd_user_dir.join(SYSTEMD_TIMER_NAME),
            default_timer,
            |current| {
                Self::generated_timer_interval(current)
                    .map(|minutes| Self::new(binary_path.to_path_buf(), minutes).render().1)
            },
        );

        let mut report = Vec::new();
        let mut changed = false;
        for unit in [service, timer] {
            match unit {
                UnitRefresh::Current => {}
                UnitRefresh::Kept(reason) => report.push(reason),
                UnitRefresh::Write(path, body) => {
                    write_atomic(&path, body.as_bytes())
                        .with_context(|| format!("failed to write {}", path.display()))?;
                    report.push(format!("updated {}", path.display()));
                    changed = true;
                }
            }
        }
        if changed {
            report.extend(systemctl.apply_probe_units());
        }
        Ok(report)
    }

    /// Repairs a service left pointing at `"<binary_path> (deleted)"` by an older `update`.
    ///
    /// Only that `ExecStart` line is rewritten. Returns one line per action, empty when
    /// there is nothing to repair.
    ///
    /// # Errors
    ///
    /// Returns an error if the repaired service cannot be written.
    pub fn repair_replaced_binary_in(
        systemd_user_dir: &Path,
        binary_path: &Path,
        systemctl: &Systemctl,
    ) -> Result<Vec<String>> {
        let service_path = systemd_user_dir.join(SYSTEMD_SERVICE_NAME);
        let Some(repaired) = fs::read_to_string(&service_path)
            .ok()
            .and_then(|current| Self::repair_exec_start(&current, binary_path))
        else {
            return Ok(Vec::new());
        };
        write_atomic(&service_path, repaired.as_bytes())
            .with_context(|| format!("failed to write {}", service_path.display()))?;
        let mut report = vec![format!("repaired {}", service_path.display())];
        report.extend(systemctl.apply_probe_units());
        Ok(report)
    }

    /// Whether `unit` is exactly a service rendered by toly, for any executable.
    fn is_generated_service(unit: &str) -> bool {
        unit.lines()
            .find_map(parse_probe_exec_start)
            .is_some_and(|path| {
                Self::new(PathBuf::from(path), DEFAULT_PROBE_INTERVAL_MINUTES)
                    .render()
                    .0
                    == unit
            })
    }

    /// Reads the interval of a timer, whoever wrote it, when it is a number of minutes.
    #[must_use]
    pub fn timer_interval(unit: &str) -> Option<u64> {
        unit.lines()
            .find_map(|line| line.trim().strip_prefix(INTERVAL_DIRECTIVE))
            .and_then(|value| value.strip_suffix('m'))
            .and_then(|minutes| minutes.parse().ok())
            .filter(|minutes| *minutes > 0)
    }

    /// Returns the interval of a timer rendered by this or an earlier release.
    fn generated_timer_interval(unit: &str) -> Option<u64> {
        let minutes = unit
            .lines()
            .find_map(|line| line.strip_prefix(INTERVAL_DIRECTIVE))?
            .strip_suffix('m')?
            .parse()
            .ok()
            .filter(|minutes| *minutes > 0)?;
        let expected = Self::new(PathBuf::new(), minutes).render().1;
        let legacy = expected.replace(FIRST_RUN_DIRECTIVE, LEGACY_FIRST_RUN_DIRECTIVE);
        (unit == expected || unit == legacy).then_some(minutes)
    }

    /// Returns `unit` with a replaced-binary `ExecStart` pointed back at `binary_path`.
    fn repair_exec_start(unit: &str, binary_path: &Path) -> Option<String> {
        let binary = binary_path.display().to_string();
        let broken = format!("{binary}{REPLACED_EXE_SUFFIX}");
        let line = unit
            .lines()
            .find(|line| parse_probe_exec_start(line).is_some_and(|path| path == broken))?;
        let fixed = format!(
            "{EXEC_START_DIRECTIVE}{}{PROBE_ARGS}",
            escape_systemd_arg(&binary)
        );
        Some(unit.replacen(line, &fixed, 1))
    }

    /// Returns installed unit paths under `systemd_user_dir` that exist on disk.
    #[must_use]
    pub fn installed_in(systemd_user_dir: &Path) -> Vec<PathBuf> {
        [SYSTEMD_SERVICE_NAME, SYSTEMD_TIMER_NAME]
            .into_iter()
            .map(|name| systemd_user_dir.join(name))
            .filter(|path| path.exists())
            .collect()
    }

    /// Disables the timer (best-effort), removes unit files, and reloads user systemd units.
    ///
    /// # Errors
    ///
    /// Returns an error if an existing unit file cannot be deleted.
    pub fn uninstall_from(systemd_user_dir: &Path) -> Result<Vec<PathBuf>> {
        let existing = Self::installed_in(systemd_user_dir);
        if existing.is_empty() {
            return Ok(Vec::new());
        }
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", SYSTEMD_TIMER_NAME])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        for path in &existing {
            fs::remove_file(path)
                .with_context(|| format!("failed to remove {}", path.display()))?;
        }
        let _ = Systemctl::default().user(&["daemon-reload"]);
        Ok(existing)
    }
}

fn escape_systemd_arg(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '$' => out.push_str("$$"),
            '%' => out.push_str("%%"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// What `refresh_in` does with one installed unit file.
enum UnitRefresh {
    Current,
    Kept(String),
    Write(PathBuf, String),
}

impl UnitRefresh {
    /// Reads `path`; `regenerate` returns `None` for content toly must not overwrite.
    fn plan(
        path: PathBuf,
        missing_body: String,
        regenerate: impl FnOnce(&str) -> Option<String>,
    ) -> Self {
        match fs::read_to_string(&path) {
            Ok(current) => match regenerate(&current) {
                Some(body) if body == current => Self::Current,
                Some(body) => Self::Write(path, body),
                None => Self::Kept(format!(
                    "kept hand-edited {} unchanged; `toly setup` regenerates both units (pass --interval-minutes to keep a custom interval)",
                    path.display()
                )),
            },
            Err(error) if error.kind() == ErrorKind::NotFound => Self::Write(path, missing_body),
            Err(error) => Self::Kept(format!(
                "kept unreadable {} unchanged: {error}",
                path.display()
            )),
        }
    }
}

/// Extracts the unescaped executable from a probe `ExecStart=` line.
fn parse_probe_exec_start(line: &str) -> Option<String> {
    let quoted = line
        .strip_prefix(EXEC_START_DIRECTIVE)?
        .strip_suffix(PROBE_ARGS)?
        .strip_prefix('"')?
        .strip_suffix('"')?;
    let mut out = String::with_capacity(quoted.len());
    let mut chars = quoted.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push(chars.next()?),
            '$' | '%' => {
                chars.next_if_eq(&ch);
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Custom probe interval in minutes used in unit rendering tests.
    const TEST_INTERVAL_MINUTES: u64 = 10;

    #[test]
    fn renders_and_installs_systemd_user_units() {
        let dir = TempDir::new().expect("temp dir");
        let units = SystemdUnits::new(PathBuf::from("/usr/local/bin/toly"), TEST_INTERVAL_MINUTES);
        let (service, timer) = units.render();

        assert!(service.contains(r#"ExecStart="/usr/local/bin/toly" probe --notify"#));
        assert!(timer.contains(&format!("OnActiveSec={FIRST_PROBE_DELAY_MINUTES}m")));
        assert!(timer.contains("OnUnitActiveSec=10m"));

        let (svc_path, tmr_path) = units.install_to(dir.path()).expect("install units");
        assert!(svc_path.is_file());
        assert!(tmr_path.is_file());
        assert!(units.is_up_to_date_in(dir.path()));
    }

    #[test]
    fn repairs_escaped_replaced_binary_path_keeping_other_edits() {
        let dir = TempDir::new().expect("temp dir");
        let exe = PathBuf::from(r#"/opt/a "b" $c 100%/toly"#);
        let broken = PathBuf::from(format!("{}{REPLACED_EXE_SUFFIX}", exe.display()));
        let (service, _) = SystemdUnits::new(broken, TEST_INTERVAL_MINUTES).render();
        let edited = format!("{service}Environment=EXTRA=1\n");
        let path = dir.path().join(SYSTEMD_SERVICE_NAME);
        fs::write(&path, edited).expect("write service");

        let systemctl = Systemctl::new(dir.path().join("missing-systemctl"));
        let report =
            SystemdUnits::repair_replaced_binary_in(dir.path(), &exe, &systemctl).expect("repair");

        let (fixed, _) = SystemdUnits::new(exe.clone(), TEST_INTERVAL_MINUTES).render();
        assert_eq!(
            fs::read_to_string(path).expect("read"),
            format!("{fixed}Environment=EXTRA=1\n")
        );
        assert!(report.iter().any(|line| line.contains("could not apply")));
        let again = SystemdUnits::repair_replaced_binary_in(dir.path(), &exe, &systemctl)
            .expect("second repair");
        assert_eq!(again, Vec::<String>::new());
    }

    #[test]
    fn repair_ignores_a_service_for_another_binary() {
        let dir = TempDir::new().expect("temp dir");
        let broken = PathBuf::from(format!("/other/toly{REPLACED_EXE_SUFFIX}"));
        SystemdUnits::new(broken, TEST_INTERVAL_MINUTES)
            .install_to(dir.path())
            .expect("install");

        let report = SystemdUnits::repair_replaced_binary_in(
            dir.path(),
            Path::new("/usr/local/bin/toly"),
            &Systemctl::new(dir.path().join("missing-systemctl")),
        )
        .expect("repair");

        assert_eq!(report, Vec::<String>::new());
    }
}
