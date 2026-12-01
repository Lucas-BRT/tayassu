//! Managed artifacts shared between `setup` and `uninstall`.

use crate::app::App;
use crate::integrations::shell::{FISH_DIR_NAME, ShellKind, ShellPaths, strip_marked_block};
use crate::integrations::systemd::{Systemctl, SystemdUnits};
use crate::legacy::data::LegacyData;
use crate::minutes::Minutes;
use anyhow::{Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Relative path under `$XDG_CONFIG_HOME` where `systemd --user` units live.
const SYSTEMD_USER_REL_DIR: &str = "systemd/user";

/// Environment override used in tests to point binary removal at a disposable copy.
const UNINSTALL_BIN_ENV: &str = "TOLY_UNINSTALL_BIN";

/// An artifact installed and/or removed by `toly setup` and `toly uninstall`.
pub trait ManagedArtifact {
    /// Short category label printed in reports.
    fn label(&self) -> &'static str;

    /// Installs or updates the artifact; returns one line per change (empty if already current).
    ///
    /// # Errors
    ///
    /// Returns an error if the artifact cannot be written or configured.
    fn install(&self, app: &App) -> Result<Vec<String>>;

    /// Lists paths or targets that `remove` would touch without modifying anything.
    ///
    /// # Errors
    ///
    /// Returns an error if inspection fails.
    fn planned_removals(&self, app: &App) -> Result<Vec<String>>;

    /// Removes the artifact; returns one line per removal.
    ///
    /// # Errors
    ///
    /// Returns an error if an existing artifact cannot be removed.
    fn remove(&self, app: &App) -> Result<Vec<String>>;
}

/// Shell activation hooks in `~/.bashrc`, `$ZDOTDIR/.zshrc`, and `$XDG_CONFIG_HOME/fish/conf.d/toly.fish`.
pub struct ShellActivation;

/// Shell completion hooks, independent of provider wrappers.
pub struct ShellCompletion;

const COMPLETION_MARKER: &str = "# toly completion";
const FISH_COMPLETION_PATH: &str = "fish/conf.d/toly-completion.fish";

impl ShellCompletion {
    fn entries(app: &App) -> Vec<(PathBuf, &'static str)> {
        let shell_paths = ShellPaths::from_xdg(&app.paths);
        let login_shell = env::var_os("SHELL").map(PathBuf::from);
        let uses = |shell: &str| {
            login_shell
                .as_deref()
                .and_then(Path::file_name)
                .is_some_and(|name| name == shell)
        };
        let mut entries = Vec::new();
        for (path, shell) in [
            (shell_paths.home.join(".bashrc"), "bash"),
            (shell_paths.zsh.join(".zshrc"), "zsh"),
        ] {
            if path.is_file() || uses(shell) {
                entries.push((path, shell));
            }
        }
        if shell_paths.config.join(FISH_DIR_NAME).is_dir() || uses("fish") {
            entries.push((shell_paths.config.join(FISH_COMPLETION_PATH), "fish"));
        }
        let default_config = shell_paths.home.join(".config");
        let legacy = default_config.join(FISH_COMPLETION_PATH);
        if shell_paths.config != default_config && legacy.is_file() {
            entries.push((legacy, "fish"));
        }
        entries
    }

    fn script(shell: &str) -> String {
        match shell {
            "fish" => "command -q toly; and env TOLY_COMPLETE=fish toly | source".to_owned(),
            // Zsh's -i skips insecure completion directories without prompting.
            "zsh" => "if command -v toly >/dev/null 2>&1 && { (( $+functions[compdef] )) || { autoload -Uz compinit && compinit -i -D; }; }; then eval \"$(TOLY_COMPLETE=zsh toly)\"; fi".to_owned(),
            _ => format!(
                "command -v toly >/dev/null 2>&1 && eval \"$(TOLY_COMPLETE={shell} toly)\""
            ),
        }
    }
}

impl ManagedArtifact for ShellCompletion {
    fn label(&self) -> &'static str {
        "completion"
    }
    fn install(&self, app: &App) -> Result<Vec<String>> {
        use std::io::Write as _;
        let mut changes = Vec::new();
        for (path, shell) in Self::entries(app) {
            let existing = match fs::read_to_string(&path) {
                Ok(contents) => contents,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("failed to read {}", path.display()));
                }
            };
            let line = Self::script(shell);
            if shell == "zsh" {
                let previous = format!(
                    "{COMPLETION_MARKER}\ncommand -v toly >/dev/null 2>&1 && eval \"$(TOLY_COMPLETE=zsh toly)\"\n"
                );
                if existing.contains(&previous) {
                    fs::write(
                        &path,
                        existing.replace(&previous, &format!("{COMPLETION_MARKER}\n{line}\n")),
                    )?;
                    changes.push(format!("{shell}: updated completion in {}", path.display()));
                    continue;
                }
            }
            if existing.lines().any(|entry| entry == COMPLETION_MARKER) {
                continue;
            }
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)?;
            if !existing.is_empty() && !existing.ends_with('\n') {
                writeln!(file)?;
            }
            writeln!(file, "{COMPLETION_MARKER}\n{line}")?;
            changes.push(format!("{shell}: added completion to {}", path.display()));
        }
        Ok(changes)
    }
    fn planned_removals(&self, app: &App) -> Result<Vec<String>> {
        Ok(Self::entries(app)
            .into_iter()
            .filter(|(path, _)| {
                fs::read_to_string(path).is_ok_and(|s| s.contains(COMPLETION_MARKER))
            })
            .map(|(path, _)| path.display().to_string())
            .collect())
    }
    fn remove(&self, app: &App) -> Result<Vec<String>> {
        let mut removed = Vec::new();
        for (path, shell) in Self::entries(app) {
            let Ok(existing) = fs::read_to_string(&path) else {
                continue;
            };
            if !existing.contains(COMPLETION_MARKER) {
                continue;
            }
            let updated = strip_marked_block(&existing, COMPLETION_MARKER, |next| {
                next.contains("TOLY_COMPLETE=")
            });
            if shell == "fish" && updated.is_empty() {
                fs::remove_file(&path)?;
            } else {
                fs::write(&path, updated)?;
            }
            removed.push(format!("removed completion from {}", path.display()));
        }
        Ok(removed)
    }
}

