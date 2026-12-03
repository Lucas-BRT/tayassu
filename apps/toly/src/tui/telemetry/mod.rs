//! Telemetry observer screen: cache hit ratios, token classes, context occupancy, and latency.

mod analytics;
#[cfg(test)]
mod tests;
mod view;

use crate::ops::sessions::ListedSession;
use chrono::Utc;
use crossterm::event::{KeyCode, KeyModifiers};
use std::collections::BTreeMap;
use toly_core::{
    AccountId, AccountTelemetrySummary, SessionTelemetrySummary, SessionTurnPoint, TokenUsage,
};
use toly_providers::SessionState;
use toly_store::{AutocompactSettings, TelemetryAggregateReport, TelemetryGroupBy, TelemetryStore};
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

/// Active display mode inside the telemetry screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui::telemetry) enum TelemetryViewMode {
    #[default]
    Live,
    Captured,
}

/// Interactive state of the telemetry observer screen.
#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct TelemetryState {
    pub(in crate::tui::telemetry) summaries: Vec<AccountTelemetrySummary>,
    pub(in crate::tui::telemetry) selected: usize,
    pub(in crate::tui::telemetry) selected_session: usize,
    pub(in crate::tui::telemetry) focus: TelemetryFocus,
    pub(in crate::tui::telemetry) view: TelemetryViewMode,
    pub(in crate::tui::telemetry) group_by: TelemetryGroupBy,
    pub(in crate::tui::telemetry) selected_group: usize,
    pub(in crate::tui::telemetry) store: TelemetryStore,
    pub(in crate::tui::telemetry) autocompact: AutocompactSettings,
    pub(in crate::tui::telemetry) session_states: BTreeMap<AccountId, Vec<(String, SessionState)>>,
    pub(in crate::tui::telemetry) help: bool,
}

impl TelemetryState {
    /// Updates live session activity states from the background session scanner.
    pub(in crate::tui) fn set_session_states(&mut self, sessions: &[ListedSession]) {
        self.session_states.clear();
        for item in sessions {
            let state = item.state();
            if state == SessionState::Saved {
                continue;
            }
            self.session_states
                .entry(item.account_id.clone())
                .or_default()
                .push((item.session.id.as_str().to_owned(), state));
        }
    }

    /// Resolves live activity state for a telemetry session (`exact` or Codex rollout suffix match).
    #[must_use]
    pub(in crate::tui::telemetry) fn session_state_for(
        &self,
        account_id: &AccountId,
        session_id: &str,
    ) -> SessionState {
        let Some(entries) = self.session_states.get(account_id) else {
            return SessionState::Saved;
        };
        entries
            .iter()
            .find(|(id, _)| session_id == id || session_id.ends_with(id.as_str()))
            .map_or(SessionState::Saved, |(_, state)| *state)
    }

    /// Updates the autocompact settings used for per-model BRT advisory display.
    pub(in crate::tui) fn set_autocompact(&mut self, settings: AutocompactSettings) {
        self.autocompact = settings;
    }

    /// Loads persisted telemetry history and merges any live summaries already in memory.
    pub(in crate::tui) fn set_store(&mut self, mut store: TelemetryStore) {
        if !self.summaries.is_empty() {
            store.record_accounts(&self.summaries, Utc::now());
        }
        self.store = store;
        self.clamp_selected_group();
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
        if !self.summaries.is_empty() {
            self.store.record_accounts(&self.summaries, Utc::now());
            self.clamp_selected_group();
        }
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

    pub(in crate::tui::telemetry) fn grouped_report(&self) -> TelemetryAggregateReport {
        self.store.summarize_local(self.group_by, &self.autocompact)
    }

    pub(in crate::tui::telemetry) fn selected_group_series(
        &self,
        report: &TelemetryAggregateReport,
    ) -> TelemetryAggregateReport {
        if self.group_by.is_chronological() {
            return report.clone();
        }
        let Some(row) = report.groups.get(self.selected_group) else {
            return TelemetryAggregateReport {
                group_by: TelemetryGroupBy::Day,
                totals: report.totals.clone(),
                groups: Vec::new(),
            };
        };
        self.store
            .group_daily_series_local(self.group_by, &row.key, &self.autocompact)
    }

    fn clamp_selected_group(&mut self) {
        let len = self.grouped_report().groups.len();
        self.selected_group = self.selected_group.min(len.saturating_sub(1));
    }

    fn step_group_by(&mut self, forward: bool) {
        let all = TelemetryGroupBy::ALL;
        let idx = all
            .iter()
            .position(|dim| *dim == self.group_by)
            .unwrap_or(0);
        let next = if forward {
            (idx + 1) % all.len()
        } else {
            (idx + all.len() - 1) % all.len()
        };
        self.group_by = all[next];
        self.selected_group = 0;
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
                return TelemetryEffect::None;
            }
            KeyCode::Char('q') | KeyCode::Esc => return TelemetryEffect::Back,
            KeyCode::Char('r') => return TelemetryEffect::Refresh,
            KeyCode::Char('v') => {
                self.view = match self.view {
                    TelemetryViewMode::Live => TelemetryViewMode::Captured,
                    TelemetryViewMode::Captured => TelemetryViewMode::Live,
                };
                return TelemetryEffect::None;
            }
            KeyCode::Char('g') => {
                if self.view == TelemetryViewMode::Live {
                    self.view = TelemetryViewMode::Captured;
                } else {
                    self.step_group_by(true);
                }
                return TelemetryEffect::None;
            }
            _ => {}
        }
        match self.view {
            TelemetryViewMode::Live => self.handle_live_key(code),
            TelemetryViewMode::Captured => self.handle_captured_key(code),
        }
    }

    fn handle_captured_key(&mut self, code: KeyCode) -> TelemetryEffect {
        let len = self.grouped_report().groups.len();
        match code {
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.step_group_by(true),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.step_group_by(false),
            KeyCode::Down | KeyCode::Char('j') if len > 0 => {
                self.selected_group = (self.selected_group + 1).min(len - 1);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected_group = self.selected_group.saturating_sub(1);
            }
            KeyCode::Home => self.selected_group = 0,
            KeyCode::End => self.selected_group = len.saturating_sub(1),
            _ => {}
        }
        TelemetryEffect::None
    }

    fn handle_live_key(&mut self, code: KeyCode) -> TelemetryEffect {
        match code {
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
