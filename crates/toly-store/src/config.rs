use crate::atomic::{FileLock, Persistable, StorageFormat};
use crate::error::StoreError;
use crate::refresh_interval::RefreshInterval;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use toly_core::{
    AccountConfig, AccountId, ChainName, FallbackTarget, ModelName, ProviderKind, SelectionPolicy,
    Shade,
};

/// Sibling lock filename for configuration read-modify-write operations.
const CONFIG_LOCK_FILE_NAME: &str = "config.lock";

/// Returns `true` for serde defaults where a feature is enabled unless explicitly disabled.
const fn default_true() -> bool {
    true
}

/// How much the terminal interface animates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnimationSetting {
    /// No explicit choice: reduced over SSH, full otherwise.
    #[default]
    Auto,
    Full,
    /// No movement.
    Reduced,
    /// Animations disabled.
    Off,
}

/// Colour theme of the terminal interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeSetting {
    /// Light when the terminal reports a light background, dark otherwise.
    #[default]
    Auto,
    Dark,
    Light,
}

/// What stands for each account on the terminal interface.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MascotSetting {
    #[default]
    Armadillo,
    /// No drawing, for terminals that do not render it well: the state in words.
    Text,
}

/// Whether the first run setup of the terminal interface is still to be offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SetupProgress {
    #[default]
    Pending,
    /// It was finished or skipped.
    Done,
}

/// Whether `value` needs no line in the file.
fn is_unset<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Longest a dashboard reading may age before it is read again, per provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RefreshSettings {
    /// Whether the dashboard refreshes by itself at all.
    pub enabled: bool,
    pub agy: RefreshInterval,
    pub claude: RefreshInterval,
    pub codex: RefreshInterval,
    pub copilot: RefreshInterval,
    pub opencode: RefreshInterval,
}

impl RefreshSettings {
    /// Providers publish no safe polling rate, so the default asks rarely.
    const DEFAULT: RefreshInterval = RefreshInterval::from_mins(5);
    /// The Claude usage endpoint is reported to reject frequent requests.
    const CLAUDE: RefreshInterval = RefreshInterval::from_mins(10);

    /// The interval chosen for `provider`, whether or not refreshing is on. A custom CLI
    /// has no quota to read.
    #[must_use]
    pub const fn chosen(&self, provider: ProviderKind) -> RefreshInterval {
        match provider {
            ProviderKind::Agy => self.agy,
            ProviderKind::Claude => self.claude,
            ProviderKind::Codex => self.codex,
            ProviderKind::Copilot => self.copilot,
            ProviderKind::Opencode => self.opencode,
            ProviderKind::Custom => RefreshInterval::OFF,
        }
    }

    /// Chooses the interval of `provider`; a custom CLI keeps none.
    pub const fn choose(&mut self, provider: ProviderKind, interval: RefreshInterval) {
        match provider {
            ProviderKind::Agy => self.agy = interval,
            ProviderKind::Claude => self.claude = interval,
            ProviderKind::Codex => self.codex = interval,
            ProviderKind::Copilot => self.copilot = interval,
            ProviderKind::Opencode => self.opencode = interval,
            ProviderKind::Custom => {}
        }
    }

    /// How often to refresh an account of `provider`; `None` when it is not refreshed.
    #[must_use]
    pub fn interval(&self, provider: ProviderKind) -> Option<Duration> {
        self.enabled
            .then(|| self.chosen(provider).duration())
            .flatten()
    }

    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for RefreshSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            agy: Self::DEFAULT,
            claude: Self::CLAUDE,
            codex: Self::DEFAULT,
            copilot: Self::DEFAULT,
            opencode: Self::DEFAULT,
        }
    }
}

