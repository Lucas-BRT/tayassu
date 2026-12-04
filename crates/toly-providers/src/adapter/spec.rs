//! What each provider declares about its files, environment and commands.

use crate::adapter::copilot::{ENV_GH_CONFIG_DIR, GH_CONFIG_SUBDIR};
use crate::adapter::{
    ENV_DBUS_SESSION_BUS_ADDRESS, ENV_GNOME_KEYRING_CONTROL, ISOLATED_DBUS_ADDRESS,
};
use crate::isolation::{JsonKeyMerge, ProfileEnvironment, SharedLink, TomlKeyMerge};
use toly_core::{AccountConfig, ProviderKind, RelativeLink, Sharing};

/// Declarative specification of one host file eligible for `toly import`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostMigrationSpec {
    /// Relative path under the real host `$HOME`.
    pub source_rel: &'static str,
    /// Relative destination path under [`ProfileEnvironment::state_root`].
    pub dest_rel: &'static str,
    /// Whether `toly import --move-auth` removes `source_rel` after verified copy.
    pub removable_on_move: bool,
}

/// What a [`Sharing::Allowlist`] account of one provider shares and separates, on top of the
/// provider's own settings.
#[derive(Debug, Clone, Copy)]
pub struct AllowlistSpec {
    /// Provider entries linked into a `FakeHome` profile, replacing
    /// [`ProviderSpec::extra_home_links`]. [`DEFAULT_SHARED_HOME_LINKS`] always applies.
    pub home_links: &'static [&'static str],
    /// Mapped links added to [`ProviderSpec::mapped_links`].
    pub mapped_links: &'static [(&'static str, &'static str)],
    /// Variables removed in addition to the provider's usual ones.
    pub removed_env: &'static [&'static str],
    /// Variables pointed at a subdirectory of the profile, as `(name, subdirectory)`.
    pub private_env_dirs: &'static [(&'static str, &'static str)],
    /// Real-home login locations that `shared_home_links` must not expose.
    pub login_paths: &'static [&'static str],
    /// When set, TOML seed files keep only these top-level keys.
    pub seed_toml_keys: Option<&'static [&'static str]>,
    /// What `toly` cannot separate for this provider, if anything.
    pub login_caveat: Option<&'static str>,
}

impl AllowlistSpec {
    /// A specification that adds nothing.
    pub(in crate::adapter) const NONE: Self = Self {
        home_links: &[],
        mapped_links: &[],
        removed_env: &[],
        private_env_dirs: &[],
        login_paths: &[],
        seed_toml_keys: None,
        login_caveat: None,
    };
}

/// Static declarative metadata shared across [`ProviderAdapter`] implementations.
#[derive(Debug, Clone, Copy)]
pub struct ProviderSpec {
    /// Provider kind owned by this specification.
    pub kind: ProviderKind,
    /// Dedicated home/config env var when natively supported (`None` => `FakeHome`).
    pub native_env_var: Option<&'static str>,
    /// Extra 1:1 `FakeHome` symlinks appended to [`DEFAULT_SHARED_HOME_LINKS`].
    pub extra_home_links: &'static [&'static str],
    /// Mapped host-to-profile symlinks created under `state_root` (used by `NativeEnvVar`).
    pub mapped_links: &'static [(&'static str, &'static str)],
    /// Selective non-auth JSON merges applied during profile preparation.
    pub json_merges: &'static [JsonKeyMerge],
    /// Selective non-auth TOML merges applied during profile preparation.
    pub toml_merges: &'static [TomlKeyMerge],
    /// Non-JSON config files copied once when missing in `state_root`.
    pub seed_files: &'static [(&'static str, &'static str)],
    /// Ambient host env vars stripped before launching the provider CLI.
    pub stripped_env_vars: &'static [&'static str],
    /// Auth paths under `state_root` cleared on `toly add`.
    pub auth_paths: &'static [&'static str],
    /// Arguments passed to the CLI for interactive login.
    pub login_args: &'static [&'static str],
    /// Arguments passed to the CLI for self-updating on the host, if supported.
    pub update_args: Option<&'static [&'static str]>,
    /// Host credential/config files inspected by `toly import`.
    pub migration_files: &'static [HostMigrationSpec],
    /// Human-readable note explaining how auto-updates remain safe.
    pub update_safety_note: &'static str,
    /// Whether imported accounts always require an interactive `toly login`.
    pub always_requires_relogin: bool,
    /// Behaviour of [`Sharing::Allowlist`] accounts.
    pub allowlist: AllowlistSpec,
}

