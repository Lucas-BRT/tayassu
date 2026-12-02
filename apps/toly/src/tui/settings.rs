//! The settings screen: the global preferences, one tab for each subject.

#[cfg(test)]
mod tests;
mod view;

use crossterm::event::{KeyCode, KeyModifiers};
use toly_core::{AutocompactMode, ProviderKind, SelectionPolicy};
use toly_store::{
    AnimationSetting, AppConfig, MascotSetting, RefreshInterval, RefreshSettings, StatuslineColor,
    StatuslineDirection, StatuslineSettings, StatuslineStyle, StatuslineTelemetryDetail,
    StatuslineTelemetryStyle, ThemeSetting,
};

pub(super) use view::SettingsFrame;

/// Seconds in a minute, the unit the refresh intervals are offered in.
const MINUTE: u64 = 60;
/// The refresh intervals offered, in minutes. Zero stops the refresh of a provider.
const INTERVAL_MINUTES: [u32; 7] = [1, 2, 5, 10, 15, 30, 60];
/// The providers whose quota is refreshed.
const REFRESHED: [ProviderKind; 5] = [
    ProviderKind::Agy,
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Copilot,
    ProviderKind::Opencode,
];
/// The providers with a status line integration.
const STATUSLINE_PROVIDERS: [ProviderKind; 4] = [
    ProviderKind::Agy,
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Opencode,
];

/// The settings as they stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Preferences {
    pub(crate) default_policy: SelectionPolicy,
    pub(crate) autocompact_mode: AutocompactMode,
    pub(crate) animations: AnimationSetting,
    pub(crate) theme: ThemeSetting,
    pub(crate) mascot: MascotSetting,
    pub(crate) mouse: bool,
    pub(crate) refresh: RefreshSettings,
    pub(crate) statusline: StatuslineSettings,
    pub(crate) update_check: bool,
    /// Accounts that still share as before the present default.
    pub(crate) older_accounts: usize,
}

impl Preferences {
    pub(crate) fn of(config: &AppConfig) -> Self {
        Self {
            default_policy: config.default_policy,
            autocompact_mode: config.autocompact.mode,
            animations: config.animations,
            theme: config.theme,
            mascot: config.mascot,
            mouse: config.mouse,
            refresh: config.refresh,
            statusline: config.effective_statusline(),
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
    Autocompact(AutocompactMode),
    Animations(AnimationSetting),
    Theme(ThemeSetting),
    Mascot(MascotSetting),
    Mouse(bool),
    AutoRefresh(bool),
    /// How often a provider is read again.
    Interval(ProviderKind, RefreshInterval),
    StatuslineBridge(bool),
    StatuslineDirection(StatuslineDirection),
    StatuslineStyle(StatuslineStyle),
    StatuslineColor(StatuslineColor),
    StatuslineShowReset(bool),
    StatuslineTelemetry(bool),
    StatuslineTelemetryDetail(StatuslineTelemetryDetail),
    StatuslineTelemetryStyle(StatuslineTelemetryStyle),
    StatuslineProvider(ProviderKind, bool),
    UpdateCheck(bool),
}

impl PreferenceChange {
    pub(crate) fn apply(self, config: &mut AppConfig) {
        match self {
            Self::DefaultPolicy(policy) => config.default_policy = policy,
            Self::Autocompact(mode) => config.autocompact.mode = mode,
            Self::Animations(animations) => config.animations = animations,
            Self::Theme(theme) => config.theme = theme,
            Self::Mascot(mascot) => config.mascot = mascot,
            Self::Mouse(mouse) => config.mouse = mouse,
            Self::AutoRefresh(enabled) => config.refresh.enabled = enabled,
            Self::Interval(provider, interval) => config.refresh.choose(provider, interval),
            Self::StatuslineBridge(bridge) => config.set_statusline_enabled(bridge),
            Self::StatuslineDirection(direction) => config.statusline.direction = direction,
            Self::StatuslineStyle(style) => config.statusline.style = style,
            Self::StatuslineColor(color) => config.statusline.color = color,
            Self::StatuslineShowReset(show) => config.statusline.show_reset = show,
            Self::StatuslineTelemetry(show) => config.statusline.show_telemetry = show,
            Self::StatuslineTelemetryDetail(detail) => config.statusline.telemetry_detail = detail,
            Self::StatuslineTelemetryStyle(style) => config.statusline.telemetry_style = style,
            Self::StatuslineProvider(provider, enabled) => {
                config.statusline.providers.set(provider, enabled);
            }
            Self::UpdateCheck(check) => config.update_check = check,
        }
    }
}

/// An interval as the screen writes it.
fn interval_label(interval: RefreshInterval) -> String {
    match interval.as_secs() {
        0 => "off".to_owned(),
        seconds if seconds.is_multiple_of(MINUTE) => format!("every {} min", seconds / MINUTE),
        seconds => format!("every {seconds} s"),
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
    Statusline,
    Updates,
    Routing,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Interface,
        Self::Quota,
        Self::Statusline,
        Self::Updates,
        Self::Routing,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Interface => "interface",
            Self::Quota => "quota",
            Self::Statusline => "status line",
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
                .collect(),
            Self::Statusline => [
                Setting::StatuslineBridge,
                Setting::StatuslineDirection,
                Setting::StatuslineStyle,
                Setting::StatuslineColor,
                Setting::StatuslineShowReset,
                Setting::StatuslineTelemetry,
                Setting::StatuslineTelemetryDetail,
                Setting::StatuslineTelemetryStyle,
            ]
            .into_iter()
            .chain(STATUSLINE_PROVIDERS.map(Setting::StatuslineProvider))
            .collect(),
            Self::Updates => vec![Setting::UpdateCheck],
            Self::Routing => vec![Setting::DefaultPolicy, Setting::Autocompact],
        }
    }
}

/// A line of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    DefaultPolicy,
    Autocompact,
    Animations,
    Theme,
    Mouse,
    Mascot,
    AutoRefresh,
    Interval(ProviderKind),
    StatuslineBridge,
    StatuslineDirection,
    StatuslineStyle,
    StatuslineColor,
    StatuslineShowReset,
    StatuslineTelemetry,
    StatuslineTelemetryDetail,
    StatuslineTelemetryStyle,
    StatuslineProvider(ProviderKind),
    UpdateCheck,
}

