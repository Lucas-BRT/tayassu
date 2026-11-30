//! Dashboard state, filters and keyboard handling.

use super::QUOTA_PAGE_SIZE;
use super::mascot::Mascot;
use super::quota::account_state;
use super::theme::Theme;
use chrono::{DateTime, Utc};
use crossterm::event::{KeyCode, KeyModifiers};
use tayassu_core::{AccountConfig, AccountStatus, ModelBucket};

/// Visual state of an account row in the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AccountState {
    /// Account is disabled in `config.toml`.
    Disabled,
    /// Last probe failed because the profile needs a fresh login.
    AuthRequired,
    /// Last probe failed for another reason.
    ProbeError,
    /// Account has an active cooldown on the evaluated bucket.
    Cooling(Option<chrono::TimeDelta>),
    /// Account has no remaining quota on the evaluated bucket.
    Exhausted,
    /// Account is available on the default bucket but has a sub-bucket cooldown.
    Partial,
    /// No current quota measurement is available.
    Unknown,
    /// Account is fully available.
    Ready,
}

impl AccountState {
    /// Sort severity, with the most actionable states first.
    pub(super) const fn severity(self) -> u8 {
        match self {
            Self::AuthRequired => 0,
            Self::ProbeError => 1,
            Self::Cooling(_) => 2,
            Self::Exhausted => 3,
            Self::Partial => 4,
            Self::Disabled => 5,
            Self::Unknown => 6,
            Self::Ready => 7,
        }
    }
}

/// Ordering applied to the accounts table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SortMode {
    /// Original order from `config.toml`.
    Configured,
    /// Lowest priority value first.
    Priority,
    /// Provider name, then priority.
    Provider,
    /// Most actionable state first.
    State,
}

impl SortMode {
    /// Advances to the next sort mode.
    pub(super) const fn next(self) -> Self {
        match self {
            Self::Configured => Self::Priority,
            Self::Priority => Self::Provider,
            Self::Provider => Self::State,
            Self::State => Self::Configured,
        }
    }

    /// Short label shown in the table title.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Configured => "config",
            Self::Priority => "priority",
            Self::Provider => "provider",
            Self::State => "state",
        }
    }
}

/// Row filter applied to the accounts table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FilterMode {
    /// Show every account.
    All,
    /// Show only accounts that need attention.
    Problems,
    /// Show only fully ready accounts.
    Ready,
}

impl FilterMode {
    /// Advances to the next filter.
    pub(super) const fn next(self) -> Self {
        match self {
            Self::All => Self::Problems,
            Self::Problems => Self::Ready,
            Self::Ready => Self::All,
        }
    }

    /// Short label shown in the table title.
    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Problems => "problems",
            Self::Ready => "ready",
        }
    }

    /// Returns `true` when `state` should be visible.
    pub(super) const fn matches(self, state: AccountState) -> bool {
        match self {
            Self::All => true,
            Self::Problems => !matches!(state, AccountState::Ready | AccountState::Unknown),
            Self::Ready => matches!(state, AccountState::Ready),
        }
    }
}

/// Actions returned by keyboard input handling in [`DashboardState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashAction {
    /// No external side effect required.
    None,
    /// Probe all configured accounts and refresh runtime state.
    ProbeAll,
    /// Cycle the provider filter.
    NextProvider,
    /// Clear active cooldowns on the currently selected account.
    ClearSelectedCooldowns,
    /// Exit the dashboard cleanly.
    Quit,
}

/// Interactive state and pure renderer for `tayassu dash`.
#[derive(Debug, Clone)]
pub struct DashboardState {
    pub(super) selected: usize,
    pub(super) status_message: String,
    pub(super) sort_mode: SortMode,
    pub(super) filter_mode: FilterMode,
    pub(super) provider_filter: Option<tayassu_core::ProviderKind>,
    pub(super) detail_scroll: u16,
    pub(super) show_models: bool,
    pub(super) scope_index: usize,
    pub(super) mascot: Mascot,
    pub(super) theme: Theme,
    pub(super) show_help: bool,
}

impl Default for DashboardState {
    fn default() -> Self {
        Self {
            selected: 0,
            status_message: "Ready".to_owned(),
            sort_mode: SortMode::Configured,
            filter_mode: FilterMode::All,
            provider_filter: None,
            detail_scroll: 0,
            show_models: false,
            scope_index: 0,
            mascot: Mascot::default(),
            theme: Theme::default(),
            show_help: false,
        }
    }
}

impl DashboardState {
    /// Updates the transient status message shown in the footer.
    pub fn set_status(&mut self, message: impl Into<String>) {
        self.status_message = message.into();
    }

