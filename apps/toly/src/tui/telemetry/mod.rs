//! Telemetry observer screen: cache hit ratios, token classes, context occupancy, and latency.

#[cfg(test)]
mod tests;
mod view;

use crossterm::event::{KeyCode, KeyModifiers};
use toly_core::{AccountId, AccountTelemetrySummary, TokenUsage};
pub(in crate::tui) use view::{TelemetryFrame, side_panel_lines};

/// What a key on the telemetry observer asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::tui) enum TelemetryEffect {
    None,
    Back,
    Quit,
    Refresh,
}

/// Interactive state of the telemetry observer screen.
#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct TelemetryState {
    pub(in crate::tui::telemetry) summaries: Vec<AccountTelemetrySummary>,
    pub(in crate::tui::telemetry) selected: usize,
    pub(in crate::tui::telemetry) help: bool,
}

impl TelemetryState {
    /// Replaces the displayed summaries, preserving the selected account when possible.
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
        self.summaries = summaries;
        self.selected = prev_id
            .and_then(|id| self.summaries.iter().position(|s| s.account_id == id))
            .unwrap_or(0)
            .min(self.summaries.len().saturating_sub(1));
    }

    pub(in crate::tui::telemetry) fn selected_account(&self) -> Option<&AccountTelemetrySummary> {
        self.summaries.get(self.selected)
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
            KeyCode::Down | KeyCode::Char('j') => {
                if !self.summaries.is_empty() {
                    self.selected = (self.selected + 1).min(self.summaries.len() - 1);
                }
                TelemetryEffect::None
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                TelemetryEffect::None
            }
            KeyCode::Home => {
                self.selected = 0;
                TelemetryEffect::None
            }
            KeyCode::End => {
                self.selected = self.summaries.len().saturating_sub(1);
                TelemetryEffect::None
            }
            _ => TelemetryEffect::None,
        }
    }
}
