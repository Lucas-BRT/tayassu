//! The `tayassu dash` event loop.

use super::EVENT_POLL_MS;
use super::mascot::Mascot;
use super::probe::{PendingProbe, sync_dashboard_state};
use super::state::{DashAction, DashboardState};
use super::terminal::TerminalGuard;
use super::theme::Theme;
use super::view::fits_minimum;
use crate::probing::ProbeProgress;
use anyhow::{Context, Result};
use chrono::Utc;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;
use tayassu_core::{AccountConfig, AccountId};
use tayassu_mascot::Motion;
use tayassu_store::RuntimeState;
use tayassu_store::{AnimationSetting, AppConfig};

/// How the interface looks and what input it takes.
#[derive(Debug, Clone, Copy)]
pub struct UiOptions {
    theme: Theme,
    animate: bool,
    mouse: bool,
}

impl UiOptions {
    /// Combines the settings of `config` with what the environment says about the terminal.
    pub fn resolve(config: &AppConfig, env: impl Fn(&str) -> Option<OsString> + Copy) -> Self {
        let chosen = match config.animations {
            AnimationSetting::Auto => None,
            AnimationSetting::Full => Some(Motion::Full),
            AnimationSetting::Reduced => Some(Motion::Reduced),
            AnimationSetting::Off => Some(Motion::Off),
        };
        Self {
            theme: Theme::resolve(config.theme, env),
            animate: Motion::resolve(chosen, env).animates(),
            mouse: config.mouse,
        }
    }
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

/// Runs the interactive `tayassu dash` event loop.
///
/// # Errors
///
/// Returns an error if terminal initialization, drawing, or event polling fails.
pub fn run_dashboard<FProbe, FClear>(
    accounts: &[AccountConfig],
    runtime_state: &mut RuntimeState,
    state_file: &std::path::Path,
    options: UiOptions,
    on_probe_all: FProbe,
    mut on_clear_cooldowns: FClear,
) -> Result<()>
where
    FProbe: Fn(&mut RuntimeState, &mut dyn FnMut(&ProbeProgress<'_>)) -> Result<String>
        + Send
        + Sync
        + 'static,
    FClear: FnMut(&mut RuntimeState, &AccountId) -> Result<String>,
{
    let mut guard = TerminalGuard::enter(options.mouse)?;
    let mut ui = DashboardState {
        mascot: if options.animate {
            Mascot::start()
        } else {
            Mascot::default()
        },
        theme: options.theme,
        ..DashboardState::default()
    };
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
            &mut ui,
        );
        let now = Utc::now();
        if let Some(probe) = &pending {
            const SPINNER: &[char] = &['|', '/', '-', '\\'];
            let tick =
                usize::try_from(now.timestamp_millis().unsigned_abs() / EVENT_POLL_MS).unwrap_or(0);
            ui.set_status(probe.status_line(SPINNER[tick % SPINNER.len()]));
        }
        let visible = ui.visible_accounts(accounts, &runtime_state.statuses, now);
        ui.clamp_selection(visible.len());

        let drawn = guard
            .terminal
            .draw(|frame| ui.render_screen(frame, accounts, &runtime_state.statuses, now))
            .context("failed to draw TUI frame")?;

        let poll_interval = ui
            .mascot
            .poll_interval(drawn.area.as_size(), Duration::from_millis(EVENT_POLL_MS));
        if event::poll(poll_interval).context("failed to poll terminal events")?
            && let Some((code, modifiers)) =
                key_of(&event::read().context("failed to read terminal event")?)
        {
            // Nothing but quitting may act on a screen the user cannot see.
            if !fits_minimum(drawn.area) && !is_quit(code, modifiers) {
                continue;
            }
            match ui.handle_key(code, modifiers, visible.len()) {
                DashAction::None => {}
                DashAction::NextProvider => {
                    let mut providers: Vec<_> =
                        accounts.iter().map(|account| account.provider).collect();
                    providers.sort_unstable_by_key(|kind| kind.as_str());
                    providers.dedup();
                    let next = providers
                        .iter()
                        .position(|kind| Some(*kind) == ui.provider_filter)
                        .map_or(0, |index| index + 1);
                    ui.provider_filter = providers.get(next).copied();
                    ui.selected = 0;
                    ui.detail_scroll = 0;
                    ui.scope_index = 0;
                }
                DashAction::Quit => break,
                DashAction::ProbeAll => {
                    if pending.is_some() {
                        ui.set_status("Probe already in progress");
                    } else {
                        ui.set_status("Probing all accounts...");
                        pending = Some(PendingProbe::start(
                            Arc::clone(&probe),
                            runtime_state.clone(),
                        ));
                    }
                }
                DashAction::ClearSelectedCooldowns => {
                    if pending.is_some() {
                        ui.set_status("Wait for probe to finish before clearing cooldowns");
                    } else if let Some(account) = ui.selected_visible_account(&visible) {
                        match on_clear_cooldowns(runtime_state, &account.id) {
                            Ok(summary) => {
                                last_seen_mtime = std::fs::metadata(state_file)
                                    .and_then(|m| m.modified())
                                    .ok();
                                ui.set_status(summary);
                            }
                            Err(err) => ui.set_status(format!("Clear error: {err}")),
                        }
                    }
                }
            }
        }
    }

    Ok(())
}
