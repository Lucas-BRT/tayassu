//! Editing one chain: its targets in order, and the name of a new one.

use super::stepped;
use crossterm::event::KeyCode;

/// Longest name of a new chain.
const MAX_NAME: usize = 32;
/// What a name may have besides letters and digits.
const NAME_PUNCTUATION: &str = "-_";

/// Whether a new chain can be called `name`.
pub(crate) fn is_chain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|letter| letter.is_ascii_alphanumeric() || NAME_PUNCTUATION.contains(letter))
}

/// What a key did to the editor.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Edited {
    Open,
    /// The editor stays open; the text says why.
    Refused(&'static str),
    Discarded,
    /// The editor stays open until the chain is saved.
    Save {
        name: String,
        targets: Vec<String>,
        new: bool,
    },
}

/// The open chain.
#[derive(Debug, Clone)]
pub(super) struct ChainEditor {
    pub(super) name: String,
    pub(super) new: bool,
    /// The name of a new chain is still being typed.
    pub(super) naming: bool,
    pub(super) targets: Vec<String>,
    pub(super) cursor: usize,
    /// The cursor of the open list of targets to add.
    pub(super) adding: Option<usize>,
    /// Every target that could be added.
    known: Vec<String>,
    /// Names a new chain cannot take.
    taken: Vec<String>,
}

impl ChainEditor {
    /// The editor of a chain that exists.
    pub(super) fn of(name: String, targets: Vec<String>, known: Vec<String>) -> Self {
        Self {
            name,
            new: false,
            naming: false,
            targets,
            cursor: 0,
            adding: None,
            known,
            taken: Vec::new(),
        }
    }

    /// The editor of a new chain, whose name comes first.
    pub(super) fn create(known: Vec<String>, taken: Vec<String>) -> Self {
        Self {
            new: true,
            naming: true,
            taken,
            ..Self::of(String::new(), Vec::new(), known)
        }
    }

    /// The known targets the chain does not have yet.
    pub(super) fn addable(&self) -> Vec<&str> {
        self.known
            .iter()
            .filter(|target| !self.targets.contains(target))
            .map(String::as_str)
            .collect()
    }

    pub(super) fn handle_key(&mut self, code: KeyCode) -> Edited {
        if self.naming {
            return self.handle_name_key(code);
        }
        if let Some(cursor) = self.adding {
            self.handle_adding_key(code, cursor);
            return Edited::Open;
        }
        let count = self.targets.len();
        match code {
            KeyCode::Esc | KeyCode::Char('q') => return Edited::Discarded,
            KeyCode::Down | KeyCode::Char('j') => self.cursor = stepped(self.cursor, count, true),
            KeyCode::Up | KeyCode::Char('k') => self.cursor = stepped(self.cursor, count, false),
            KeyCode::Char('J') if self.cursor + 1 < count => {
                self.targets.swap(self.cursor, self.cursor + 1);
                self.cursor += 1;
            }
            KeyCode::Char('K') if self.cursor > 0 => {
                self.targets.swap(self.cursor, self.cursor - 1);
                self.cursor -= 1;
            }
            KeyCode::Char('d') if self.cursor < count => {
                self.targets.remove(self.cursor);
                self.cursor = self.cursor.min(self.targets.len().saturating_sub(1));
            }
            KeyCode::Char('a') => {
                if self.addable().is_empty() {
                    return Edited::Refused("Every target toly knows is already in the chain.");
                }
                self.adding = Some(0);
            }
            KeyCode::Enter => return self.save(),
            _ => {}
        }
        Edited::Open
    }

    fn handle_name_key(&mut self, code: KeyCode) -> Edited {
        match code {
            KeyCode::Esc => return Edited::Discarded,
            KeyCode::Backspace => {
                self.name.pop();
            }
            KeyCode::Char(letter) => self.name.push(letter),
            KeyCode::Enter => {
                if !is_chain_name(&self.name) {
                    return Edited::Refused(
                        "A name has up to 32 letters, digits, hyphens or underscores.",
                    );
                }
                if self.taken.contains(&self.name) {
                    return Edited::Refused("A chain already has that name.");
                }
                self.naming = false;
            }
            _ => {}
        }
        Edited::Open
    }

    fn handle_adding_key(&mut self, code: KeyCode, cursor: usize) {
        let count = self.addable().len();
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.adding = Some(stepped(cursor, count, true)),
            KeyCode::Up | KeyCode::Char('k') => self.adding = Some(stepped(cursor, count, false)),
            KeyCode::Esc | KeyCode::Char('q') => self.adding = None,
            KeyCode::Enter => {
                if let Some(target) = self.addable().get(cursor).map(|t| (*t).to_owned()) {
                    // After the selected one, which the new one then is.
                    let at = (self.cursor + 1).min(self.targets.len());
                    self.targets.insert(at, target);
                    self.cursor = at;
                }
                self.adding = None;
            }
            _ => {}
        }
    }

    fn save(&self) -> Edited {
        if self.targets.is_empty() {
            return Edited::Refused("A chain needs a target. Add one, or press esc to discard.");
        }
        Edited::Save {
            name: self.name.clone(),
            targets: self.targets.clone(),
            new: self.new,
        }
    }
}
