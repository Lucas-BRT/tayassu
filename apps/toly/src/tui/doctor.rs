//! The doctor screen: what `toly doctor` finds, problems first, and what can be done
//! about each. It changes nothing.

#[cfg(test)]
mod tests;
mod view;

use crate::doctor::{CheckItem, CheckLevel};
use crossterm::event::{KeyCode, KeyModifiers};

pub(super) use view::DoctorFrame;

/// Where a finding goes in the list: what is broken first.
const fn rank(level: CheckLevel) -> u8 {
    match level {
        CheckLevel::Error => 0,
        CheckLevel::Warn => 1,
        CheckLevel::Ok => 2,
    }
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
        self.findings = Some(findings);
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
                return DoctorEffect::Check;
            }
            KeyCode::Down | KeyCode::Char('j') => self.line = (self.line + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.line = self.line.saturating_sub(1),
            KeyCode::Home => self.line = 0,
            KeyCode::End => self.line = last,
            _ => {}
        }
        DoctorEffect::None
    }
}
