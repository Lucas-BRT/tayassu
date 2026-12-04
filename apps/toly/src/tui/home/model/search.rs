//! The command palette and searching accounts, actions, commands and aliases.

use crate::tui::home::PALETTE_PREFIX;
use crate::tui::home::model::{Action, Entry, HomeModel};
use crate::tui::maintenance::MaintenanceStart;

/// Minimum query length for substring matches against entry descriptions.
const MIN_DETAIL_QUERY_LEN: usize = 2;

/// Match quality rank; smaller values sort first within a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MatchRank {
    LabelPrefix,
    LabelContains,
    AliasPrefix,
    AliasContains,
    DetailContains,
    Subsequence,
}

impl HomeModel {
    /// Every command of the palette, with searchable aliases. Those the interface does not
    /// have yet show the command line that does the same.
    pub(in crate::tui::home::model) fn palette(
        logins: &[Entry],
        has_accounts: bool,
    ) -> Vec<Entry> {
        let later = |command: &str| Action::Equivalent(command.to_owned());
        let login = if !logins.is_empty() || has_accounts {
            Action::Search("log in ".to_owned())
        } else {
            Action::Add
        };
        let specs: [(&str, &str, &[&str], Action); 17] = [
            (
                "/run",
                "Route to the best account and run its CLI",
                &["launch", "start", "exec", "agent"],
                Action::Search("run ".to_owned()),
            ),
            (
                "/sessions",
                "List and resume saved or active sessions",
                &["history", "recent"],
                Action::Sessions(None),
            ),
            (
                "/resume",
                "Resume a saved or active session",
                &["continue", "last", "reopen"],
                Action::Sessions(None),
            ),
            (
                "/accounts",
                "Quotas, cooldowns, logins and profiles",
                &["profiles", "quotas", "list", "status", "cooldowns"],
                Action::Accounts(None),
            ),
            (
                "/add",
                "Create an isolated profile and log in",
                &["new", "register", "create", "connect"],
                Action::Add,
            ),
            (
                "/import",
                "Copy installed CLI logins into profiles",
                &["copy", "migrate", "discover", "credentials"],
                Action::Import,
            ),
            (
                "/login",
                "Authenticate or re-login an account",
                &["auth", "signin", "sign-in", "authenticate", "reauth"],
                login,
            ),
            (
                "/probe",
                "Refresh quota windows",
                &["refresh", "check", "quota", "sync", "poll"],
                Action::Probe,
            ),
            (
                "/routing",
                "Project pins, chains and selection policy",
                &["route", "pin", "policy", "chain", "chains", "failover"],
                Action::Routing,
            ),
            (
                "/doctor",
                "Check binaries, profiles and permissions",
                &["diagnose", "health", "permissions", "verify"],
                Action::Doctor,
            ),
            (
                "/settings",
                "Preferences, theme, mascot and autocompact",
                &[
                    "prefs",
                    "preferences",
                    "config",
                    "theme",
                    "mascot",
                    "animations",
                    "autocompact",
                ],
                Action::Settings,
            ),
            (
                "/setup",
                "Background probe timer and shell setup",
                &["shell", "completion", "daemon", "background", "systemd"],
                Action::Maintenance(MaintenanceStart::Setup),
            ),
            (
                "/update",
                "Update toly and installed provider CLIs",
                &["upgrade", "release", "version"],
                Action::Maintenance(MaintenanceStart::Menu),
            ),
            (
                "/help",
                "Keys of this screen",
                &["keys", "shortcuts", "keybindings"],
                Action::Help,
            ),
            (
                "/quit",
                "Leave toly",
                &["exit", "bye", "close", "leave"],
                Action::Quit,
            ),
            (
                "/telemetry",
                "Usage, cache hits, reported vs estimated cost",
                &["metrics", "tokens", "cache", "latency", "cost", "stats"],
                Action::Telemetry(None),
            ),
            (
                "/uninstall",
                "Preview what toly uninstall removes",
                &["remove", "purge", "delete"],
                Action::Maintenance(MaintenanceStart::UninstallPreview),
            ),
        ];
        specs
            .into_iter()
            .map(|(name, description, aliases, action)| Entry {
                section: "COMMANDS",
                label: name.to_owned(),
                detail: description.to_owned(),
                aliases,
                action,
            })
            .collect()
    }

    /// The lines matching `query`: commands after a `/`, otherwise accounts, actions and
    /// commands (including aliases and descriptions). Stronger matches come first within each
    /// section.
    pub(in crate::tui::home) fn search(&self, query: &str) -> Vec<&Entry> {
        let raw = query.to_lowercase();
        let palette_only = raw.starts_with(PALETTE_PREFIX);
        let needle = raw
            .strip_prefix(PALETTE_PREFIX)
            .unwrap_or(&raw)
            .trim_end();
        let pool: Vec<&Entry> = if palette_only {
            self.commands.iter().collect()
        } else {
            self.accounts
                .iter()
                .chain(&self.actions)
                .chain(&self.commands)
                .collect()
        };
        if needle.is_empty() {
            return pool;
        }
        let mut matches: Vec<(MatchRank, &Entry)> = pool
            .into_iter()
            .filter_map(|entry| Self::rank_match(entry, needle).map(|rank| (rank, entry)))
            .collect();
        // Stable, so each group keeps its listed order; sections stay together.
        matches.sort_by_key(|(rank, entry)| (Self::section_order(entry.section), *rank));
        matches.into_iter().map(|(_, entry)| entry).collect()
    }

    fn section_order(section: &str) -> u8 {
        match section {
            "ACCOUNTS" => 0,
            "ACTIONS" => 1,
            "COMMANDS" => 2,
            _ => 3,
        }
    }

    fn rank_match(entry: &Entry, needle: &str) -> Option<MatchRank> {
        let label = entry.label.to_lowercase();
        let bare = label.strip_prefix(PALETTE_PREFIX).unwrap_or(&label);
        if label.starts_with(needle) || bare.starts_with(needle) {
            return Some(MatchRank::LabelPrefix);
        }
        if label.contains(needle) {
            return Some(MatchRank::LabelContains);
        }
        if entry
            .aliases
            .iter()
            .any(|alias| alias.to_lowercase().starts_with(needle))
        {
            return Some(MatchRank::AliasPrefix);
        }
        if entry
            .aliases
            .iter()
            .any(|alias| alias.to_lowercase().contains(needle))
        {
            return Some(MatchRank::AliasContains);
        }
        if needle.chars().count() >= MIN_DETAIL_QUERY_LEN
            && entry.detail.to_lowercase().contains(needle)
        {
            return Some(MatchRank::DetailContains);
        }
        if Self::is_subsequence(needle, bare) {
            return Some(MatchRank::Subsequence);
        }
        None
    }

    fn is_subsequence(needle: &str, haystack: &str) -> bool {
        let mut letters = haystack.chars();
        needle
            .chars()
            .filter(|letter| !letter.is_whitespace())
            .all(|wanted| letters.any(|letter| letter == wanted))
    }
}
