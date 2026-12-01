//! The one screen that adds an account: every field has a default, so that choosing a
//! provider and pressing `enter` is enough.

use crate::ops::account::NewAccount;
use crate::tui::accounts::AccountsEffect;
use crate::tui::accounts::AccountsState;
use crossterm::event::KeyCode;
use toly_core::{
    AccountId, AccountLabel, CoreError, DEFAULT_ACCOUNT_PRIORITY, Priority, ProviderKind,
    RelativeLink,
};
use toly_providers::AdapterRegistry;

/// Providers in the order the form offers them, the first one at the start.
const PROVIDERS: [ProviderKind; 6] = [
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Copilot,
    ProviderKind::Agy,
    ProviderKind::Opencode,
    ProviderKind::Custom,
];
/// Separates the paths typed into one field.
const PATH_SEPARATOR: char = ',';
/// Digits of the highest priority.
const PRIORITY_DIGITS: usize = 3;

/// A line of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Row {
    Provider,
    Name,
    /// Where a custom CLI keeps its login.
    LoginPaths,
    Binary,
    /// What happens to a login saved under the name.
    SavedLogin,
    LogIn,
    Tools,
    Advanced,
    Label,
    Priority,
    /// More of the home to link into the profile.
    Share,
}

impl Row {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Name => "name",
            Self::LoginPaths => "logins",
            Self::Binary => "binary",
            Self::SavedLogin => "old login",
            Self::LogIn => "log in",
            Self::Tools => "tools",
            Self::Advanced => "advanced",
            Self::Label => "label",
            Self::Priority => "priority",
            Self::Share => "share",
        }
    }
}

/// What the host says about the account the form would add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AddPreview {
    /// The name used when none is typed.
    pub(crate) default_id: AccountId,
    /// A profile left from before under this name holds a login, which adding would
    /// delete.
    pub(crate) saved_login: bool,
}

/// An account to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct Addition {
    pub(in crate::tui) account: NewAccount,
    /// Sign it in once it is added.
    pub(in crate::tui) log_in: bool,
}

/// What a key did to the form.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Filled {
    Open,
    /// The provider or the name changed, so the preview has to be read again.
    Renamed,
    /// The form stays open; the text says why nothing was added.
    Refused(String),
    Cancelled,
    /// The form stays open until the account is added.
    Submitted(Addition),
}

/// What happens to a login saved under the name being added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum OldLogin {
    #[default]
    Keep,
    Delete,
}

/// The fields as they are being filled in.
#[derive(Debug, Clone)]
pub(super) struct AddForm {
    pub(super) provider: ProviderKind,
    pub(super) name: String,
    pub(super) login_paths: String,
    pub(super) binary: String,
    pub(super) log_in: bool,
    pub(super) old_login: OldLogin,
    pub(super) isolate_tools: bool,
    pub(super) advanced: bool,
    pub(super) label: String,
    pub(super) priority: String,
    pub(super) share: String,
    selected: usize,
    pub(super) preview: Option<AddPreview>,
}

impl Default for AddForm {
    fn default() -> Self {
        Self {
            provider: PROVIDERS[0],
            name: String::new(),
            login_paths: String::new(),
            binary: String::new(),
            log_in: true,
            old_login: OldLogin::default(),
            isolate_tools: false,
            advanced: false,
            label: String::new(),
            priority: DEFAULT_ACCOUNT_PRIORITY.to_string(),
            share: String::new(),
            selected: 0,
            preview: None,
        }
    }
}

/// The paths typed into one field.
fn paths(text: &str) -> Result<Vec<RelativeLink>, CoreError> {
    text.split(PATH_SEPARATOR)
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::parse)
        .collect()
}

impl AddForm {
    /// Only a profile that replaces the home can have more of it linked in.
    fn can_share(&self) -> bool {
        AdapterRegistry
            .adapter_for(self.provider)
            .spec()
            .native_env_var
            .is_none()
    }

    /// The lines the form has for its provider. A custom CLI needs its login paths and
    /// usually its binary, so they are not folded away for it.
    pub(super) fn rows(&self) -> Vec<Row> {
        let custom = self.provider == ProviderKind::Custom;
        let mut rows = vec![Row::Provider, Row::Name];
        if self.saved_login() {
            rows.push(Row::SavedLogin);
        }
        if custom {
            rows.extend([Row::LoginPaths, Row::Binary]);
        }
        rows.extend([Row::LogIn, Row::Tools, Row::Advanced]);
        if self.advanced {
            rows.extend([Row::Label, Row::Priority]);
            if !custom {
                rows.push(Row::Binary);
            }
            if self.can_share() {
                rows.push(Row::Share);
            }
        }
        rows
    }

