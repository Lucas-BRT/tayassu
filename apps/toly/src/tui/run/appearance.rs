//! How the interface looks and moves.

use crate::tui::theme::Theme;
use std::ffi::OsString;
use toly_mascot::{Appearance, Mascot, Motion};
use toly_store::{AnimationSetting, AppConfig, MascotSetting, RefreshSettings, SetupProgress};

/// Spinner shown while a probe runs.
pub(in crate::tui::run) const SPINNER: &[char] = &['|', '/', '-', '\\'];

/// How the interface looks and what input it takes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UiOptions {
    pub(in crate::tui::run) theme: Theme,
    motion: Motion,
    pub(in crate::tui::run) mouse: bool,
    pub(in crate::tui::run) refresh: RefreshSettings,
    appearance: Appearance,
    /// Nothing is set up yet, so the interface opens on the setup.
    pub(in crate::tui::run) first_run: bool,
    /// Whether the optional side-by-side telemetry panel starts open in Account Details.
    pub(in crate::tui::run) telemetry_panel: bool,
}

impl UiOptions {
    /// Combines the settings of `config` with what the environment says about the terminal.
    pub(crate) fn resolve(
        config: &AppConfig,
        env: impl Fn(&str) -> Option<OsString> + Copy,
    ) -> Self {
        let chosen = match config.animations {
            AnimationSetting::Auto => None,
            AnimationSetting::Full => Some(Motion::Full),
            AnimationSetting::Reduced => Some(Motion::Reduced),
            AnimationSetting::Off => Some(Motion::Off),
        };
        Self {
            theme: Theme::resolve(config.theme, env),
            motion: Motion::resolve(chosen, env),
            mouse: config.mouse,
            refresh: config.refresh,
            appearance: match config.mascot {
                MascotSetting::Armadillo => Appearance::Armadillo,
                MascotSetting::Text => Appearance::TextOnly,
            },
            first_run: config.accounts.is_empty() && config.setup == SetupProgress::Pending,
            telemetry_panel: config.telemetry_panel,
        }
    }

    pub(in crate::tui::run) fn mascot(&self) -> Mascot {
        let mut mascot = Mascot::new(self.motion, self.theme.color_mode());
        mascot.appearance = self.appearance;
        mascot
    }
}
