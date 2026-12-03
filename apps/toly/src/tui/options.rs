//! The options of a run: what can be chosen, the request the choices make and the
//! command line that makes the same one.

#[cfg(test)]
mod tests;
pub(super) mod view;

use crate::run::agents::AgentTarget;
use crate::run::routing::RunRequest;
use crossterm::event::{KeyCode, KeyModifiers};
use std::borrow::Cow;
use std::collections::BTreeSet;
use toly_core::{
    AccountConfig, AccountId, AccountStatus, ChainName, ModelBucket, ProviderKind, SelectionPolicy,
};

/// The policies a run may ask for, besides leaving the choice to the configuration.
const POLICIES: [SelectionPolicy; 3] = [
    SelectionPolicy::Priority,
    SelectionPolicy::MostQuota,
    SelectionPolicy::SoonestReset,
];

/// What there is to choose from.
#[derive(Debug, Clone, Copy)]
pub(super) struct OptionsData<'a> {
    pub(super) accounts: &'a [AccountConfig],
    pub(super) statuses: &'a [AccountStatus],
    /// The fallback chains of the configuration, by name.
    pub(super) chains: &'a [ChainName],
}

impl OptionsData<'_> {
    /// The providers with an account that may run.
    fn agents(&self) -> Vec<ProviderKind> {
        let mut agents = Vec::new();
        for account in self.accounts.iter().filter(|account| account.enabled) {
            if !agents.contains(&account.provider) {
                agents.push(account.provider);
            }
        }
        agents
    }

    fn targets(&self, agent: ProviderKind) -> Vec<Target> {
        let accounts = self
            .accounts
            .iter()
            .filter(|account| account.enabled && account.provider == agent)
            .map(|account| Target::Account(account.id.clone()));
        let chains = self.chains.iter().cloned().map(Target::Chain);
        std::iter::once(Target::Automatic)
            .chain(accounts)
            .chain(chains)
            .collect()
    }

    /// The default bucket, then every other one measured on the accounts `target` allows.
    fn models(&self, agent: ProviderKind, target: &Target) -> Vec<Option<ModelBucket>> {
        let measured: BTreeSet<&ModelBucket> = self
            .accounts
            .iter()
            .filter(|account| match target {
                Target::Automatic => account.enabled && account.provider == agent,
                Target::Account(id) => &account.id == id,
                Target::Chain(_) => false,
            })
            .filter_map(|account| {
                self.statuses
                    .iter()
                    .find(|status| status.account_id == account.id)
            })
            .flat_map(|status| status.windows.iter().map(|window| &window.bucket))
            .collect();
        let default = ModelBucket::default_bucket();
        std::iter::once(None)
            .chain(
                measured
                    .into_iter()
                    .filter(|bucket| **bucket != default)
                    .map(|bucket| Some(bucket.clone())),
            )
            .collect()
    }
}

/// Which accounts a run may use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Target {
    /// Routing chooses among the agent's accounts.
    #[default]
    Automatic,
    Account(AccountId),
    /// A fallback chain, which names its own agents and models.
    Chain(ChainName),
}

/// A line or button that can have the focus, in the order the keys visit them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Field {
    #[default]
    Agent,
    Target,
    Model,
    Policy,
    Arguments,
    Failover,
    RequireQuota,
    Launch,
    DryRun,
    Cancel,
}

impl Field {
    const ORDER: [Self; 10] = [
        Self::Agent,
        Self::Target,
        Self::Model,
        Self::Policy,
        Self::Arguments,
        Self::Failover,
        Self::RequireQuota,
        Self::Launch,
        Self::DryRun,
        Self::Cancel,
    ];

    fn neighbour(self, forward: bool) -> Self {
        let count = Self::ORDER.len();
        let at = Self::ORDER.iter().position(|&f| f == self).unwrap_or(0);
        Self::ORDER[(at + if forward { 1 } else { count - 1 }) % count]
    }

    const fn is_button(self) -> bool {
        matches!(self, Self::Launch | Self::DryRun | Self::Cancel)
    }
}

/// What a key on the options asks the event loop to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OptionsEffect {
    None,
    Back,
    Quit,
    Launch,
    DryRun,
}

/// What the dry run screen remembers.
#[derive(Debug, Clone, Default)]
pub(super) struct DryRunState {
    /// Name and value of each row, from the plan at the time the screen opened.
    pub(super) rows: Vec<(String, String)>,
    pub(super) scroll: usize,
    /// "Back" is selected instead of "Launch".
    pub(super) back: bool,
}

