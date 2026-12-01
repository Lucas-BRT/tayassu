//! The state of an account on these screens, and how the list is sorted and filtered.

/// Health of an account as the list sorts and filters it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum AccountState {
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
    pub(in crate::tui::accounts) const fn severity(self) -> u8 {
        match self {
            Self::AuthRequired => 0,
            Self::ProbeError => 1,
            Self::Cooling(_) => 2,
            Self::Exhausted => 3,
            Self::Partial => 4,
            Self::Unknown => 5,
            Self::Ready => 6,
            Self::Disabled => 7,
        }
    }
}

/// Ordering applied to the list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum SortMode {
    /// Most actionable state first.
    #[default]
    State,
    /// Original order from `config.toml`.
    Configured,
    /// Lowest priority value first.
    Priority,
    /// Provider name, then priority.
    Provider,
}

impl SortMode {
    pub(in crate::tui::accounts) const fn next(self) -> Self {
        match self {
            Self::State => Self::Configured,
            Self::Configured => Self::Priority,
            Self::Priority => Self::Provider,
            Self::Provider => Self::State,
        }
    }

    pub(in crate::tui::accounts) const fn label(self) -> &'static str {
        match self {
            Self::State => "state",
            Self::Configured => "config",
            Self::Priority => "priority",
            Self::Provider => "provider",
        }
    }
}

/// Row filter applied to the list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum FilterMode {
    /// Show every account.
    #[default]
    All,
    /// Show only accounts that need attention.
    Problems,
    /// Show only fully ready accounts.
    Ready,
}

impl FilterMode {
    pub(in crate::tui::accounts) const fn next(self) -> Self {
        match self {
            Self::All => Self::Problems,
            Self::Problems => Self::Ready,
            Self::Ready => Self::All,
        }
    }

    pub(in crate::tui::accounts) const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Problems => "problems",
            Self::Ready => "ready",
        }
    }

    pub(in crate::tui::accounts) const fn matches(self, state: AccountState) -> bool {
        match self {
            Self::All => true,
            Self::Problems => !matches!(state, AccountState::Ready | AccountState::Unknown),
            Self::Ready => matches!(state, AccountState::Ready),
        }
    }
}
