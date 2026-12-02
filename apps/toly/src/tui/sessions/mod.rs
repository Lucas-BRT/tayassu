//! The sessions screen: list and resume saved or active sessions across providers.

#[cfg(test)]
mod tests;
mod view;

use crate::ops::sessions::{
    DEFAULT_SESSION_LIMIT, ListedSession, SessionFilter, SessionScanReport, resume_request_for,
};
use crate::run::routing::RunRequest;
use crossterm::event::{KeyCode, KeyModifiers};
use std::path::PathBuf;

pub(in crate::tui) use view::SessionsFrame;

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
    query: String,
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
            query: String::new(),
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
        self.notice = (!report.warnings.is_empty()).then(|| {
            let first = &report.warnings[0];
            format!("{}: {}", first.0, first.1)
        });
        self.report = report;
        self.clamp_cursor();
    }

    pub(in crate::tui) fn set_loading(&mut self) {
        self.loading = true;
        self.notice = None;
    }

    fn visible(&self) -> Vec<&ListedSession> {
        let needle = self.query.trim().to_ascii_lowercase();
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

    pub(in crate::tui) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> SessionsEffect {
        if self.help {
            if matches!(code, KeyCode::Char('?') | KeyCode::Esc) {
                self.help = false;
            }
            return SessionsEffect::None;
        }

        if self.searching {
            return self.handle_search_key(code, modifiers);
        }

        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            return SessionsEffect::Quit;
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
            KeyCode::Char('r') => {
                self.set_loading();
                SessionsEffect::Reload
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
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            return SessionsEffect::Quit;
        }
        match code {
            KeyCode::Esc => {
                self.searching = false;
                self.query.clear();
                self.clamp_cursor();
            }
            KeyCode::Enter => {
                self.searching = false;
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.cursor = 0;
            }
            KeyCode::Char(ch) if !modifiers.contains(KeyModifiers::CONTROL) => {
                self.query.push(ch);
                self.cursor = 0;
            }
            _ => {}
        }
        SessionsEffect::None
    }
}
