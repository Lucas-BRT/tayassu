//! Drawing the screen that is shown.

use crate::tui::EVENT_POLL_MS;
use crate::tui::accounts::AccountsFrame;
use crate::tui::doctor::DoctorFrame;
use crate::tui::home::HomeFrame;
use crate::tui::maintenance::MaintenanceFrame;
use crate::tui::options::view::{DryRunFrame, OptionsFrame};
use crate::tui::routing::RoutingFrame;
use crate::tui::run::Interface;
use crate::tui::run::screen::{Screen, Shown};
use crate::tui::sessions::SessionsFrame;
use crate::tui::settings::SettingsFrame;
use crate::tui::telemetry::TelemetryFrame;
use crate::tui::view::{fits_minimum, render_backdrop};
use crate::tui::welcome::WelcomeFrame;
use anyhow::Result;
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::Rect;
use std::time::Duration;

impl Interface {
    /// Draws the open screen and returns how long it may stay as it is.
    pub(in crate::tui::run) fn draw(
        &self,
        terminal: &mut Terminal<impl Backend>,
        shown: Shown<'_>,
        elapsed: Duration,
    ) -> Result<(Rect, Duration)> {
        let status = Some(self.status.as_str()).filter(|text| !text.is_empty());
        let home = HomeFrame {
            state: &self.home,
            model: shown.model,
            theme: &self.theme,
            mascot: self.mascot,
            project: &shown.surroundings.project,
            status,
            elapsed,
        };
        let accounts = AccountsFrame {
            state: &self.accounts,
            data: shown.data,
            theme: &self.theme,
            probed: shown.probed,
            profile: shown.profile,
            status,
            telemetry: Some(&self.account_telemetry),
        };
        let area = terminal
            .draw(|frame| {
                if !render_backdrop(frame, &self.theme) {
                    return;
                }
                match (self.screen, &self.ended) {
                    (Screen::Accounts, _) => accounts.render(frame, frame.area()),
                    (Screen::Settings, _) => SettingsFrame {
                        state: &self.settings,
                        theme: &self.theme,
                    }
                    .render(frame, frame.area()),
                    (Screen::Doctor, _) => DoctorFrame {
                        state: &self.doctor,
                        theme: &self.theme,
                    }
                    .render(frame, frame.area()),
                    (Screen::Maintenance, _) => MaintenanceFrame {
                        state: &self.maintenance,
                        theme: &self.theme,
                        version: env!("CARGO_PKG_VERSION"),
                    }
                    .render(frame, frame.area()),
                    (Screen::Welcome, _) => WelcomeFrame {
                        state: &self.welcome,
                        theme: &self.theme,
                        mascot: self.mascot,
                        elapsed,
                    }
                    .render(frame, frame.area()),
                    (Screen::Routing, _) => RoutingFrame {
                        state: &self.routing,
                        theme: &self.theme,
                    }
                    .render(frame, frame.area()),
                    (Screen::Sessions, _) => SessionsFrame {
                        state: &self.sessions,
                        theme: &self.theme,
                    }
                    .render(frame, frame.area()),
                    (Screen::Telemetry, _) => TelemetryFrame {
                        state: &self.telemetry,
                        theme: &self.theme,
                    }
                    .render(frame, frame.area()),
                    (Screen::Summary, Some(ended)) => {
                        self.summary(ended, shown, elapsed).render(frame);
                    }
                    (Screen::Options | Screen::DryRun, _) => self.render_options(frame, shown),
                    (Screen::Home | Screen::Summary, _) => home.render(frame, frame.area()),
                }
            })
            .map_err(|error| anyhow::anyhow!("failed to draw TUI frame: {error}"))?
            .area;
        let idle = Duration::from_millis(EVENT_POLL_MS);
        let wait = Some(self.screen)
            .filter(|&screen| screen == Screen::Home && fits_minimum(area))
            .and_then(|_| home.next_change())
            .map_or(idle, |change| change.min(idle));
        Ok((area, wait))
    }

    fn render_options(&self, frame: &mut ratatui::Frame<'_>, shown: Shown<'_>) {
        if self.screen == Screen::DryRun {
            DryRunFrame {
                theme: &self.theme,
                rows: &self.dry_run.rows,
                scroll: self.dry_run.scroll,
                back: self.dry_run.back,
            }
            .render(frame);
        } else if let (Some(state), Some(preview)) = (&self.options, shown.preview) {
            OptionsFrame {
                state,
                data: shown.options_data(),
                theme: &self.theme,
                plan: &preview.plan,
                default_policy: &shown.surroundings.default_policy,
                now: shown.data.now,
            }
            .render(frame);
        }
    }
}
