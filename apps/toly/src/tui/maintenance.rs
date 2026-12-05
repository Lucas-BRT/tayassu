//! The maintenance screen: updates for toly and provider CLIs, background probe timer
//! and shell setup, and a read-only preview of what `toly uninstall` would remove.

#[cfg(test)]
mod tests;
mod view;

use crate::ops::providers::ProviderUpdateTarget;
use crate::ops::release::ReleaseCheck;
use crate::ops::setup::{SetupOperation, SetupStatus, TIMER_INTERVAL_PRESETS};
use crate::ops::uninstall::UninstallPlan;
use crossterm::event::{KeyCode, KeyModifiers};
use std::cell::Cell;
use toly_core::ProviderKind;

pub(super) use view::MaintenanceFrame;

/// Default index into [`TIMER_INTERVAL_PRESETS`] (`15 min`) when no timer is installed yet.
const DEFAULT_TIMER_PRESET_INDEX: usize = 2;
/// Rows scrolled per `PageUp` / `PageDown` inside the uninstall preview.
const PLAN_PAGE_STEP: usize = 6;

/// Which view the maintenance screen opens on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui) enum MaintenanceStart {
    #[default]
    Menu,
    Setup,
    UninstallPreview,
}

/// What an update did to the running program.
#[derive(Debug)]
pub(crate) struct UpdateOutcome {
    /// The executable was replaced, even if something after that failed.
    pub(crate) replaced: bool,
    pub(crate) result: anyhow::Result<()>,
}

/// Where the search for a newer release stands.
#[derive(Debug, Clone, Default)]
enum Search {
    #[default]
    NotYet,
    Running,
    Found(ReleaseCheck),
    Failed(String),
}

/// A line of the maintenance menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Check,
    Update,
    Providers,
    Setup,
    Uninstall,
}

/// A line of the setup subview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SetupItem {
    InstallTimer,
    EnableTimer,
    InstallShell,
    InstallCompletion,
}

impl SetupItem {
    const ALL: [Self; 4] = [
        Self::InstallTimer,
        Self::EnableTimer,
        Self::InstallShell,
        Self::InstallCompletion,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::InstallTimer => "Install / update background probe timer...",
            Self::EnableTimer => "Enable & start background probe timer",
            Self::InstallShell => "Install shell wrappers & completion",
            Self::InstallCompletion => "Install shell completion only",
        }
    }
}

/// Active subview inside the maintenance screen.
#[derive(Debug, Clone, Default)]
enum Mode {
    #[default]
    Menu,
    ConfirmTolyUpdate {
        tag: String,
        confirm: bool,
    },
    Providers {
        cursor: usize,
    },
    Setup {
        cursor: usize,
    },
    TimerInterval {
        cursor: usize,
    },
    UninstallPlan {
        plan: UninstallPlan,
        scroll: usize,
    },
}

/// What a key on this screen asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum MaintenanceEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    Check,
    /// Install the release with this tag, which the user confirmed.
    Update(String),
    /// Run native self-updaters for all updatable providers or one selected provider.
    UpdateProviders(Option<ProviderKind>),
    /// Apply a setup operation via shared ops.
    ApplySetup(SetupOperation),
    ReadPlan,
}

/// What the user has chosen on the screen.
#[derive(Debug, Clone, Default)]
pub(super) struct MaintenanceState {
    search: Search,
    setup_status: Option<SetupStatus>,
    provider_targets: Vec<ProviderUpdateTarget>,
    line: usize,
    mode: Mode,
    /// True when opened directly into a subscreen (`/setup` or `/uninstall`) from Home.
    direct_subscreen: bool,
    /// Last rendered maximum scroll offset for the uninstall preview.
    plan_max_scroll: Cell<Option<usize>>,
    help: bool,
    notice: Option<String>,
}

/// Steps an index forward or backward, wrapping around `count`.
fn stepped(at: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    (at + if forward { 1 } else { count - 1 }) % count
}

impl MaintenanceState {
    /// Starts the screen over at `start`, keeping what a release search already found.
    pub(super) fn open_at(&mut self, start: MaintenanceStart) {
        let search = std::mem::take(&mut self.search);
        let setup_status = self.setup_status.take();
        let provider_targets = std::mem::take(&mut self.provider_targets);
        let mode = match start {
            MaintenanceStart::Menu | MaintenanceStart::UninstallPreview => Mode::Menu,
            MaintenanceStart::Setup => Mode::Setup { cursor: 0 },
        };
        let direct_subscreen = matches!(start, MaintenanceStart::Setup);
        *self = Self {
            search,
            setup_status,
            provider_targets,
            mode,
            direct_subscreen,
            ..Self::default()
        };
    }

    /// Starts the screen over on the main menu, keeping what a search found.
    #[cfg(test)]
    pub(super) fn open(&mut self) {
        self.open_at(MaintenanceStart::Menu);
    }

    /// Stores the latest inspected setup status.
    pub(super) fn set_setup_status(&mut self, status: SetupStatus) {
        self.setup_status = Some(status);
    }

