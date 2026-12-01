//! The `toly dash` event loop.

use super::EVENT_POLL_MS;
use super::accounts::{
    AccountChange, AccountsData, AccountsEffect, AccountsFrame, AccountsState, AddPreview,
    Addition, FolderSize, Removal,
};
use super::doctor::{DoctorEffect, DoctorFrame, DoctorState};
use super::home::{HomeData, HomeEffect, HomeFrame, HomeModel, HomeState, OptionsStart};
use super::launch::flow::{Handoff, Look, run_session, take_back};
use super::launch::view::SummaryFrame;
use super::launch::{SessionEnd, SummaryAction, SummaryState};
use super::maintenance::{MaintenanceEffect, MaintenanceFrame, MaintenanceState, UpdateOutcome};
use super::options::view::{DryRunFrame, OptionsFrame, dry_run_rows};
use super::options::{DryRunState, OptionsData, OptionsEffect, OptionsState};
use super::probe::{PendingProbe, ProbeJob, sync_dashboard_state};
use super::refresh::Schedule;
use super::routing::{RoutingChange, RoutingEffect, RoutingFrame, RoutingState, RoutingView};
use super::settings::{
    PreferenceChange, Preferences, SettingsEffect, SettingsFrame, SettingsState,
};
use super::terminal::TerminalGuard;
use super::theme::Theme;
use super::view::{fits_minimum, render_backdrop};
use super::welcome::{WelcomeEffect, WelcomeFrame, WelcomeState};
use crate::doctor::{CheckItem, CheckLevel};
use crate::ops::account::NewAccount;
use crate::ops::import::{ImportCandidate, Imported};
use crate::ops::release::ReleaseCheck;
use crate::ops::uninstall::UninstallPlan;
use crate::run::agents::{AgentRoute, AgentTarget};
use crate::run::decision::RunPlan;
use crate::run::observer::RunObserver;
use crate::run::routing::RunRequest;
use crate::run::spawn::AgentExit;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use ratatui::Terminal;
use ratatui::backend::Backend;
use ratatui::layout::Rect;
use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};
use toly_core::{
    AccountConfig, AccountId, AccountLabel, AccountStatus, ChainName, Priority, ProviderKind,
    StatusLookup,
};
use toly_mascot::{Appearance, Mascot, Motion};
use toly_store::RuntimeState;
use toly_store::{AnimationSetting, AppConfig, MascotSetting, RefreshSettings, SetupProgress};

/// Spinner shown while a probe runs.
const SPINNER: &[char] = &['|', '/', '-', '\\'];

/// How the interface looks and what input it takes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct UiOptions {
    theme: Theme,
    motion: Motion,
    mouse: bool,
    refresh: RefreshSettings,
    appearance: Appearance,
    /// Nothing is set up yet, so the interface opens on the setup.
    first_run: bool,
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
            refresh: config.refresh,
            appearance: match config.mascot {
                MascotSetting::Armadillo => Appearance::Armadillo,
                MascotSetting::Text => Appearance::TextOnly,
            },
            first_run: config.accounts.is_empty() && config.setup == SetupProgress::Pending,
        }
    }

    fn mascot(&self) -> Mascot {
        let mut mascot = Mascot::new(self.motion, self.theme.color_mode());
        mascot.appearance = self.appearance;
        mascot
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

    /// Changes the label or priority of an account, saving the configuration.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read or saved.
    fn edit_account(
        &mut self,
        account: &AccountId,
        label: Option<AccountLabel>,
        priority: Option<Priority>,
    ) -> Result<()>;

    /// What the profile folder of `account` holds; `None` for an unknown account.
    fn profile_size(&self, account: &AccountId) -> Option<FolderSize>;

    /// Removes an account, deleting its profile folder too with `purge`.
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be removed, such as while a session of it runs.
    fn remove_account(&mut self, account: &AccountId, purge: bool) -> Result<()>;

    /// What adding an account of `provider`, named `id` if it is given, would meet.
    fn add_preview(&self, provider: ProviderKind, id: Option<&AccountId>) -> AddPreview;

    /// Adds an account, without logging it in.
    ///
    /// # Errors
    ///
    /// Returns an error if the account cannot be added.
    fn add_account(&mut self, new: NewAccount) -> Result<AccountId>;

    /// The installed CLIs whose logins could be imported.
    fn import_candidates(&self) -> Vec<ImportCandidate>;

    /// Imports the CLIs of `providers`, keeping their original logins.
    ///
    /// # Errors
    ///
    /// Returns an error if one cannot be imported; those before it stay imported.
    fn import(&mut self, providers: Vec<ProviderKind>) -> Result<Vec<Imported>>;

    /// The routing settings as they are on disk now.
    ///
    /// # Errors
    ///
    /// Returns an error if a configuration file cannot be read.
    fn routing(&mut self, state: &RuntimeState) -> Result<RoutingView>;

    /// Saves one routing setting.
    ///
    /// # Errors
    ///
    /// Returns an error if it cannot be saved, leaving the file as it was.
    fn set_routing(&mut self, change: RoutingChange) -> Result<()>;

    /// What [`Surroundings`] holds that follows the routing settings: the project
    /// line, the default policy and the names of the chains.
    fn describe_project(&self) -> (String, String, Vec<ChainName>);

    /// The global preferences as they are on disk now.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read.
    fn preferences(&mut self) -> Result<Preferences>;

    /// Saves one preference, and returns how the interface looks and behaves with it.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be saved.
    fn set_preference(&mut self, change: PreferenceChange) -> Result<UiOptions>;

    /// Checks binaries, profiles and credential permissions, changing nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be read.
    fn doctor(&mut self) -> Result<Vec<CheckItem>>;

    /// A search for the newest release, to be run away from the interface.
    fn release_check_job(&self) -> ReleaseCheckJob;

    /// Updates toly to the release `tag`, writing to the terminal as it is.
    fn update(&mut self, tag: &str) -> UpdateOutcome;

    /// What uninstalling would remove, changing nothing.
    ///
    /// # Errors
    ///
    /// Returns an error if what is installed cannot be inspected.
    fn uninstall_plan(&self) -> Result<UninstallPlan>;

    /// Records that the setup of the first run is over.
    ///
    /// # Errors
    ///
    /// Returns an error if the configuration cannot be saved.
    fn finish_setup(&mut self) -> Result<()>;

    /// Where the profile of `account` is.
    fn profile_of(&self, account: &AccountConfig) -> String;

    /// What `request` would launch from `state`, without fetching or changing anything.
    ///
    /// # Errors
    ///
    /// Returns why it would launch nothing.
    fn plan(&self, request: &RunRequest, state: &RuntimeState) -> Result<RunPlan>;

    /// Runs the agent `request` asks for, in the terminal as it is.
    ///
    /// # Errors
    ///
    /// Returns an error if the run cannot be carried out.
    fn run_agent(
        &mut self,
        request: &RunRequest,
        observer: &mut dyn RunObserver,
    ) -> Result<AgentExit>;

    /// Logs `account` in, in the terminal as it is.
    ///
    /// # Errors
    ///
    /// Returns an error if the login does not succeed.
    fn login(&mut self, account: &AccountId) -> Result<()>;

    /// A probe of one account, or of all of them.
    fn probe_job(&self, only: Option<&AccountId>) -> ProbeJob;
}

