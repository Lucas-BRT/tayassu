//! The home screen: the armadillos, the prompt and what to do next.

mod herd;
mod model;
#[cfg(test)]
mod tests;
mod view;

use crate::run::agents::AgentTarget;
use crossterm::event::{KeyCode, KeyModifiers};
use herd::Scroll;
use model::{Action, Entry, Member, PALETTE_PREFIX};
use std::time::Duration;
use toly_core::AccountId;

pub(super) use model::{HomeData, HomeModel};
pub(super) use view::HomeFrame;

/// What a key on the home asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HomeEffect {
    None,
    Quit,
    Probe,
    Accounts(Option<AccountId>),
    /// Open the form that adds an account.
    Add,
    /// Open the checklist of logins to import.
    Import,
    /// Open the routing settings.
    Routing,
    /// Open the global preferences.
    Settings,
    /// Open the checks of binaries, profiles and permissions.
    Doctor,
    /// Open the update and uninstall screen.
    Maintenance,
    /// Open the run options.
    Options(OptionsStart),
    /// Run an agent, which takes the terminal.
    Run(AgentTarget),
    /// Run one account's agent on that account.
    RunOn(AccountId),
    /// Open the sessions browser, optionally filtered to one account.
    Sessions(Option<AccountId>),
    /// Open the telemetry observer, optionally focused on one account.
    Telemetry(Option<AccountId>),
    /// Continue the most recent session of one account in the current folder.
    ResumeLast(AccountId),
    /// Log an account in, which takes the terminal.
    Login(AccountId),
}

/// What the run options start on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OptionsStart {
    /// The recommended agent.
    Recommended,
    Agent(AgentTarget),
    Account(AccountId),
}

/// What the user has typed and selected on the home.
#[derive(Debug, Clone, Default)]
pub(super) struct HomeState {
    query: String,
    /// The prompt has the focus, so every letter is typed into it.
    typing: bool,
    selected: usize,
    /// The account moved to; `None` follows the recommendation.
    account: Option<AccountId>,
    /// Answer to the last choice, shown above the project line.
    notice: Option<String>,
    scroll: Scroll,
    help: bool,
}