impl DryRunState {
    pub(super) fn new(rows: Vec<(String, String)>) -> Self {
        Self {
            rows,
            ..Self::default()
        }
    }

    /// Handles one key. "Back" and `esc` return to the options.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> OptionsEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                OptionsEffect::Quit
            } else {
                OptionsEffect::None
            };
        }
        let last = self.rows.len().saturating_sub(view::DRY_RUN_ROWS);
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.scroll = (self.scroll + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Left
            | KeyCode::Right
            | KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Char('h' | 'l') => self.back = !self.back,
            KeyCode::Esc | KeyCode::Char('q') => return OptionsEffect::Back,
            KeyCode::Enter if self.back => return OptionsEffect::Back,
            KeyCode::Enter => return OptionsEffect::Launch,
            _ => {}
        }
        OptionsEffect::None
    }
}

/// The choices of one run.
#[derive(Debug, Clone)]
pub(super) struct OptionsState {
    agent: ProviderKind,
    target: Target,
    model: Option<ModelBucket>,
    /// `None` leaves the policy to the project or the global configuration.
    policy: Option<SelectionPolicy>,
    arguments: String,
    failover: bool,
    require_quota: bool,
    focus: Field,
    /// Why the last choice could not be carried out.
    notice: Option<String>,
}

/// The element `step` places from `current`, going around.
fn cycled<T: Clone + PartialEq>(choices: &[T], current: &T, forward: bool) -> T {
    let count = choices.len();
    let next = match choices.iter().position(|choice| choice == current) {
        Some(at) => (at + if forward { 1 } else { count - 1 }) % count,
        None => 0,
    };
    choices.get(next).unwrap_or(current).clone()
}

impl OptionsState {
    /// Options that start on `asked`. `None` when no account may run.
    pub(super) fn open(asked: Option<&AgentTarget>, data: OptionsData<'_>) -> Option<Self> {
        let agents = data.agents();
        let first = *agents.first()?;
        let (agent, target) = match asked {
            Some(AgentTarget::Provider(provider)) if agents.contains(provider) => {
                (*provider, Target::Automatic)
            }
            Some(AgentTarget::Chain(name)) => (first, Target::Chain(name.clone())),
            _ => (first, Target::Automatic),
        };
        Some(Self {
            agent,
            target,
            model: None,
            policy: None,
            arguments: String::new(),
            failover: true,
            require_quota: false,
            focus: Field::default(),
            notice: None,
        })
    }