    /// Whether the name has a saved login that adding would delete.
    pub(super) fn saved_login(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| preview.saved_login)
    }

    /// A choice about the login of one name does not carry over to another.
    fn renamed(&mut self) -> Filled {
        self.old_login = OldLogin::default();
        self.preview = None;
        Filled::Renamed
    }

    pub(super) fn selected_row(&self) -> Row {
        let rows = self.rows();
        rows[self.selected.min(rows.len() - 1)]
    }

    /// The typed name, or why it cannot be one. `None` leaves the default.
    pub(super) fn typed_id(&self) -> Result<Option<AccountId>, String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Ok(None);
        }
        name.parse()
            .map(Some)
            .map_err(|error| format!("The name cannot be used: {error}"))
    }

    fn text_of(&mut self, row: Row) -> Option<&mut String> {
        match row {
            Row::Name => Some(&mut self.name),
            Row::LoginPaths => Some(&mut self.login_paths),
            Row::Binary => Some(&mut self.binary),
            Row::Label => Some(&mut self.label),
            Row::Priority => Some(&mut self.priority),
            Row::Share => Some(&mut self.share),
            Row::Provider | Row::SavedLogin | Row::LogIn | Row::Tools | Row::Advanced => None,
        }
    }

    /// Changes the value of a line that is chosen rather than typed.
    fn change(&mut self, row: Row, forward: bool) -> Filled {
        match row {
            Row::Provider => {
                let step = if forward { 1 } else { PROVIDERS.len() - 1 };
                let at = PROVIDERS.iter().position(|kind| *kind == self.provider);
                self.provider = PROVIDERS[(at.unwrap_or_default() + step) % PROVIDERS.len()];
                return self.renamed();
            }
            Row::SavedLogin => {
                self.old_login = match self.old_login {
                    OldLogin::Keep => OldLogin::Delete,
                    OldLogin::Delete => OldLogin::Keep,
                };
            }
            Row::LogIn => self.log_in = !self.log_in,
            Row::Tools => self.isolate_tools = !self.isolate_tools,
            Row::Advanced => self.advanced = !self.advanced,
            _ => {}
        }
        Filled::Open
    }

    /// Types into the selected line, or erases from it with `None`.
    fn edit(&mut self, typed: Option<char>) -> Filled {
        let row = self.selected_row();
        let Some(text) = self.text_of(row) else {
            return Filled::Open;
        };
        match typed {
            Some(letter)
                if row != Row::Priority
                    || (letter.is_ascii_digit() && text.len() < PRIORITY_DIGITS) =>
            {
                text.push(letter);
            }
            Some(_) => return Filled::Open,
            None => {
                text.pop();
            }
        }
        if row == Row::Name {
            return self.renamed();
        }
        Filled::Open
    }

    pub(super) fn handle_key(&mut self, code: KeyCode) -> Filled {
        let count = self.rows().len();
        let row = self.selected_row();
        let chosen = !matches!(
            row,
            Row::Name | Row::LoginPaths | Row::Binary | Row::Label | Row::Priority | Row::Share
        );
        match code {
            KeyCode::Esc => Filled::Cancelled,
            KeyCode::Enter => self.submit(),
            KeyCode::Down | KeyCode::Tab => {
                self.selected = (self.selected + 1) % count;
                Filled::Open
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.selected = (self.selected + count - 1) % count;
                Filled::Open
            }
            KeyCode::Right | KeyCode::Char(' ') if chosen => self.change(row, true),
            KeyCode::Left if chosen => self.change(row, false),
            KeyCode::Char(letter) => self.edit(Some(letter)),
            KeyCode::Backspace => self.edit(None),
            _ => Filled::Open,
        }
    }

    fn submit(&self) -> Filled {
        let id = match self.typed_id() {
            Ok(id) => id,
            Err(why) => return Filled::Refused(why),
        };
        let Ok(priority) = self.priority.parse::<Priority>() else {
            return Filled::Refused("The priority is a number from 0 to 255.".to_owned());
        };
        if self.saved_login() && self.old_login == OldLogin::Keep {
            return Filled::Refused(
                "A login is saved under this name. Change the name or the old login line."
                    .to_owned(),
            );
        }
        let Ok(label) = self.label.parse::<AccountLabel>() else {
            return Filled::Refused("A label cannot have control characters.".to_owned());
        };
        let custom = self.provider == ProviderKind::Custom;
        let binary = self.binary.trim();
        // What was typed for another provider is left behind.
        let share = if self.can_share() {
            paths(&self.share)
        } else {
            Ok(Vec::new())
        };
        let login_paths = if custom {
            paths(&self.login_paths)
        } else {
            Ok(Vec::new())
        };
        let (share, login_paths) = match share.and_then(|share| Ok((share, login_paths?))) {
            Ok(typed) => typed,
            Err(why) => return Filled::Refused(why.to_string()),
        };
        Filled::Submitted(Addition {
            account: NewAccount {
                provider: self.provider,
                id,
                label,
                priority,
                binary: (!binary.is_empty()).then(|| binary.to_owned()),
                share,
                isolate_tools: self.isolate_tools,
                login_paths,
                replace_login: self.old_login == OldLogin::Delete,
            },
            log_in: self.log_in,
        })
    }
}

impl AccountsState {
    /// Opens the form that adds an account.
    pub(in crate::tui) fn start_add(&mut self) -> AccountsEffect {
        self.detail = None;
        self.notice = None;
        let form = AddForm::default();
        let provider = form.provider;
        self.add = Some(form);
        AccountsEffect::PreviewAdd(provider, None)
    }

    /// A key given to the open add form, which every key is while it is open.
    pub(in crate::tui::accounts) fn handle_add_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(form) = &mut self.add else {
            return AccountsEffect::None;
        };
        let filled = form.handle_key(code);
        if filled != Filled::Open {
            self.notice = None;
        }
        match filled {
            Filled::Open => AccountsEffect::None,
            // A name that cannot be used previews as no name.
            Filled::Renamed => {
                AccountsEffect::PreviewAdd(form.provider, form.typed_id().unwrap_or_default())
            }
            Filled::Refused(why) => {
                self.notice = Some(why);
                AccountsEffect::None
            }
            Filled::Cancelled => {
                self.add = None;
                AccountsEffect::None
            }
            Filled::Submitted(addition) => AccountsEffect::Add(addition),
        }
    }

    /// Adds what the host knows to the open add form.
    pub(in crate::tui) fn set_add_preview(&mut self, preview: AddPreview) {
        if let Some(form) = &mut self.add {
            form.preview = Some(preview);
        }
    }

    /// Closes the add form and shows the account it added.
    pub(in crate::tui) fn added(&mut self, account: AccountId) {
        self.add = None;
        self.open_detail(account);
    }
}
