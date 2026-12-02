//! What a profile keeps apart and what it shares.

use toly_core::RelativeLink;

/// Subdirectory created inside a profile directory when isolating via fake `HOME`.
pub const FAKE_HOME_SUBDIR: &str = "home";

/// Default dotfile/config entries symlinked from the real `$HOME` into a fake `HOME` profile.
pub const DEFAULT_SHARED_HOME_LINKS: &[&str] =
    &[".gitconfig", ".ssh", ".config/gh", ".cargo", ".rustup"];

/// One symlink mapping a relative path under the real `$HOME` into a profile's state root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedLink {
    /// Source path relative to the real host `$HOME`.
    pub source_rel: RelativeLink,
    /// Destination path relative to [`ProfileEnvironment::state_root`].
    pub dest_rel: RelativeLink,
}

impl SharedLink {
    /// Creates a 1:1 relative symlink (`source_rel == dest_rel`), used in `FakeHome` profiles.
    #[must_use]
    pub fn same(rel: RelativeLink) -> Self {
        Self {
            source_rel: rel.clone(),
            dest_rel: rel,
        }
    }

    /// Creates a mapped symlink from `$HOME/<source_rel>` to `<state_root>/<dest_rel>`.
    #[must_use]
    pub fn mapped(source_rel: RelativeLink, dest_rel: RelativeLink) -> Self {
        Self {
            source_rel,
            dest_rel,
        }
    }
}

/// Selective non-auth JSON key merge from a host config file into an isolated profile file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonKeyMerge {
    /// Source JSON file relative to the real host `$HOME`.
    pub source_rel: &'static str,
    /// Destination JSON file relative to [`ProfileEnvironment::state_root`].
    pub dest_rel: &'static str,
    /// Top-level JSON keys safe to synchronize from host (never credential keys).
    pub keys: &'static [&'static str],
    /// Whether to create `dest_rel` when missing if at least one key exists in `source_rel`.
    pub create_if_missing: bool,
}

/// Selective non-auth TOML key merge from a host config file into an isolated profile file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TomlKeyMerge {
    /// Source TOML file relative to the real host `$HOME`.
    pub source_rel: &'static str,
    /// Destination TOML file relative to [`ProfileEnvironment::state_root`].
    pub dest_rel: &'static str,
    /// Top-level TOML keys safe to synchronize from host (never credential keys).
    pub keys: &'static [&'static str],
    /// Whether to create `dest_rel` when missing if at least one key exists in `source_rel`.
    pub create_if_missing: bool,
}

/// How a provider isolates one account's credentials and session state on Linux.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IsolationStrategy {
    /// Provider natively supports a dedicated config/home environment variable.
    NativeEnvVar {
        /// Environment variable set to the profile directory.
        var_name: &'static str,
    },
    /// Provider reads credentials from `$HOME`; isolate via a dedicated fake `HOME` directory.
    FakeHome {
        /// Relative paths under the real `$HOME` to symlink into the fake `HOME`.
        shared_links: Vec<RelativeLink>,
    },
}
