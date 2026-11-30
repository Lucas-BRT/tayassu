//! The accounts screens: the list, one account in detail and the progress of a probe.

mod add;
mod add_view;
mod detail;
mod edit;
pub(in crate::tui) mod import;
mod list;
mod progress;
mod remove;
#[cfg(test)]
mod tests;
mod view;

use crate::commands::import::ImportCandidate;
use crate::tui::quota::account_state;
use chrono::{DateTime, Utc};
use crossterm::event::{KeyCode, KeyModifiers};
use std::cell::Cell;
use toly_core::{AccountConfig, AccountId, AccountStatus, ModelBucket, ProviderKind, StatusLookup};

pub(crate) use add::AddPreview;
pub(super) use add::Addition;
pub(super) use edit::AccountChange;
pub(crate) use remove::FolderSize;
pub(super) use remove::Removal;
pub(super) use view::AccountsFrame;

/// Most quota or model lines shown at once in the detail of an account.
pub(super) const QUOTA_PAGE_SIZE: usize = 5;

/// Health of an account as the list sorts and filters it.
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
    const fn severity(self) -> u8 {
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
pub(super) enum SortMode {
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
    const fn next(self) -> Self {
        match self {
            Self::State => Self::Configured,
            Self::Configured => Self::Priority,
            Self::Priority => Self::Provider,
            Self::Provider => Self::State,
        }
    }

    const fn label(self) -> &'static str {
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
pub(super) enum FilterMode {
    /// Show every account.
    #[default]
    All,
    /// Show only accounts that need attention.
    Problems,
    /// Show only fully ready accounts.
    Ready,
}

impl FilterMode {
    const fn next(self) -> Self {
        match self {
            Self::All => Self::Problems,
            Self::Problems => Self::Ready,
            Self::Ready => Self::All,
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Problems => "problems",
            Self::Ready => "ready",
        }
    }

    const fn matches(self, state: AccountState) -> bool {
        match self {
            Self::All => true,
            Self::Problems => !matches!(state, AccountState::Ready | AccountState::Unknown),
            Self::Ready => matches!(state, AccountState::Ready),
        }
    }
}

/// A line of the detail's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetailAction {
    Run,
    Login,
    Toggle,
    Edit,
    Remove,
}

impl DetailAction {
    const ALL: [Self; 5] = [
        Self::Run,
        Self::Login,
        Self::Toggle,
        Self::Edit,
        Self::Remove,
    ];

    const fn label(self, enabled: bool) -> &'static str {
        match self {
            Self::Run => "Run on this account",
            Self::Login => "Log in again",
            Self::Toggle if enabled => "Disable",
            Self::Toggle => "Enable",
            Self::Edit => "Edit label and priority",
            Self::Remove => "Remove...",
        }
    }
}

/// What a key on these screens asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum AccountsEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    Probe,
    /// Run the agent of the account on it.
    Run(AccountId),
    /// Sign the account in.
    Login(AccountId),
    SetEnabled(AccountId, bool),
    Edit(AccountChange),
    /// Measure the profile folder, to show it with the removal question.
    MeasureProfile(AccountId),
    Remove(Removal),
    /// Read what the add form says about the account it would add.
    PreviewAdd(ProviderKind, Option<AccountId>),
    Add(Addition),
    /// Look for the installed CLIs to import.
    ReadImport,
    Import(Vec<ProviderKind>),
}

/// The accounts and what is known about them at one instant.
#[derive(Debug, Clone, Copy)]
pub(super) struct AccountsData<'a> {
    pub(super) accounts: &'a [AccountConfig],
    pub(super) statuses: &'a [AccountStatus],
    pub(super) now: DateTime<Utc>,
}

impl<'a> AccountsData<'a> {
    fn status(&self, account: &AccountConfig) -> Option<&'a AccountStatus> {
        self.statuses.status_for(&account.id)
    }

    fn state_of(&self, account: &AccountConfig) -> AccountState {
        account_state(
            account,
            self.status(account),
            &ModelBucket::default_bucket(),
            self.now,
        )
    }
}