impl ProviderSpec {
    /// Adds to `env` what `account` takes from the real home, according to its [`Sharing`].
    pub(in crate::adapter) fn apply_sharing(
        &self,
        account: &AccountConfig,
        env: ProfileEnvironment,
    ) -> ProfileEnvironment {
        let allowlist = match account.sharing {
            Sharing::Legacy => AllowlistSpec::NONE,
            Sharing::Allowlist => self.allowlist,
        };
        let links = self
            .mapped_links
            .iter()
            .chain(allowlist.mapped_links)
            .map(|&(src, dst)| declared_link(src, dst))
            .collect();
        let seed_files = self
            .seed_files
            .iter()
            .map(|&(src, dst)| declared_link(src, dst))
            .collect();
        let private_gh = account
            .isolates_tools()
            .then_some((ENV_GH_CONFIG_DIR, GH_CONFIG_SUBDIR));
        let private_dirs: Vec<(&str, String)> = allowlist
            .private_env_dirs
            .iter()
            .copied()
            .chain(private_gh)
            .map(|(name, subdir)| (name, env.profile_dir.join(subdir).display().to_string()))
            .collect();
        let mirror = match account.sharing {
            Sharing::Legacy => account.mirror_home,
            // Everything but logins is shared, so the login location must be known.
            Sharing::Allowlist => !account.isolates_tools(),
        };
        let env = env
            .with_mirror(mirror)
            .with_kept_profile_entries(!account.sharing.is_legacy())
            .with_env(private_dirs)
            .with_removed_env(allowlist.removed_env.iter().copied())
            .with_extra_links(links)
            .with_json_merges(self.json_merges.to_vec())
            .with_toml_merges(self.toml_merges.to_vec())
            .with_share_between_accounts(account.share_between_accounts)
            .with_seed_files(seed_files)
            .with_seed_toml_keys(allowlist.seed_toml_keys)
            .with_login_paths(
                allowlist
                    .login_paths
                    .iter()
                    .map(|path| RelativeLink::declared(path)),
            );
        if account.isolate_keyring {
            env.with_env([(
                ENV_DBUS_SESSION_BUS_ADDRESS,
                ISOLATED_DBUS_ADDRESS.to_owned(),
            )])
            .with_removed_env([ENV_GNOME_KEYRING_CONTROL])
        } else {
            env
        }
    }
}

/// A link between two paths a provider declares.
fn declared_link(source: &'static str, destination: &'static str) -> SharedLink {
    SharedLink::mapped(
        RelativeLink::declared(source),
        RelativeLink::declared(destination),
    )
}

#[cfg(test)]
mod tests {
    use crate::adapter::AdapterRegistry;
    use toly_core::{ProviderKind, RelativeLink};

    /// [`RelativeLink::declared`] panics on a mistake, so every declared path is built
    /// here.
    #[test]
    fn every_declared_path_is_a_link() {
        for kind in ProviderKind::ALL {
            let adapter = AdapterRegistry.adapter_for(kind);
            let spec = adapter.spec();
            let pairs = spec
                .mapped_links
                .iter()
                .chain(spec.allowlist.mapped_links)
                .chain(spec.seed_files)
                .flat_map(|&(source, destination)| [source, destination]);
            let merged = spec
                .json_merges
                .iter()
                .flat_map(|merge| [merge.source_rel, merge.dest_rel])
                .chain(
                    spec.toml_merges
                        .iter()
                        .flat_map(|merge| [merge.source_rel, merge.dest_rel]),
                );
            for path in pairs
                .chain(merged)
                .chain(spec.extra_home_links.iter().copied())
                .chain(spec.allowlist.home_links.iter().copied())
                .chain(spec.allowlist.login_paths.iter().copied())
                .chain(crate::DEFAULT_SHARED_HOME_LINKS.iter().copied())
            {
                let _ = RelativeLink::declared(path);
            }
        }
    }
}
