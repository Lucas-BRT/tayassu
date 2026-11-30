//! The settings screen: the global preferences, one tab for each subject.

#[cfg(test)]
mod tests;
mod view;

use crossterm::event::{KeyCode, KeyModifiers};
use toly_core::{ProviderKind, SelectionPolicy};
use toly_store::{AnimationSetting, AppConfig, MascotSetting, RefreshSettings, ThemeSetting};

pub(super) use view::SettingsFrame;

/// Seconds in a minute, the unit the refresh intervals are offered in.
const MINUTE: u64 = 60;
/// The refresh intervals offered, in minutes. Zero stops the refresh of a provider.
const INTERVALS: [u64; 8] = [0, 1, 2, 5, 10, 15, 30, 60];
/// The providers whose quota is refreshed.
const REFRESHED: [ProviderKind; 5] = [
    ProviderKind::Agy,
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Copilot,
    ProviderKind::Opencode,
];

/// The settings as they stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub(crate) default_policy: SelectionPolicy,
    pub(crate) animations: AnimationSetting,
    pub(crate) theme: ThemeSetting,
    pub(crate) mascot: MascotSetting,
    pub(crate) mouse: bool,
    pub(crate) refresh: RefreshSettings,
    pub(crate) statusline_bridge: bool,
    pub(crate) update_check: bool,
    /// Accounts that still share as before the present default.
    pub(crate) older_accounts: usize,
}

impl Preferences {
    pub(crate) fn of(config: &AppConfig) -> Self {
        Self {
            default_policy: config.default_policy,
            animations: config.animations,
            theme: config.theme,
            mascot: config.mascot,
            mouse: config.mouse,
            refresh: config.refresh,
            statusline_bridge: config.statusline_bridge,
            update_check: config.update_check,
            older_accounts: config
                .accounts
                .iter()
                .filter(|account| account.sharing.is_legacy())
                .count(),
        }
    }
}

/// One setting to save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreferenceChange {
    DefaultPolicy(SelectionPolicy),
    Animations(AnimationSetting),
    Theme(ThemeSetting),
    Mascot(MascotSetting),
    Mouse(bool),
    AutoRefresh(bool),
    /// Seconds between readings of a provider; zero stops them.
    Interval(ProviderKind, u64),
    StatuslineBridge(bool),
    UpdateCheck(bool),
}

impl PreferenceChange {
    pub(crate) fn apply(self, config: &mut AppConfig) {
        match self {
            Self::DefaultPolicy(policy) => config.default_policy = policy,
            Self::Animations(animations) => config.animations = animations,
            Self::Theme(theme) => config.theme = theme,
            Self::Mascot(mascot) => config.mascot = mascot,
            Self::Mouse(mouse) => config.mouse = mouse,
            Self::AutoRefresh(enabled) => config.refresh.enabled = enabled,
            Self::Interval(provider, seconds) => {
                if let Some(interval) = interval_mut(&mut config.refresh, provider) {
                    *interval = seconds;
                }
            }
            Self::StatuslineBridge(bridge) => config.statusline_bridge = bridge,
            Self::UpdateCheck(check) => config.update_check = check,
        }
    }
}

/// The stored interval of `provider`; a custom CLI has none.
fn interval_mut(refresh: &mut RefreshSettings, provider: ProviderKind) -> Option<&mut u64> {
    match provider {
        ProviderKind::Agy => Some(&mut refresh.agy),
        ProviderKind::Claude => Some(&mut refresh.claude),
        ProviderKind::Codex => Some(&mut refresh.codex),
        ProviderKind::Copilot => Some(&mut refresh.copilot),
        ProviderKind::Opencode => Some(&mut refresh.opencode),
        ProviderKind::Custom => None,
    }
}

/// An interval as the screen writes it.
fn interval_label(seconds: u64) -> String {
    match seconds {
        0 => "off".to_owned(),
        _ if seconds.is_multiple_of(MINUTE) => format!("every {} min", seconds / MINUTE),
        _ => format!("every {seconds} s"),
    }
}

const fn on_or_off(value: bool) -> &'static str {
    if value { "on" } else { "off" }
}