impl HomeState {
    fn lines<'a>(&self, model: &'a HomeModel) -> Vec<&'a Entry> {
        if self.typing {
            return model.search(&self.query);
        }
        model
            .herd
            .get(self.member(model))
            .map_or(&model.suggestions, |member| &member.actions)
            .iter()
            .collect()
    }

    /// Where the selected armadillo is in the herd.
    pub(super) fn member(&self, model: &HomeModel) -> usize {
        self.account
            .as_ref()
            .and_then(|id| model.herd.iter().position(|member| &member.id == id))
            .unwrap_or(model.recommended)
    }

    /// The selected account, when it is not the recommended one.
    fn other_account<'a>(&self, model: &'a HomeModel) -> Option<&'a Member> {
        let selected = self.member(model);
        model
            .herd
            .get(selected)
            .filter(|_| selected != model.recommended)
    }

    /// Selects the armadillo beside the selected one, turning to its page.
    fn move_account(&mut self, forward: bool, model: &HomeModel, now: Duration, animate: bool) {
        let current = self.member(model);
        let next = if forward {
            (current + 1).min(model.herd.len().saturating_sub(1))
        } else {
            current.saturating_sub(1)
        };
        if next == current {
            return;
        }
        // On the recommendation the selection follows it again.
        self.account = model
            .herd
            .get(next)
            .filter(|_| next != model.recommended)
            .map(|member| member.id.clone());
        self.selected = 0;
        self.notice = None;
        self.show_member(next, now, animate);
    }

    /// Turns to the page of `member`; the main armadillo is on every page.
    fn show_member(&mut self, member: usize, now: Duration, animate: bool) {
        if let Some(page) = herd::page_of(member) {
            self.scroll.turn_to(page, now, animate);
        }
    }

    /// Keeps the selection and the page valid after the accounts changed.
    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    pub(super) fn clamp(&mut self, model: &HomeModel, now: Duration) {
        self.selected = self.selected.min(self.lines(model).len().saturating_sub(1));
        let last = herd::pages(model.herd.len()) - 1;
        if self.scroll.page() > last {
            self.scroll.turn_to(last, now, false);
        }
        // The selection may have moved by itself, with the recommendation.
        self.show_member(self.member(model), now, false);
    }

    fn move_selection(&mut self, forward: bool, model: &HomeModel) {
        let count = self.lines(model).len();
        if count > 0 {
            let step = if forward { 1 } else { count - 1 };
            self.selected = (self.selected + step) % count;
        }
    }

    fn type_text(&mut self, query: String) {
        self.query = query;
        self.typing = true;
        self.selected = 0;
        self.notice = None;
    }

    fn close_prompt(&mut self) {
        self.query.clear();
        self.typing = false;
        self.selected = 0;
        self.notice = None;
    }

    fn activate(&mut self, action: Action) -> HomeEffect {
        let effect = match action {
            Action::Search(query) => {
                self.type_text(query);
                return HomeEffect::None;
            }
            Action::Equivalent(command) => {
                self.close_prompt();
                self.notice = Some(format!("Not in the interface yet. Run: {command}"));
                return HomeEffect::None;
            }
            Action::Explain(reason) => {
                self.notice = Some(reason);
                return HomeEffect::None;
            }
            Action::Help => {
                self.help = true;
                HomeEffect::None
            }
            Action::Quit => HomeEffect::Quit,
            Action::Probe => HomeEffect::Probe,
            Action::Accounts(id) => HomeEffect::Accounts(id),
            Action::Add => HomeEffect::Add,
            Action::Import => HomeEffect::Import,
            Action::Routing => HomeEffect::Routing,
            Action::Settings => HomeEffect::Settings,
            Action::Doctor => HomeEffect::Doctor,
            Action::Maintenance => HomeEffect::Maintenance,
            Action::Run(target) => HomeEffect::Run(target),
            Action::RunOn(id) => HomeEffect::RunOn(id),
            Action::Sessions(id) => HomeEffect::Sessions(id),
            Action::Telemetry(id) => HomeEffect::Telemetry(id),
            Action::ResumeLast(id) => HomeEffect::ResumeLast(id),
            Action::Options(id) => HomeEffect::Options(OptionsStart::Account(id)),
            Action::Login(id) => HomeEffect::Login(id),
        };
        self.close_prompt();
        effect
    }

    /// Handles one key at `now`. With the focus on the list, `j k` choose, `h l` select an account;
    /// the armadillos and any other letter starts a search; `tab` focuses the prompt.
    pub(super) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        model: &HomeModel,
        now: Duration,
        animate: bool,
    ) -> HomeEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                HomeEffect::Quit
            } else {
                HomeEffect::None
            };
        }
        if self.help {
            if matches!(code, KeyCode::Char('?' | 'q') | KeyCode::Esc) {
                self.help = false;
            }
            return HomeEffect::None;
        }
        // With the focus on the list, the vim keys stand for the arrows.
        let code = match code {
            KeyCode::Char('j') if !self.typing => KeyCode::Down,
            KeyCode::Char('k') if !self.typing => KeyCode::Up,
            KeyCode::Char('h') if !self.typing => KeyCode::Left,
            KeyCode::Char('l') if !self.typing => KeyCode::Right,
            other => other,
        };
        match code {
            KeyCode::Down => self.move_selection(true, model),
            KeyCode::Up => self.move_selection(false, model),
            KeyCode::Enter => {
                let action = self
                    .lines(model)
                    .get(self.selected)
                    .map(|e| e.action.clone());
                if let Some(action) = action {
                    return self.activate(action);
                }
            }
            KeyCode::Esc => {
                if !self.typing {
                    self.account = None;
                }
                self.close_prompt();
                self.show_member(self.member(model), now, animate);
            }
            KeyCode::Right if !self.typing => self.move_account(true, model, now, animate),
            KeyCode::Left if !self.typing => self.move_account(false, model, now, animate),
            KeyCode::Tab if !self.typing => self.type_text(String::new()),
            // In the palette, tab completes the selected command.
            KeyCode::Tab if self.query.starts_with(PALETTE_PREFIX) => {
                let label = self
                    .lines(model)
                    .get(self.selected)
                    .map(|e| e.label.clone());
                if let Some(label) = label {
                    self.type_text(label);
                }
            }
            KeyCode::Backspace if self.typing => {
                if self.query.pop().is_none() {
                    self.close_prompt();
                } else {
                    self.selected = 0;
                }
            }
            KeyCode::Char(letter) if self.typing => {
                let query = format!("{}{letter}", self.query);
                self.type_text(query);
            }
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('o') => {
                if let Some(member) = self.other_account(model) {
                    return HomeEffect::Options(OptionsStart::Account(member.id.clone()));
                }
                let selected = self.lines(model).get(self.selected).map(|e| &e.action);
                return HomeEffect::Options(match selected {
                    Some(Action::Run(target)) => OptionsStart::Agent(target.clone()),
                    _ => OptionsStart::Recommended,
                });
            }
            KeyCode::Char(letter) if !letter.is_whitespace() => {
                self.type_text(letter.to_string());
            }
            _ => {}
        }
        HomeEffect::None
    }
}
