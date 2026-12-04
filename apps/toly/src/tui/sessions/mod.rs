//! The sessions screen: list and resume saved or active sessions across providers.

#[cfg(test)]
mod tests;
mod view;

use crate::ops::sessions::{
    DEFAULT_SESSION_LIMIT, ListedSession, SessionFilter, SessionScanReport, resume_request_for,
};
use crate::run::routing::RunRequest;
use crate::tui::view::{TextInput, TextKeyOutcome, is_ctrl_c};
use crossterm::event::{KeyCode, KeyModifiers};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub(in crate::tui) use view::SessionsFrame;

/// Additional sessions per account loaded when pressing `m`.
pub(super) const LOAD_MORE_STEP: usize = DEFAULT_SESSION_LIMIT;
/// Upper bound on sessions loaded per account from the interactive screen.
pub(super) const MAX_SESSION_LIMIT: usize = 200;

/// What a key on the sessions screen asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum SessionsEffect {
    None,
    Back,
    Quit,
    Reload,
    Launch(Box<(String, RunRequest)>),
}

/// Interactive state of the sessions browser screen.
#[derive(Debug, Clone)]
pub(in crate::tui) struct SessionsState {
    cwd: PathBuf,
    filter: SessionFilter,
    extra_args: Vec<String>,
    loading: bool,
    report: SessionScanReport,
    cursor: usize,
    searching: bool,
    query: TextInput,
    help: bool,
    notice: Option<String>,
}

impl Default for SessionsState {
    fn default() -> Self {
        Self::new(
            PathBuf::from("."),
            SessionFilter::for_directory(None),
            vec![],
        )
    }
}

impl SessionsState {
    /// Creates a new sessions screen state with the given initial filter and trailing args.
    #[must_use]
    pub(in crate::tui) fn new(
        cwd: PathBuf,
        filter: SessionFilter,
        extra_args: Vec<String>,
    ) -> Self {
        Self {
            cwd,
            filter,
            extra_args,
            loading: true,
            report: SessionScanReport::default(),
            cursor: 0,
            searching: false,
            query: TextInput::default(),
            help: false,
            notice: None,
        }
    }

    pub(in crate::tui) fn open_with(
        &mut self,
        cwd: PathBuf,
        filter: SessionFilter,
        extra_args: Vec<String>,
    ) {
        *self = Self::new(cwd, filter, extra_args);
    }

    pub(in crate::tui) const fn filter(&self) -> &SessionFilter {
        &self.filter
    }

    pub(in crate::tui) fn set_report(&mut self, report: SessionScanReport) {
        self.loading = false;
        self.notice = report.warnings.first().map(|first| {
            let extra = report.warnings.len().saturating_sub(1);
            if extra == 0 {
                format!("{}: {}", first.0, first.1)
            } else {
                format!("{}: {} (+{extra} more)", first.0, first.1)
            }
        });
        self.report = report;
        self.clamp_cursor();
    }

    pub(in crate::tui) fn set_loading(&mut self) {
        self.loading = true;
        self.notice = None;
    }

    /// Marks an interrupted scan as finished with a notice instead of hanging in loading state.
    pub(in crate::tui) fn fail_loading(&mut self, message: impl Into<String>) {
        self.loading = false;
        self.notice = Some(message.into());
    }

    /// Whether any folder, provider, account, or search filter narrows the loaded list.
    pub(super) const fn has_scope_restriction(&self) -> bool {
        self.filter.directory.is_some()
            || self.filter.provider.is_some()
            || self.filter.account.is_some()
            || !self.query.is_empty()
    }

    /// Whether at least one account hit the current per-account recent cap and can load more.
    pub(super) fn may_have_more(&self) -> bool {
        if self.filter.limit_per_account >= MAX_SESSION_LIMIT {
            return false;
        }
        let mut per_account: BTreeMap<&str, usize> = BTreeMap::new();
        for item in &self.report.sessions {
            *per_account.entry(item.account_id.as_str()).or_insert(0) += 1;
        }
        per_account
            .values()
            .any(|&count| count >= self.filter.limit_per_account)
    }

    pub(super) fn visible(&self) -> Vec<&ListedSession> {
        let needle = self.query.as_str().trim().to_ascii_lowercase();
        self.report
            .sessions
            .iter()
            .filter(|item| {
                if needle.is_empty() {
                    return true;
                }
                item.account_id
                    .as_str()
                    .to_ascii_lowercase()
                    .contains(&needle)
                    || item.provider.as_str().contains(&needle)
                    || item
                        .session
                        .id
                        .as_str()
                        .to_ascii_lowercase()
                        .contains(&needle)
                    || item
                        .session
                        .title
                        .as_deref()
                        .is_some_and(|t| t.to_ascii_lowercase().contains(&needle))
                    || item.session.directory.as_ref().is_some_and(|dir| {
                        dir.display()
                            .to_string()
                            .to_ascii_lowercase()
                            .contains(&needle)
                    })
            })
            .collect()
    }

