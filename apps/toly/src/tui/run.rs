//! The `toly dash` event loop.

use super::EVENT_POLL_MS;
use super::home::{Departure, HomeData, HomeEffect, HomeFrame, HomeModel, HomeState};
use super::probe::{PendingProbe, sync_dashboard_state};
use super::state::{DashAction, DashboardState, FilterMode};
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
use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use toly_core::{AccountConfig, AccountId, AccountStatus};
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

/// What the interface shows besides the runtime state.
pub(crate) struct Surroundings<'a> {
    pub(crate) accounts: &'a [AccountConfig],
    pub(crate) state_file: &'a Path,
    /// The line naming the project and its routing policy.
    pub(crate) project: String,
    /// A newer release known from the last update check.
    pub(crate) update: Option<String>,
    /// The agents of the project, the recommended one first, for a runtime state.
    pub(crate) routes: &'a dyn Fn(&RuntimeState) -> Vec<AgentRoute>,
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
    ClearCooldowns(AccountId),
    Quit,
    Leave(Departure),
}

/// What one frame shows, and what its keys act on.
#[derive(Clone, Copy)]
struct Shown<'a> {
    model: &'a HomeModel,
    accounts: &'a [AccountConfig],
    statuses: &'a [AccountStatus],
}

/// The open screen and what each screen remembers.
struct Interface {
    screen: Screen,
    ui: DashboardState,
    home: HomeState,
    mascot: Mascot,
}

impl Interface {
    fn new(options: UiOptions) -> Self {
        Self {
            screen: Screen::Home,
            ui: DashboardState {
                theme: options.theme,
                status_message: String::new(),
                ..DashboardState::default()
            },
            home: HomeState::default(),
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
        let home = HomeFrame {
            state: &self.home,
            model: shown.model,
            theme: &self.ui.theme,
            mascot: self.mascot,
            project,
            status: Some(self.ui.status_message.as_str()).filter(|text| !text.is_empty()),
            elapsed,
        };
        let area = terminal
            .draw(|frame| {
                if !render_backdrop(frame, &self.ui.theme) {
                    return;
                }
                match self.screen {
                    Screen::Home => home.render(frame, frame.area()),
                    Screen::Accounts => {
                        self.ui
                            .render_accounts(frame, shown.accounts, shown.statuses, Utc::now());
                    }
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
                        self.ui
                            .open_accounts(account.as_ref(), shown.accounts, shown.statuses);
                        self.screen = Screen::Accounts;
                        Step::Stay
                    }
                    HomeEffect::Leave(departure) => Step::Leave(departure),
                }
            }
            Screen::Accounts => self.on_accounts_key(code, modifiers, shown),
        }
    }

    fn on_accounts_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        shown: Shown<'_>,
    ) -> Step {
        let visible = self
            .ui
            .visible_accounts(shown.accounts, shown.statuses, Utc::now());
        match self.ui.handle_key(code, modifiers, visible.len()) {
            DashAction::None => Step::Stay,
            DashAction::NextProvider => {
                self.ui.next_provider(shown.accounts);
                Step::Stay
            }
            DashAction::Back => {
                self.screen = Screen::Home;
                Step::Stay
            }
            DashAction::Quit => Step::Quit,
            DashAction::ProbeAll => Step::Probe,
            DashAction::ClearSelectedCooldowns => self
                .ui
                .selected_visible_account(&visible)
                .map_or(Step::Stay, |account| {
                    Step::ClearCooldowns(account.id.clone())
                }),
        }
    }

    /// Shows the progress of a running probe, with a spinner that follows the clock.
    fn show_probe(&mut self, probe: &PendingProbe, now: DateTime<Utc>) {
        let tick =
            usize::try_from(now.timestamp_millis().unsigned_abs() / EVENT_POLL_MS).unwrap_or(0);
        self.ui
            .set_status(probe.status_line(SPINNER[tick % SPINNER.len()]));
    }
}

impl DashboardState {
    /// Opens the accounts screen, on `account` when one is named.
    fn open_accounts(
        &mut self,
        account: Option<&AccountId>,
        accounts: &[AccountConfig],
        statuses: &[AccountStatus],
    ) {
        let Some(account) = account else {
            return;
        };
        // Every account must be listed for the named one to be among them.
        self.filter_mode = FilterMode::All;
        self.provider_filter = None;
        self.detail_scroll = 0;
        self.scope_index = 0;
        let visible = self.visible_accounts(accounts, statuses, Utc::now());
        if let Some(index) = visible.iter().position(|entry| &entry.id == account) {
            self.selected = index;
        }
    }