    /// Returns the accounts visible under the current filter, in sort order.
    #[must_use]
    pub fn visible_accounts<'a>(
        &self,
        accounts: &'a [AccountConfig],
        statuses: &[AccountStatus],
        now: DateTime<Utc>,
    ) -> Vec<&'a AccountConfig> {
        let default_bucket = ModelBucket::default_bucket();
        let mut visible: Vec<&AccountConfig> = accounts
            .iter()
            .filter(|account| {
                self.provider_filter
                    .is_none_or(|kind| account.provider == kind)
            })
            .filter(|account| {
                let status = statuses.iter().find(|st| st.account_id == account.id);
                self.filter_mode
                    .matches(account_state(account, status, &default_bucket, now))
            })
            .collect();

        match self.sort_mode {
            SortMode::Configured => {}
            SortMode::Priority => {
                visible.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
            }
            SortMode::Provider => visible.sort_by(|a, b| {
                a.provider
                    .as_str()
                    .cmp(b.provider.as_str())
                    .then_with(|| a.priority.cmp(&b.priority))
                    .then_with(|| a.id.cmp(&b.id))
            }),
            SortMode::State => visible.sort_by(|a, b| {
                let a_state = account_state(
                    a,
                    statuses.iter().find(|st| st.account_id == a.id),
                    &default_bucket,
                    now,
                );
                let b_state = account_state(
                    b,
                    statuses.iter().find(|st| st.account_id == b.id),
                    &default_bucket,
                    now,
                );
                a_state
                    .severity()
                    .cmp(&b_state.severity())
                    .then_with(|| a.priority.cmp(&b.priority))
                    .then_with(|| a.id.cmp(&b.id))
            }),
        }

        visible
    }

    /// Returns the selected account from a precomputed visible list.
    #[must_use]
    pub fn selected_visible_account<'a>(
        &self,
        visible: &[&'a AccountConfig],
    ) -> Option<&'a AccountConfig> {
        visible.get(self.selected).copied()
    }

    /// Advances selection to the next account (wrapping around).
    pub fn select_next(&mut self, count: usize) {
        if count > 0 {
            self.selected = (self.selected + 1) % count;
        }
    }

    /// Moves selection to the previous account (wrapping around).
    pub fn select_prev(&mut self, count: usize) {
        if count > 0 {
            self.selected = if self.selected == 0 {
                count - 1
            } else {
                self.selected - 1
            };
        }
    }

    /// Clamps selection index when the account list shrinks.
    pub fn clamp_selection(&mut self, count: usize) {
        if count == 0 {
            self.selected = 0;
        } else if self.selected >= count {
            self.selected = count - 1;
        }
    }

    /// Translates a key event into a [`DashAction`].
    pub fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        account_count: usize,
    ) -> DashAction {
        if modifiers.contains(KeyModifiers::CONTROL) && code == KeyCode::Char('c') {
            return DashAction::Quit;
        }
        if self.show_help {
            if matches!(code, KeyCode::Char('?' | 'q') | KeyCode::Esc) {
                self.show_help = false;
            }
            return DashAction::None;
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => DashAction::Quit,
            KeyCode::Char('?') => {
                self.show_help = true;
                DashAction::None
            }
            KeyCode::Home | KeyCode::End => {
                self.selected = if code == KeyCode::End {
                    account_count.saturating_sub(1)
                } else {
                    0
                };
                self.detail_scroll = 0;
                self.scope_index = 0;
                DashAction::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.select_next(account_count);
                self.detail_scroll = 0;
                self.scope_index = 0;
                DashAction::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.select_prev(account_count);
                self.detail_scroll = 0;
                self.scope_index = 0;
                DashAction::None
            }
            KeyCode::PageDown => {
                self.detail_scroll = self
                    .detail_scroll
                    .saturating_add(u16::try_from(QUOTA_PAGE_SIZE).unwrap_or(u16::MAX));
                DashAction::None
            }
            KeyCode::PageUp => {
                self.detail_scroll = self
                    .detail_scroll
                    .saturating_sub(u16::try_from(QUOTA_PAGE_SIZE).unwrap_or(u16::MAX));
                DashAction::None
            }
            KeyCode::Char('g') => {
                self.scope_index = self.scope_index.wrapping_add(1);
                self.detail_scroll = 0;
                DashAction::None
            }
            KeyCode::Char('m') => {
                self.show_models = !self.show_models;
                self.detail_scroll = 0;
                DashAction::None
            }
            KeyCode::Char('p') => DashAction::NextProvider,
            KeyCode::Char('r') => DashAction::ProbeAll,
            KeyCode::Char('c') => DashAction::ClearSelectedCooldowns,
            KeyCode::Char('s') => {
                self.sort_mode = self.sort_mode.next();
                self.selected = 0;
                self.detail_scroll = 0;
                DashAction::None
            }
            KeyCode::Char('f') => {
                self.filter_mode = self.filter_mode.next();
                self.selected = 0;
                self.detail_scroll = 0;
                DashAction::None
            }
            _ => DashAction::None,
        }
    }
}
