//! Reading and saving settings and routing.

use crate::tui::routing::RoutingChange;
use crate::tui::run::Interface;
use crate::tui::run::feed::Feed;
use crate::tui::run::host::{Host, Surroundings};
use crate::tui::settings::PreferenceChange;
use crate::tui::terminal::TerminalGuard;
use anyhow::Result;
use toly_core::AutocompactPreset;
use toly_store::RuntimeState;

impl Interface {
    pub(in crate::tui::run) fn read_preferences(&mut self, host: &mut impl Host) {
        match host.preferences() {
            Ok(preferences) => self.settings.show(preferences),
            Err(error) => self
                .settings
                .set_notice(format!("Could not read the settings: {error:#}")),
        }
    }

    pub(in crate::tui::run) fn prefer(&mut self, host: &mut impl Host, change: PreferenceChange) {
        match host.set_preference(change) {
            Ok(options) => {
                self.theme = options.theme;
                self.mascot = options.mascot();
                self.restyled = Some(options);
                self.redescribe = true;
                self.settings.set_notice("Saved.");
            }
            Err(error) => self
                .settings
                .set_notice(format!("Could not save: {error:#}")),
        }
        self.read_preferences(host);
    }

    pub(in crate::tui::run) fn calibrate_autocompact(
        &mut self,
        host: &mut impl Host,
        preset: AutocompactPreset,
    ) {
        match host.calibrate_autocompact(preset) {
            Ok(outcome) => {
                self.settings.set_notice(format!(
                    "Calibrated ({}): {} adaptive, {} native, {} cleared.",
                    outcome.preset,
                    outcome.adaptive_models_applied,
                    outcome.native_models_kept,
                    outcome.stale_overrides_cleared
                ));
            }
            Err(error) => self
                .settings
                .set_notice(format!("Calibration failed: {error:#}")),
        }
        self.read_preferences(host);
    }

    /// Passes on to the terminal and the refresh what a saved preference changed.
    pub(in crate::tui::run) fn restyle(
        &mut self,
        guard: &mut TerminalGuard,
        feed: &mut Feed<'_>,
    ) -> Result<()> {
        if let Some(options) = self.restyled.take() {
            guard.set_mouse(options.mouse)?;
            feed.schedule.follow(options.refresh);
        }
        Ok(())
    }

    /// Reads the surroundings again after the settings behind them changed.
    pub(in crate::tui::run) fn describe(
        &mut self,
        host: &impl Host,
        surroundings: &mut Surroundings<'_>,
    ) {
        if std::mem::take(&mut self.redescribe) {
            (
                surroundings.project,
                surroundings.default_policy,
                surroundings.chains,
            ) = host.describe_project();
        }
    }

    pub(in crate::tui::run) fn read_routing(&mut self, host: &mut impl Host, state: &RuntimeState) {
        match host.routing(state) {
            Ok(view) => self.routing.show(view),
            Err(error) => self
                .routing
                .set_notice(format!("Could not read the settings: {error:#}")),
        }
    }

    pub(in crate::tui::run) fn route(
        &mut self,
        host: &mut impl Host,
        state: &RuntimeState,
        change: &RoutingChange,
    ) {
        let saved = match host.set_routing(change.clone()) {
            Ok(()) => {
                self.routing.saved(change);
                self.routing.set_notice(change.saved_notice());
                self.redescribe = true;
                true
            }
            Err(error) => {
                self.routing
                    .set_notice(format!("Could not save: {error:#}"));
                false
            }
        };
        // What is on disk is shown, saved or not.
        self.read_routing(host, state);
        if let (true, RoutingChange::SaveChain { name, .. }) = (saved, change) {
            self.routing.select_chain(name);
        }
    }
}