impl ManagedArtifact for ShellActivation {
    fn label(&self) -> &'static str {
        "shell"
    }

    fn install(&self, app: &App) -> Result<Vec<String>> {
        let shell_paths = ShellPaths::from_xdg(&app.paths);
        let mut changes = Vec::new();
        for kind in ShellKind::ALL {
            let change = kind
                .shell()
                .install_in(&shell_paths)
                .with_context(|| format!("failed to set up {}", kind.shell().name()))?;
            changes.extend(change);
        }
        Ok(changes)
    }

    fn planned_removals(&self, app: &App) -> Result<Vec<String>> {
        let shell_paths = ShellPaths::from_xdg(&app.paths);
        let mut items = Vec::new();
        for kind in ShellKind::ALL {
            if let Some(path) = kind
                .shell()
                .installed_path_in(&shell_paths)
                .with_context(|| format!("failed to inspect {}", kind.shell().name()))?
            {
                items.push(format!("{}: {}", kind.shell().name(), path.display()));
            }
        }
        Ok(items)
    }

    fn remove(&self, app: &App) -> Result<Vec<String>> {
        let shell_paths = ShellPaths::from_xdg(&app.paths);
        let mut removed = Vec::new();
        for kind in ShellKind::ALL {
            let change = kind
                .shell()
                .uninstall_in(&shell_paths)
                .with_context(|| format!("failed to remove {}", kind.shell().name()))?;
            removed.extend(change);
        }
        Ok(removed)
    }
}

/// `systemd --user` probe service and timer units.
pub struct SystemdTimer {
    /// Background probe interval in minutes.
    pub(crate) interval: Minutes,
}

impl SystemdTimer {
    /// Directory holding the `systemd --user` units under the XDG config root.
    ///
    /// # Errors
    ///
    /// Returns an error if the XDG config root cannot be derived.
    pub fn systemd_dir(app: &App) -> Result<PathBuf> {
        let config_base = app
            .paths
            .config_file
            .parent()
            .and_then(Path::parent)
            .context("failed to resolve XDG config root")?;
        Ok(config_base.join(SYSTEMD_USER_REL_DIR))
    }
}

