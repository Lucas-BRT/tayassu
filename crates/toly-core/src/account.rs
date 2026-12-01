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

/// Default account selection priority (lower value = higher preference).
pub const DEFAULT_ACCOUNT_PRIORITY: u8 = 50;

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
        "only ASCII letters, digits, '-', '_', '.', '/', and ':' are allowed";

    fn is_valid_byte(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'/' | b':')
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
    /// User-defined CLI binary with explicit configuration.
    Custom,
}

impl ProviderKind {
    /// Built-in providers with fixed default binary names (excludes [`Self::Custom`]).
    pub const BUILTIN: [Self; 5] = [
        Self::Agy,
        Self::Claude,
        Self::Codex,
        Self::Copilot,
        Self::Opencode,
    ];

    /// Every supported provider variant, including [`Self::Custom`].
    pub const ALL: [Self; 6] = [
        Self::Agy,
        Self::Claude,
        Self::Codex,
        Self::Copilot,
        Self::Opencode,
        Self::Custom,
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
            Self::Custom => "custom-agent",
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
            Self::Custom => "custom",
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
            "custom" => Ok(Self::Custom),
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
pub struct AccountConfig {
    /// Stable local identifier (e.g. `agy-student`, `agy-pro`).
    pub id: AccountId,
    /// CLI provider this account belongs to.
    pub provider: ProviderKind,
    /// Human-friendly description shown in status output.
    pub label: String,
    /// Selection preference (lower number is preferred first).
    #[serde(default = "default_priority")]
    pub priority: u8,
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
    /// Paths relative to `$HOME` where the tool keeps its login. They stay private to the
    /// profile. A `custom` account needs them before the rest of the home is shared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_paths: Vec<RelativeLink>,
    /// When the account was registered; `None` for accounts older than this record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_at: Option<DateTime<Utc>>,
    /// Which shade of its provider's color family the account's armadillo wears.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shade: Option<u8>,
}

const fn default_priority() -> u8 {
    DEFAULT_ACCOUNT_PRIORITY
}

const fn default_enabled() -> bool {
    true
}

impl AccountConfig {
    /// Creates a new enabled account with default priority and no overrides.
    #[must_use]
    pub fn new(id: AccountId, provider: ProviderKind, label: impl Into<String>) -> Self {
        Self {
            id,
            provider,
            label: label.into(),
            priority: DEFAULT_ACCOUNT_PRIORITY,
            opencode_copilot_account: None,
            binary_override: None,
            enabled: true,
            shared_home_links: Vec::new(),
            // Also `false` so that a release without `sharing` does not mirror the home.
            mirror_home: false,
            sharing: Sharing::Allowlist,
            isolate_tools: false,
            login_paths: Vec::new(),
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
