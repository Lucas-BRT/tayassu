//! The update and uninstall screen. It looks for a newer release and installs it after
//! asking; of uninstalling it only shows what the command would remove.

#[cfg(test)]
mod tests;
mod view;

use crossterm::event::{KeyCode, KeyModifiers};

pub(super) use view::MaintenanceFrame;

/// The newest release next to the running version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReleaseCheck {
    /// Tag of the newest release.
    pub(crate) latest: String,
    pub(crate) is_newer: bool,
}

/// What `toly uninstall` would remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct UninstallPlan {
    pub(crate) removes: Vec<String>,
    /// What `--purge` would delete besides.
    pub(crate) purge_also: Vec<String>,
}

/// What an update did to the running program.
#[derive(Debug)]
pub(crate) struct UpdateOutcome {
    /// The executable was replaced, even if something after that failed.
    pub(crate) replaced: bool,
    pub(crate) result: anyhow::Result<()>,
}

/// Where the search for a newer release stands.
#[derive(Debug, Clone, Default)]
enum Search {
    #[default]
    NotYet,
    Running,
    Found(ReleaseCheck),
    Failed(String),
}

/// A line of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Check,
    Update,
    Uninstall,
}

/// What a key on this screen asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MaintenanceEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    Check,
    /// Install the release with this tag, which the user confirmed.
    Update(String),
    ReadPlan,
}

/// What the user has chosen on the screen.
#[derive(Debug, Clone, Default)]
pub(super) struct MaintenanceState {
    search: Search,
    line: usize,
    /// The open question about updating, and whether the cursor is on doing it.
    confirmation: Option<(String, bool)>,
    /// What uninstalling would remove, while it is shown.
    plan: Option<UninstallPlan>,
    scroll: usize,
    help: bool,
    notice: Option<String>,
}

impl MaintenanceState {
    /// Starts the screen over, keeping what a search found.
    pub(super) fn open(&mut self) {
        let search = std::mem::take(&mut self.search);
        *self = Self {
            search,
            ..Self::default()
        };
    }

    /// Takes in the end of a search.
    pub(super) fn searched(&mut self, found: Result<ReleaseCheck, String>) {
        self.search = match found {
            Ok(check) => Search::Found(check),
            Err(why) => Search::Failed(why),
        };
        self.line = self.line.min(self.items().len() - 1);
    }

    pub(super) fn show_plan(&mut self, plan: UninstallPlan) {
        self.scroll = 0;
        self.plan = Some(plan);
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Updating is only offered once a newer release is known.
    fn items(&self) -> Vec<Item> {
        let newer = matches!(&self.search, Search::Found(check) if check.is_newer);
        [Item::Check]
            .into_iter()
            .chain(newer.then_some(Item::Update))
            .chain([Item::Uninstall])
            .collect()
    }

    fn activate(&mut self) -> MaintenanceEffect {
        self.notice = None;
        match self.items().get(self.line) {
            Some(Item::Check) if matches!(self.search, Search::Running) => MaintenanceEffect::None,
            Some(Item::Check) => {
                self.search = Search::Running;
                MaintenanceEffect::Check
            }
            Some(Item::Update) => {
                if let Search::Found(check) = &self.search {
                    self.confirmation = Some((check.latest.clone(), false));
                }
                MaintenanceEffect::None
            }
            Some(Item::Uninstall) => MaintenanceEffect::ReadPlan,
            None => MaintenanceEffect::None,
        }
    }

    fn handle_confirmation_key(&mut self, code: KeyCode) -> MaintenanceEffect {
        let Some((tag, update)) = &mut self.confirmation else {
            return MaintenanceEffect::None;
        };
        match code {
            KeyCode::Down | KeyCode::Up | KeyCode::Char('j' | 'k') => *update = !*update,
            KeyCode::Enter => {
                let effect = if *update {
                    MaintenanceEffect::Update(tag.clone())
                } else {
                    MaintenanceEffect::None
                };
                self.confirmation = None;
                return effect;
            }
            KeyCode::Esc | KeyCode::Char('q') => self.confirmation = None,
            _ => {}
        }
        MaintenanceEffect::None
    }

    /// Handles one key.
    pub(super) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> MaintenanceEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                MaintenanceEffect::Quit
            } else {
                MaintenanceEffect::None
            };
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return MaintenanceEffect::None;
        }
        if self.confirmation.is_some() {
            return self.handle_confirmation_key(code);
        }
        if self.plan.is_some() {
            match code {
                KeyCode::Down | KeyCode::Char('j') => self.scroll += 1,
                KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
                _ if closes => self.plan = None,
                _ => {}
            }
            return MaintenanceEffect::None;
        }
        if closes {
            return MaintenanceEffect::Back;
        }
        let count = self.items().len();
        match code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Down | KeyCode::Char('j') => self.line = (self.line + 1) % count,
            KeyCode::Up | KeyCode::Char('k') => self.line = (self.line + count - 1) % count,
            KeyCode::Enter => return self.activate(),
            _ => {}
        }
        MaintenanceEffect::None
    }
}
