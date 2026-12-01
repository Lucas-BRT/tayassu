//! Editing the label and priority of the account in detail.

use crate::tui::accounts::AccountsEffect;
use crate::tui::accounts::AccountsState;
use crossterm::event::KeyCode;
use toly_core::{AccountConfig, AccountId, AccountLabel, Priority};

/// Digits of the highest priority.
const PRIORITY_DIGITS: usize = 3;

/// The field the keys type into.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Field {
    #[default]
    Label,
    Priority,
}

/// The new values of an account. `None` leaves a value as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct AccountChange {
    pub(in crate::tui) account: AccountId,
    pub(in crate::tui) label: Option<AccountLabel>,
    pub(in crate::tui) priority: Option<Priority>,
}

/// What a key did to the form.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Edited {
    Open,
    /// The form stays open; the text says why it cannot be saved.
    Refused(&'static str),
    Cancelled,
    Saved(AccountChange),
}

/// The two fields as they are being typed.
#[derive(Debug, Clone)]
pub(super) struct EditForm {
    account: AccountId,
    pub(super) label: String,
    pub(super) priority: String,
    pub(super) field: Field,
    /// The values the form opened with, so that only changes are saved.
    opened: (String, Priority),
}

impl EditForm {
    pub(super) fn new(account: &AccountConfig) -> Self {
        Self {
            account: account.id.clone(),
            label: account.label.to_string(),
            priority: account.priority.to_string(),
            field: Field::default(),
            opened: (account.label.to_string(), account.priority),
        }
    }

    pub(super) fn handle_key(&mut self, code: KeyCode) -> Edited {
        match code {
            KeyCode::Esc => return Edited::Cancelled,
            KeyCode::Enter => return self.save(),
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                self.field = match self.field {
                    Field::Label => Field::Priority,
                    Field::Priority => Field::Label,
                };
            }
            KeyCode::Backspace => {
                self.typed().pop();
            }
            KeyCode::Char(typed) => match self.field {
                Field::Label => self.label.push(typed),
                Field::Priority => {
                    if typed.is_ascii_digit() && self.priority.len() < PRIORITY_DIGITS {
                        self.priority.push(typed);
                    }
                }
            },
            _ => {}
        }
        Edited::Open
    }

    fn typed(&mut self) -> &mut String {
        match self.field {
            Field::Label => &mut self.label,
            Field::Priority => &mut self.priority,
        }
    }

    fn save(&self) -> Edited {
        let Ok(priority) = self.priority.parse::<Priority>() else {
            return Edited::Refused("The priority is a number from 0 to 255.");
        };
        let (label, opened_priority) = &self.opened;
        let Ok(typed) = self.label.parse::<AccountLabel>() else {
            return Edited::Refused("A label cannot have control characters.");
        };
        let change = AccountChange {
            account: self.account.clone(),
            label: (self.label != *label).then_some(typed),
            priority: (priority != *opened_priority).then_some(priority),
        };
        if change.label.is_none() && change.priority.is_none() {
            return Edited::Cancelled;
        }
        Edited::Saved(change)
    }
}

impl AccountsState {
    pub(in crate::tui::accounts) fn start_edit(&mut self, account: &AccountConfig) {
        self.notice = None;
        self.edit = Some(EditForm::new(account));
    }

    /// A key typed into the open form, which every key is while it is open.
    pub(in crate::tui::accounts) fn handle_edit_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(form) = &mut self.edit else {
            return AccountsEffect::None;
        };
        let effect = match form.handle_key(code) {
            Edited::Open => return AccountsEffect::None,
            Edited::Refused(why) => {
                self.notice = Some(why.to_owned());
                return AccountsEffect::None;
            }
            Edited::Cancelled => AccountsEffect::None,
            Edited::Saved(change) => AccountsEffect::Edit(change),
        };
        self.edit = None;
        self.notice = None;
        effect
    }
}
