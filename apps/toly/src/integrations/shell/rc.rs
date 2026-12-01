//! The shells set up by a line in their startup file.

use crate::integrations::shell::Shell;
use crate::integrations::shell::completion::COMPLETION_ENV;
use crate::integrations::shell::paths::ShellPaths;
use std::path::PathBuf;
use std::{fs, io};
use toly_core::ProviderKind;

/// Marker line that makes rc-file edits idempotent.
pub const RC_MARKER: &str = "# toly activate";

/// Removes a marked 2-line block (`marker` followed by a line matching `predicate`) from `existing`.
#[must_use]
pub fn strip_marked_block(
    existing: &str,
    marker: &str,
    next_line_matches: impl Fn(&str) -> bool,
) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut lines = existing.lines();
    while let Some(line) = lines.next() {
        if line.trim() == marker {
            if let Some(next) = lines.next() {
                if next_line_matches(next) {
                    if kept.last().is_some_and(|prev| prev.is_empty()) {
                        kept.pop();
                    }
                    continue;
                }
                kept.push(line);
                kept.push(next);
            }
            continue;
        }
        kept.push(line);
    }
    let mut updated = kept.join("\n");
    if existing.ends_with('\n') && !updated.is_empty() {
        updated.push('\n');
    }
    updated
}

/// Supertrait for POSIX-style shells configured through a single rc file (`~/.bashrc`, `~/.zshrc`).
pub trait RcShell: Shell {
    /// Resolves the rc file path from `paths`.
    fn rc_path(&self, paths: &ShellPaths) -> PathBuf;

    /// Line appended to the rc file.
    fn activate_line(&self) -> String {
        format!(
            "command -v toly >/dev/null 2>&1 && eval \"$(toly activate {})\"",
            self.name()
        )
    }

    /// Appends the marked activation block to an existing rc file, once.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the rc file cannot be read or appended to.
    fn install_rc(&self, paths: &ShellPaths) -> io::Result<Option<String>> {
        use std::io::Write as _;
        let path = self.rc_path(paths);
        if !path.exists() {
            return Ok(None);
        }
        let existing = fs::read_to_string(&path)?;
        if existing.contains(RC_MARKER) {
            return Ok(None);
        }
        let sep = if existing.is_empty() || existing.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let mut file = fs::OpenOptions::new().append(true).open(&path)?;
        write!(file, "{sep}\n{RC_MARKER}\n{}\n", self.activate_line())?;
        Ok(Some(format!(
            "{}: added activation to {}",
            self.name(),
            path.display()
        )))
    }

    /// Returns the rc file path if it contains the `toly activate` marker.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the rc file cannot be read.
    fn installed_rc(&self, paths: &ShellPaths) -> io::Result<Option<PathBuf>> {
        let path = self.rc_path(paths);
        if !path.is_file() {
            return Ok(None);
        }
        let existing = fs::read_to_string(&path)?;
        Ok(existing.contains(RC_MARKER).then_some(path))
    }

    /// Removes the marked activation block from the rc file, if present.
    ///
    /// # Errors
    ///
    /// Returns an I/O error when the rc file cannot be read or written.
    fn uninstall_rc(&self, paths: &ShellPaths) -> io::Result<Option<String>> {
        let path = self.rc_path(paths);
        if !path.is_file() {
            return Ok(None);
        }
        let existing = fs::read_to_string(&path)?;
        if !existing.contains(RC_MARKER) {
            return Ok(None);
        }
        let updated = strip_marked_block(&existing, RC_MARKER, |line| {
            line.contains("command -v toly") && line.contains("toly activate")
        });
        fs::write(&path, updated)?;
        Ok(Some(format!(
            "{}: removed activation from {}",
            self.name(),
            path.display()
        )))
    }
}

fn posix_wrapper(provider: ProviderKind, failover: bool) -> String {
    let flag = if failover { "" } else { " --no-failover" };
    format!(
        "{}() {{ if [ ! -x \"$(command -v toly)\" ] || [ \"$(command toly __has-account {})\" = false ]; then command {} \"$@\"; else command toly run {}{flag} -- \"$@\"; fi; }}",
        provider.default_binary(),
        provider.as_str(),
        provider.default_binary(),
        provider.as_str()
    )
}

/// Shared implementation for POSIX rc-based shells (`bash` and `zsh`).
pub(in crate::integrations::shell) struct PosixRcShell {
    name: &'static str,
    use_zdotdir: bool,
    rc_filename: &'static str,
}

pub(in crate::integrations::shell) static BASH_SHELL: PosixRcShell = PosixRcShell {
    name: "bash",
    use_zdotdir: false,
    rc_filename: ".bashrc",
};

pub(in crate::integrations::shell) static ZSH_SHELL: PosixRcShell = PosixRcShell {
    name: "zsh",
    use_zdotdir: true,
    rc_filename: ".zshrc",
};

impl Shell for PosixRcShell {
    fn name(&self) -> &'static str {
        self.name
    }
    fn wrapper(&self, provider: ProviderKind, failover: bool) -> String {
        posix_wrapper(provider, failover)
    }
    fn completion(&self) -> String {
        format!("eval \"$({COMPLETION_ENV}={} toly)\"", self.name)
    }
    fn install_in(&self, paths: &ShellPaths) -> io::Result<Option<String>> {
        self.install_rc(paths)
    }
    fn uninstall_in(&self, paths: &ShellPaths) -> io::Result<Option<String>> {
        self.uninstall_rc(paths)
    }
    fn installed_path_in(&self, paths: &ShellPaths) -> io::Result<Option<PathBuf>> {
        self.installed_rc(paths)
    }
}

impl RcShell for PosixRcShell {
    fn rc_path(&self, paths: &ShellPaths) -> PathBuf {
        let dir = if self.use_zdotdir {
            &paths.zsh
        } else {
            &paths.home
        };
        dir.join(self.rc_filename)
    }
}
