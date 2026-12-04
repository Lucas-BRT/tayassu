//! The doctor screen: what `toly doctor` finds, problems first, and what can be done
//! about each. It changes nothing.

#[cfg(test)]
mod tests;
mod view;

use crate::doctor::{CheckItem, CheckLevel};
use crossterm::event::{KeyCode, KeyModifiers};
use std::cell::Cell;

pub(super) use view::DoctorFrame;

/// Lines scrolled by `PageUp` / `PageDown` inside the detail pane.
const DETAIL_PAGE_STEP: usize = 5;

/// Where a finding goes in the list: what is broken first.
const fn rank(level: CheckLevel) -> u8 {
    match level {
        CheckLevel::Error => 0,
        CheckLevel::Warn => 1,
        CheckLevel::Ok => 2,
    }
}

/// Which pane currently receives `j`/`k` and arrow keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum DoctorFocus {
    #[default]
    List,
    Detail,
}

/// What a key on this screen asks the event loop to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DoctorEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    /// Run the checks again.
    Check,
}

/// What the user has chosen on the doctor screen.
#[derive(Debug, Clone, Default)]
pub(super) struct DoctorState {
    /// Absent until the checks have run.
    findings: Option<Vec<CheckItem>>,
    line: usize,
    focus: DoctorFocus,
    detail_scroll: Cell<usize>,
    /// Last rendered maximum vertical scroll offset for the selected finding's detail pane.
    detail_max_scroll: Cell<Option<usize>>,
    help: bool,
}

impl DoctorState {
    /// Starts the screen over, before the checks run.
    pub(super) fn open(&mut self) {
        *self = Self::default();
    }

    /// Shows the findings of a check, from the first problem.
    pub(super) fn show(&mut self, mut findings: Vec<CheckItem>) {
        // The sort is stable, so each level keeps the order of the checks.
        findings.sort_by_key(|finding| rank(finding.level));
        self.line = 0;
        self.focus = DoctorFocus::List;
        self.reset_detail_scroll();
        self.findings = Some(findings);
    }

    fn reset_detail_scroll(&mut self) {
        self.detail_scroll.set(0);
        self.detail_max_scroll.set(None);
    }

    fn select_line(&mut self, next: usize) {
        if next != self.line {
            self.line = next;
            self.reset_detail_scroll();
        }
    }

    fn scroll_detail_down(&mut self, rows: usize) {
        let next = self.detail_scroll.get().saturating_add(rows);
        self.detail_scroll.set(
            self.detail_max_scroll
                .get()
                .map_or(next, |max| next.min(max)),
        );
    }

    fn scroll_detail_up(&mut self, rows: usize) {
        let current = self
            .detail_max_scroll
            .get()
            .map_or(self.detail_scroll.get(), |max| {
                self.detail_scroll.get().min(max)
            });
        self.detail_scroll.set(current.saturating_sub(rows));
    }

    /// Handles one key.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> DoctorEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                DoctorEffect::Quit
            } else {
                DoctorEffect::None
            };
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return DoctorEffect::None;
        }
        if closes {
            return DoctorEffect::Back;
        }
        let last = self
            .findings
            .as_ref()
            .map_or(0, |findings| findings.len().saturating_sub(1));
        match code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('r') => {
                self.findings = None;
                self.focus = DoctorFocus::List;
                self.reset_detail_scroll();
                return DoctorEffect::Check;
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    DoctorFocus::List => DoctorFocus::Detail,
                    DoctorFocus::Detail => DoctorFocus::List,
                };
            }
            KeyCode::PageDown => self.scroll_detail_down(DETAIL_PAGE_STEP),
            KeyCode::PageUp => self.scroll_detail_up(DETAIL_PAGE_STEP),
            KeyCode::Char('J') => self.scroll_detail_down(1),
            KeyCode::Char('K') => self.scroll_detail_up(1),
            KeyCode::Down | KeyCode::Char('j') => match self.focus {
                DoctorFocus::List => self.select_line((self.line + 1).min(last)),
                DoctorFocus::Detail => self.scroll_detail_down(1),
            },
            KeyCode::Up | KeyCode::Char('k') => match self.focus {
                DoctorFocus::List => self.select_line(self.line.saturating_sub(1)),
                DoctorFocus::Detail => self.scroll_detail_up(1),
            },
            KeyCode::Home => match self.focus {
                DoctorFocus::List => self.select_line(0),
                DoctorFocus::Detail => self.detail_scroll.set(0),
            },
            KeyCode::End => match self.focus {
                DoctorFocus::List => self.select_line(last),
                DoctorFocus::Detail => {
                    self.detail_scroll
                        .set(self.detail_max_scroll.get().unwrap_or(usize::MAX));
                }
            },
            _ => {}
        }
        DoctorEffect::None
    }
}