impl ManagedArtifact for SystemdTimer {
    fn label(&self) -> &'static str {
        "systemd"
    }

    fn install(&self, app: &App) -> Result<Vec<String>> {
        let exe = env::current_exe().context("failed to resolve current toly binary")?;
        let dir = Self::systemd_dir(app)?;
        let units = SystemdUnits::new(exe, self.interval);
        if units.is_up_to_date_in(&dir) {
            return Ok(Vec::new());
        }
        let (svc, tmr) = units.install_to(&dir)?;
        let warning = Systemctl::default().apply_probe_units();
        let mut changes = vec![
            format!("installed {}", svc.display()),
            format!("installed {}", tmr.display()),
            "installation does not enable the timer; enable with: systemctl --user daemon-reload && systemctl --user enable --now toly-probe.timer"
                .to_owned(),
        ];
        changes.extend(warning);
        Ok(changes)
    }

    fn planned_removals(&self, app: &App) -> Result<Vec<String>> {
        let dir = Self::systemd_dir(app)?;
        Ok(SystemdUnits::installed_in(&dir)
            .into_iter()
            .map(|path| path.display().to_string())
            .collect())
    }

    fn remove(&self, app: &App) -> Result<Vec<String>> {
        let dir = Self::systemd_dir(app)?;
        Ok(SystemdUnits::uninstall_from(&dir)?
            .into_iter()
            .map(|path| format!("removed {}", path.display()))
            .collect())
    }
}

/// The `toly` executable itself.
pub struct BinaryFile;

impl BinaryFile {
    fn target_path() -> Result<PathBuf> {
        if let Some(overridden) = env::var_os(UNINSTALL_BIN_ENV).filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(overridden));
        }
        env::current_exe().context("failed to resolve current toly binary")
    }
}

impl ManagedArtifact for BinaryFile {
    fn label(&self) -> &'static str {
        "binary"
    }

    fn install(&self, _app: &App) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn planned_removals(&self, _app: &App) -> Result<Vec<String>> {
        let path = Self::target_path()?;
        Ok(path
            .exists()
            .then(|| path.display().to_string())
            .into_iter()
            .collect())
    }

    fn remove(&self, _app: &App) -> Result<Vec<String>> {
        let path = Self::target_path()?;
        if !path.exists() {
            return Ok(Vec::new());
        }
        fs::remove_file(&path).with_context(|| format!("failed to remove {}", path.display()))?;
        Ok(vec![format!("removed {}", path.display())])
    }
}

/// User configuration, runtime state, and isolated account profiles (only removed with `--purge`).
pub struct UserData;

impl UserData {
    fn data_dirs(app: &App) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(dir) = app.paths.config_file.parent() {
            dirs.push(dir.to_path_buf());
        }
        if let Some(dir) = app.paths.state_file.parent()
            && !dirs.iter().any(|existing| existing == dir)
        {
            dirs.push(dir.to_path_buf());
        }
        if let Some(dir) = app.paths.profiles_dir.parent()
            && !dirs.iter().any(|existing| existing == dir)
        {
            dirs.push(dir.to_path_buf());
        }
        dirs.into_iter().filter(|dir| dir.exists()).collect()
    }
}

impl ManagedArtifact for UserData {
    fn label(&self) -> &'static str {
        "data"
    }

    fn install(&self, _app: &App) -> Result<Vec<String>> {
        Ok(Vec::new())
    }

    fn planned_removals(&self, app: &App) -> Result<Vec<String>> {
        Ok(Self::data_dirs(app)
            .into_iter()
            .chain(
                LegacyData::of(&app.paths)
                    .links()
                    .into_iter()
                    .map(|link| link.from),
            )
            .map(|dir| dir.display().to_string())
            .collect())
    }

    fn remove(&self, app: &App) -> Result<Vec<String>> {
        // The configuration goes first and its directory, which holds `config.lock`, last:
        // a `run` that no longer finds the state lock must not find a configured account.
        let config_file = &app.paths.config_file;
        if let Err(error) = fs::remove_file(config_file)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Err(error)
                .with_context(|| format!("failed to remove {}", config_file.display()));
        }
        let links = LegacyData::of(&app.paths).links();
        let mut removed = Vec::new();
        for dir in Self::data_dirs(app).into_iter().rev() {
            fs::remove_dir_all(&dir)
                .with_context(|| format!("failed to remove {}", dir.display()))?;
            removed.push(format!("removed {}", dir.display()));
        }
        // They would point nowhere now.
        for link in links {
            fs::remove_file(&link.from)
                .with_context(|| format!("failed to remove {}", link.from.display()))?;
            removed.push(format!("removed {}", link.from.display()));
        }
        Ok(removed)
    }
}