    /// Aims the run at `account`.
    pub(super) fn choose_account(&mut self, account: AccountId) {
        self.target = Target::Account(account);
    }

    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    /// Why `field` cannot be changed for the chosen target.
    pub(super) fn not_applicable(&self, field: Field) -> Option<&'static str> {
        match (&self.target, field) {
            (Target::Account(_), Field::Policy) => Some("a named account is not ranked"),
            (Target::Account(_), Field::Failover) => Some("a named account never fails over"),
            (Target::Account(_), Field::RequireQuota) => Some("not available for a named account"),
            (Target::Chain(_), Field::Agent) => Some("the chain names its agents"),
            (Target::Chain(_), Field::Model) => Some("the chain names its models"),
            _ => None,
        }
    }

    /// The arguments for the agent, split as a shell would.
    fn split_arguments(&self) -> Result<Vec<String>, String> {
        shlex::split(&self.arguments)
            .ok_or_else(|| "Arguments: a quote or escape is not closed.".to_owned())
    }

    /// The request the choices make. A choice that does not apply is left out.
    ///
    /// # Errors
    ///
    /// Returns what is wrong with the typed arguments.
    pub(super) fn request(&self) -> Result<RunRequest, String> {
        let args = self.split_arguments()?;
        let applies = |field| self.not_applicable(field).is_none();
        let (account, provider, chain) = match &self.target {
            Target::Automatic => (None, Some(self.agent), None),
            Target::Account(id) => (Some(id.clone()), Some(self.agent), None),
            Target::Chain(name) => (None, None, Some(name.clone())),
        };
        Ok(RunRequest {
            account,
            provider,
            chain,
            model: self.model.clone().filter(|_| applies(Field::Model)),
            policy: self.policy.filter(|_| applies(Field::Policy)),
            autocompact: None,
            dry_run: false,
            require_quota: self.require_quota && applies(Field::RequireQuota),
            failover: self.failover && applies(Field::Failover),
            resume: None,
            args,
        })
    }

    /// What the run is called in the handoff and the summary.
    pub(super) fn asked(&self) -> String {
        match &self.target {
            Target::Chain(name) => AgentTarget::Chain(name.clone()).name(),
            Target::Automatic | Target::Account(_) => self.agent.to_string(),
        }
    }

    fn change(&mut self, forward: bool, data: OptionsData<'_>) {
        if self.not_applicable(self.focus).is_some() {
            return;
        }
        match self.focus {
            Field::Agent => {
                self.agent = cycled(&data.agents(), &self.agent, forward);
                self.target = Target::Automatic;
                self.model = None;
            }
            Field::Target => {
                self.target = cycled(&data.targets(self.agent), &self.target, forward);
                self.model = None;
            }
            Field::Model => {
                let models = data.models(self.agent, &self.target);
                self.model = cycled(&models, &self.model, forward);
            }
            Field::Policy => {
                let policies: Vec<_> = std::iter::once(None).chain(POLICIES.map(Some)).collect();
                self.policy = cycled(&policies, &self.policy, forward);
            }
            Field::Failover => self.failover = !self.failover,
            Field::RequireQuota => self.require_quota = !self.require_quota,
            Field::Launch | Field::DryRun | Field::Cancel => {
                self.focus = self.focus.neighbour(forward);
            }
            Field::Arguments => {}
        }
    }

    /// Handles one key. `q` goes back and `j k h l` move, except while typing arguments.
    pub(super) fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        data: OptionsData<'_>,
    ) -> OptionsEffect {
        let typing = self.focus == Field::Arguments;
        if modifiers.contains(KeyModifiers::CONTROL) {
            return match code {
                KeyCode::Char('c') => OptionsEffect::Quit,
                KeyCode::Char('u') if typing => {
                    self.arguments.clear();
                    OptionsEffect::None
                }
                _ => OptionsEffect::None,
            };
        }
        let code = match code {
            KeyCode::Char('j') if !typing => KeyCode::Down,
            KeyCode::Char('k') if !typing => KeyCode::Up,
            KeyCode::Char('h') if !typing => KeyCode::Left,
            KeyCode::Char('l') if !typing => KeyCode::Right,
            KeyCode::Char('q') if !typing => KeyCode::Esc,
            other => other,
        };
        self.notice = None;
        match code {
            KeyCode::Esc => return OptionsEffect::Back,
            KeyCode::Down | KeyCode::Tab => self.focus = self.focus.neighbour(true),
            KeyCode::Up | KeyCode::BackTab => self.focus = self.focus.neighbour(false),
            KeyCode::Left if !typing => self.change(false, data),
            KeyCode::Right if !typing => self.change(true, data),
            KeyCode::Char(' ') if !typing && !self.focus.is_button() => self.change(true, data),
            KeyCode::Backspace if typing => {
                self.arguments.pop();
            }
            KeyCode::Char(letter) if typing => self.arguments.push(letter),
            KeyCode::Enter => match self.focus {
                Field::Launch => return OptionsEffect::Launch,
                Field::DryRun => return OptionsEffect::DryRun,
                Field::Cancel => return OptionsEffect::Back,
                // A toggle flips; any other line confirms what it shows and moves on.
                Field::Failover | Field::RequireQuota => self.change(true, data),
                _ => self.focus = self.focus.neighbour(true),
            },
            _ => {}
        }
        OptionsEffect::None
    }
}

/// The command line that asks for the same run as `request`.
pub(super) fn shell_command(request: &RunRequest) -> String {
    let mut words = vec!["toly".to_owned(), "run".to_owned()];
    if let Some(provider) = request.provider {
        words.push(provider.to_string());
    }
    let named = [
        (
            "--account",
            request.account.as_ref().map(ToString::to_string),
        ),
        ("--chain", request.chain.as_ref().map(ToString::to_string)),
        ("--model", request.model.as_ref().map(ToString::to_string)),
        ("--policy", request.policy.map(|p| p.as_str().to_owned())),
    ];
    for (option, value) in named {
        if let Some(value) = value {
            words.extend([option.to_owned(), value]);
        }
    }
    // A named account takes neither option.
    if request.account.is_none() {
        if !request.failover {
            words.push("--no-failover".to_owned());
        }
        if request.require_quota {
            words.push("--require-quota".to_owned());
        }
    }
    if !request.args.is_empty() {
        words.push("--".to_owned());
        words.extend(request.args.iter().cloned());
    }
    let quoted: Vec<_> = words
        .iter()
        .map(|word| {
            // Only a NUL byte cannot be quoted, and no terminal key types one.
            shlex::try_quote(word).map_or_else(|_| word.clone(), Cow::into_owned)
        })
        .collect();
    quoted.join(" ")
}