/// A subject of settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Interface,
    Quota,
    Updates,
    Routing,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Interface, Self::Quota, Self::Updates, Self::Routing];

    const fn name(self) -> &'static str {
        match self {
            Self::Interface => "interface",
            Self::Quota => "quota",
            Self::Updates => "updates",
            Self::Routing => "routing",
        }
    }

    fn lines(self) -> Vec<Setting> {
        match self {
            Self::Interface => vec![
                Setting::Animations,
                Setting::Theme,
                Setting::Mouse,
                Setting::Mascot,
            ],
            Self::Quota => std::iter::once(Setting::AutoRefresh)
                .chain(REFRESHED.map(Setting::Interval))
                .chain([Setting::StatuslineBridge])
                .collect(),
            Self::Updates => vec![Setting::UpdateCheck],
            Self::Routing => vec![Setting::DefaultPolicy],
        }
    }
}

/// A line of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    DefaultPolicy,
    Animations,
    Theme,
    Mouse,
    Mascot,
    AutoRefresh,
    Interval(ProviderKind),
    StatuslineBridge,
    UpdateCheck,
}

/// A value a setting can take, and whether it is the one in force.
type Choice = (String, PreferenceChange, bool);

fn switch(now: bool, change: fn(bool) -> PreferenceChange) -> Vec<Choice> {
    [true, false]
        .map(|value| (on_or_off(value).to_owned(), change(value), value == now))
        .to_vec()
}

impl Setting {
    fn name(self) -> String {
        match self {
            Self::DefaultPolicy => "default policy".to_owned(),
            Self::Animations => "animations".to_owned(),
            Self::Theme => "theme".to_owned(),
            Self::Mouse => "mouse".to_owned(),
            Self::Mascot => "armadillo".to_owned(),
            Self::AutoRefresh => "auto refresh".to_owned(),
            Self::Interval(provider) => format!("  {provider}"),
            Self::StatuslineBridge => "status line".to_owned(),
            Self::UpdateCheck => "check for updates".to_owned(),
        }
    }

    /// What the line says about itself under the list.
    const fn hint(self) -> &'static str {
        match self {
            Self::DefaultPolicy => "How an account is chosen where no project says otherwise.",
            Self::Animations => "auto reduces them over SSH.",
            Self::Theme => "auto follows what the terminal reports about its background.",
            Self::Mouse => "With the mouse on, the terminal no longer selects text itself.",
            Self::Mascot => "Use text only where the drawing does not render well.",
            Self::AutoRefresh => "Whether the dashboard reads quotas again by itself.",
            Self::Interval(_) => "Asking more often may make a provider refuse for a while.",
            Self::StatuslineBridge => {
                "Records quota from the sessions toly launches; your status line still runs."
            }
            Self::UpdateCheck => "Applies the next time toly starts.",
        }
    }

    fn choices(self, now: &Preferences) -> Vec<Choice> {
        match self {
            Self::DefaultPolicy => [
                SelectionPolicy::MostQuota,
                SelectionPolicy::Priority,
                SelectionPolicy::SoonestReset,
            ]
            .map(|policy| {
                (
                    policy.to_string(),
                    PreferenceChange::DefaultPolicy(policy),
                    policy == now.default_policy,
                )
            })
            .to_vec(),
            Self::Animations => [
                ("auto", AnimationSetting::Auto),
                ("full", AnimationSetting::Full),
                ("reduced", AnimationSetting::Reduced),
                ("off", AnimationSetting::Off),
            ]
            .map(|(label, value)| {
                (
                    label.to_owned(),
                    PreferenceChange::Animations(value),
                    value == now.animations,
                )
            })
            .to_vec(),
            Self::Theme => [
                ("auto", ThemeSetting::Auto),
                ("dark", ThemeSetting::Dark),
                ("light", ThemeSetting::Light),
            ]
            .map(|(label, value)| {
                (
                    label.to_owned(),
                    PreferenceChange::Theme(value),
                    value == now.theme,
                )
            })
            .to_vec(),
            Self::Mouse => switch(now.mouse, PreferenceChange::Mouse),
            Self::Mascot => [
                ("drawn", MascotSetting::Armadillo),
                ("text only", MascotSetting::Text),
            ]
            .map(|(label, value)| {
                (
                    label.to_owned(),
                    PreferenceChange::Mascot(value),
                    value == now.mascot,
                )
            })
            .to_vec(),
            Self::AutoRefresh => switch(now.refresh.enabled, PreferenceChange::AutoRefresh),
            Self::Interval(provider) => {
                let stored = interval_of(now.refresh, provider);
                let mut seconds = INTERVALS.map(|minutes| minutes * MINUTE).to_vec();
                // A value written by hand stays on offer.
                if !seconds.contains(&stored) {
                    seconds.push(stored);
                    seconds.sort_unstable();
                }
                seconds
                    .into_iter()
                    .map(|value| {
                        (
                            interval_label(value),
                            PreferenceChange::Interval(provider, value),
                            value == stored,
                        )
                    })
                    .collect()
            }
            Self::StatuslineBridge => {
                switch(now.statusline_bridge, PreferenceChange::StatuslineBridge)
            }
            Self::UpdateCheck => switch(now.update_check, PreferenceChange::UpdateCheck),
        }
    }

    /// The value in force, as the line shows it.
    fn value(self, now: &Preferences) -> String {
        self.choices(now)
            .into_iter()
            .find_map(|(label, _, in_force)| in_force.then_some(label))
            .unwrap_or_default()
    }
}