/// A value a setting can take, and whether it is the one in force.
type Choice = (String, PreferenceChange, bool);

fn switch(now: bool, change: fn(bool) -> PreferenceChange) -> Vec<Choice> {
    [true, false]
        .map(|value| (on_or_off(value).to_owned(), change(value), value == now))
        .to_vec()
}

fn choice_list<T: Copy + PartialEq + ToString>(
    items: &[T],
    now: T,
    change: fn(T) -> PreferenceChange,
) -> Vec<Choice> {
    items
        .iter()
        .map(|&value| (value.to_string(), change(value), value == now))
        .collect()
}

fn interval_choices(now: &Preferences, provider: ProviderKind) -> Vec<Choice> {
    let stored = now.refresh.chosen(provider);
    let mut intervals: Vec<_> = std::iter::once(RefreshInterval::OFF)
        .chain(INTERVAL_MINUTES.map(RefreshInterval::from_mins))
        .collect();
    // A value written by hand stays on offer.
    if !intervals.contains(&stored) {
        intervals.push(stored);
        intervals.sort_unstable();
    }
    intervals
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

impl Setting {
    fn name(self) -> String {
        match self {
            Self::DefaultPolicy => "default policy".to_owned(),
            Self::Autocompact => "autocompact".to_owned(),
            Self::Animations => "animations".to_owned(),
            Self::Theme => "theme".to_owned(),
            Self::Mouse => "mouse".to_owned(),
            Self::Mascot => "armadillo".to_owned(),
            Self::AutoRefresh => "auto refresh".to_owned(),
            Self::Interval(provider) | Self::StatuslineProvider(provider) => {
                format!("  {provider}")
            }
            Self::StatuslineBridge => "enabled".to_owned(),
            Self::StatuslineDirection => "direction".to_owned(),
            Self::StatuslineStyle => "style".to_owned(),
            Self::StatuslineColor => "color".to_owned(),
            Self::StatuslineShowReset => "show reset".to_owned(),
            Self::StatuslineTelemetry => "show telemetry".to_owned(),
            Self::StatuslineTelemetryDetail => "telemetry detail".to_owned(),
            Self::StatuslineTelemetryStyle => "telemetry style".to_owned(),
            Self::UpdateCheck => "check for updates".to_owned(),
        }
    }

    /// What the line says about itself under the list.
    const fn hint(self) -> &'static str {
        match self {
            Self::DefaultPolicy => "How an account is chosen where no project says otherwise.",
            Self::Autocompact => {
                "Telemetry and compaction policy: native, observe (passive), or adaptive."
            }
            Self::Animations => "auto reduces them over SSH.",
            Self::Theme => "auto follows what the terminal reports about its background.",
            Self::Mouse => "With the mouse on, the terminal no longer selects text itself.",
            Self::Mascot => "Use text only where the drawing does not render well.",
            Self::AutoRefresh => "Whether the dashboard reads quotas again by itself.",
            Self::Interval(_) => "Asking more often may make a provider refuse for a while.",
            Self::StatuslineBridge => {
                "Shows account and quota in launched sessions; records quota without extra polling."
            }
            Self::StatuslineDirection => "Show quota remaining until limit or quota already used.",
            Self::StatuslineStyle => "How each quota window is drawn in the status line.",
            Self::StatuslineColor => {
                "mascot uses each session's armadillo coat; theme follows CLI colors."
            }
            Self::StatuslineShowReset => "Include the time until the quota window resets.",
            Self::StatuslineTelemetry => {
                "Append live cache hit and context occupancy from the newest session."
            }
            Self::StatuslineTelemetryDetail => {
                "How much session telemetry appears: compact, standard (tokens), or full (+ttft/cost)."
            }
            Self::StatuslineTelemetryStyle => {
                "Style for telemetry meters (inherit follows the status line style)."
            }
            Self::StatuslineProvider(_) => "Enable or disable the status line for this provider.",
            Self::UpdateCheck => "Applies the next time toly starts.",
        }
    }

    fn choices(self, now: &Preferences) -> Vec<Choice> {
        match self {
            Self::DefaultPolicy => choice_list(
                &[
                    SelectionPolicy::MostQuota,
                    SelectionPolicy::Priority,
                    SelectionPolicy::SoonestReset,
                ],
                now.default_policy,
                PreferenceChange::DefaultPolicy,
            ),
            Self::Autocompact => choice_list(
                &[
                    AutocompactMode::Native,
                    AutocompactMode::Observe,
                    AutocompactMode::Adaptive,
                ],
                now.autocompact_mode,
                PreferenceChange::Autocompact,
            ),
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
            Self::Interval(provider) => interval_choices(now, provider),
            Self::StatuslineBridge
            | Self::StatuslineDirection
            | Self::StatuslineStyle
            | Self::StatuslineColor
            | Self::StatuslineShowReset
            | Self::StatuslineTelemetry
            | Self::StatuslineTelemetryDetail
            | Self::StatuslineTelemetryStyle => statusline_choices(self, now),
            Self::StatuslineProvider(provider) => {
                let enabled = now.statusline.providers.enabled_for(provider);
                [true, false]
                    .map(|value| {
                        (
                            on_or_off(value).to_owned(),
                            PreferenceChange::StatuslineProvider(provider, value),
                            value == enabled,
                        )
                    })
                    .to_vec()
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

/// Choices of a status line appearance setting.
fn statusline_choices(setting: Setting, now: &Preferences) -> Vec<Choice> {
    match setting {
        Setting::StatuslineBridge => {
            switch(now.statusline.enabled, PreferenceChange::StatuslineBridge)
        }
        Setting::StatuslineDirection => choice_list(
            &[StatuslineDirection::Remaining, StatuslineDirection::Used],
            now.statusline.direction,
            PreferenceChange::StatuslineDirection,
        ),
        Setting::StatuslineStyle => choice_list(
            &[
                StatuslineStyle::Percent,
                StatuslineStyle::Ascii,
                StatuslineStyle::Blocks,
                StatuslineStyle::Compact,
            ],
            now.statusline.style,
            PreferenceChange::StatuslineStyle,
        ),
        Setting::StatuslineColor => choice_list(
            &[
                StatuslineColor::Mascot,
                StatuslineColor::Theme,
                StatuslineColor::Fixed,
                StatuslineColor::None,
            ],
            now.statusline.color,
            PreferenceChange::StatuslineColor,
        ),
        Setting::StatuslineShowReset => switch(
            now.statusline.show_reset,
            PreferenceChange::StatuslineShowReset,
        ),
        Setting::StatuslineTelemetry => switch(
            now.statusline.show_telemetry,
            PreferenceChange::StatuslineTelemetry,
        ),
        Setting::StatuslineTelemetryDetail => choice_list(
            &[
                StatuslineTelemetryDetail::Compact,
                StatuslineTelemetryDetail::Standard,
                StatuslineTelemetryDetail::Full,
            ],
            now.statusline.telemetry_detail,
            PreferenceChange::StatuslineTelemetryDetail,
        ),
        Setting::StatuslineTelemetryStyle => choice_list(
            &[
                StatuslineTelemetryStyle::Inherit,
                StatuslineTelemetryStyle::Percent,
                StatuslineTelemetryStyle::Ascii,
                StatuslineTelemetryStyle::Blocks,
                StatuslineTelemetryStyle::Compact,
            ],
            now.statusline.telemetry_style,
            PreferenceChange::StatuslineTelemetryStyle,
        ),
        _ => Vec::new(),
    }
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