    /// Stores discovered provider CLI targets for updating.
    pub(super) fn set_provider_targets(&mut self, targets: Vec<ProviderUpdateTarget>) {
        self.provider_targets = targets;
        let count = self.provider_row_count();
        if let Mode::Providers { cursor } = &mut self.mode {
            *cursor = (*cursor).min(count.saturating_sub(1));
        }
    }

    /// Takes in the end of a search.
    pub(super) fn searched(&mut self, found: Result<ReleaseCheck, String>) {
        self.search = match found {
            Ok(check) => Search::Found(check),
            Err(why) => Search::Failed(why),
        };
        self.line = self.line.min(self.items().len().saturating_sub(1));
    }

    pub(super) fn show_plan(&mut self, plan: UninstallPlan) {
        self.plan_max_scroll.set(None);
        self.mode = Mode::UninstallPlan { plan, scroll: 0 };
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Updating toly is only offered once a newer release is known.
    fn items(&self) -> Vec<Item> {
        let newer = matches!(&self.search, Search::Found(check) if check.is_newer);
        [Item::Check]
            .into_iter()
            .chain(newer.then_some(Item::Update))
            .chain([Item::Providers, Item::Setup, Item::Uninstall])
            .collect()
    }

    fn updatable_provider_count(&self) -> usize {
        self.provider_targets
            .iter()
            .filter(|target| target.has_builtin_updater())
            .count()
    }

    fn provider_row_count(&self) -> usize {
        if self.provider_targets.is_empty() {
            return 0;
        }
        let all_row = usize::from(self.updatable_provider_count() > 0);
        all_row + self.provider_targets.len()
    }

    fn activate(&mut self) -> MaintenanceEffect {
        self.notice = None;
        match self.items().get(self.line) {
            Some(Item::Check) if matches!(self.search, Search::Running) => MaintenanceEffect::None,
            Some(Item::Check) => {
                self.search = Search::Running;
                MaintenanceEffect::Check
            }
            Some(Item::Update) => {
                if let Search::Found(check) = &self.search {
                    self.mode = Mode::ConfirmTolyUpdate {
                        tag: check.latest.clone(),
                        confirm: false,
                    };
                }
                MaintenanceEffect::None
            }
            Some(Item::Providers) => {
                self.mode = Mode::Providers { cursor: 0 };
                MaintenanceEffect::None
            }
            Some(Item::Setup) => {
                self.mode = Mode::Setup { cursor: 0 };
                MaintenanceEffect::None
            }
            Some(Item::Uninstall) => MaintenanceEffect::ReadPlan,
            None => MaintenanceEffect::None,
        }
    }

    fn handle_confirmation_key(&mut self, code: KeyCode) -> MaintenanceEffect {
        let Mode::ConfirmTolyUpdate { tag, confirm } = &mut self.mode else {
            return MaintenanceEffect::None;
        };
        match code {
            KeyCode::Down | KeyCode::Up | KeyCode::Char('j' | 'k') => *confirm = !*confirm,
            KeyCode::Enter => {
                let effect = if *confirm {
                    MaintenanceEffect::Update(tag.clone())
                } else {
                    MaintenanceEffect::None
                };
                self.mode = Mode::Menu;
                return effect;
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.direct_subscreen {
                    return MaintenanceEffect::Back;
                }
                self.mode = Mode::Menu;
            }
            _ => {}
        }
        MaintenanceEffect::None
    }

    fn handle_providers_key(&mut self, code: KeyCode) -> MaintenanceEffect {
        let count = self.provider_row_count();
        let has_all_row = self.updatable_provider_count() > 0;
        let Mode::Providers { cursor } = &mut self.mode else {
            return MaintenanceEffect::None;
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.notice = None;
                self.mode = Mode::Menu;
            }
            KeyCode::Down | KeyCode::Char('j') if count > 0 => {
                *cursor = stepped(*cursor, count, true);
            }
            KeyCode::Up | KeyCode::Char('k') if count > 0 => {
                *cursor = stepped(*cursor, count, false);
            }
            KeyCode::Enter if count > 0 => {
                let selected = *cursor;
                if has_all_row && selected == 0 {
                    self.notice = None;
                    return MaintenanceEffect::UpdateProviders(None);
                }
                let target_idx = if has_all_row {
                    selected.saturating_sub(1)
                } else {
                    selected
                };
                if let Some(target) = self.provider_targets.get(target_idx) {
                    if target.has_builtin_updater() {
                        self.notice = None;
                        return MaintenanceEffect::UpdateProviders(Some(target.provider));
                    }
                    self.notice = Some(format!(
                        "{} has no built-in self-updater; update it via your package manager.",
                        target.provider
                    ));
                }
            }
            _ => {}
        }
        MaintenanceEffect::None
    }

