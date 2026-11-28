use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tayassu_store::write_atomic;

/// Service unit filename installed under `$XDG_CONFIG_HOME/systemd/user/`.
pub const SYSTEMD_SERVICE_NAME: &str = "tayassu-probe.service";

/// Timer unit filename installed under `$XDG_CONFIG_HOME/systemd/user/`.
pub const SYSTEMD_TIMER_NAME: &str = "tayassu-probe.timer";

/// Default background probe interval in minutes.
pub const DEFAULT_PROBE_INTERVAL_MINUTES: u64 = 15;

/// Delay after timer activation before the first background probe runs.
const FIRST_PROBE_DELAY_MINUTES: u64 = 2;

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
             Description=Refresh tayassu AI CLI account quotas and cooldowns\n\
             After=network-online.target\n\
             \n\
             [Service]\n\
             Type=oneshot\n\
             ExecStart={escaped} probe --notify\n"
        );
        let timer = format!(
            "[Unit]\n\
             Description=Periodic tayassu quota probe timer\n\
             \n\
             [Timer]\n\
             OnActiveSec={FIRST_PROBE_DELAY_MINUTES}m\n\
             OnUnitActiveSec={}m\n\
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

    /// Best-effort `systemctl --user daemon-reload` after unit modifications.
    pub fn reload_daemon_best_effort() {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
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
        Self::reload_daemon_best_effort();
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
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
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
        let units = SystemdUnits::new(
            PathBuf::from("/usr/local/bin/tayassu"),
            TEST_INTERVAL_MINUTES,
        );
        let (service, timer) = units.render();

        assert!(service.contains(r#"ExecStart="/usr/local/bin/tayassu" probe --notify"#));
        assert!(timer.contains(&format!("OnActiveSec={FIRST_PROBE_DELAY_MINUTES}m")));
        assert!(timer.contains("OnUnitActiveSec=10m"));

        let (svc_path, tmr_path) = units.install_to(dir.path()).expect("install units");
        assert!(svc_path.is_file());
        assert!(tmr_path.is_file());
        assert!(units.is_up_to_date_in(dir.path()));
    }
}