    fn next_provider(&mut self, accounts: &[AccountConfig]) {
        let mut providers: Vec<_> = accounts.iter().map(|account| account.provider).collect();
        providers.sort_unstable_by_key(|kind| kind.as_str());
        providers.dedup();
        let next = providers
            .iter()
            .position(|kind| Some(*kind) == self.provider_filter)
            .map_or(0, |index| index + 1);
        self.provider_filter = providers.get(next).copied();
        self.selected = 0;
        self.detail_scroll = 0;
        self.scope_index = 0;
    }
}

/// Runs the interactive interface until the user quits or asks for something that needs
/// the terminal, which is returned to be done after the screen is restored.
///
/// # Errors
///
/// Returns an error if terminal initialization, drawing, or event polling fails.
pub(crate) fn run<FProbe, FClear>(
    surroundings: &Surroundings<'_>,
    runtime_state: &mut RuntimeState,
    options: UiOptions,
    on_probe_all: FProbe,
    mut on_clear_cooldowns: FClear,
) -> Result<Option<Departure>>
where
    FProbe: Fn(&mut RuntimeState, &mut dyn FnMut(&ProbeProgress<'_>)) -> Result<String>
        + Send
        + Sync
        + 'static,
    FClear: FnMut(&mut RuntimeState, &AccountId) -> Result<String>,
{
    let accounts = surroundings.accounts;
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
            &mut interface.ui,
        );
        let now = Utc::now();
        let elapsed = opened.elapsed();
        if let Some(probe) = &pending {
            interface.show_probe(probe, now);
        }
        let visible = interface
            .ui
            .visible_accounts(accounts, &runtime_state.statuses, now);
        interface.ui.clamp_selection(visible.len());
        let routes = (surroundings.routes)(runtime_state);
        let model = HomeModel::new(HomeData {
            accounts,
            statuses: &runtime_state.statuses,
            routes: &routes,
            probed: pending.as_ref().map(|probe| &probe.done),
            update: surroundings.update.as_deref(),
            now,
        });
        interface.home.clamp(&model, elapsed);
        let shown = Shown {
            model: &model,
            accounts,
            statuses: &runtime_state.statuses,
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
        let at = opened.elapsed();
        let step = interface.on_key(code, modifiers, shown, at);
        match step {
            Step::Stay => {}
            Step::Quit => break,
            Step::Leave(departure) => return Ok(Some(departure)),
            Step::Probe if pending.is_some() => {
                interface.ui.set_status("Probe already in progress");
            }
            Step::Probe => {
                interface.ui.set_status("Probing all accounts...");
                pending = Some(PendingProbe::start(
                    Arc::clone(&probe),
                    runtime_state.clone(),
                ));
            }
            Step::ClearCooldowns(_) if pending.is_some() => {
                interface
                    .ui
                    .set_status("Wait for probe to finish before clearing cooldowns");
            }
            Step::ClearCooldowns(account) => match on_clear_cooldowns(runtime_state, &account) {
                Ok(summary) => {
                    last_seen_mtime = std::fs::metadata(state_file)
                        .and_then(|m| m.modified())
                        .ok();
                    interface.ui.set_status(summary);
                }
                Err(err) => interface.ui.set_status(format!("Clear error: {err}")),
            },
        }
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::state::SortMode;
    use toly_core::{ProbeFailure, ProviderKind};

    #[test]
    fn an_account_opened_by_name_is_selected_in_the_current_order() {
        let accounts: Vec<AccountConfig> = ["first", "second"]
            .into_iter()
            .map(|id| AccountConfig::new(id.parse().expect("id"), ProviderKind::Codex, id))
            .collect();
        // Sorting by state moves the account that needs a login to the top.
        let mut logged_out = AccountStatus::empty(accounts[1].id.clone());
        logged_out.last_probe_error = Some(ProbeFailure::authentication("login expired"));
        let statuses = [logged_out];
        let mut ui = DashboardState {
            sort_mode: SortMode::State,
            ..DashboardState::default()
        };

        ui.open_accounts(Some(&accounts[1].id), &accounts, &statuses);

        let visible = ui.visible_accounts(&accounts, &statuses, Utc::now());
        assert_eq!(
            ui.selected_visible_account(&visible).map(|a| &a.id),
            Some(&accounts[1].id)
        );
    }
}
