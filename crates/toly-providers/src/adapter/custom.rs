//! A CLI the user describes.

use crate::adapter::spec::{AllowlistSpec, ProviderSpec};
use crate::adapter::{ENV_GNOME_KEYRING_CONTROL, ProviderAdapter};
use crate::provider::Provider;
use toly_core::ProviderKind;

/// Ambient host environment variables cleared before launching a custom provider profile.
const CUSTOM_STRIPPED_ENV_VARS: &[&str] = &[ENV_GNOME_KEYRING_CONTROL];

/// Real-home paths never shared with an allowlist `custom` account, even when declared.
const CUSTOM_LOGIN_PATHS: &[&str] = &[".local/share/keyrings"];

/// What `toly` cannot separate for custom CLIs.
const CUSTOM_LOGIN_CAVEAT: &str = "only the paths given with --login-path stay separate; the system keyring, environment variables and any other path can still carry a login, so check the signed-in account";

const CUSTOM_SPEC: ProviderSpec = ProviderSpec {
    kind: ProviderKind::Custom,
    native_env_var: None,
    extra_home_links: &[],
    mapped_links: &[],
    json_merges: &[],
    seed_files: &[],
    toml_merges: &[],
    stripped_env_vars: CUSTOM_STRIPPED_ENV_VARS,
    auth_paths: &[],
    login_args: &[],
    update_args: None,
    migration_files: &[],
    update_safety_note: "Custom provider; manage updates and credentials manually",
    always_requires_relogin: true,
    allowlist: AllowlistSpec {
        login_paths: CUSTOM_LOGIN_PATHS,
        login_caveat: Some(CUSTOM_LOGIN_CAVEAT),
        ..AllowlistSpec::NONE
    },
};

/// Generic adapter for custom subscription-authenticated CLIs.
#[derive(Debug, Default, Clone, Copy)]
pub struct CustomAdapter;

impl Provider for CustomAdapter {
    fn kind(&self) -> ProviderKind {
        CUSTOM_SPEC.kind
    }
}

impl ProviderAdapter for CustomAdapter {
    fn spec(&self) -> &'static ProviderSpec {
        &CUSTOM_SPEC
    }
}
