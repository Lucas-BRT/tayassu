use crate::account_values::{AccountLabel, DEFAULT_ACCOUNT_PRIORITY, Priority, Shade};
use crate::error::CoreError;
use crate::relative_link::RelativeLink;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use toly_macros::SlugNewtype;

/// Maximum length allowed for an [`AccountId`] slug.
pub const MAX_ACCOUNT_ID_LEN: usize = 64;

/// Maximum length allowed for a [`ModelBucket`] identifier.
pub const MAX_MODEL_BUCKET_LEN: usize = 64;

/// Default model bucket used when no specific sub-model is requested.
pub const DEFAULT_MODEL_BUCKET: &str = "default";

/// Suffix marking free-tier model variants (e.g. `openrouter/meta:free`).
const FREE_MODEL_SUFFIX: &str = ":free";

/// Standalone name marking a free-tier model variant.
const FREE_MODEL_NAME: &str = "free";

/// Validation rules for normalized ASCII slug newtypes.
pub trait SlugSpec: Sized {
    /// Maximum allowed byte length.
    const MAX_LEN: usize;
    /// Human-readable description of permitted characters.
    const ALLOWED_DESC: &'static str;

    /// Returns `true` when `byte` is permitted in this slug.
    fn is_valid_byte(byte: u8) -> bool;

    /// Builds the typed [`CoreError`] when validation fails.
    fn invalid_error(value: String, reason: String) -> CoreError;

    /// Trims, validates, and ASCII-lowercases `raw`.
    ///
    /// # Errors
    ///
    /// Returns [`Self::invalid_error`] if empty, too long, or containing disallowed bytes.
    fn validate_and_normalize(raw: &str) -> Result<String, CoreError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > Self::MAX_LEN {
            return Err(Self::invalid_error(
                raw.to_owned(),
                format!("length must be 1..={}", Self::MAX_LEN),
            ));
        }
        if !trimmed.bytes().all(Self::is_valid_byte) {
            return Err(Self::invalid_error(
                raw.to_owned(),
                Self::ALLOWED_DESC.to_owned(),
            ));
        }
        Ok(trimmed.to_ascii_lowercase())
    }
}

/// Validated, filesystem-safe identifier for a configured account.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, SlugNewtype,
)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(String);

impl SlugSpec for AccountId {
    const MAX_LEN: usize = MAX_ACCOUNT_ID_LEN;
    const ALLOWED_DESC: &'static str = "only ASCII letters, digits, '-' and '_' are allowed";

    fn is_valid_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
    }

    fn invalid_error(value: String, reason: String) -> CoreError {
        CoreError::InvalidAccountId { value, reason }
    }
}

/// Quota bucket inside an account (for example `default` or `claude` inside `agy`).
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, SlugNewtype,
)]
#[serde(try_from = "String", into = "String")]
pub struct ModelBucket(String);

impl SlugSpec for ModelBucket {
    const MAX_LEN: usize = MAX_MODEL_BUCKET_LEN;
    const ALLOWED_DESC: &'static str =
        "only ASCII letters, digits, '-', '_', '.', '/', ':' and '~' are allowed";

    fn is_valid_byte(byte: u8) -> bool {
        // `OpenRouter` marks the aliases of its latest models with a tilde.
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/' | b':' | b'~')
    }

    fn invalid_error(value: String, reason: String) -> CoreError {
        CoreError::InvalidModelBucket { value, reason }
    }
}

impl ModelBucket {
    /// Returns the default model bucket.
    #[must_use]
    pub fn default_bucket() -> Self {
        Self(DEFAULT_MODEL_BUCKET.to_owned())
    }

    /// Returns `true` when this model identifier denotes a free-tier variant (`:free` or `free`).
    #[must_use]
    pub fn is_free_variant(&self) -> bool {
        let model_part = self
            .0
            .split_once('/')
            .map_or(self.0.as_str(), |(_, name)| name);
        model_part == FREE_MODEL_NAME || model_part.ends_with(FREE_MODEL_SUFFIX)
    }
}

impl Default for ModelBucket {
    fn default() -> Self {
        Self::default_bucket()
    }
}

/// Supported AI CLI agent providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderKind {
    /// Antigravity CLI (`agy`).
    Agy,
    /// Claude Code CLI (`claude`).
    Claude,
    /// `OpenAI` Codex CLI (`codex`).
    Codex,
    /// GitHub Copilot CLI (`copilot`).
    Copilot,
    /// `OpenCode` CLI (`opencode`).
    Opencode,
}

impl ProviderKind {
    /// Every supported provider variant.
    pub const ALL: [Self; 5] = [
        Self::Agy,
        Self::Claude,
        Self::Codex,
        Self::Copilot,
        Self::Opencode,
    ];

    /// Default executable name for this provider.
    #[must_use]
    pub const fn default_binary(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Copilot => "copilot",
            Self::Opencode => "opencode",
        }
    }

    /// Canonical lowercase identifier used in config and profile paths.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Agy => "agy",
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Copilot => "copilot",
            Self::Opencode => "opencode",
        }
    }
}

