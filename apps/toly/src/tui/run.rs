//! The event loop of the dashboard.

mod accounts;
mod appearance;
mod draw;
mod feed;
mod host;
mod keys;
mod maintenance;
mod preferences;
mod screen;
mod sessions;
#[cfg(test)]
mod tests;

pub(crate) use appearance::UiOptions;
pub(crate) use host::{Host, ReleaseCheckJob, Surroundings};

use crate::ops::release::ReleaseCheck;
use crate::tui::accounts::{AccountsData, AccountsState};
use crate::tui::doctor::DoctorState;
use crate::tui::home::{HomeData, HomeModel, HomeState};
use crate::tui::launch::flow::Handoff;
use crate::tui::maintenance::MaintenanceState;
use crate::tui::options::{DryRunState, OptionsState};
use crate::tui::routing::RoutingState;
use crate::tui::run::feed::Feed;
use crate::tui::run::screen::{Ended, Preview, Screen, Shown, Step, is_quit, key_of};
use crate::tui::settings::SettingsState;
use crate::tui::terminal::TerminalGuard;
use crate::tui::theme::Theme;
use crate::tui::view::fits_minimum;
use crate::tui::welcome::WelcomeState;
use anyhow::Context;
use anyhow::Result;
use chrono::Utc;
use crossterm::event;
use std::sync::mpsc::Receiver;
use std::time::Instant;
use toly_core::AccountConfig;
use toly_mascot::Mascot;
use toly_store::RuntimeState;

/// The open screen and what each screen remembers.
struct Interface {
    screen: Screen,
    theme: Theme,
    /// Progress or result of a probe.
    status: String,
    home: HomeState,
    routing: RoutingState,
    settings: SettingsState,
    doctor: DoctorState,
    maintenance: MaintenanceState,
    welcome: WelcomeState,
    /// The release search that has not ended.
    searching: Option<Receiver<Result<ReleaseCheck, String>>>,
    /// A saved preference changed how the interface looks or behaves.
    restyled: Option<UiOptions>,
    /// The settings behind [`Surroundings`] changed.
    redescribe: bool,
    accounts: AccountsState,
    /// The choices of the options screen, while it or the dry run is open.
    options: Option<OptionsState>,
    dry_run: DryRunState,
    mascot: Mascot,
    /// The last run, until the next one.
    ended: Option<Ended>,
}

impl Interface {
    fn new(options: UiOptions) -> Self {
        Self {
            screen: if options.first_run {
                Screen::Welcome
            } else {
                Screen::Home
            },
            welcome: WelcomeState::start(),
            theme: options.theme,
            status: String::new(),
            home: HomeState::default(),
            accounts: AccountsState::default(),
            routing: RoutingState::default(),
            settings: SettingsState::default(),
            restyled: None,
            doctor: DoctorState::default(),
            maintenance: MaintenanceState::default(),
            searching: None,
            redescribe: false,
            options: None,
            dry_run: DryRunState::default(),
            mascot: options.mascot(),
            ended: None,
        }
    }
}

/// Runs the interactive interface until the user quits. Agents and logins take the
/// terminal for as long as they run.
///
/// # Errors
///
/// Returns an error if terminal initialization, drawing, or event polling fails.
pub(crate) fn run(
    host: &mut impl Host,
    surroundings: &Surroundings<'_>,
    runtime_state: &mut RuntimeState,
    options: UiOptions,
) -> Result<()> {
    let mut guard = TerminalGuard::enter(options.mouse)?;
    let mut interface = Interface::new(options);
    let opened = Instant::now();
    let mut feed = Feed::new(surroundings.state_file, options.refresh);
    let mut surroundings = surroundings.clone();

    loop {
        if crate::run::session::INTERRUPTS.pending() {
            break;
        }
        interface.receive_release();
        interface.restyle(&mut guard, &mut feed)?;
        interface.describe(host, &mut surroundings);
        feed.sync(runtime_state, &mut interface.status);
        let now = Utc::now();
        let elapsed = opened.elapsed();
        feed.refresh(host, runtime_state, now);
        if let Some(probe) = &feed.pending {
            interface.show_probe(probe, now);
        }
        let routes = host.routes(runtime_state);
        let probed = feed.pending.as_ref().map(|probe| &probe.done);
        let data = AccountsData {
            accounts: host.accounts(),
            statuses: &runtime_state.statuses,
            now,
        };
        let model = HomeModel::new(HomeData {
            accounts: data.accounts,
            statuses: data.statuses,
            routes: &routes,
            probed,
            update: surroundings.update.as_deref(),
            now,
        });
        interface.home.clamp(&model, elapsed);
        let profile = |account: &AccountConfig| host.profile_of(account);
        let preview = interface
            .options
            .as_ref()
            .filter(|_| matches!(interface.screen, Screen::Options | Screen::DryRun))
            .map(|options| Preview::new(options, host, runtime_state));
        let shown = Shown {
            surroundings: &surroundings,
            routes: &routes,
            preview: preview.as_ref(),
            model: &model,
            data,
            probed,
            profile: &profile,
        };
        let (area, wait) = interface.draw(&mut guard.terminal, shown, elapsed)?;

        if !event::poll(wait).context("failed to poll terminal events")? {
            continue;
        }
        let Some((code, modifiers)) =
            key_of(&event::read().context("failed to read terminal event")?)
        else {
            continue;
        };
        // Nothing but quitting may act on a screen the user cannot see.
        if !fits_minimum(area) {
            if is_quit(code, modifiers) {
                break;
            }
            continue;
        }
        match interface.on_key(code, modifiers, shown, opened.elapsed()) {
            Step::Stay => {}
            Step::Quit => break,
            Step::Update(tag) => {
                if interface.update(&mut guard, host, &tag)? {
                    break;
                }
            }
            Step::Launch(launch) => {
                let (asked, request) = *launch;
                let handoff = Handoff::planned(host, runtime_state, asked, request);
                interface.launch(&mut guard, host, &mut feed, runtime_state, handoff)?;
            }
            Step::Login(account) => {
                interface.sign_in(&mut guard, host, &mut feed, runtime_state, &account)?;
            }
            Step::Probe => {
                if feed.probe(host, None, runtime_state) {
                    "Probing all accounts...".clone_into(&mut interface.status);
                }
            }
            Step::Manage(change) => interface.manage(host, runtime_state, change),
            Step::Add(addition) => {
                interface.add(&mut guard, host, &mut feed, runtime_state, *addition)?;
            }
        }
    }

    Ok(())
}
