//! The probe timer and shell hooks that `tayassu` installed.

use crate::integrations::shell::{FISH_DIR_NAME, ShellPaths};
use crate::integrations::systemd::{DEFAULT_PROBE_INTERVAL, Systemctl, SystemdUnits};
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use toly_store::{APP_DIR_NAME, LEGACY_APP_DIR_NAME, XdgPaths};

/// Units installed by `tayassu setup`.
const LEGACY_SERVICE: &str = "tayassu-probe.service";
const LEGACY_TIMER: &str = "tayassu-probe.timer";

/// Comment lines preceding each shell startup line that `tayassu` added.
const LEGACY_MARKERS: [&str; 2] = ["# tayassu activate", "# tayassu completion"];

/// Fish files that `tayassu` created, relative to the fish configuration directory.
const LEGACY_FISH_FILES: [&str; 2] = ["conf.d/tayassu.fish", "conf.d/tayassu-completion.fish"];

/// Upper-case prefix of the old environment variables.
const LEGACY_VARIABLE_PREFIX: &str = "TAYASSU_";
const VARIABLE_PREFIX: &str = "TOLY_";

/// Rewrites a hook that `tayassu` generated for `toly`, keeping the options in it.
fn renamed(text: &str) -> String {
    text.replace(LEGACY_VARIABLE_PREFIX, VARIABLE_PREFIX)
        .replace(LEGACY_APP_DIR_NAME, APP_DIR_NAME)
}

/// The old probe timer.
pub struct LegacyTimer {
    directory: PathBuf,
    systemctl: Systemctl,
}

impl LegacyTimer {
    pub const fn new(directory: PathBuf, systemctl: Systemctl) -> Self {
        Self {
            directory,
            systemctl,
        }
    }

    fn installed(&self) -> Vec<PathBuf> {
        [LEGACY_SERVICE, LEGACY_TIMER]
            .iter()
            .map(|name| self.directory.join(name))
            .filter(|path| path.is_file())
            .collect()
    }

    pub fn plan(&self) -> Vec<String> {
        self.installed()
            .iter()
            .map(|path| format!("replace the probe unit {}", path.display()))
            .collect()
    }

    /// Installs the `toly` units with the old interval and removes the old ones. The new
    /// timer is enabled only if the old one was.
    pub fn replace(&self, executable: &Path) -> Result<Vec<String>> {
        let installed = self.installed();
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        let was_enabled = self.systemctl.user(&["is-enabled", LEGACY_TIMER]);
        let interval = fs::read_to_string(self.directory.join(LEGACY_TIMER))
            .ok()
            .and_then(|unit| SystemdUnits::timer_interval(&unit));
        let mut report = Vec::new();
        if interval.is_none() {
            report.push(format!(
                "could not read the old probe interval; using {DEFAULT_PROBE_INTERVAL} minutes"
            ));
        }
        let units = SystemdUnits::new(
            executable.to_path_buf(),
            interval.unwrap_or(DEFAULT_PROBE_INTERVAL),
        );
        let (service, timer) = units.install_to(&self.directory)?;
        report.push(format!("installed {}", service.display()));
        report.push(format!("installed {}", timer.display()));
        if was_enabled && !self.systemctl.user(&["disable", "--now", LEGACY_TIMER]) {
            report.push(format!(
                "could not disable the old timer; run: systemctl --user disable --now {LEGACY_TIMER}"
            ));
        }
        for path in installed {
            fs::remove_file(&path)
                .with_context(|| format!("failed to remove {}", path.display()))?;
            report.push(format!("removed {}", path.display()));
        }
        let reloaded = self.systemctl.user(&["daemon-reload"]);
        if was_enabled {
            if !(reloaded && self.systemctl.enable_probe_timer()) {
                report.push(Systemctl::enable_instructions());
            }
        } else {
            report.push(format!(
                "the old timer was not enabled, so the new one is not either; {}",
                Systemctl::enable_instructions()
            ));
        }
        Ok(report)
    }
}

/// The old shell startup blocks and fish files.
pub struct LegacyShellHooks {
    rc_files: Vec<PathBuf>,
    fish_dirs: Vec<PathBuf>,
}

impl LegacyShellHooks {
    pub fn of(paths: &XdgPaths) -> Self {
        let shell = ShellPaths::from_xdg(paths);
        let mut fish_dirs = vec![shell.config.join(FISH_DIR_NAME)];
        let default_fish = shell.home.join(".config").join(FISH_DIR_NAME);
        if !fish_dirs.contains(&default_fish) {
            fish_dirs.push(default_fish);
        }
        Self {
            rc_files: vec![shell.home.join(".bashrc"), shell.zsh.join(".zshrc")],
            fish_dirs,
        }
    }

    /// Renames each marked block, or returns `None` when there is none.
    fn rewrite_rc(contents: &str) -> Option<String> {
        let mut changed = false;
        let mut follows_marker = false;
        let lines: Vec<String> = contents
            .split_inclusive('\n')
            .map(|line| {
                let is_marker = LEGACY_MARKERS.contains(&line.trim());
                let belongs = is_marker || (follows_marker && line.contains(LEGACY_APP_DIR_NAME));
                follows_marker = is_marker;
                if belongs {
                    changed = true;
                    renamed(line)
                } else {
                    line.to_owned()
                }
            })
            .collect();
        changed.then(|| lines.concat())
    }

    fn rc_changes(&self) -> Result<Vec<(PathBuf, String)>> {
        let mut changes = Vec::new();
        for path in &self.rc_files {
            if !path.is_file() {
                continue;
            }
            let contents = fs::read_to_string(path)
                .with_context(|| format!("failed to read {}", path.display()))?;
            if let Some(updated) = Self::rewrite_rc(&contents) {
                changes.push((path.clone(), updated));
            }
        }
        Ok(changes)
    }

    fn fish_files(&self) -> Vec<PathBuf> {
        self.fish_dirs
            .iter()
            .flat_map(|dir| LEGACY_FISH_FILES.iter().map(move |file| dir.join(file)))
            .filter(|path| path.is_file())
            .collect()
    }

    pub fn plan(&self) -> Result<Vec<String>> {
        let rc = self.rc_changes()?.into_iter().map(|(path, _)| path);
        Ok(rc
            .chain(self.fish_files())
            .map(|path| format!("update the shell hooks in {}", path.display()))
            .collect())
    }

    pub fn replace(&self) -> Result<Vec<String>> {
        let mut report = Vec::new();
        for (path, updated) in self.rc_changes()? {
            fs::write(&path, updated)
                .with_context(|| format!("failed to write {}", path.display()))?;
            report.push(format!("updated the shell hooks in {}", path.display()));
        }
        for old in self.fish_files() {
            let contents = fs::read_to_string(&old)
                .with_context(|| format!("failed to read {}", old.display()))?;
            let name = old
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            let new = old.with_file_name(renamed(name));
            if new.exists() {
                report.push(format!(
                    "{} already exists; left {} in place",
                    new.display(),
                    old.display()
                ));
                continue;
            }
            fs::write(&new, renamed(&contents))
                .with_context(|| format!("failed to write {}", new.display()))?;
            fs::remove_file(&old).with_context(|| format!("failed to remove {}", old.display()))?;
            report.push(format!("replaced {} with {}", old.display(), new.display()));
        }
        Ok(report)
    }
}