/// A search for the newest release.
pub(crate) type ReleaseCheckJob = Box<dyn FnOnce() -> Result<ReleaseCheck> + Send>;

/// What the interface shows around its screens. Only a change of routing settings
/// alters it while it is open.
#[derive(Clone)]
pub(crate) struct Surroundings<'a> {
    pub(crate) state_file: &'a Path,
    /// The line naming the project and its routing policy.
    pub(crate) project: String,
    /// The policy a run uses when it names none, and where it comes from.
    pub(crate) default_policy: String,
    /// The names of the fallback chains.
    pub(crate) chains: Vec<ChainName>,
    /// A newer release known from the last update check.
    pub(crate) update: Option<String>,
}

/// What keeps the shown state current: the state file, the probe the user watches and
/// the automatic refreshes behind it.
struct Feed<'a> {
    pending: Option<PendingProbe>,
    schedule: Schedule,
    refreshing: Vec<(AccountId, PendingProbe)>,
    state_file: &'a Path,
    seen: Option<SystemTime>,
}

impl<'a> Feed<'a> {
    fn new(state_file: &'a Path, refresh: RefreshSettings) -> Self {
        Self {
            pending: None,
            schedule: Schedule::new(refresh),
            refreshing: Vec::new(),
            state_file,
            seen: modified(state_file),
        }
    }

    /// Takes in what the probes reported, or what another process saved.
    fn sync(&mut self, state: &mut RuntimeState, status: &mut String) {
        sync_dashboard_state(
            &mut self.pending,
            state,
            self.state_file,
            &mut self.seen,
            status,
        );
        self.end_refreshes(state);
    }

    fn end_refreshes(&mut self, state: &mut RuntimeState) {
        let mut ended = Vec::new();
        self.refreshing.retain(|(account, probe)| {
            let end = probe.poll_end();
            ended.extend(end.map(|ok| (account.clone(), ok)));
            end.is_none()
        });
        if ended.is_empty() {
            return;
        }
        self.reload(state);
        for (account, ok) in ended {
            // A provider that failed is recorded in the state, not in the job's result.
            let failed = !ok
                || state
                    .statuses
                    .status_for(&account)
                    .is_some_and(|status: &AccountStatus| status.last_probe_error.is_some());
            self.schedule.finished(&account, failed);
        }
    }

    /// Starts the refreshes that are due. They wait while the user watches a probe.
    fn refresh(&mut self, host: &impl Host, state: &RuntimeState, now: DateTime<Utc>) {
        if self.pending.is_some() {
            return;
        }
        for account in self
            .schedule
            .take_due(host.accounts(), &state.statuses, now)
        {
            let job = host.probe_job(Some(&account));
            let probe = PendingProbe::start(job, state.clone());
            self.refreshing.push((account, probe));
        }
    }

