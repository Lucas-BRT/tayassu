//! The screens and what a key asks the event loop to do.

use crate::ops::import::Imported;
use crate::ops::setup::SetupOperation;
use crate::run::agents::{AgentRoute, AgentTarget};
use crate::run::decision::RunPlan;
use crate::run::routing::RunRequest;
use crate::tui::accounts::{AccountChange, AccountsData, Addition, Removal};
use crate::tui::home::HomeModel;
use crate::tui::launch::{SessionEnd, SummaryState};
use crate::tui::maintenance::MaintenanceStart;
use crate::tui::options::{OptionsData, OptionsState};
use crate::tui::routing::RoutingChange;
use crate::tui::run::host::{Host, Surroundings};
use crate::tui::settings::PreferenceChange;
use crate::tui::welcome::WelcomeEffect;
use anyhow::Result;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use std::collections::HashSet;
use toly_core::{AccountConfig, AccountId, AutocompactPreset, ProviderKind};
use toly_store::RuntimeState;

/// The key a terminal event stands for. The wheel moves the selection like the arrows.
pub(in crate::tui::run) fn key_of(event: &Event) -> Option<(KeyCode, KeyModifiers)> {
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

/// Quits from the small-terminal notice. `Esc` never quits the app, matching every other screen.
pub(in crate::tui) fn is_quit(code: KeyCode, modifiers: KeyModifiers) -> bool {
    (code == KeyCode::Char('q') && !modifiers.contains(KeyModifiers::CONTROL))
        || (code == KeyCode::Char('c') && modifiers.contains(KeyModifiers::CONTROL))
}

/// Which screen is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui::run) enum Screen {
    Home,
    Accounts,
    Options,
    DryRun,
    Summary,
    Routing,
    Settings,
    Doctor,
    Maintenance,
    Sessions,
    Telemetry,
    Welcome,
}

/// What a key asks of the event loop.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui::run) enum Step {
    Stay,
    Probe,
    LoadSessions,
    LoadTelemetry(Option<AccountId>),
    Manage(Manage),
    Add(Box<Addition>),
    /// Install the release with this tag, which takes the terminal.
    Update(String),
    /// Run native self-updaters for provider CLIs, which takes the terminal.
    UpdateProviders(Option<ProviderKind>),
    Quit,
    /// Run an agent: what it is called and what is asked.
    Launch(Box<(String, RunRequest)>),
    Login(AccountId),
}

/// What an import did, naming the accounts that still have to be signed in.
pub(in crate::tui::run) fn import_notice(imported: &[Imported]) -> String {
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
#[derive(Debug, Clone, PartialEq)]
pub(in crate::tui::run) enum Manage {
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
    CalibrateAutocompact(AutocompactPreset),
    Check,
    LoadMaintenance(MaintenanceStart),
    ApplySetup(SetupOperation),
    SearchRelease,
    ReadUninstallPlan,
    Welcome(WelcomeEffect),
}

/// What one frame shows, and what its keys act on.
#[derive(Clone, Copy)]
pub(in crate::tui::run) struct Shown<'a> {
    pub(in crate::tui::run) model: &'a HomeModel,
    pub(in crate::tui::run) routes: &'a [AgentRoute],
    pub(in crate::tui::run) data: AccountsData<'a>,
    pub(in crate::tui::run) probed: Option<&'a HashSet<AccountId>>,
    pub(in crate::tui::run) profile: &'a dyn Fn(&AccountConfig) -> String,
    pub(in crate::tui::run) surroundings: &'a Surroundings<'a>,
    /// What the open options would launch.
    pub(in crate::tui::run) preview: Option<&'a Preview>,
}

impl<'a> Shown<'a> {
    pub(in crate::tui::run) fn options_data(&self) -> OptionsData<'a> {
        OptionsData {
            accounts: self.data.accounts,
            statuses: self.data.statuses,
            chains: &self.surroundings.chains,
        }
    }
}

/// The run the options ask for, and what it would launch.
pub(in crate::tui::run) struct Preview {
    pub(in crate::tui::run) request: Result<RunRequest, String>,
    pub(in crate::tui::run) plan: Result<RunPlan, String>,
}

impl Preview {
    pub(in crate::tui::run) fn new(
        options: &OptionsState,
        host: &impl Host,
        state: &RuntimeState,
    ) -> Self {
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
    pub(in crate::tui::run) fn launchable(&self) -> Result<RunRequest, String> {
        let request = self.request.clone()?;
        match &self.plan {
            Err(reason) if !request.require_quota => Err(reason.clone()),
            _ => Ok(request),
        }
    }
}

/// A finished run and what is needed to repeat it.
pub(in crate::tui::run) struct Ended {
    pub(in crate::tui::run) end: SessionEnd,
    pub(in crate::tui::run) request: RunRequest,
    pub(in crate::tui::run) choice: SummaryState,
}

/// Runs the agent of account `id` on it, named after its provider.
pub(in crate::tui::run) fn run_on(id: AccountId, accounts: &[AccountConfig]) -> Step {
    let asked = accounts
        .iter()
        .find(|account| account.id == id)
        .map_or_else(|| id.to_string(), |account| account.provider.to_string());
    Step::Launch(Box::new((asked, RunRequest::on_account(id))))
}

pub(in crate::tui::run) fn launch_of(target: &AgentTarget) -> Step {
    Step::Launch(Box::new((target.name(), target.request(false))))
}
