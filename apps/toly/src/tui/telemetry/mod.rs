//! Telemetry observer screen: cache hit ratios, token classes, context occupancy, and latency.

#[cfg(test)]
mod tests;
mod view;

use crossterm::event::{KeyCode, KeyModifiers};
use toly_core::{
    AccountId, AccountTelemetrySummary, SessionTelemetrySummary, SessionTurnPoint, TokenUsage,
};
use toly_store::AutocompactSettings;
pub(in crate::tui) use view::{TelemetryFrame, side_panel_lines};

/// What a key on the telemetry observer asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum TelemetryEffect {
    None,
    Back,
    Quit,
    Refresh,
}

/// Which list in the left pane currently receives navigation keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui::telemetry) enum TelemetryFocus {
    #[default]
    Accounts,
    Sessions,
}

/// Interactive state of the telemetry observer screen.
#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct TelemetryState {
    pub(in crate::tui::telemetry) summaries: Vec<AccountTelemetrySummary>,
    pub(in crate::tui::telemetry) selected: usize,
    pub(in crate::tui::telemetry) selected_session: usize,
    pub(in crate::tui::telemetry) focus: TelemetryFocus,
    pub(in crate::tui::telemetry) autocompact: AutocompactSettings,
    pub(in crate::tui::telemetry) help: bool,
}

impl TelemetryState {
    /// Updates the autocompact settings used for per-model BRT advisory display.
    pub(in crate::tui) fn set_autocompact(&mut self, settings: AutocompactSettings) {
        self.autocompact = settings;
    }
    /// Replaces the displayed summaries, preserving the selected account and session when possible.
    pub(in crate::tui) fn set_summaries(
        &mut self,
        summaries: Vec<AccountTelemetrySummary>,
        focus: Option<&AccountId>,
    ) {
        let prev_id = focus.cloned().or_else(|| {
            self.summaries
                .get(self.selected)
                .map(|summary| summary.account_id.clone())
        });
        let prev_session_id = self
            .selected_session_summary()
            .map(|session| session.session_id.clone());
        self.summaries = summaries;
        self.selected = prev_id
            .and_then(|id| self.summaries.iter().position(|s| s.account_id == id))
            .unwrap_or(0)
            .min(self.summaries.len().saturating_sub(1));
        let session_count = self
            .selected_account()
            .map_or(0, |account| account.recent_sessions.len());
        self.selected_session = prev_session_id
            .and_then(|sid| {
                self.selected_account()
                    .and_then(|acc| acc.recent_sessions.iter().position(|s| s.session_id == sid))
            })
            .unwrap_or(0)
            .min(session_count.saturating_sub(1));
    }

    pub(in crate::tui::telemetry) fn selected_account(&self) -> Option<&AccountTelemetrySummary> {
        self.summaries.get(self.selected)
    }

    pub(in crate::tui::telemetry) fn selected_session_summary(
        &self,
    ) -> Option<&SessionTelemetrySummary> {
        self.selected_account()
            .and_then(|account| account.recent_sessions.get(self.selected_session))
    }

    /// Returns per-session turn segments for the active focus (one segment in `Sessions` mode,
    /// or one segment per recent session in chronological order in `Accounts` mode).
    pub(in crate::tui::telemetry) fn active_timelines(&self) -> Vec<Vec<SessionTurnPoint>> {
        match self.focus {
            TelemetryFocus::Sessions => self
                .selected_session_summary()
                .filter(|session| !session.turn_history.is_empty())
                .map(|session| vec![session.turn_history.clone()])
                .unwrap_or_default(),
            TelemetryFocus::Accounts => {
                let Some(account) = self.selected_account() else {
                    return Vec::new();
                };
                let mut segments = Vec::new();
                let mut turn_offset = 0u64;
                // Sessions are sorted newest-first; reverse to plot oldest-to-newest.
                for session in account.recent_sessions.iter().rev() {
                    if session.turn_history.is_empty() {
                        continue;
                    }
                    let mut seg = Vec::with_capacity(session.turn_history.len());
                    for point in &session.turn_history {
                        turn_offset = turn_offset.saturating_add(1);
                        let mut p = point.clone();
                        p.turn = turn_offset;
                        seg.push(p);
                    }
                    segments.push(seg);
                }
                segments
            }
        }
    }

    pub(in crate::tui::telemetry) fn totals(&self) -> (u64, TokenUsage, Option<f64>) {
        let mut turns = 0u64;
        let mut usage = TokenUsage::default();
        let mut cost_sum = 0.0f64;
        let mut has_cost = false;
        for item in &self.summaries {
            turns = turns.saturating_add(item.turns);
            usage.add_assign(&item.usage);
            if let Some(cost) = item.reported_cost_usd {
                cost_sum += cost;
                has_cost = true;
            }
        }
        (turns, usage, has_cost.then_some(cost_sum))
    }

    pub(in crate::tui) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> TelemetryEffect {
        if code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL) {
            return TelemetryEffect::Quit;
        }
        if self.help {
            if matches!(code, KeyCode::Char('?') | KeyCode::Esc) {
                self.help = false;
            }
            return TelemetryEffect::None;
        }
        match code {
            KeyCode::Char('?') => {
                self.help = true;
                TelemetryEffect::None
            }
            KeyCode::Char('q') | KeyCode::Esc => TelemetryEffect::Back,
            KeyCode::Char('r') => TelemetryEffect::Refresh,
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Char('h' | 'l') => {
                self.focus = match self.focus {
                    TelemetryFocus::Accounts => TelemetryFocus::Sessions,
                    TelemetryFocus::Sessions => TelemetryFocus::Accounts,
                };
                TelemetryEffect::None
            }
            KeyCode::Down | KeyCode::Char('j') => {
                match self.focus {
                    TelemetryFocus::Accounts => {
                        if !self.summaries.is_empty() {
                            self.selected = (self.selected + 1).min(self.summaries.len() - 1);
                            self.selected_session = 0;
                        }
                    }
                    TelemetryFocus::Sessions => {
                        let len = self
                            .selected_account()
                            .map_or(0, |account| account.recent_sessions.len());
                        if len > 0 {
                            self.selected_session = (self.selected_session + 1).min(len - 1);
                        }
                    }
                }
                TelemetryEffect::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                match self.focus {
                    TelemetryFocus::Accounts => {
                        self.selected = self.selected.saturating_sub(1);
                        self.selected_session = 0;
                    }
                    TelemetryFocus::Sessions => {
                        self.selected_session = self.selected_session.saturating_sub(1);
                    }
                }
                TelemetryEffect::None
            }
            KeyCode::Home => {
                match self.focus {
                    TelemetryFocus::Accounts => {
                        self.selected = 0;
                        self.selected_session = 0;
                    }
                    TelemetryFocus::Sessions => self.selected_session = 0,
                }
                TelemetryEffect::None
            }
            KeyCode::End => {
                match self.focus {
                    TelemetryFocus::Accounts => {
                        self.selected = self.summaries.len().saturating_sub(1);
                        self.selected_session = 0;
                    }
                    TelemetryFocus::Sessions => {
                        let len = self
                            .selected_account()
                            .map_or(0, |account| account.recent_sessions.len());
                        self.selected_session = len.saturating_sub(1);
                    }
                }
                TelemetryEffect::None
            }
            _ => TelemetryEffect::None,
        }
    }
}
