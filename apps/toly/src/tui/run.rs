//! The `toly dash` event loop.

use super::EVENT_POLL_MS;
use super::accounts::{AccountsData, AccountsEffect, AccountsFrame, AccountsState};
use super::home::{Departure, HomeData, HomeEffect, HomeFrame, HomeModel, HomeState};
use super::probe::{PendingProbe, sync_dashboard_state};
use super::terminal::TerminalGuard;
use super::theme::Theme;
use super::view::{fits_minimum, render_backdrop};
use crate::agents::AgentRoute;
use crate::probing::ProbeProgress;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::Rect;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use toly_core::{AccountConfig, AccountId};
use toly_mascot::{Mascot, Motion};
use toly_store::RuntimeState;
use toly_store::{AnimationSetting, AppConfig};

/// Spinner shown while a probe runs.
const SPINNER: &[char] = &['|', '/', '-', '\\'];

/// How the interface looks and what input it takes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UiOptions {
    theme: Theme,
    motion: Motion,
    mouse: bool,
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
        }
    }
}

/// What the interface asks of the program around it.
pub(crate) trait Host {
    /// The configured accounts.
    fn accounts(&self) -> &[AccountConfig];

    /// The agents of the project, the recommended one first, for a runtime state.
    fn routes(&self, state: &RuntimeState) -> Vec<AgentRoute>;

    /// Includes an account in routing or takes it out, saving the configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read or saved.
    fn set_enabled(&mut self, account: &AccountId, enabled: bool) -> Result<()>;

    /// Where the profile of `account` is.
    fn profile_of(&self, account: &AccountConfig) -> String;
}

/// What the interface shows that does not change while it is open.
pub(crate) struct Surroundings<'a> {
    pub(crate) state_file: &'a Path,
    /// The line naming the project and its routing policy.
    pub(crate) project: String,
    /// A newer release known from the last update check.
    pub(crate) update: Option<String>,
}

/// The key a terminal event stands for. The wheel moves the selection like the arrows.
fn key_of(event: &Event) -> Option<(KeyCode, KeyModifiers)> {
    match event {
        Event::Key(key) if key.kind == KeyEventKind::Press => Some((key.code, key.modifiers)),
        Event::Mouse(mouse) => match mouse.kind {
            MouseEventKind::ScrollDown => Some((KeyCode::Down, KeyModifiers::NONE)),
            MouseEventKind::ScrollUp => Some((KeyCode::Up, KeyModifiers::NONE)),
            _ => None,
        },
        _ => None,
    }
}

fn is_quit(code: KeyCode, modifiers: KeyModifiers) -> bool {
    matches!(code, KeyCode::Char('q') | KeyCode::Esc)
        || (code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL))
}

/// Which screen is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Home,
    Accounts,
}

/// What a key asks of the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Stay,
    Probe,
    SetEnabled(AccountId, bool),
    Quit,
    Leave(Departure),
}

/// What one frame shows, and what its keys act on.
#[derive(Clone, Copy)]
struct Shown<'a> {
    model: &'a HomeModel,
    data: AccountsData<'a>,
    probed: Option<&'a HashSet<AccountId>>,
    profile: &'a dyn Fn(&AccountConfig) -> String,
}

/// The open screen and what each screen remembers.
struct Interface {
    screen: Screen,
    theme: Theme,
    /// Progress or result of a probe.
    status: String,
    home: HomeState,
    accounts: AccountsState,
    mascot: Mascot,
}

impl Interface {
    fn new(options: UiOptions) -> Self {
        Self {
            screen: Screen::Home,
            theme: options.theme,
            status: String::new(),
            home: HomeState::default(),
            accounts: AccountsState::default(),
            mascot: Mascot::new(options.motion, options.theme.color_mode()),
        }
    }

