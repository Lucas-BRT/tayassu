//! The command palette and searching it.

use crate::tui::home::PALETTE_PREFIX;
use crate::tui::home::model::{Action, Entry, HomeModel};

impl HomeModel {
    /// Every command of the palette. Those the interface does not have yet show the
    /// command line that does the same.
    pub(in crate::tui::home::model) fn palette(logins: &[Entry]) -> Vec<Entry> {
        let later = |command: &str| Action::Equivalent(command.to_owned());
        let login = if logins.is_empty() {
            later("toly login <id>")
        } else {
            Action::Search("log in ".to_owned())
        };
        [
            (
                "/run",
                "Route to the best account and run its CLI",
                Action::Search("run ".to_owned()),
            ),
            (
                "/sessions",
                "List and resume saved or active sessions",
                Action::Sessions(None),
            ),
            (
                "/resume",
                "Resume a saved or active session",
                Action::Sessions(None),
            ),
            (
                "/accounts",
                "Quotas, cooldowns and sessions",
                Action::Accounts(None),
            ),
            ("/add", "Register an account and log in", Action::Add),
            (
                "/import",
                "Copy credentials from installed CLIs",
                Action::Import,
            ),
            ("/login", "Authenticate an existing account", login),
            ("/probe", "Refresh quota windows", Action::Probe),
            ("/routing", "Project pins and policy", Action::Routing),
            (
                "/doctor",
                "Check binaries, profiles and permissions",
                Action::Doctor,
            ),
            ("/settings", "Preferences", Action::Settings),
            (
                "/setup",
                "Background probe and shell integration",
                later("toly setup --help"),
            ),
            (
                "/update",
                "Update toly or provider CLIs",
                Action::Maintenance,
            ),
            ("/help", "Keys of this screen", Action::Help),
            ("/quit", "Leave toly", Action::Quit),
            (
                "/telemetry",
                "Cache hits, token classes, context and latency",
                Action::Telemetry(None),
            ),
            ("/uninstall", "Remove toly", Action::Maintenance),
        ]
        .into_iter()
        .map(|(name, description, action)| Entry {
            section: "COMMANDS",
            label: name.to_owned(),
            detail: description.to_owned(),
            action,
        })
        .collect()
    }

    /// The lines matching `query`: commands after a `/`, otherwise accounts and actions.
    /// Lines containing the text come before those that only have its letters in order.
    pub(in crate::tui::home) fn search(&self, query: &str) -> Vec<&Entry> {
        let query = query.to_lowercase();
        let pool: Vec<&Entry> = if query.starts_with(PALETTE_PREFIX) {
            self.commands.iter().collect()
        } else {
            self.accounts.iter().chain(&self.actions).collect()
        };
        let query = query.trim_end();
        let mut matches: Vec<(bool, &Entry)> = pool
            .into_iter()
            .filter_map(|entry| {
                let label = entry.label.to_lowercase();
                let contains = label.contains(query);
                (contains || Self::is_subsequence(query, &label)).then_some((!contains, entry))
            })
            .collect();
        // Stable, so each group keeps its listed order; sections stay together.
        matches.sort_by_key(|(loose, entry)| (entry.section != "ACCOUNTS", *loose));
        matches.into_iter().map(|(_, entry)| entry).collect()
    }

    fn is_subsequence(needle: &str, haystack: &str) -> bool {
        let mut letters = haystack.chars();
        needle
            .chars()
            .filter(|letter| !letter.is_whitespace())
            .all(|wanted| letters.any(|letter| letter == wanted))
    }
}