    /// Reads the state that a command which had the terminal may have changed.
    fn reload(&mut self, state: &mut RuntimeState) {
        // On failure the shown state is kept; the next change of the file is read again.
        if let Ok(saved) = RuntimeState::load(self.state_file) {
            *state = saved;
            self.seen = modified(self.state_file);
        }
    }

    /// Starts the watched probe of one account, or of all of them, unless one is
    /// already running; whether it started.
    fn probe(&mut self, host: &impl Host, only: Option<&AccountId>, state: &RuntimeState) -> bool {
        let idle = self.pending.is_none();
        if idle {
            let now = Utc::now();
            let asked = host.accounts().iter().map(|account| &account.id);
            for account in asked.filter(|id| only.is_none_or(|only| only == *id)) {
                self.schedule.attempted(account, now);
            }
            self.pending = Some(PendingProbe::start(host.probe_job(only), state.clone()));
        }
        idle
    }
}

fn modified(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|m| m.modified()).ok()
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
    Options,
    DryRun,
    Summary,
    Routing,
    Settings,
    Doctor,
    Maintenance,
    Welcome,
}

/// What a key asks of the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Stay,
    Probe,
    Manage(Manage),
    Add(Box<Addition>),
    /// Install the release with this tag, which takes the terminal.
    Update(String),
    Quit,
    /// Run an agent: what it is called and what is asked.
    Launch(Box<(String, RunRequest)>),
    Login(AccountId),
}

/// What an import did, naming the accounts that still have to be signed in.
fn import_notice(imported: &[Imported]) -> String {
    let names = |needs_login: Option<bool>| {
        imported
            .iter()
            .filter(|account| needs_login.is_none_or(|needs| account.needs_login == needs))
            .map(|account| account.id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    if imported.is_empty() {
        return "Nothing was imported.".to_owned();
    }
    let signed_out = names(Some(true));
    if signed_out.is_empty() {
        format!("Imported {}.", names(None))
    } else {
        format!("Imported {}. Log in: {signed_out}.", names(None))
    }
}

/// A change to the accounts, or something to read for one, done without leaving the
/// interface.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Manage {
    SetEnabled(AccountId, bool),
    Edit(AccountChange),
    MeasureProfile(AccountId),
    Remove(Removal),
    PreviewAdd(ProviderKind, Option<AccountId>),
    ReadImport,
    Import(Vec<ProviderKind>),
    ReadRouting,
    Route(RoutingChange),
    ReadPreferences,
    Prefer(PreferenceChange),
    Check,
    SearchRelease,
    ReadUninstallPlan,
    Welcome(WelcomeEffect),
}

/// What one frame shows, and what its keys act on.
#[derive(Clone, Copy)]
struct Shown<'a> {
    model: &'a HomeModel,
    routes: &'a [AgentRoute],
    data: AccountsData<'a>,
    probed: Option<&'a HashSet<AccountId>>,
    profile: &'a dyn Fn(&AccountConfig) -> String,
    surroundings: &'a Surroundings<'a>,
    /// What the open options would launch.
    preview: Option<&'a Preview>,
}

impl<'a> Shown<'a> {
    fn options_data(&self) -> OptionsData<'a> {
        OptionsData {
            accounts: self.data.accounts,
            statuses: self.data.statuses,
            chains: &self.surroundings.chains,
        }
    }
}

/// The run the options ask for, and what it would launch.
struct Preview {
    request: Result<RunRequest, String>,
    plan: Result<RunPlan, String>,
}

impl Preview {
    fn new(options: &OptionsState, host: &impl Host, state: &RuntimeState) -> Self {
        let request = options.request();
        let plan = request.clone().and_then(|request| {
            // A plan is a dry run: routing must not announce what it is not doing.
            let asked = RunRequest {
                dry_run: true,
                ..request
            };
            host.plan(&asked, state)
                .map_err(|error| format!("{error:#}"))
        });
        Self { request, plan }
    }

    /// The request to launch, or why it cannot be. A run that measures quota first may
    /// find an account the recorded readings do not offer.
    fn launchable(&self) -> Result<RunRequest, String> {
        let request = self.request.clone()?;
        match &self.plan {
            Err(reason) if !request.require_quota => Err(reason.clone()),
            _ => Ok(request),
        }
    }
}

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

/// A finished run and what is needed to repeat it.
struct Ended {
    end: SessionEnd,
    request: RunRequest,
    choice: SummaryState,
}

/// Runs the agent of account `id` on it, named after its provider.
fn run_on(id: AccountId, accounts: &[AccountConfig]) -> Step {
    let asked = accounts
        .iter()
        .find(|account| account.id == id)
        .map_or_else(|| id.to_string(), |account| account.provider.to_string());
    Step::Launch(Box::new((asked, RunRequest::on_account(id))))
}