    fn handle_setup_key(&mut self, code: KeyCode) -> MaintenanceEffect {
        let count = SetupItem::ALL.len();
        let Mode::Setup { cursor } = &mut self.mode else {
            return MaintenanceEffect::None;
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.notice = None;
                self.mode = Mode::Menu;
            }
            KeyCode::Down | KeyCode::Char('j') => *cursor = stepped(*cursor, count, true),
            KeyCode::Up | KeyCode::Char('k') => *cursor = stepped(*cursor, count, false),
            KeyCode::Enter => {
                let picked = SetupItem::ALL[*cursor];
                self.notice = None;
                match picked {
                    SetupItem::InstallTimer => {
                        let initial = self
                            .setup_status
                            .as_ref()
                            .and_then(|status| status.systemd_interval)
                            .and_then(|current| {
                                TIMER_INTERVAL_PRESETS
                                    .iter()
                                    .position(|preset| *preset == current)
                            })
                            .unwrap_or(DEFAULT_TIMER_PRESET_INDEX);
                        self.mode = Mode::TimerInterval { cursor: initial };
                    }
                    SetupItem::EnableTimer => {
                        return MaintenanceEffect::ApplySetup(SetupOperation::EnableTimer);
                    }
                    SetupItem::InstallShell => {
                        return MaintenanceEffect::ApplySetup(SetupOperation::InstallShell);
                    }
                    SetupItem::InstallCompletion => {
                        return MaintenanceEffect::ApplySetup(SetupOperation::InstallCompletion);
                    }
                }
            }
            _ => {}
        }
        MaintenanceEffect::None
    }

    fn handle_timer_interval_key(&mut self, code: KeyCode) -> MaintenanceEffect {
        let count = TIMER_INTERVAL_PRESETS.len();
        let Mode::TimerInterval { cursor } = &mut self.mode else {
            return MaintenanceEffect::None;
        };
        match code {
            KeyCode::Esc | KeyCode::Char('q') => self.mode = Mode::Setup { cursor: 0 },
            KeyCode::Down | KeyCode::Char('j') => *cursor = stepped(*cursor, count, true),
            KeyCode::Up | KeyCode::Char('k') => *cursor = stepped(*cursor, count, false),
            KeyCode::Enter => {
                let interval = TIMER_INTERVAL_PRESETS[*cursor];
                self.mode = Mode::Setup { cursor: 0 };
                return MaintenanceEffect::ApplySetup(SetupOperation::InstallTimer(interval));
            }
            _ => {}
        }
        MaintenanceEffect::None
    }

    fn handle_plan_key(&mut self, code: KeyCode) -> MaintenanceEffect {
        let max_scroll = self.plan_max_scroll.get();
        let Mode::UninstallPlan { scroll, .. } = &mut self.mode else {
            return MaintenanceEffect::None;
        };
        match code {
            KeyCode::Down | KeyCode::Char('j') => {
                let next = scroll.saturating_add(1);
                *scroll = max_scroll.map_or(next, |max| next.min(max));
            }
            KeyCode::PageDown => {
                let next = scroll.saturating_add(PLAN_PAGE_STEP);
                *scroll = max_scroll.map_or(next, |max| next.min(max));
            }
            KeyCode::Up | KeyCode::Char('k') => {
                let cur = max_scroll.map_or(*scroll, |max| (*scroll).min(max));
                *scroll = cur.saturating_sub(1);
            }
            KeyCode::PageUp => {
                let cur = max_scroll.map_or(*scroll, |max| (*scroll).min(max));
                *scroll = cur.saturating_sub(PLAN_PAGE_STEP);
            }
            KeyCode::Home => *scroll = 0,
            KeyCode::End => {
                if let Some(max) = max_scroll {
                    *scroll = max;
                }
            }
            KeyCode::Esc | KeyCode::Char('q') => {
                if self.direct_subscreen {
                    return MaintenanceEffect::Back;
                }
                self.mode = Mode::Menu;
            }
            _ => {}
        }
        MaintenanceEffect::None
    }

    /// Handles one key.
    pub(super) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> MaintenanceEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                MaintenanceEffect::Quit
            } else {
                MaintenanceEffect::None
            };
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return MaintenanceEffect::None;
        }
        if code == KeyCode::Char('?') {
            self.help = true;
            return MaintenanceEffect::None;
        }
        match &self.mode {
            Mode::ConfirmTolyUpdate { .. } => self.handle_confirmation_key(code),
            Mode::Providers { .. } => self.handle_providers_key(code),
            Mode::Setup { .. } => self.handle_setup_key(code),
            Mode::TimerInterval { .. } => self.handle_timer_interval_key(code),
            Mode::UninstallPlan { .. } => self.handle_plan_key(code),
            Mode::Menu => {
                if closes {
                    return MaintenanceEffect::Back;
                }
                let count = self.items().len();
                match code {
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.line = stepped(self.line, count, true);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.line = stepped(self.line, count, false);
                    }
                    KeyCode::Enter => return self.activate(),
                    _ => {}
                }
                MaintenanceEffect::None
            }
        }
    }
}