fn interval_of(mut refresh: RefreshSettings, provider: ProviderKind) -> u64 {
    interval_mut(&mut refresh, provider).map_or(0, |seconds| *seconds)
}

/// The open list of values of one setting.
#[derive(Debug, Clone)]
struct Chooser {
    setting: Setting,
    choices: Vec<Choice>,
    cursor: usize,
}

/// What a key on this screen asks the event loop to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    Save(PreferenceChange),
}

/// What the user has chosen on the settings screen.
#[derive(Debug, Clone, Default)]
pub(super) struct SettingsState {
    /// Absent until it is read, or when it cannot be.
    preferences: Option<Preferences>,
    tab: Tab,
    line: usize,
    chooser: Option<Chooser>,
    help: bool,
    notice: Option<String>,
}

/// The place one step from `at` among `count`, wrapping around.
fn stepped(at: usize, count: usize, forward: bool) -> usize {
    if count == 0 {
        return 0;
    }
    (at + if forward { 1 } else { count - 1 }) % count
}

impl SettingsState {
    /// Starts the screen over, before the settings are read.
    pub(super) fn open(&mut self) {
        *self = Self::default();
    }

    pub(super) fn show(&mut self, preferences: Preferences) {
        self.preferences = Some(preferences);
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    fn handle_chooser_key(&mut self, code: KeyCode) -> SettingsEffect {
        let Some(chooser) = &mut self.chooser else {
            return SettingsEffect::None;
        };
        let count = chooser.choices.len();
        match code {
            KeyCode::Down | KeyCode::Char('j') => {
                chooser.cursor = stepped(chooser.cursor, count, true);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                chooser.cursor = stepped(chooser.cursor, count, false);
            }
            KeyCode::Esc | KeyCode::Char('q') => self.chooser = None,
            KeyCode::Enter => {
                // Picking the value in force saves nothing.
                let picked = chooser
                    .choices
                    .get(chooser.cursor)
                    .filter(|(.., in_force)| !in_force)
                    .map(|(_, change, _)| *change);
                self.chooser = None;
                if let Some(change) = picked {
                    return SettingsEffect::Save(change);
                }
            }
            _ => {}
        }
        SettingsEffect::None
    }

    /// Handles one key.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> SettingsEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                SettingsEffect::Quit
            } else {
                SettingsEffect::None
            };
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return SettingsEffect::None;
        }
        if self.chooser.is_some() {
            return self.handle_chooser_key(code);
        }
        if closes {
            return SettingsEffect::Back;
        }
        match code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Tab | KeyCode::Right => self.switch_tab(true),
            KeyCode::BackTab | KeyCode::Left => self.switch_tab(false),
            KeyCode::Down | KeyCode::Char('j') => {
                self.line = stepped(self.line, self.tab.lines().len(), true);
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.line = stepped(self.line, self.tab.lines().len(), false);
            }
            KeyCode::Enter => self.open_chooser(),
            _ => {}
        }
        SettingsEffect::None
    }

    fn switch_tab(&mut self, forward: bool) {
        let at = Tab::ALL.iter().position(|tab| *tab == self.tab);
        self.tab = Tab::ALL[stepped(at.unwrap_or_default(), Tab::ALL.len(), forward)];
        self.line = 0;
        self.notice = None;
    }

    fn open_chooser(&mut self) {
        let Some(preferences) = &self.preferences else {
            return;
        };
        let Some(setting) = self.tab.lines().get(self.line).copied() else {
            return;
        };
        let choices = setting.choices(preferences);
        let cursor = choices
            .iter()
            .position(|(.., in_force)| *in_force)
            .unwrap_or_default();
        self.notice = None;
        self.chooser = Some(Chooser {
            setting,
            choices,
            cursor,
        });
    }
}