/// Top-level user configuration persisted in `config.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Default routing policy when `--policy` is not passed on the CLI.
    #[serde(default)]
    pub default_policy: SelectionPolicy,
    /// Whether background update checks and terminal notices are enabled.
    #[serde(default = "default_true")]
    pub update_check: bool,
    /// Animation level of the terminal interface.
    #[serde(default)]
    pub animations: AnimationSetting,
    /// Colour theme of the terminal interface.
    #[serde(default)]
    pub theme: ThemeSetting,
    /// Whether the armadillo is drawn.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub mascot: MascotSetting,
    /// The first run setup of the terminal interface.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub setup: SetupProgress,
    /// Whether the terminal interface captures the mouse. Off by default, since capturing
    /// it takes over the terminal's own text selection.
    #[serde(default)]
    pub mouse: bool,
    /// Automatic refresh of the dashboard.
    #[serde(default, skip_serializing_if = "RefreshSettings::is_default")]
    pub refresh: RefreshSettings,
    /// Whether sessions toly launches report their quota through the status line. Off
    /// by default, since it replaces the status line command for those sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub statusline_bridge: bool,
    /// Named cross-provider fallback chains (e.g. `claude = ["agy:claude", "claude:default"]`).
    #[serde(default)]
    pub fallback_chains: BTreeMap<ChainName, Vec<FallbackTarget>>,
    /// The names one model has in each CLI, one model per entry, used to carry a model
    /// over when a run moves to another provider.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_equivalents: Vec<BTreeMap<ProviderKind, ModelName>>,
    /// Configured subscription accounts.
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            default_policy: SelectionPolicy::default(),
            update_check: true,
            animations: AnimationSetting::default(),
            theme: ThemeSetting::default(),
            mascot: MascotSetting::default(),
            setup: SetupProgress::default(),
            mouse: false,
            statusline_bridge: false,
            refresh: RefreshSettings::default(),
            fallback_chains: BTreeMap::new(),
            model_equivalents: Vec::new(),
            accounts: Vec::new(),
        }
    }
}

impl Persistable for AppConfig {
    const FORMAT: StorageFormat = StorageFormat::Toml;
    const LOCK_FILE_NAME: &'static str = CONFIG_LOCK_FILE_NAME;
}

impl AppConfig {
    /// The name on `to` of the model `from` calls `model`, from the first entry that
    /// names it on both.
    #[must_use]
    pub fn model_equivalent(
        &self,
        from: ProviderKind,
        model: &str,
        to: ProviderKind,
    ) -> Option<&ModelName> {
        self.model_equivalents
            .iter()
            .filter(|names| names.get(&from).is_some_and(|name| name.as_str() == model))
            .find_map(|names| names.get(&to))
    }

    /// Loads `config.toml` from `path`, returning an empty default config if the file does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::Io`] or [`StoreError::ConfigParse`] on read/parse failures.
    pub fn load(path: &Path) -> Result<Self, StoreError> {
        Self::load_file(path)
    }

    /// Atomically writes this configuration to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError::ConfigSerialize`] or [`StoreError::Io`].
    pub fn save_atomic(&self, path: &Path) -> Result<(), StoreError> {
        self.save_file_atomic(path)
    }

    /// Loads the latest config and runs an operation while holding its exclusive lock.
    ///
    /// # Errors
    ///
    /// Returns lock, load or operation errors.
    pub fn with_current_locked<T, E>(
        path: &Path,
        operation: impl FnOnce(Self) -> Result<T, E>,
    ) -> Result<T, E>
    where
        E: From<StoreError>,
    {
        let _lock = FileLock::acquire(path.with_file_name(CONFIG_LOCK_FILE_NAME))?;
        operation(Self::load(path)?)
    }

    /// Acquires `config.lock`, loads `config.toml`, applies `mutate`, and saves atomically.
    ///
    /// # Errors
    ///
    /// Returns [`StoreError`] if locking, loading, or saving fails.
    pub fn update_locked<T, F>(path: &Path, mutate: F) -> Result<(Self, T), StoreError>
    where
        F: FnOnce(&mut Self) -> T,
    {
        Self::update_file_locked(path, mutate)
    }

