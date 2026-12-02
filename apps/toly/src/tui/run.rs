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
pub(crate) use host::{Host, ReleaseCheckJob, SessionsJob, Surroundings};

use crate::ops::release::ReleaseCheck;
use crate::ops::sessions::{SessionFilter, SessionScanReport};
use crate::tui::accounts::{AccountsData, AccountsState};
use crate::tui::doctor::DoctorState;
use crate::tui::home::{HomeData, HomeModel, HomeState};
use crate::tui::launch::flow::Handoff;
use crate::tui::maintenance::MaintenanceState;
use crate::tui::options::{DryRunState, OptionsState};
use crate::tui::routing::RoutingState;
use crate::tui::run::feed::Feed;
use crate::tui::run::screen::{Ended, Preview, Screen, Shown, Step, is_quit, key_of};
use crate::tui::sessions::SessionsState;
use crate::tui::settings::SettingsState;
use crate::tui::telemetry::TelemetryState;
use crate::tui::terminal::TerminalGuard;
use crate::tui::theme::Theme;
use crate::tui::view::fits_minimum;
use crate::tui::welcome::WelcomeState;
use anyhow::Context;
use anyhow::Result;
use chrono::Utc;
use crossterm::event;
use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;
use std::time::Instant;
use toly_core::{AccountConfig, AccountId, AccountTelemetrySummary};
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
    sessions: SessionsState,
    sessions_job: Option<Receiver<SessionScanReport>>,
    telemetry: TelemetryState,
    account_telemetry: BTreeMap<AccountId, AccountTelemetrySummary>,
    cwd: std::path::PathBuf,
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
    fn new(options: UiOptions, cwd: std::path::PathBuf) -> Self {
        let mut accounts = AccountsState::default();
        accounts.set_show_telemetry(options.telemetry_panel);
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
            accounts,
            routing: RoutingState::default(),
            settings: SettingsState::default(),
            restyled: None,
            doctor: DoctorState::default(),
            maintenance: MaintenanceState::default(),
            sessions: SessionsState::default(),
            sessions_job: None,
            telemetry: TelemetryState::default(),
            account_telemetry: BTreeMap::new(),
            cwd,
            searching: None,
            redescribe: false,
            options: None,
            dry_run: DryRunState::default(),
            mascot: options.mascot(),
            ended: None,
        }
    }
    fn start_sessions_job(&mut self, host: &impl Host, state: &RuntimeState) {
        let job = host.sessions_job(state, self.sessions.filter());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(job());
        });
        self.sessions_job = Some(rx);
    }

    fn load_telemetry(&mut self, host: &mut impl Host, focus: Option<&AccountId>) {
        if let Ok(prefs) = host.preferences() {
            self.telemetry.set_autocompact_mode(prefs.autocompact_mode);
        }
        let summaries = host.account_telemetry(None);
        for item in &summaries {
            self.account_telemetry
                .insert(item.account_id.clone(), item.clone());
        }
        self.telemetry.set_summaries(summaries, focus);
    }

    fn receive_sessions(&mut self) {
        let Some(rx) = &self.sessions_job else {
            return;
        };
        if let Ok(report) = rx.try_recv() {
            self.sessions.set_report(report);
            self.sessions_job = None;
        }
    }
}

fn init_interface(
    host: &impl Host,
    runtime_state: &RuntimeState,
    options: UiOptions,
    initial_sessions: Option<InitialSessions>,
) -> Interface {
    let cwd = host.cwd().to_path_buf();
    let mut interface = Interface::new(options, cwd.clone());
    if let Some(initial) = initial_sessions {
        interface.screen = Screen::Sessions;
        interface
            .sessions
            .open_with(cwd, initial.filter, initial.extra_args);
        interface.start_sessions_job(host, runtime_state);
    }
    interface
}

/// Initial filter and trailing args when opening directly on the sessions browser.
pub(crate) struct InitialSessions {
    pub(crate) filter: SessionFilter,
    pub(crate) extra_args: Vec<String>,
}

/// Runs the interactive interface, optionally starting on the sessions browser.
///
/// # Errors
///
/// Returns an error if terminal initialization, drawing, or event polling fails.
pub(crate) fn run_with_sessions(
    host: &mut impl Host,
    surroundings: &Surroundings<'_>,
    runtime_state: &mut RuntimeState,
    options: UiOptions,
    initial_sessions: Option<InitialSessions>,
) -> Result<()> {
    let mut guard = TerminalGuard::enter(options.mouse)?;
    let mut interface = init_interface(host, runtime_state, options, initial_sessions);
    let opened = Instant::now();
    let mut feed = Feed::new(surroundings.state_file, options.refresh);
    let mut surroundings = surroundings.clone();

    loop {
        if crate::run::session::INTERRUPTS.pending() {
            break;
        }
        interface.receive_release();
        interface.receive_sessions();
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
            Step::LoadSessions => interface.start_sessions_job(host, runtime_state),
            Step::LoadTelemetry(focus) => interface.load_telemetry(host, focus.as_ref()),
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