fn launch_of(target: &AgentTarget) -> Step {
    Step::Launch(Box::new((target.name(), target.request(false))))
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

    /// Draws the open screen and returns how long it may stay as it is.
    fn draw(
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

    fn open_options(&mut self, start: OptionsStart, shown: Shown<'_>) {
        let recommended = || shown.routes.first().map(|route| route.target.clone());
        let (asked, account) = match start {
            OptionsStart::Recommended => (recommended(), None),
            OptionsStart::Agent(target) => (Some(target), None),
            OptionsStart::Account(id) => {
                let account = shown.data.accounts.iter().find(|a| a.id == id);
                (account.map(|a| AgentTarget::Provider(a.provider)), Some(id))
            }
        };
        match OptionsState::open(asked.as_ref(), shown.options_data()) {
            Some(mut options) => {
                if let Some(account) = account {
                    options.choose_account(account);
                }
                self.options = Some(options);
                self.screen = Screen::Options;
            }
            None => self.home.set_notice("No enabled account to run on yet."),
        }
    }

    /// Launches what the options ask for, or says why they cannot.
    fn launch_options(&mut self, preview: &Preview) -> Step {
        let Some(options) = &mut self.options else {
            return Step::Stay;
        };
        match preview.launchable() {
            Ok(request) => Step::Launch(Box::new((options.asked(), request))),
            Err(reason) => {
                options.set_notice(reason);
                self.screen = Screen::Options;
                Step::Stay
            }
        }
    }

    fn on_options_key(&mut self, code: KeyCode, modifiers: KeyModifiers, shown: Shown<'_>) -> Step {
        let (Some(options), Some(preview)) = (&mut self.options, shown.preview) else {
            self.screen = Screen::Home;
            return Step::Stay;
        };
        let on_dry_run = self.screen == Screen::DryRun;
        let effect = if on_dry_run {
            self.dry_run.handle_key(code, modifiers)
        } else {
            options.handle_key(code, modifiers, shown.options_data())
        };
        match effect {
            OptionsEffect::None => Step::Stay,
            OptionsEffect::Quit => Step::Quit,
            OptionsEffect::Back => {
                self.screen = if on_dry_run {
                    Screen::Options
                } else {
                    Screen::Home
                };
                Step::Stay
            }
            OptionsEffect::Launch => self.launch_options(preview),
            OptionsEffect::DryRun => {
                match (&preview.request, &preview.plan) {
                    (Ok(request), Ok(plan)) => {
                        let rows = dry_run_rows(plan, request.require_quota);
                        self.dry_run = DryRunState::new(rows);
                        self.screen = Screen::DryRun;
                    }
                    (Err(reason), _) | (_, Err(reason)) => options.set_notice(reason.clone()),
                }
                Step::Stay
            }
        }
    }

    fn summary<'a>(
        &'a self,
        ended: &'a Ended,
        shown: Shown<'a>,
        elapsed: Duration,
    ) -> SummaryFrame<'a> {
        let account = ended.end.record.last_account();
        SummaryFrame {
            state: &ended.choice,
            end: &ended.end,
            theme: &self.theme,
            mascot: self.mascot,
            status: account.and_then(|id| shown.data.statuses.status_for(id)),
            checking: shown
                .probed
                .zip(account)
                .is_some_and(|(done, id)| !done.contains(id)),
            now: shown.data.now,
            elapsed,
        }
    }

    fn on_summary_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> Step {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                Step::Quit
            } else {
                Step::Stay
            };
        }
        let Some(ended) = &mut self.ended else {
            self.screen = Screen::Home;
            return Step::Stay;
        };
        // As on the accounts screens, `q` goes back.
        let code = if code == KeyCode::Char('q') {
            KeyCode::Esc
        } else {
            code
        };
        match ended.choice.handle_key(code, &ended.end) {
            None => Step::Stay,
            Some(SummaryAction::Home) => {
                self.screen = Screen::Home;
                Step::Stay
            }
            Some(SummaryAction::RunAgain) => {
                Step::Launch(Box::new((ended.end.asked.clone(), ended.request.clone())))
            }
            Some(SummaryAction::Accounts(account)) => {
                self.accounts.open(account);
                self.screen = Screen::Accounts;
                Step::Stay
            }
        }
    }

    /// What the event loop is asked for by the accounts screens.
    fn on_accounts_effect(&mut self, effect: AccountsEffect, accounts: &[AccountConfig]) -> Step {
        match effect {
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
            AccountsEffect::Login(account) => Step::Login(account),
            AccountsEffect::Run(id) => run_on(id, accounts),
            AccountsEffect::SetEnabled(account, enabled) => {
                Step::Manage(Manage::SetEnabled(account, enabled))
            }
            AccountsEffect::Edit(change) => Step::Manage(Manage::Edit(change)),
            AccountsEffect::MeasureProfile(account) => {
                Step::Manage(Manage::MeasureProfile(account))
            }
            AccountsEffect::Remove(removal) => Step::Manage(Manage::Remove(removal)),
            AccountsEffect::PreviewAdd(provider, id) => {
                Step::Manage(Manage::PreviewAdd(provider, id))
            }
            AccountsEffect::ReadImport => Step::Manage(Manage::ReadImport),
            AccountsEffect::Import(providers) => Step::Manage(Manage::Import(providers)),
            AccountsEffect::Add(addition) => Step::Add(Box::new(addition)),
        }
    }

    /// What the event loop is asked for by the home.
    fn on_home_effect(&mut self, effect: HomeEffect, shown: Shown<'_>) -> Step {
        match effect {
            HomeEffect::None => Step::Stay,
            HomeEffect::Quit => Step::Quit,
            HomeEffect::Probe => Step::Probe,
            HomeEffect::Add => {
                self.screen = Screen::Accounts;
                self.accounts.open(None);
                let effect = self.accounts.start_add();
                self.on_accounts_effect(effect, shown.data.accounts)
            }
            HomeEffect::Maintenance => {
                self.screen = Screen::Maintenance;
                self.maintenance.open();
                Step::Stay
            }
            HomeEffect::Doctor => {
                self.screen = Screen::Doctor;
                self.doctor.open();
                Step::Manage(Manage::Check)
            }
            HomeEffect::Settings => {
                self.screen = Screen::Settings;
                self.settings.open();
                Step::Manage(Manage::ReadPreferences)
            }
            HomeEffect::Routing => {
                self.screen = Screen::Routing;
                self.routing.open();
                Step::Manage(Manage::ReadRouting)
            }
            HomeEffect::Import => {
                self.screen = Screen::Accounts;
                self.accounts.open(None);
                let effect = self.accounts.start_import();
                self.on_accounts_effect(effect, shown.data.accounts)
            }
            HomeEffect::Accounts(account) => {
                self.accounts.open(account);
                self.screen = Screen::Accounts;
                Step::Stay
            }
            HomeEffect::Run(target) => launch_of(&target),
            HomeEffect::RunOn(id) => run_on(id, shown.data.accounts),
            HomeEffect::Options(start) => {
                self.open_options(start, shown);
                Step::Stay
            }
            HomeEffect::Login(account) => Step::Login(account),
        }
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
                let effect = self
                    .home
                    .handle_key(code, modifiers, shown.model, elapsed, animate);
                self.on_home_effect(effect, shown)
            }
            Screen::Accounts => {
                let effect = self.accounts.handle_key(code, modifiers, shown.data);
                self.on_accounts_effect(effect, shown.data.accounts)
            }
            Screen::Options | Screen::DryRun => self.on_options_key(code, modifiers, shown),
            Screen::Routing => match self.routing.handle_key(code, modifiers) {
                RoutingEffect::None => Step::Stay,
                RoutingEffect::Back => {
                    self.screen = Screen::Home;
                    Step::Stay
                }
                RoutingEffect::Quit => Step::Quit,
                RoutingEffect::Save(change) => Step::Manage(Manage::Route(change)),
            },
            Screen::Settings => match self.settings.handle_key(code, modifiers) {
                SettingsEffect::None => Step::Stay,
                SettingsEffect::Back => {
                    self.screen = Screen::Home;
                    Step::Stay
                }
                SettingsEffect::Quit => Step::Quit,
                SettingsEffect::Save(change) => Step::Manage(Manage::Prefer(change)),
            },
            Screen::Doctor => match self.doctor.handle_key(code, modifiers) {
                DoctorEffect::None => Step::Stay,
                DoctorEffect::Back => {
                    self.screen = Screen::Home;
                    Step::Stay
                }
                DoctorEffect::Quit => Step::Quit,
                DoctorEffect::Check => Step::Manage(Manage::Check),
            },
            Screen::Maintenance => match self.maintenance.handle_key(code, modifiers) {
                MaintenanceEffect::None => Step::Stay,
                MaintenanceEffect::Back => {
                    self.screen = Screen::Home;
                    Step::Stay
                }
                MaintenanceEffect::Quit => Step::Quit,
                MaintenanceEffect::Check => Step::Manage(Manage::SearchRelease),
                MaintenanceEffect::ReadPlan => Step::Manage(Manage::ReadUninstallPlan),
                MaintenanceEffect::Update(tag) => Step::Update(tag),
            },
            Screen::Welcome => match self.welcome.handle_key(code, modifiers) {
                WelcomeEffect::None => Step::Stay,
                WelcomeEffect::Quit => Step::Quit,
                effect => Step::Manage(Manage::Welcome(effect)),
            },
            Screen::Summary => self.on_summary_key(code, modifiers),
        }
    }

    /// Shows the progress of a running probe, with a spinner that follows the clock.
    fn show_probe(&mut self, probe: &PendingProbe, now: DateTime<Utc>) {
        let tick =
            usize::try_from(now.timestamp_millis().unsigned_abs() / EVENT_POLL_MS).unwrap_or(0);
        self.status = probe.status_line(SPINNER[tick % SPINNER.len()]);
    }

    /// Runs an agent and shows what became of it, reading its quota again behind that.
    fn launch(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        feed: &mut Feed<'_>,
        state: &mut RuntimeState,
        handoff: Handoff,
    ) -> Result<()> {
        let look = Look {
            theme: self.theme,
            mascot: self.mascot,
        };
        let request = handoff.request.clone();
        let end = run_session(guard, look, host, handoff)?;
        feed.reload(state);
        if let Some(account) = end.record.last_account() {
            feed.probe(host, Some(account), state);
        }
        self.status.clear();
        self.ended = Some(Ended {
            end,
            request,
            choice: SummaryState::default(),
        });
        self.screen = Screen::Summary;
        Ok(())
    }

    /// Logs an account in on the shell screen and comes back to the open screen.
    fn sign_in(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        feed: &mut Feed<'_>,
        state: &mut RuntimeState,
        account: &AccountId,
    ) -> Result<()> {
        guard.release();
        let result = host.login(account);
        take_back(guard)?;
        feed.reload(state);
        self.after_login(account, &result);
        Ok(())
    }

    /// Adds an account and, if asked, signs it in right away.
    fn add(
        &mut self,
        guard: &mut TerminalGuard,
        host: &mut impl Host,
        feed: &mut Feed<'_>,
        state: &mut RuntimeState,
        addition: Addition,
    ) -> Result<()> {
        let log_in = addition.log_in;
        match host.add_account(addition.account) {
            Ok(account) => {
                self.accounts.added(account.clone());
                if log_in {
                    return self.sign_in(guard, host, feed, state, &account);
                }
                self.accounts
                    .set_notice(format!("Added '{account}'. Press l to log in."));
            }
            Err(error) => self
                .accounts
                .set_notice(format!("Could not add: {error:#}")),
        }
        Ok(())
    }

    fn after_login(&mut self, account: &AccountId, result: &Result<()>) {
        let notice = match result {
            Ok(()) => format!("Logged in '{account}'"),
            Err(error) => format!("Login of '{account}' failed: {error:#}"),
        };
        match self.screen {
            Screen::Accounts => self.accounts.set_notice(notice),
            Screen::Home
            | Screen::Options
            | Screen::DryRun
            | Screen::Summary
            | Screen::Routing
            | Screen::Settings
            | Screen::Doctor
            | Screen::Maintenance
            | Screen::Welcome => {
                self.home.set_notice(notice);
            }
        }
    }

    /// Does what a step of the first run asks for.
    fn set_up(&mut self, host: &mut impl Host, effect: WelcomeEffect) {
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

    fn search_release(&mut self, host: &impl Host) {
        let job = host.release_check_job();
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            // Nobody may be waiting for it anymore.
            let _ = sender.send(job().map_err(|error| format!("{error:#}")));
        });
        self.searching = Some(receiver);
    }

    /// Takes in the release search once it ends.
    fn receive_release(&mut self) {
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
    fn update(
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

    fn check(&mut self, host: &mut impl Host) {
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

    fn read_preferences(&mut self, host: &mut impl Host) {
        match host.preferences() {
            Ok(preferences) => self.settings.show(preferences),
            Err(error) => self
                .settings
                .set_notice(format!("Could not read the settings: {error:#}")),
        }
    }

    fn prefer(&mut self, host: &mut impl Host, change: PreferenceChange) {
        match host.set_preference(change) {
            Ok(options) => {
                self.theme = options.theme;
                self.mascot = options.mascot();
                self.restyled = Some(options);
                self.redescribe = true;
                self.settings.set_notice("Saved.");
            }
            Err(error) => self
                .settings
                .set_notice(format!("Could not save: {error:#}")),
        }
        self.read_preferences(host);
    }

    /// Passes on to the terminal and the refresh what a saved preference changed.
    fn restyle(&mut self, guard: &mut TerminalGuard, feed: &mut Feed<'_>) -> Result<()> {
        if let Some(options) = self.restyled.take() {
            guard.set_mouse(options.mouse)?;
            feed.schedule.follow(options.refresh);
        }
        Ok(())
    }

    /// Reads the surroundings again after the settings behind them changed.
    fn describe(&mut self, host: &impl Host, surroundings: &mut Surroundings<'_>) {
        if std::mem::take(&mut self.redescribe) {
            (
                surroundings.project,
                surroundings.default_policy,
                surroundings.chains,
            ) = host.describe_project();
        }
    }

    fn read_routing(&mut self, host: &mut impl Host, state: &RuntimeState) {
        match host.routing(state) {
            Ok(view) => self.routing.show(view),
            Err(error) => self
                .routing
                .set_notice(format!("Could not read the settings: {error:#}")),
        }
    }

    fn route(&mut self, host: &mut impl Host, state: &RuntimeState, change: &RoutingChange) {
        let saved = match host.set_routing(change.clone()) {
            Ok(()) => {
                self.routing.saved(change);
                self.routing.set_notice("Saved.");
                self.redescribe = true;
                true
            }
            Err(error) => {
                self.routing
                    .set_notice(format!("Could not save: {error:#}"));
                false
            }
        };
        // What is on disk is shown, saved or not.
        self.read_routing(host, state);
        if let (true, RoutingChange::SaveChain { name, .. }) = (saved, change) {
            self.routing.select_chain(name);
        }
    }

    fn manage(&mut self, host: &mut impl Host, state: &RuntimeState, change: Manage) {
        match change {
            Manage::Welcome(effect) => self.set_up(host, effect),
            Manage::Check => self.check(host),
            Manage::SearchRelease => self.search_release(host),
            Manage::ReadUninstallPlan => match host.uninstall_plan() {
                Ok(plan) => self.maintenance.show_plan(plan),
                Err(error) => self
                    .maintenance
                    .set_notice(format!("Could not look: {error:#}")),
            },
            Manage::ReadPreferences => self.read_preferences(host),
            Manage::Prefer(change) => self.prefer(host, change),
            Manage::ReadRouting => self.read_routing(host, state),
            Manage::Route(change) => self.route(host, state, &change),
            Manage::SetEnabled(account, enabled) => self.set_enabled(host, &account, enabled),
            Manage::Edit(change) => self.edit(host, change),
            Manage::MeasureProfile(account) => self.measure_profile(host, &account),
            Manage::Remove(removal) => self.remove(host, &removal),
            Manage::PreviewAdd(provider, id) => {
                let preview = host.add_preview(provider, id.as_ref());
                self.accounts.set_add_preview(preview);
            }
            Manage::ReadImport => {
                self.accounts
                    .set_import_candidates(host.import_candidates());
            }
            Manage::Import(providers) => self.import(host, providers),
        }
    }

    fn import(&mut self, host: &mut impl Host, providers: Vec<ProviderKind>) {
        self.accounts.set_notice(match host.import(providers) {
            Ok(imported) => import_notice(&imported),
            Err(error) => format!("Could not import: {error:#}"),
        });
    }

    fn set_enabled(&mut self, host: &mut impl Host, account: &AccountId, enabled: bool) {
        self.accounts
            .set_notice(match host.set_enabled(account, enabled) {
                Ok(()) if enabled => format!("Enabled account '{account}'"),
                Ok(()) => format!("Disabled account '{account}'"),
                Err(error) => format!("Could not save: {error:#}"),
            });
    }

    fn measure_profile(&mut self, host: &impl Host, account: &AccountId) {
        if let Some(size) = host.profile_size(account) {
            self.accounts.set_profile_size(account, size);
        }
    }

    fn remove(&mut self, host: &mut impl Host, removal: &Removal) {
        let account = &removal.account;
        let result = host.remove_account(account, removal.purge);
        // A failed deletion of the folder comes after the account is already gone.
        if !host.accounts().iter().any(|known| &known.id == account) {
            self.accounts.removed();
        }
        self.accounts.set_notice(match result {
            Ok(()) if removal.purge => {
                format!("Removed account '{account}' and deleted its profile folder")
            }
            Ok(()) => format!("Removed account '{account}', its profile folder is kept"),
            Err(error) => format!("Could not remove: {error:#}"),
        });
    }

    fn edit(&mut self, host: &mut impl Host, change: AccountChange) {
        let account = &change.account;
        let result = host.edit_account(account, change.label, change.priority);
        self.accounts.set_notice(match result {
            Ok(()) => format!("Updated account '{account}'"),
            Err(error) => format!("Could not save: {error:#}"),
        });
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use toly_core::ProbeFailure;

    /// A host whose probes save a reading, failing for the account `down`.
    struct Probing {
        accounts: Vec<AccountConfig>,
        state_file: std::path::PathBuf,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Host for Probing {
        fn accounts(&self) -> &[AccountConfig] {
            &self.accounts
        }

        fn probe_job(&self, only: Option<&AccountId>) -> ProbeJob {
            let id = only
                .expect("the schedule probes one account at a time")
                .clone();
            self.asked.lock().expect("lock").push(id.to_string());
            let file = self.state_file.clone();
            Box::new(move |_, _| {
                RuntimeState::update_locked(&file, |state| {
                    let status = state.status_for_mut(&id);
                    status.last_probed_at = Some(Utc::now());
                    if id.as_str() == "down" {
                        status.set_probe_failure(ProbeFailure::other("offline"));
                    }
                })?;
                Ok(String::new())
            })
        }

        fn routes(&self, _: &RuntimeState) -> Vec<AgentRoute> {
            unimplemented!()
        }
        fn set_enabled(&mut self, _: &AccountId, _: bool) -> Result<()> {
            unimplemented!()
        }
        fn edit_account(
            &mut self,
            _: &AccountId,
            _: Option<AccountLabel>,
            _: Option<Priority>,
        ) -> Result<()> {
            unimplemented!()
        }
        fn profile_size(&self, _: &AccountId) -> Option<FolderSize> {
            unimplemented!()
        }
        fn remove_account(&mut self, _: &AccountId, _: bool) -> Result<()> {
            unimplemented!()
        }
        fn add_preview(&self, _: ProviderKind, _: Option<&AccountId>) -> AddPreview {
            unimplemented!()
        }
        fn add_account(&mut self, _: NewAccount) -> Result<AccountId> {
            unimplemented!()
        }
        fn import_candidates(&self) -> Vec<ImportCandidate> {
            unimplemented!()
        }
        fn import(&mut self, _: Vec<ProviderKind>) -> Result<Vec<Imported>> {
            unimplemented!()
        }
        fn routing(&mut self, _: &RuntimeState) -> Result<RoutingView> {
            unimplemented!()
        }
        fn set_routing(&mut self, _: RoutingChange) -> Result<()> {
            unimplemented!()
        }
        fn describe_project(&self) -> (String, String, Vec<ChainName>) {
            unimplemented!()
        }
        fn preferences(&mut self) -> Result<Preferences> {
            unimplemented!()
        }
        fn set_preference(&mut self, _: PreferenceChange) -> Result<UiOptions> {
            unimplemented!()
        }
        fn finish_setup(&mut self) -> Result<()> {
            unimplemented!()
        }
        fn release_check_job(&self) -> ReleaseCheckJob {
            unimplemented!()
        }
        fn update(&mut self, _: &str) -> UpdateOutcome {
            unimplemented!()
        }
        fn uninstall_plan(&self) -> Result<UninstallPlan> {
            unimplemented!()
        }
        fn doctor(&mut self) -> Result<Vec<CheckItem>> {
            unimplemented!()
        }
        fn profile_of(&self, _: &AccountConfig) -> String {
            unimplemented!()
        }
        fn plan(&self, _: &RunRequest, _: &RuntimeState) -> Result<RunPlan> {
            unimplemented!()
        }
        fn run_agent(&mut self, _: &RunRequest, _: &mut dyn RunObserver) -> Result<AgentExit> {
            unimplemented!()
        }
        fn login(&mut self, _: &AccountId) -> Result<()> {
            unimplemented!()
        }
    }

    #[test]
    fn automatic_refreshes_take_in_readings_without_a_status_and_back_off_failures() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state_file = dir.path().join("state.json");
        let account = |id: &str| {
            AccountConfig::new(
                id.parse().expect("id"),
                ProviderKind::Codex,
                id.parse().expect("label"),
            )
        };
        let host = Probing {
            accounts: vec![account("up"), account("down")],
            state_file: state_file.clone(),
            asked: Arc::default(),
        };
        let mut feed = Feed::new(&state_file, RefreshSettings::default());
        let (mut state, mut status) = (RuntimeState::default(), String::new());
        let opened = Utc::now();

        feed.refresh(&host, &state, opened);
        while !feed.refreshing.is_empty() {
            std::thread::yield_now();
            feed.sync(&mut state, &mut status);
        }

        assert_eq!(state.statuses.len(), 2);
        assert_eq!(status, "");
        // Past the interval but within the doubled wait of the failed one.
        feed.refresh(&host, &state, opened + chrono::TimeDelta::seconds(450));
        assert_eq!(*host.asked.lock().expect("lock"), ["up", "down", "up"]);
    }

    #[test]
    fn automatic_refreshes_wait_while_the_user_watches_a_probe() {
        let dir = tempfile::tempdir().expect("temp dir");
        let state_file = dir.path().join("state.json");
        let host = Probing {
            accounts: vec![AccountConfig::new(
                "up".parse().expect("id"),
                ProviderKind::Codex,
                "up".parse().expect("label"),
            )],
            state_file: state_file.clone(),
            asked: Arc::default(),
        };
        let mut feed = Feed::new(&state_file, RefreshSettings::default());
        let state = RuntimeState::default();
        let id = host.accounts[0].id.clone();

        assert!(feed.probe(&host, Some(&id), &state));
        feed.refresh(&host, &state, Utc::now() + chrono::TimeDelta::hours(1));

        assert_eq!(feed.refreshing.len(), 0);
        assert_eq!(*host.asked.lock().expect("lock"), ["up"]);
    }

    #[test]
    fn only_a_run_that_measures_quota_first_launches_without_a_plan() {
        let preview = |require_quota| Preview {
            request: Ok(RunRequest {
                require_quota,
                ..AgentTarget::Provider(toly_core::ProviderKind::Claude).request(false)
            }),
            plan: Err("no account has quota left".to_owned()),
        };

        assert_eq!(
            preview(false).launchable(),
            Err("no account has quota left".to_owned())
        );
        assert!(preview(true).launchable().is_ok());
    }

    #[test]
    fn the_import_notice_names_the_accounts_still_to_sign_in() {
        let imported = |id: &str, needs_login| Imported {
            id: id.parse().expect("id"),
            needs_login,
        };

        assert_eq!(import_notice(&[]), "Nothing was imported.");
        assert_eq!(
            import_notice(&[imported("claude-host", false)]),
            "Imported claude-host."
        );
        assert_eq!(
            import_notice(&[imported("claude-host", false), imported("agy-host", true)]),
            "Imported claude-host, agy-host. Log in: agy-host."
        );
    }
}
