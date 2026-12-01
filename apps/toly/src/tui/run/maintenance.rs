//! The first run, updates and the check of the installation.

use crate::doctor::{CheckItem, CheckLevel};
use crate::tui::launch::flow::take_back;
use crate::tui::run::Interface;
use crate::tui::run::host::Host;
use crate::tui::run::screen::Screen;
use crate::tui::settings::PreferenceChange;
use crate::tui::terminal::TerminalGuard;
use crate::tui::welcome::WelcomeEffect;
use anyhow::Result;
use std::sync::mpsc::{TryRecvError, channel};
use toly_store::MascotSetting;

impl Interface {
    /// Does what a step of the first run asks for.
    pub(in crate::tui::run) fn set_up(&mut self, host: &mut impl Host, effect: WelcomeEffect) {
        match effect {
            WelcomeEffect::Choose { text_only } => {
                let mascot = if text_only {
                    MascotSetting::Text
                } else {
                    MascotSetting::Armadillo
                };
                match host.set_preference(PreferenceChange::Mascot(mascot)) {
                    Ok(options) => {
                        self.mascot = options.mascot();
                        self.welcome.go_to_import();
                        self.welcome.found(host.import_candidates());
                    }
                    Err(error) => self
                        .welcome
                        .set_notice(format!("Could not save: {error:#}")),
                }
            }
            WelcomeEffect::ReadImport => self.welcome.found(host.import_candidates()),
            WelcomeEffect::Import(providers) => match host.import(providers) {
                Ok(imported) => self.welcome.imported(imported),
                Err(error) => {
                    // What was imported before the failure is listed as registered now.
                    self.welcome.found(host.import_candidates());
                    self.welcome
                        .set_notice(format!("Could not import: {error:#}"));
                }
            },
            WelcomeEffect::Finish => {
                self.screen = Screen::Home;
                if let Err(error) = host.finish_setup() {
                    self.home
                        .set_notice(format!("The setup will open again: {error:#}"));
                }
            }
            WelcomeEffect::None | WelcomeEffect::Quit => {}
        }
    }

    pub(in crate::tui::run) fn search_release(&mut self, host: &impl Host) {
        let job = host.release_check_job();
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            // Nobody may be waiting for it anymore.
            let _ = sender.send(job().map_err(|error| format!("{error:#}")));
        });
        self.searching = Some(receiver);
    }

    /// Takes in the release search once it ends.
    pub(in crate::tui::run) fn receive_release(&mut self) {
        let Some(searching) = &self.searching else {
            return;
        };
        let found = match searching.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("the search stopped".to_owned()),
        };
        self.searching = None;
        self.maintenance.searched(found);
    }

    /// Updates toly on the shell screen. `true` when the interface has to close, because
    /// the program behind it was replaced.
    pub(in crate::tui::run) fn update(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        tag: &str,
    ) -> Result<bool> {
        guard.release();
        let outcome = host.update(tag);
        if outcome.replaced {
            // What it printed stays on the shell screen, with what went wrong after it.
            if let Err(error) = outcome.result {
                crate::notice::tell(format_args!(
                    "toly was replaced, but the update did not finish: {error:#}"
                ));
            }
            return Ok(true);
        }
        take_back(guard)?;
        self.maintenance.set_notice(match outcome.result {
            Ok(()) => "Nothing was replaced.".to_owned(),
            Err(error) => format!("Could not update: {error:#}"),
        });
        Ok(false)
    }

    pub(in crate::tui::run) fn check(&mut self, host: &mut impl Host) {
        match host.doctor() {
            Ok(findings) => self.doctor.show(findings),
            Err(error) => self.doctor.show(vec![CheckItem {
                level: CheckLevel::Error,
                subject: "config".to_owned(),
                message: format!("The checks could not run: {error:#}"),
                advice: None,
            }]),
        }
    }
}