/// What the user has chosen on the accounts screens. The selection follows an account,
/// not a row, so that a probe that reorders the list does not move it elsewhere.
#[derive(Debug, Clone, Default)]
pub(super) struct AccountsState {
    selected: Option<AccountId>,
    /// The account whose detail is open.
    detail: Option<AccountId>,
    /// The progress of a probe covers the screen.
    progress: bool,
    sort: SortMode,
    filter: FilterMode,
    provider_filter: Option<ProviderKind>,
    action: usize,
    quota_page: usize,
    /// The last page of the quota as last drawn, which depends on the rows left for it.
    last_quota_page: Cell<usize>,
    show_models: bool,
    scope_index: usize,
    help: bool,
    /// The open edit of the account in detail.
    edit: Option<edit::EditForm>,
    /// The open question about removing the account in detail.
    removal: Option<remove::RemoveForm>,
    /// The open form that adds an account.
    add: Option<add::AddForm>,
    /// The open checklist of logins to import.
    import: Option<import::ImportList>,
    /// Answer to the last choice.
    notice: Option<String>,
}

impl AccountsState {
    /// Opens the list, or the detail of `account` when one is named.
    pub(super) fn open(&mut self, account: Option<AccountId>) {
        self.progress = false;
        self.help = false;
        self.edit = None;
        self.removal = None;
        self.add = None;
        self.import = None;
        self.notice = None;
        if let Some(account) = account {
            self.open_detail(account);
        } else {
            self.detail = None;
        }
    }

    fn open_detail(&mut self, account: AccountId) {
        self.selected = Some(account.clone());
        self.detail = Some(account);
        self.action = 0;
        self.quota_page = 0;
        self.show_models = false;
        self.scope_index = 0;
    }

