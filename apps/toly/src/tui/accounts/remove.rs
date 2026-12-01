//! Removing the account in detail: keep its profile folder, or delete it after its
//! name is typed.

use crate::tui::accounts::AccountsEffect;
use crate::tui::accounts::AccountsState;
use crossterm::event::KeyCode;
use toly_core::AccountId;

/// What the folder of a profile holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct FolderSize {
    pub(crate) bytes: u64,
    /// Not everything was counted.
    pub(crate) partial: bool,
}

/// A line of the removal menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Choice {
    Cancel,
    Keep,
    Delete,
}

impl Choice {
    /// Cancel comes first, so that it is what `enter` does at once.
    pub(super) const ALL: [Self; 3] = [Self::Cancel, Self::Keep, Self::Delete];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Cancel => "Cancel",
            Self::Keep => "Remove, keep the profile folder",
            Self::Delete => "Remove and delete the profile folder",
        }
    }
}

/// An account to remove.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) struct Removal {
    pub(in crate::tui) account: AccountId,
    /// Also delete the profile folder.
    pub(in crate::tui) purge: bool,
}

/// What a key did to the question.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Answered {
    Open,
    /// The question stays open; the text says why nothing was removed.
    Refused(&'static str),
    Cancelled,
    Remove(Removal),
}

/// The open question.
#[derive(Debug, Clone)]
pub(super) struct RemoveForm {
    pub(super) account: AccountId,
    pub(super) choice: usize,
    /// The name being typed to confirm deleting the folder.
    pub(super) typed: Option<String>,
    /// Absent until it is measured.
    pub(super) size: Option<FolderSize>,
}

impl RemoveForm {
    pub(super) fn new(account: AccountId) -> Self {
        Self {
            account,
            choice: 0,
            typed: None,
            size: None,
        }
    }

    pub(super) fn handle_key(&mut self, code: KeyCode) -> Answered {
        if let Some(typed) = &mut self.typed {
            match code {
                KeyCode::Esc => self.typed = None,
                KeyCode::Backspace => {
                    typed.pop();
                }
                KeyCode::Char(letter) => typed.push(letter),
                KeyCode::Enter if *typed == self.account.as_str() => {
                    return self.remove(true);
                }
                KeyCode::Enter => {
                    return Answered::Refused("That is not the account name. Nothing was removed.");
                }
                _ => {}
            }
            return Answered::Open;
        }
        let count = Choice::ALL.len();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return Answered::Cancelled,
            KeyCode::Down | KeyCode::Char('j') => self.choice = (self.choice + 1) % count,
            KeyCode::Up | KeyCode::Char('k') => self.choice = (self.choice + count - 1) % count,
            KeyCode::Enter => match Choice::ALL.get(self.choice) {
                Some(Choice::Keep) => return self.remove(false),
                Some(Choice::Delete) => self.typed = Some(String::new()),
                Some(Choice::Cancel) | None => return Answered::Cancelled,
            },
            _ => {}
        }
        Answered::Open
    }

    fn remove(&self, purge: bool) -> Answered {
        Answered::Remove(Removal {
            account: self.account.clone(),
            purge,
        })
    }
}

impl AccountsState {
    /// A key given to the open removal question, which every key is while it is open.
    pub(in crate::tui::accounts) fn handle_removal_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(form) = &mut self.removal else {
            return AccountsEffect::None;
        };
        let effect = match form.handle_key(code) {
            Answered::Open => {
                self.notice = None;
                return AccountsEffect::None;
            }
            Answered::Refused(why) => {
                self.notice = Some(why.to_owned());
                return AccountsEffect::None;
            }
            Answered::Cancelled => AccountsEffect::None,
            Answered::Remove(removal) => AccountsEffect::Remove(removal),
        };
        self.removal = None;
        self.notice = None;
        effect
    }

    /// Adds the size of the profile folder to the open removal question.
    pub(in crate::tui) fn set_profile_size(&mut self, account: &AccountId, size: FolderSize) {
        if let Some(form) = &mut self.removal
            && form.account == *account
        {
            form.size = Some(size);
        }
    }

    /// Leaves the detail of an account that is gone.
    pub(in crate::tui) fn removed(&mut self) {
        self.detail = None;
        self.selected = None;
    }
}