    fn clamp_cursor(&mut self) {
        let len = self.visible().len();
        if len == 0 {
            self.cursor = 0;
        } else if self.cursor >= len {
            self.cursor = len - 1;
        }
    }

    fn clear_scope(&mut self) -> SessionsEffect {
        let had_scan_scope = self.filter.directory.is_some()
            || self.filter.provider.is_some()
            || self.filter.account.is_some();
        let had_query = self.query.clear();
        self.cursor = 0;
        if had_scan_scope {
            self.filter.directory = None;
            self.filter.provider = None;
            self.filter.account = None;
            self.filter.limit_per_account = DEFAULT_SESSION_LIMIT;
            self.set_loading();
            return SessionsEffect::Reload;
        }
        if had_query {
            self.notice = None;
            self.clamp_cursor();
        } else {
            self.notice = Some("Scope is already cleared (all folders and accounts).".to_owned());
        }
        SessionsEffect::None
    }

    fn load_more(&mut self) -> SessionsEffect {
        if self.filter.limit_per_account >= MAX_SESSION_LIMIT {
            self.notice = Some(format!(
                "Already showing up to {MAX_SESSION_LIMIT} recent sessions per account."
            ));
            return SessionsEffect::None;
        }
        self.filter.limit_per_account = self
            .filter
            .limit_per_account
            .saturating_add(LOAD_MORE_STEP)
            .min(MAX_SESSION_LIMIT);
        self.set_loading();
        SessionsEffect::Reload
    }

    pub(in crate::tui) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> SessionsEffect {
        if is_ctrl_c(code, modifiers) {
            return SessionsEffect::Quit;
        }
        if self.help {
            if matches!(code, KeyCode::Char('?' | 'q') | KeyCode::Esc) {
                self.help = false;
            }
            return SessionsEffect::None;
        }

        if self.searching {
            return self.handle_search_key(code, modifiers);
        }

        if modifiers.contains(KeyModifiers::CONTROL) {
            return SessionsEffect::None;
        }
        if matches!(code, KeyCode::Char('q') | KeyCode::Esc) {
            return SessionsEffect::Back;
        }

        match code {
            KeyCode::Char('?') => {
                self.help = true;
                SessionsEffect::None
            }
            KeyCode::Char('/') => {
                self.searching = true;
                self.notice = None;
                SessionsEffect::None
            }
            KeyCode::Char('a') => {
                self.filter.directory = if self.filter.directory.is_some() {
                    None
                } else {
                    Some(self.cwd.clone())
                };
                self.filter.limit_per_account = DEFAULT_SESSION_LIMIT;
                self.set_loading();
                SessionsEffect::Reload
            }
            KeyCode::Char('c') => self.clear_scope(),
            KeyCode::Char('m') => self.load_more(),
            KeyCode::Char('r') => {
                self.set_loading();
                SessionsEffect::Reload
            }
            KeyCode::Home => {
                self.cursor = 0;
                SessionsEffect::None
            }
            KeyCode::End => {
                self.cursor = self.visible().len().saturating_sub(1);
                SessionsEffect::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = self.visible().len();
                if len > 0 && self.cursor + 1 < len {
                    self.cursor += 1;
                }
                SessionsEffect::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.cursor = self.cursor.saturating_sub(1);
                SessionsEffect::None
            }
            KeyCode::Enter => {
                let visible = self.visible();
                let Some(selected) = visible.get(self.cursor) else {
                    return SessionsEffect::None;
                };
                let asked = format!("{} ({})", selected.provider, selected.account_id);
                let request = resume_request_for(selected, self.extra_args.clone());
                SessionsEffect::Launch(Box::new((asked, request)))
            }
            _ => SessionsEffect::None,
        }
    }

    fn handle_search_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> SessionsEffect {
        match code {
            KeyCode::Esc => {
                self.searching = false;
                self.query.clear();
                self.clamp_cursor();
                return SessionsEffect::None;
            }
            KeyCode::Enter => {
                self.searching = false;
                self.clamp_cursor();
                return SessionsEffect::None;
            }
            _ => {}
        }
        if self.query.handle_key(code, modifiers) == TextKeyOutcome::Changed {
            self.cursor = 0;
        }
        SessionsEffect::None
    }
}