impl FromStr for ProviderKind {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "agy" | "antigravity" => Ok(Self::Agy),
            "claude" | "claude-code" => Ok(Self::Claude),
            "codex" => Ok(Self::Codex),
            "copilot" | "github-copilot" => Ok(Self::Copilot),
            "opencode" => Ok(Self::Opencode),
            _ => Err(CoreError::UnknownProvider {
                value: raw.to_owned(),
            }),
        }
    }
}

impl fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// What an account profile takes from the real home.
///
/// The value is stored when an account is created. A configuration without it keeps the
/// behaviour that accounts had before the setting existed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sharing {
    /// Accounts without the setting: `mirror_home` applies and nothing extra is done to keep
    /// logins apart.
    #[default]
    Legacy,
    /// Only the provider's allowlist is shared, and the login must happen in the profile.
    Allowlist,
}

impl Sharing {
    /// Returns `true` for accounts created before the setting existed.
    #[must_use]
    pub const fn is_legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }
}

/// Declarative configuration for one subscription account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct AccountConfig {
    /// Stable local identifier (e.g. `agy-student`, `agy-pro`).
    pub id: AccountId,
    /// CLI provider this account belongs to.
    pub provider: ProviderKind,
    /// Human-friendly description shown in status output.
    pub label: AccountLabel,
    /// Selection preference (lower number is preferred first).
    #[serde(default)]
    pub priority: Priority,
    /// Copilot profile that the user confirms matches this `OpenCode` profile's Copilot connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opencode_copilot_account: Option<AccountId>,
    /// Optional binary path override instead of the provider default.
    #[serde(default)]
    pub binary_override: Option<String>,
    /// Whether this account participates in automatic routing.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Relative paths under `$HOME` to symlink into a fake-HOME profile (appended to provider defaults).
    #[serde(default)]
    pub shared_home_links: Vec<RelativeLink>,
    /// Mirror the real `$HOME` into a fake-HOME profile (except harness-owned roots). Only
    /// applies to [`Sharing::Legacy`] accounts.
    #[serde(default = "default_enabled")]
    pub mirror_home: bool,
    /// What the profile takes from the real home.
    #[serde(default, skip_serializing_if = "Sharing::is_legacy")]
    pub sharing: Sharing,
    /// Share only the provider's allowlist, without `gh`, other tooling or the rest of the
    /// home. Everything but the provider login is shared by default. Only applies to [`Sharing::Allowlist`] accounts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub isolate_tools: bool,
    /// Block Secret Service / desktop keyring access (`DBUS_SESSION_BUS_ADDRESS` and
    /// `GNOME_KEYRING_CONTROL`) so logins fall back to files in the isolated profile.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub isolate_keyring: bool,
    /// Atomic controls for which non-auth host configs (MCPs, permissions, trust, plugins)
    /// are shared across accounts of the same provider (all enabled by default).
    #[serde(
        default = "ShareBetweenAccounts::all",
        skip_serializing_if = "ShareBetweenAccounts::is_all"
    )]
    pub share_between_accounts: ShareBetweenAccounts,
    /// When the account was registered; `None` for accounts older than this record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_at: Option<DateTime<Utc>>,
    /// Which shade of its provider's color family the account's armadillo wears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shade: Option<Shade>,
}

const fn default_enabled() -> bool {
    true
}

impl AccountConfig {
    /// Creates a new enabled account with default priority and no overrides.
    #[must_use]
    pub fn new(id: AccountId, provider: ProviderKind, label: AccountLabel) -> Self {
        Self {
            id,
            provider,
            label,
            priority: DEFAULT_ACCOUNT_PRIORITY,
            opencode_copilot_account: None,
            binary_override: None,
            enabled: true,
            shared_home_links: Vec::new(),
            // Also `false` so that a release without `sharing` does not mirror the home.
            mirror_home: false,
            sharing: Sharing::Allowlist,
            isolate_tools: false,
            isolate_keyring: false,
            share_between_accounts: ShareBetweenAccounts::all(),
            connected_at: None,
            shade: None,
        }
    }

    /// Returns `true` when developer tooling must stay out of this account's profile.
    #[must_use]
    pub const fn isolates_tools(&self) -> bool {
        self.isolate_tools && !self.sharing.is_legacy()
    }

    /// Returns the executable name or path to invoke for this account.
    #[must_use]
    pub fn executable(&self) -> &str {
        self.binary_override
            .as_deref()
            .unwrap_or_else(|| self.provider.default_binary())
    }

    /// Validates that this account belongs to `expected`, if specified.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::ProviderMismatch`] when `expected` differs from `self.provider`.
    pub fn ensure_provider(&self, expected: Option<ProviderKind>) -> Result<(), CoreError> {
        if let Some(expected) = expected
            && self.provider != expected
        {
            return Err(CoreError::ProviderMismatch {
                id: self.id.clone(),
                actual: self.provider,
                expected,
            });
        }
        Ok(())
    }
}

