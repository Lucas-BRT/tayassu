//! The first run: whether the armadillo draws well, the logins already on the computer,
//! and what there is to run with. Each step can be skipped, and so can the whole of it.

#[cfg(test)]
mod tests;
mod view;

use crate::commands::import::{ImportCandidate, Imported};
use crate::tui::accounts::import::{ImportList, Picked};
use crossterm::event::{KeyCode, KeyModifiers};
use toly_core::ProviderKind;

pub(super) use view::WelcomeFrame;

/// Where the setup is.
#[derive(Debug, Clone, Default)]
enum Step {
    /// Whether the cursor is on using text only.
    Armadillo {
        text_only: bool,
    },
    Import(ImportList),
    /// What was imported, if anything.
    Summary(Vec<Imported>),
    #[default]
    Done,
}

/// What a key on the setup asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum WelcomeEffect {
    None,
    Quit,
    /// Keep the armadillo, or use text only; then look for logins to import.
    Choose {
        text_only: bool,
    },
    /// Look for logins to import.
    ReadImport,
    Import(Vec<ProviderKind>),
    /// Leave the setup for the home, and do not open it again.
    Finish,
}

/// What the user has chosen during the setup.
#[derive(Debug, Clone, Default)]
pub(super) struct WelcomeState {
    step: Step,
    notice: Option<String>,
}

impl WelcomeState {
    /// The setup at its first step.
    pub(super) fn start() -> Self {
        Self {
            step: Step::Armadillo { text_only: false },
            notice: None,
        }
    }

    /// Goes on to the logins to import, which are still being looked for.
    pub(super) fn go_to_import(&mut self) {
        self.notice = None;
        self.step = Step::Import(ImportList::default());
    }

    /// Shows what was found to import.
    pub(super) fn found(&mut self, candidates: Vec<ImportCandidate>) {
        if let Step::Import(list) = &mut self.step {
            list.found(candidates);
        }
    }

    /// Goes on to the summary.
    pub(super) fn imported(&mut self, imported: Vec<Imported>) {
        self.notice = None;
        self.step = Step::Summary(imported);
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Handles one key.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> WelcomeEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            // Quitting is not an answer: the setup comes back next time.
            return if code == KeyCode::Char('c') {
                WelcomeEffect::Quit
            } else {
                WelcomeEffect::None
            };
        }
        if matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
            return WelcomeEffect::Finish;
        }
        match &mut self.step {
            Step::Armadillo { text_only } => match code {
                KeyCode::Up | KeyCode::Down | KeyCode::Char('j' | 'k') => {
                    *text_only = !*text_only;
                    WelcomeEffect::None
                }
                KeyCode::Enter => WelcomeEffect::Choose {
                    text_only: *text_only,
                },
                // Skipping keeps the armadillo, which is the default.
                KeyCode::Char('s') => {
                    self.go_to_import();
                    WelcomeEffect::ReadImport
                }
                _ => WelcomeEffect::None,
            },
            Step::Import(list) => {
                // With nothing to mark, `enter` only goes on.
                let nothing = list.has_nothing_to_import();
                if code == KeyCode::Char('s') || (nothing && code == KeyCode::Enter) {
                    self.imported(Vec::new());
                    return WelcomeEffect::None;
                }
                self.notice = None;
                match list.handle_key(code) {
                    Picked::Import(providers) => WelcomeEffect::Import(providers),
                    Picked::Refused(_) => {
                        self.set_notice("Mark one with space, or press s to skip this step.");
                        WelcomeEffect::None
                    }
                    Picked::Open | Picked::Cancelled => WelcomeEffect::None,
                }
            }
            Step::Summary(_) if code == KeyCode::Enter => WelcomeEffect::Finish,
            Step::Summary(_) | Step::Done => WelcomeEffect::None,
        }
    }
}
