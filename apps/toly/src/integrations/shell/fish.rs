//! Fish, set up by a file of its own.

use crate::integrations::shell::Shell;
use crate::integrations::shell::completion::COMPLETION_ENV;
use crate::integrations::shell::paths::{FISH_DIR_NAME, ShellPaths};
use std::path::PathBuf;
use std::{fs, io};
use toly_core::ProviderKind;

/// Fish snippet filename under `fish/conf.d/` (autoloaded by fish).
const FISH_CONF_FILE: &str = "conf.d/toly.fish";

pub(in crate::integrations::shell) struct Fish;

impl Fish {
    fn snippet_path(paths: &ShellPaths) -> PathBuf {
        let primary = paths.config.join(FISH_DIR_NAME).join(FISH_CONF_FILE);
        if primary.exists() || paths.config.join(FISH_DIR_NAME).is_dir() {
            return primary;
        }
        let legacy = paths
            .home
            .join(".config")
            .join(FISH_DIR_NAME)
            .join(FISH_CONF_FILE);
        if legacy.exists() || paths.home.join(".config").join(FISH_DIR_NAME).is_dir() {
            return legacy;
        }
        primary
    }
}

impl Shell for Fish {
    fn name(&self) -> &'static str {
        "fish"
    }
    fn wrapper(&self, provider: ProviderKind, failover: bool) -> String {
        let cmd = provider.default_binary();
        let flag = if failover { "" } else { " --no-failover" };
        format!(
            "function {cmd} --wraps {cmd}\n    if not command -q toly; or test (command toly __has-account {}) = false\n        command {cmd} $argv\n    else\n        command toly run {}{flag} -- $argv\n    end\nend",
            provider.as_str(),
            provider.as_str()
        )
    }
    fn completion(&self) -> String {
        format!("env {COMPLETION_ENV}=fish toly | source")
    }
    fn install_in(&self, paths: &ShellPaths) -> io::Result<Option<String>> {
        let fish_root = paths.config.join(FISH_DIR_NAME);
        let legacy_root = paths.home.join(".config").join(FISH_DIR_NAME);
        let target_root = if fish_root.is_dir() {
            fish_root
        } else if legacy_root.is_dir() {
            legacy_root
        } else {
            return Ok(None);
        };
        let path = target_root.join(FISH_CONF_FILE);
        let script = "command -q toly; and toly activate fish | source\n";
        if fs::read_to_string(&path).ok().as_deref() == Some(script) {
            return Ok(None);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, script)?;
        Ok(Some(format!("fish: wrote {}", path.display())))
    }
    fn uninstall_in(&self, paths: &ShellPaths) -> io::Result<Option<String>> {
        let path = Self::snippet_path(paths);
        if !path.exists() {
            return Ok(None);
        }
        fs::remove_file(&path)?;
        Ok(Some(format!("fish: removed {}", path.display())))
    }
    fn installed_path_in(&self, paths: &ShellPaths) -> io::Result<Option<PathBuf>> {
        let path = Self::snippet_path(paths);
        Ok(path.exists().then_some(path))
    }
}