    /// Returns the first unused account id for `provider` (`claude`, `claude-2`, `claude-3`, ...).
    ///
    /// # Panics
    ///
    /// Never in practice: the candidate sequence is unbounded and ids are short valid slugs.
    #[must_use]
    pub fn next_free_id(&self, provider: ProviderKind) -> AccountId {
        let base = provider.as_str();
        (1_u32..)
            .map(|n| {
                if n == 1 {
                    base.to_owned()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find_map(|candidate| {
                candidate
                    .parse::<AccountId>()
                    .ok()
                    .filter(|id| self.find_account(id).is_none())
            })
            .expect("unbounded candidate sequence yields a free id")
    }

    /// Looks up a configured account by `id`.
    #[must_use]
    pub fn find_account(&self, id: &AccountId) -> Option<&AccountConfig> {
        self.accounts.iter().find(|account| &account.id == id)
    }

    /// Looks up a configured account for editing.
    pub fn find_account_mut(&mut self, id: &AccountId) -> Option<&mut AccountConfig> {
        self.accounts.iter_mut().find(|account| &account.id == id)
    }

    /// Inserts or replaces an account configuration by its [`AccountId`].
    ///
    /// A replaced account keeps its position and, unless `account` sets them, its
    /// connection time and shade: replacing is not connecting again.
    pub fn upsert_account(&mut self, mut account: AccountConfig) {
        match self.find_account_mut(&account.id) {
            Some(existing) => {
                account.connected_at = account.connected_at.or(existing.connected_at);
                account.shade = account.shade.or(existing.shade);
                *existing = account;
            }
            None => self.accounts.push(account),
        }
    }

    /// Registers a new account as connected at `now`, giving it the least used shade of its
    /// provider. `shades_in` says how many shades each provider has.
    ///
    /// An id that is already registered is only replaced, as by [`Self::upsert_account`].
    pub fn connect_account(
        &mut self,
        mut account: AccountConfig,
        now: DateTime<Utc>,
        shades_in: impl Fn(ProviderKind) -> usize,
    ) {
        self.assign_missing_shades(&shades_in);
        if self.find_account(&account.id).is_none() {
            account.connected_at = Some(now);
            account.shade = Some(self.least_used_shade(account.provider, &shades_in));
        }
        self.upsert_account(account);
    }

    /// Accounts from the first connected to the last. The first is the main one.
    ///
    /// Accounts without a connection time predate that record and come first, in file order,
    /// the closest there is to the order in which they were connected.
    #[must_use]
    pub fn accounts_by_connection(&self) -> Vec<&AccountConfig> {
        let mut accounts: Vec<_> = self.accounts.iter().collect();
        accounts.sort_by_key(|account| account.connected_at);
        accounts
    }

    /// Gives every account without a shade one, in connection order, so that it no longer
    /// depends on which other accounts exist.
    pub fn assign_missing_shades(&mut self, shades_in: impl Fn(ProviderKind) -> usize) {
        let mut order: Vec<_> = (0..self.accounts.len()).collect();
        order.sort_by_key(|&index| self.accounts[index].connected_at);
        for index in order {
            if self.accounts[index].shade.is_none() {
                let shade = self.least_used_shade(self.accounts[index].provider, &shades_in);
                self.accounts[index].shade = Some(shade);
            }
        }
    }

    /// The lowest of the shades worn by the fewest companions of `provider`. The main
    /// account does not use one up: it keeps the natural coat.
    fn least_used_shade(
        &self,
        provider: ProviderKind,
        shades_in: impl Fn(ProviderKind) -> usize,
    ) -> Shade {
        let main = self.accounts_by_connection().first().map(|main| &main.id);
        let wearers = |shade: u8| {
            self.accounts
                .iter()
                .filter(|account| {
                    Some(&account.id) != main
                        && account.provider == provider
                        && account.shade == Some(Shade::new(shade))
                })
                .count()
        };
        let shades = u8::try_from(shades_in(provider)).unwrap_or(u8::MAX);
        Shade::new(
            (0..shades)
                .min_by_key(|&shade| wearers(shade))
                .unwrap_or_default(),
        )
    }

    /// Removes an account configuration by `id`. Returns `true` if removed.
    ///
    /// Shades are settled first, so the remaining accounts keep theirs.
    pub fn remove_account(
        &mut self,
        id: &AccountId,
        shades_in: impl Fn(ProviderKind) -> usize,
    ) -> bool {
        self.assign_missing_shades(shades_in);
        let before = self.accounts.len();
        self.accounts.retain(|existing| &existing.id != id);
        self.accounts.len() < before
    }
}

#[cfg(test)]
mod tests;
