//! Where the shells keep their files.

use std::env;
use std::path::{Path, PathBuf};
use toly_store::XdgPaths;

/// Fish configuration directory name under `$XDG_CONFIG_HOME` (or `~/.config`).
pub const FISH_DIR_NAME: &str = "fish";

/// Resolved startup directory roots for shell integration hooks.
#[derive(Debug, Clone)]
pub struct ShellPaths {
    /// User `$HOME` directory (used for `~/.bashrc` and legacy `~/.config/fish`).
    pub home: PathBuf,
    /// Active `$XDG_CONFIG_HOME` directory (defaults to `$HOME/.config`).
    pub config: PathBuf,
    /// Directory containing `.zshrc` (`$ZDOTDIR` when set, otherwise `$HOME`).
    pub zsh: PathBuf,
}

impl ShellPaths {
    /// Builds default paths rooted strictly under `home` (isolated from ambient env).
    #[cfg(test)]
    #[must_use]
    pub fn from_home(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            config: home.join(".config"),
            zsh: home.to_path_buf(),
        }
    }

    /// Resolves paths from `paths` plus `ZDOTDIR` / `XDG_CONFIG_HOME` environment overrides.
    #[must_use]
    pub fn from_xdg(paths: &XdgPaths) -> Self {
        let default_config = paths.home_dir.join(".config");
        let config = paths
            .config_file
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| default_config.clone(), Path::to_path_buf);
        let zsh = env::var_os("ZDOTDIR")
            .filter(|dir| !dir.is_empty())
            .map_or_else(|| paths.home_dir.clone(), PathBuf::from);
        Self {
            home: paths.home_dir.clone(),
            config,
            zsh,
        }
    }
}