    /// The accounts the list shows, in its order.
    pub(super) fn visible<'a>(&self, data: AccountsData<'a>) -> Vec<&'a AccountConfig> {
        let mut visible: Vec<&AccountConfig> = data
            .accounts
            .iter()
            .filter(|account| {
                self.provider_filter
                    .is_none_or(|kind| account.provider == kind)
            })
            .filter(|account| self.filter.matches(data.state_of(account)))
            .collect();
        let by_priority = |a: &&AccountConfig, b: &&AccountConfig| {
            a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id))
        };
        match self.sort {
            SortMode::Configured => {}
            SortMode::Priority => visible.sort_by(by_priority),
            SortMode::Provider => visible.sort_by(|a, b| {
                a.provider
                    .as_str()
                    .cmp(b.provider.as_str())
                    .then_with(|| by_priority(a, b))
            }),
            SortMode::State => visible.sort_by(|a, b| {
                data.state_of(a)
                    .severity()
                    .cmp(&data.state_of(b).severity())
                    .then_with(|| by_priority(a, b))
            }),
        }
        visible
    }

    /// The row of the selected account, or the first one.
    fn selected_row(&self, visible: &[&AccountConfig]) -> usize {
        visible
            .iter()
            .position(|account| Some(&account.id) == self.selected.as_ref())
            .unwrap_or_default()
    }

    /// The account the keys act on: the one in detail, else the selected row.
    fn current<'a>(&self, data: AccountsData<'a>) -> Option<&'a AccountConfig> {
        if let Some(id) = &self.detail {
            return data.accounts.iter().find(|account| &account.id == id);
        }
        let visible = self.visible(data);
        visible.get(self.selected_row(&visible)).copied()
    }

    fn select_row(&mut self, row: usize, data: AccountsData<'_>) {
        self.selected = self.visible(data).get(row).map(|a| a.id.clone());
    }

    /// Moves the selection one line, wrapping around.
    fn step(&mut self, forward: bool, data: AccountsData<'_>) {
        let count = if self.detail.is_some() {
            DetailAction::ALL.len()
        } else {
            self.visible(data).len()
        };
        if count == 0 {
            return;
        }
        let step = if forward { 1 } else { count - 1 };
        if self.detail.is_some() {
            self.action = (self.action + step) % count;
        } else {
            let row = self.selected_row(&self.visible(data));
            self.select_row((row + step) % count, data);
        }
    }

    /// Cycles through all providers and each one that has an account.
    fn next_provider(&mut self, accounts: &[AccountConfig]) {
        let mut providers: Vec<_> = accounts.iter().map(|account| account.provider).collect();
        providers.sort_unstable_by_key(|kind| kind.as_str());
        providers.dedup();
        let next = providers
            .iter()
            .position(|kind| Some(*kind) == self.provider_filter)
            .map_or(0, |index| index + 1);
        self.provider_filter = providers.get(next).copied();
        self.selected = None;
    }

    fn toggle(account: &AccountConfig) -> AccountsEffect {
        AccountsEffect::SetEnabled(account.id.clone(), !account.enabled)
    }

    fn activate(&mut self, account: &AccountConfig) -> AccountsEffect {
        match DetailAction::ALL.get(self.action) {
            Some(DetailAction::Run) if account.enabled => AccountsEffect::Run(account.id.clone()),
            Some(DetailAction::Run) => {
                self.notice = Some("Enable the account before running on it.".to_owned());
                AccountsEffect::None
            }
            Some(DetailAction::Login) => AccountsEffect::Login(account.id.clone()),
            Some(DetailAction::Toggle) => Self::toggle(account),
            Some(DetailAction::Edit) => {
                self.start_edit(account);
                AccountsEffect::None
            }
            Some(DetailAction::Remove) => {
                self.notice = None;
                self.removal = Some(remove::RemoveForm::new(account.id.clone()));
                AccountsEffect::MeasureProfile(account.id.clone())
            }
            None => AccountsEffect::None,
        }
    }

    fn start_edit(&mut self, account: &AccountConfig) {
        self.notice = None;
        self.edit = Some(edit::EditForm::new(account));
    }

    /// A key typed into the open form, which every key is while it is open.
    fn handle_edit_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(form) = &mut self.edit else {
            return AccountsEffect::None;
        };
        let effect = match form.handle_key(code) {
            edit::Edited::Open => return AccountsEffect::None,
            edit::Edited::Refused(why) => {
                self.notice = Some(why.to_owned());
                return AccountsEffect::None;
            }
            edit::Edited::Cancelled => AccountsEffect::None,
            edit::Edited::Saved(change) => AccountsEffect::Edit(change),
        };
        self.edit = None;
        self.notice = None;
        effect
    }

    /// A key given to the open removal question, which every key is while it is open.
    fn handle_removal_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(form) = &mut self.removal else {
            return AccountsEffect::None;
        };
        let effect = match form.handle_key(code) {
            remove::Answered::Open => {
                self.notice = None;
                return AccountsEffect::None;
            }
            remove::Answered::Refused(why) => {
                self.notice = Some(why.to_owned());
                return AccountsEffect::None;
            }
            remove::Answered::Cancelled => AccountsEffect::None,
            remove::Answered::Remove(removal) => AccountsEffect::Remove(removal),
        };
        self.removal = None;
        self.notice = None;
        effect
    }

    /// Adds the size of the profile folder to the open removal question.
    pub(super) fn set_profile_size(&mut self, account: &AccountId, size: FolderSize) {
        if let Some(form) = &mut self.removal
            && form.account == *account
        {
            form.size = Some(size);
        }
    }

    /// Leaves the detail of an account that is gone.
    pub(super) fn removed(&mut self) {
        self.detail = None;
        self.selected = None;
    }

    /// Opens the form that adds an account.
    pub(super) fn start_add(&mut self) -> AccountsEffect {
        self.detail = None;
        self.notice = None;
        let form = add::AddForm::default();
        let provider = form.provider;
        self.add = Some(form);
        AccountsEffect::PreviewAdd(provider, None)
    }

    /// A key given to the open add form, which every key is while it is open.
    fn handle_add_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(form) = &mut self.add else {
            return AccountsEffect::None;
        };
        let filled = form.handle_key(code);
        if filled != add::Filled::Open {
            self.notice = None;
        }
        match filled {
            add::Filled::Open => AccountsEffect::None,
            // A name that cannot be used previews as no name.
            add::Filled::Renamed => {
                AccountsEffect::PreviewAdd(form.provider, form.typed_id().unwrap_or_default())
            }
            add::Filled::Refused(why) => {
                self.notice = Some(why);
                AccountsEffect::None
            }
            add::Filled::Cancelled => {
                self.add = None;
                AccountsEffect::None
            }
            add::Filled::Submitted(addition) => AccountsEffect::Add(addition),
        }
    }

    /// Adds what the host knows to the open add form.
    pub(super) fn set_add_preview(&mut self, preview: AddPreview) {
        if let Some(form) = &mut self.add {
            form.preview = Some(preview);
        }
    }

    /// Closes the add form and shows the account it added.
    pub(super) fn added(&mut self, account: AccountId) {
        self.add = None;
        self.open_detail(account);
    }

    /// Opens the checklist of logins to import.
    pub(super) fn start_import(&mut self) -> AccountsEffect {
        self.detail = None;
        self.notice = None;
        self.import = Some(import::ImportList::default());
        AccountsEffect::ReadImport
    }

    /// A key given to the open checklist, which every key is while it is open.
    fn handle_import_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(list) = &mut self.import else {
            return AccountsEffect::None;
        };
        match list.handle_key(code) {
            import::Picked::Open => {
                self.notice = None;
                AccountsEffect::None
            }
            import::Picked::Refused(why) => {
                self.notice = Some(why.to_owned());
                AccountsEffect::None
            }
            import::Picked::Cancelled => {
                self.import = None;
                self.notice = None;
                AccountsEffect::None
            }
            import::Picked::Import(providers) => {
                self.import = None;
                AccountsEffect::Import(providers)
            }
        }
    }

    /// Shows what was found in the open checklist.
    pub(super) fn set_import_candidates(&mut self, candidates: Vec<ImportCandidate>) {
        if let Some(list) = &mut self.import {
            list.found(candidates);
        }
    }

    /// Shows the progress of a probe over the current screen.
    pub(super) fn show_progress(&mut self) {
        self.progress = true;
        self.notice = None;
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Handles one key.
    pub(super) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        data: AccountsData<'_>,
    ) -> AccountsEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                AccountsEffect::Quit
            } else {
                AccountsEffect::None
            };
        }
        if self.edit.is_some() {
            return self.handle_edit_key(code);
        }
        if self.import.is_some() {
            return self.handle_import_key(code);
        }
        if self.add.is_some() {
            return self.handle_add_key(code);
        }
        if self.removal.is_some() {
            return self.handle_removal_key(code);
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return AccountsEffect::None;
        }
        if self.progress {
            // The probe goes on behind the screen that is returned to.
            self.progress = !closes;
            return AccountsEffect::None;
        }
        let current = self.current(data);
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.step(true, data),
            KeyCode::Up | KeyCode::Char('k') => self.step(false, data),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('r') => return AccountsEffect::Probe,
            KeyCode::Char('l') => {
                if let Some(account) = current {
                    return AccountsEffect::Login(account.id.clone());
                }
            }
            _ if closes => {
                self.notice = None;
                if self.detail.take().is_none() {
                    return AccountsEffect::Back;
                }
            }
            KeyCode::Enter => {
                if let Some(account) = current {
                    if self.detail.is_some() {
                        return self.activate(account);
                    }
                    self.notice = None;
                    self.open_detail(account.id.clone());
                }
            }
            KeyCode::Char('e') if self.detail.is_some() => {
                if let Some(account) = current {
                    self.start_edit(account);
                }
            }
            _ if self.detail.is_some() => self.handle_detail_key(code),
            KeyCode::Char(' ') => {
                if let Some(account) = current {
                    return Self::toggle(account);
                }
            }
            KeyCode::Home => self.select_row(0, data),
            KeyCode::End => {
                let last = self.visible(data).len().saturating_sub(1);
                self.select_row(last, data);
            }
            KeyCode::Char('s') => {
                self.sort = self.sort.next();
            }
            KeyCode::Char('f') => {
                self.filter = self.filter.next();
                self.selected = None;
            }
            KeyCode::Char('p') => self.next_provider(data.accounts),
            KeyCode::Char('a') => return self.start_add(),
            KeyCode::Char('i') => return self.start_import(),
            _ => {}
        }
        AccountsEffect::None
    }

    /// The keys that only page and switch what the detail lists.
    fn handle_detail_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::PageDown => {
                self.quota_page = (self.quota_page + 1).min(self.last_quota_page.get());
            }
            KeyCode::PageUp => self.quota_page = self.quota_page.saturating_sub(1),
            KeyCode::Char('m') => {
                self.show_models = !self.show_models;
                self.quota_page = 0;
            }
            KeyCode::Char('g') => {
                self.scope_index = self.scope_index.wrapping_add(1);
                self.quota_page = 0;
            }
            _ => {}
        }
    }
}
