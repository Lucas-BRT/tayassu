//! A line of the home that can be chosen, and what choosing it does.

use crate::run::agents::AgentTarget;
use toly_core::AccountId;

/// What choosing a line of the home does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::home) enum Action {
    /// Leave the interface and run the agent.
    Run(AgentTarget),
    /// Run one account's agent on that account.
    RunOn(AccountId),
    /// Open the sessions browser, optionally filtered to one account.
    Sessions(Option<AccountId>),
    /// Open the telemetry observer, optionally focused on one account.
    Telemetry(Option<AccountId>),
    /// Continue the most recent session of one account in the current folder.
    ResumeLast(AccountId),
    /// Open the run options on one account.
    Options(AccountId),
    /// Leave the interface and sign the account in.
    Login(AccountId),
    Probe,
    /// Open the accounts screen, on one account when named.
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
    /// Put this text in the prompt.
    Search(String),
    /// Not in the interface yet: show the command that does it.
    Equivalent(String),
    /// Say why nothing can be done.
    Explain(String),
    Help,
    Quit,
}

/// One selectable line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui::home) struct Entry {
    /// Heading the line is listed under in search results.
    pub(in crate::tui::home) section: &'static str,
    pub(in crate::tui::home) label: String,
    pub(in crate::tui::home) detail: String,
    pub(in crate::tui::home) action: Action,
}

impl Entry {
    pub(in crate::tui::home::model) fn new(
        label: impl Into<String>,
        detail: impl Into<String>,
        action: Action,
    ) -> Self {
        Self {
            section: "ACTIONS",
            label: label.into(),
            detail: detail.into(),
            action,
        }
    }
}

pub(in crate::tui::home::model) fn login_entry(id: AccountId) -> Entry {
    Entry::new(format!("Log in to {id}"), "leaves toly", Action::Login(id))
}
