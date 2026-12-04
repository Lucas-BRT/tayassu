//! The home screen: the armadillos, the prompt and what to do next.

mod herd;
mod model;
#[cfg(test)]
mod tests;
mod view;

use crate::run::agents::AgentTarget;
use crate::tui::maintenance::MaintenanceStart;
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
    /// Open the maintenance screen (updates, setup, or read-only uninstall preview).
    Maintenance(MaintenanceStart),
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
    /// Action the user deliberately highlighted, preserved across background refreshes.
    selected_action: Option<Action>,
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
        self.selected_action = None;
        self.notice = None;
        self.show_member(next, now, animate);
    }

    /// Turns to the page of `member`; the main armadillo is on every page.
    fn show_member(&mut self, member: usize, now: Duration, animate: bool) {
        if let Some(page) = herd::page_of(member) {
            self.scroll.turn_to(page, now, animate);
        }
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Keeps the selection, intent and page valid after accounts or quotas refresh.
    pub(super) fn clamp(&mut self, model: &HomeModel, now: Duration) {
        if let Some(id) = &self.account
            && !model.herd.iter().any(|member| &member.id == id)
        {
            self.account = None;
        }
        let lines = self.lines(model);
        if let Some(wanted) = &self.selected_action {
            if let Some(pos) = lines.iter().position(|entry| &entry.action == wanted) {
                self.selected = pos;
            } else {
                self.selected = self.selected.min(lines.len().saturating_sub(1));
                self.selected_action = lines.get(self.selected).map(|entry| entry.action.clone());
            }
        } else {
            self.selected = self.selected.min(lines.len().saturating_sub(1));
        }
        let last = herd::pages(model.herd.len()) - 1;
        if self.scroll.page() > last {
            self.scroll.turn_to(last, now, false);
        }
        // The selection may have moved by itself, with the recommendation.
        self.show_member(self.member(model), now, false);
    }

    fn move_selection(&mut self, forward: bool, model: &HomeModel) {
        let lines = self.lines(model);
        let count = lines.len();
        if count > 0 {
            let step = if forward { 1 } else { count - 1 };
            self.selected = (self.selected + step) % count;
            self.selected_action = lines.get(self.selected).map(|entry| entry.action.clone());
            // Pin the current account while the user is browsing its action list so a
            // background refresh shifting the recommendation does not yank the menu away.
            if !self.typing && self.selected > 0 && self.account.is_none() {
                self.account = model
                    .herd
                    .get(self.member(model))
                    .map(|member| member.id.clone());
            }
        }
    }

    fn type_text(&mut self, query: String) {
        self.query = query;
        self.typing = true;
        self.selected = 0;
        self.selected_action = None;
        self.notice = None;
    }

    fn close_prompt(&mut self) {
        self.query.clear();
        self.typing = false;
        self.selected = 0;
        self.selected_action = None;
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
            Action::Maintenance(start) => HomeEffect::Maintenance(start),
            Action::Run(target) => HomeEffect::Run(target),
            Action::RunOn(id) => HomeEffect::RunOn(id),
            Action::Sessions(id) => HomeEffect::Sessions(id),
            Action::Telemetry(id) => HomeEffect::Telemetry(id),
            Action::ResumeLast(id) => HomeEffect::ResumeLast(id),
            Action::Options(id) => HomeEffect::Options(OptionsStart::Account(id)),
            Action::Login(id) => HomeEffect::Login(id),
        };
        if self.typing {
            self.close_prompt();
        }
        effect
    }

    /// Handles one key at `now`. In normal mode, arrows or `h j k l` navigate and single-key
    /// shortcuts act directly without colliding with search; `tab` opens universal search and
    /// `/` opens the command palette, where every printable character types into the query.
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
        if self.typing {
            return self.handle_typing_key(code, model);
        }
        // Normal mode: arrows or vim keys navigate; shortcuts never collide with search.
        let code = match code {
            KeyCode::Char('j') => KeyCode::Down,
            KeyCode::Char('k') => KeyCode::Up,
            KeyCode::Char('h') => KeyCode::Left,
            KeyCode::Char('l') => KeyCode::Right,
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
                self.account = None;
                self.close_prompt();
                self.show_member(self.member(model), now, animate);
            }
            KeyCode::Right => self.move_account(true, model, now, animate),
            KeyCode::Left => self.move_account(false, model, now, animate),
            KeyCode::Tab => self.type_text(String::new()),
            KeyCode::Char(PALETTE_PREFIX) => self.type_text(PALETTE_PREFIX.to_string()),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('a') => return HomeEffect::Add,
            KeyCode::Char('i') => return HomeEffect::Import,
            KeyCode::Char('r') => return HomeEffect::Probe,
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
            _ => {}
        }
        HomeEffect::None
    }

    fn handle_typing_key(&mut self, code: KeyCode, model: &HomeModel) -> HomeEffect {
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
            KeyCode::Esc => self.close_prompt(),
            KeyCode::Tab if self.query.starts_with(PALETTE_PREFIX) => {
                let label = self
                    .lines(model)
                    .get(self.selected)
                    .map(|e| e.label.clone());
                if let Some(label) = label {
                    self.type_text(label);
                }
            }
            KeyCode::Backspace => {
                if self.query.pop().is_none() {
                    self.close_prompt();
                } else {
                    self.selected = 0;
                    self.selected_action = None;
                }
            }
            KeyCode::Char(letter) => {
                let query = format!("{}{letter}", self.query);
                self.type_text(query);
            }
            _ => {}
        }
        HomeEffect::None
    }
}