    /// Draws the open screen and returns how long it may stay as it is.
    fn draw(
        &self,
        terminal: &mut Terminal<impl Backend>,
        shown: Shown<'_>,
        project: &str,
        elapsed: Duration,
    ) -> Result<(Rect, Duration)> {
        let status = Some(self.status.as_str()).filter(|text| !text.is_empty());
        let home = HomeFrame {
            state: &self.home,
            model: shown.model,
            theme: &self.theme,
            mascot: self.mascot,
            project,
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
        };
        let area = terminal
            .draw(|frame| {
                if !render_backdrop(frame, &self.theme) {
                    return;
                }
                match self.screen {
                    Screen::Home => home.render(frame, frame.area()),
                    Screen::Accounts => accounts.render(frame, frame.area()),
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

    fn on_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        shown: Shown<'_>,
        elapsed: Duration,
    ) -> Step {
        match self.screen {
            Screen::Home => {
                let animate = self.mascot.motion.animates();
                match self
                    .home
                    .handle_key(code, modifiers, shown.model, elapsed, animate)
                {
                    HomeEffect::None => Step::Stay,
                    HomeEffect::Quit => Step::Quit,
                    HomeEffect::Probe => Step::Probe,
                    HomeEffect::Accounts(account) => {
                        self.accounts.open(account);
                        self.screen = Screen::Accounts;
                        Step::Stay
                    }
                    HomeEffect::Leave(departure) => Step::Leave(departure),
                }
            }
            Screen::Accounts => match self.accounts.handle_key(code, modifiers, shown.data) {
                AccountsEffect::None => Step::Stay,
                AccountsEffect::Back => {
                    self.screen = Screen::Home;
                    Step::Stay
                }
                AccountsEffect::Quit => Step::Quit,
                AccountsEffect::Probe => {
                    self.accounts.show_progress();
                    Step::Probe
                }
                AccountsEffect::Login(account) => Step::Leave(Departure::Login(account)),
                AccountsEffect::SetEnabled(account, enabled) => Step::SetEnabled(account, enabled),
            },
        }
    }

    /// Shows the progress of a running probe, with a spinner that follows the clock.
    fn show_probe(&mut self, probe: &PendingProbe, now: DateTime<Utc>) {
        let tick =
            usize::try_from(now.timestamp_millis().unsigned_abs() / EVENT_POLL_MS).unwrap_or(0);
        self.status = probe.status_line(SPINNER[tick % SPINNER.len()]);
    }

    fn after_toggle(&mut self, account: &AccountId, enabled: bool, result: Result<()>) {
        self.accounts.set_notice(match result {
            Ok(()) if enabled => format!("Enabled account '{account}'"),
            Ok(()) => format!("Disabled account '{account}'"),
            Err(error) => format!("Could not save: {error:#}"),
        });
    }
}

/// Runs the interactive interface until the user quits or asks for something that needs
/// the terminal, which is returned to be done after the screen is restored.
///
/// # Errors
///
/// Returns an error if terminal initialization, drawing, or event polling fails.
pub(crate) fn run<FProbe>(
    host: &mut impl Host,
    surroundings: &Surroundings<'_>,
    runtime_state: &mut RuntimeState,
    options: UiOptions,
    on_probe_all: FProbe,
) -> Result<Option<Departure>>
where
    FProbe: Fn(&mut RuntimeState, &mut dyn FnMut(&ProbeProgress<'_>)) -> Result<String>
        + Send
        + Sync
        + 'static,
{
    let state_file = surroundings.state_file;
    let mut guard = TerminalGuard::enter(options.mouse)?;
    let mut interface = Interface::new(options);
    let opened = Instant::now();
    let probe = Arc::new(on_probe_all);
    let mut pending: Option<PendingProbe> = None;
    let mut last_seen_mtime = std::fs::metadata(state_file)
        .and_then(|m| m.modified())
        .ok();

    loop {
        if crate::session::INTERRUPTS.pending() {
            break;
        }
        sync_dashboard_state(
            &mut pending,
            runtime_state,
            state_file,
            &mut last_seen_mtime,
            &mut interface.status,
        );
        let now = Utc::now();
        let elapsed = opened.elapsed();
        if let Some(probe) = &pending {
            interface.show_probe(probe, now);
        }
        let routes = host.routes(runtime_state);
        let probed = pending.as_ref().map(|probe| &probe.done);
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
        let shown = Shown {
            model: &model,
            data,
            probed,
            profile: &profile,
        };
        let (area, wait) =
            interface.draw(&mut guard.terminal, shown, &surroundings.project, elapsed)?;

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
            Step::Leave(departure) => return Ok(Some(departure)),
            Step::Probe if pending.is_some() => {}
            Step::Probe => {
                "Probing all accounts...".clone_into(&mut interface.status);
                pending = Some(PendingProbe::start(
                    Arc::clone(&probe),
                    runtime_state.clone(),
                ));
            }
            Step::SetEnabled(account, enabled) => {
                let result = host.set_enabled(&account, enabled);
                interface.after_toggle(&account, enabled, result);
            }
        }
    }

    Ok(None)
}