/// Atomic category of non-auth host configuration that can be shared across accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareCategory {
    /// MCP server definitions (`mcpServers`, `mcp`, `mcp_servers`).
    Mcp,
    /// Tool and permission approval rules (`permissions`, `toolPermission`, `autoMode`, `permission`, `approval_policy`).
    Permissions,
    /// Trusted workspaces and per-project approvals (`trustedWorkspaces`, `projects`, onboarding flags).
    Trust,
    /// Hooks, plugins, marketplaces, instructions, and non-auth UI/model defaults.
    Plugins,
}

impl ShareCategory {
    /// Classifies a non-auth provider config key into its atomic [`ShareCategory`].
    #[must_use]
    pub fn from_config_key(key: &str) -> Self {
        match key {
            "mcpServers" | "mcp" | "mcp_servers" | "mcp_oauth_credentials_store" => Self::Mcp,
            "permissions"
            | "toolPermission"
            | "autoMode"
            | "permission"
            | "approval_policy"
            | "sandbox_mode"
            | "sandbox_workspace_write"
            | "allowNonWorkspaceAccess"
            | "tools" => Self::Permissions,
            "trustedWorkspaces"
            | "projects"
            | "project_doc_fallback_filenames"
            | "project_doc_max_bytes"
            | "project_root_markers"
            | "hasCompletedOnboarding"
            | "shiftEnterKeyBindingInstalled"
            | "claudeAiMcpEverConnected" => Self::Trust,
            _ => Self::Plugins,
        }
    }
}

/// Atomic controls for which non-auth host configs are shared across accounts of a provider.
///
/// Auth files and credential keys remain isolated regardless of these settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[allow(clippy::struct_excessive_bools)]
pub struct ShareBetweenAccounts {
    /// Master toggle for merging non-auth configs from the real host home.
    pub enabled: bool,
    /// Share MCP server definitions.
    pub mcp: bool,
    /// Share tool and permission approvals.
    pub permissions: bool,
    /// Share trusted workspaces and per-project approvals.
    pub trust: bool,
    /// Share hooks, plugins, instructions, and non-auth preferences.
    pub plugins: bool,
}

impl ShareBetweenAccounts {
    /// Shares every non-auth config category (the default).
    #[must_use]
    pub const fn all() -> Self {
        Self {
            enabled: true,
            mcp: true,
            permissions: true,
            trust: true,
            plugins: true,
        }
    }

    /// Disables sharing of all non-auth config merges.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            enabled: false,
            mcp: false,
            permissions: false,
            trust: false,
            plugins: false,
        }
    }

    /// Returns `true` when all non-auth config categories are enabled.
    #[must_use]
    pub const fn is_all(&self) -> bool {
        self.enabled && self.mcp && self.permissions && self.trust && self.plugins
    }

    /// Returns `true` when `category` is enabled under this policy.
    #[must_use]
    pub const fn allows(&self, category: ShareCategory) -> bool {
        if !self.enabled {
            return false;
        }
        match category {
            ShareCategory::Mcp => self.mcp,
            ShareCategory::Permissions => self.permissions,
            ShareCategory::Trust => self.trust,
            ShareCategory::Plugins => self.plugins,
        }
    }

    /// Returns `true` when a non-auth top-level config `key` should be shared.
    #[must_use]
    pub fn allows_key(&self, key: &str) -> bool {
        self.allows(ShareCategory::from_config_key(key))
    }
}

impl Default for ShareBetweenAccounts {
    fn default() -> Self {
        Self::all()
    }
}

impl fmt::Display for ShareBetweenAccounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_all() {
            return f.write_str("all");
        }
        if !self.enabled || !(self.mcp || self.permissions || self.trust || self.plugins) {
            return f.write_str("none");
        }
        let mut parts = Vec::new();
        if self.mcp {
            parts.push("mcp");
        }
        if self.permissions {
            parts.push("permissions");
        }
        if self.trust {
            parts.push("trust");
        }
        if self.plugins {
            parts.push("plugins");
        }
        f.write_str(&parts.join(","))
    }
}

impl FromStr for ShareBetweenAccounts {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let trimmed = raw.trim().to_ascii_lowercase();
        match trimmed.as_str() {
            "all" | "on" | "true" => return Ok(Self::all()),
            "none" | "off" | "false" => return Ok(Self::none()),
            "" => return Err("share-between-accounts value cannot be empty".to_owned()),
            _ => {}
        }
        let mut policy = Self::none();
        policy.enabled = true;
        for token in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            match token {
                "mcp" => policy.mcp = true,
                "permissions" | "perms" => policy.permissions = true,
                "trust" | "workspaces" | "projects" => policy.trust = true,
                "plugins" | "hooks" => policy.plugins = true,
                other => {
                    return Err(format!(
                        "unknown share category '{other}' (expected all, none, or comma-separated: mcp, permissions, trust, plugins)"
                    ));
                }
            }
        }
        if !(policy.mcp || policy.permissions || policy.trust || policy.plugins) {
            policy.enabled = false;
        }
        Ok(policy)
    }
}

#[cfg(test)]
mod tests;
