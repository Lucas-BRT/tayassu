//! The routing screen: what decides which account a run in this project uses, and the
//! fallback chains.

mod editor;
#[cfg(test)]
mod tests;
mod view;

use crossterm::event::{KeyCode, KeyModifiers};
use toly_core::{AccountId, ChainName, ProviderKind, SelectionPolicy};

pub(super) use view::RoutingFrame;

/// The policies, in the order the screen offers them.
const POLICIES: [SelectionPolicy; 3] = [
    SelectionPolicy::MostQuota,
    SelectionPolicy::Priority,
    SelectionPolicy::SoonestReset,
];

/// The preferred account of one provider in the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Preference {
    pub(crate) provider: ProviderKind,
    pub(crate) current: Option<AccountId>,
    /// The accounts of the provider.
    pub(crate) choices: Vec<AccountId>,
}

/// A chain a run can be given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChainSummary {
    pub(crate) name: ChainName,
    /// toly has it without configuration; its order is the one of now.
    pub(crate) built_in: bool,
    pub(crate) targets: Vec<String>,
}

/// The routing settings as they stand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RoutingView {
    /// Where the interface was opened.
    pub(crate) directory: String,
    /// The project file that applies, or the one the first change would create.
    pub(crate) file: String,
    pub(crate) file_exists: bool,
    pub(crate) project_policy: Option<SelectionPolicy>,
    pub(crate) project_chain: Option<ChainName>,
    pub(crate) preferences: Vec<Preference>,
    pub(crate) global_policy: SelectionPolicy,
    pub(crate) chains: Vec<ChainSummary>,
    /// The targets a chain of the user can be given.
    pub(crate) known_targets: Vec<String>,
}

/// One routing setting to save. `None` takes a project setting out of its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RoutingChange {
    ProjectPolicy(Option<SelectionPolicy>),
    ProjectChain(Option<ChainName>),
    Preferred(ProviderKind, Option<AccountId>),
    GlobalPolicy(SelectionPolicy),
    /// Writes a chain of the user; `new` refuses to replace one.
    SaveChain {
        name: ChainName,
        targets: Vec<String>,
        new: bool,
    },
    DeleteChain(ChainName),
}

/// A line of the settings tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Setting {
    ProjectPolicy,
    ProjectChain,
    /// The preference at this place of [`RoutingView::preferences`].
    Preferred(usize),
    GlobalPolicy,
}

impl RoutingView {
    fn settings(&self) -> Vec<Setting> {
        [Setting::ProjectPolicy, Setting::ProjectChain]
            .into_iter()
            .chain((0..self.preferences.len()).map(Setting::Preferred))
            .chain([Setting::GlobalPolicy])
            .collect()
    }

    /// What `setting` can be set to, with the choice that is in force now.
    fn choices(&self, setting: Setting) -> (Vec<(String, RoutingChange)>, usize) {
        let mut choices = Vec::new();
        let mut current = 0;
        let mut offer = |label: String, change: RoutingChange, in_force: bool| {
            if in_force {
                current = choices.len();
            }
            choices.push((label, change));
        };
        match setting {
            Setting::ProjectPolicy => {
                offer(
                    format!("the global one ({})", self.global_policy),
                    RoutingChange::ProjectPolicy(None),
                    self.project_policy.is_none(),
                );
                for policy in POLICIES {
                    offer(
                        policy.to_string(),
                        RoutingChange::ProjectPolicy(Some(policy)),
                        self.project_policy == Some(policy),
                    );
                }
            }
            Setting::ProjectChain => {
                offer(
                    "none".to_owned(),
                    RoutingChange::ProjectChain(None),
                    self.project_chain.is_none(),
                );
                for chain in &self.chains {
                    offer(
                        chain.name.to_string(),
                        RoutingChange::ProjectChain(Some(chain.name.clone())),
                        self.project_chain.as_ref() == Some(&chain.name),
                    );
                }
            }
            Setting::Preferred(at) => {
                if let Some(preference) = self.preferences.get(at) {
                    let provider = preference.provider;
                    offer(
                        "none".to_owned(),
                        RoutingChange::Preferred(provider, None),
                        preference.current.is_none(),
                    );
                    for id in &preference.choices {
                        offer(
                            id.to_string(),
                            RoutingChange::Preferred(provider, Some(id.clone())),
                            preference.current.as_ref() == Some(id),
                        );
                    }
                }
            }
            Setting::GlobalPolicy => {
                for policy in POLICIES {
                    offer(
                        policy.to_string(),
                        RoutingChange::GlobalPolicy(policy),
                        self.global_policy == policy,
                    );
                }
            }
        }
        (choices, current)
    }
}

/// Which tab is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Settings,
    Chains,
}

/// The open list of values of one setting.
#[derive(Debug, Clone)]
struct Chooser {
    setting: Setting,
    choices: Vec<(String, RoutingChange)>,
    /// The choice in force, which picking again does not save.
    current: usize,
    cursor: usize,
}

/// What a key on this screen asks the event loop to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RoutingEffect {
    None,
    /// Return to the home.
    Back,
    Quit,
    Save(RoutingChange),
}

/// What the user has chosen on the routing screen.
#[derive(Debug, Clone, Default)]
pub(super) struct RoutingState {
    /// Absent until it is read, or when it cannot be.
    view: Option<RoutingView>,
    tab: Tab,
    setting: usize,
    chain: usize,
    chooser: Option<Chooser>,
    editor: Option<editor::ChainEditor>,
    /// The chain asked to be deleted, and whether the cursor is on deleting it.
    deletion: Option<(ChainName, bool)>,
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

impl RoutingState {
    /// Starts the screen over, before its settings are read.
    pub(super) fn open(&mut self) {
        *self = Self::default();
    }

    /// Shows the settings as read, keeping the selection.
    pub(super) fn show(&mut self, view: RoutingView) {
        self.setting = self.setting.min(view.settings().len().saturating_sub(1));
        self.chain = self.chain.min(view.chains.len().saturating_sub(1));
        self.view = Some(view);
    }

    /// Closes what `change` was saved from.
    pub(super) fn saved(&mut self, change: &RoutingChange) {
        match change {
            RoutingChange::SaveChain { .. } => self.editor = None,
            RoutingChange::DeleteChain(_) => self.deletion = None,
            _ => {}
        }
    }

    /// Selects the chain called `name`, if it is listed.
    pub(super) fn select_chain(&mut self, name: &ChainName) {
        let listed = self
            .view
            .as_ref()
            .and_then(|view| view.chains.iter().position(|chain| chain.name == *name));
        self.chain = listed.unwrap_or(self.chain);
    }

    /// Replaces the answer to the last choice.
    pub(super) fn set_notice(&mut self, notice: impl Into<String>) {
        self.notice = Some(notice.into());
    }

    fn handle_chooser_key(&mut self, code: KeyCode) -> RoutingEffect {
        let Some(chooser) = &mut self.chooser else {
            return RoutingEffect::None;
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
                let picked = (chooser.cursor != chooser.current)
                    .then(|| chooser.choices.get(chooser.cursor))
                    .flatten()
                    .map(|(_, change)| change.clone());
                self.chooser = None;
                if let Some(change) = picked {
                    return RoutingEffect::Save(change);
                }
            }
            _ => {}
        }
        RoutingEffect::None
    }

    fn handle_editor_key(&mut self, code: KeyCode) -> RoutingEffect {
        let Some(open) = &mut self.editor else {
            return RoutingEffect::None;
        };
        self.notice = None;
        match open.handle_key(code) {
            editor::Edited::Open => {}
            editor::Edited::Refused(why) => self.notice = Some(why.to_owned()),
            editor::Edited::Discarded => self.editor = None,
            editor::Edited::Save { name, targets, new } => {
                return RoutingEffect::Save(RoutingChange::SaveChain { name, targets, new });
            }
        }
        RoutingEffect::None
    }

    fn handle_deletion_key(&mut self, code: KeyCode) -> RoutingEffect {
        let Some((name, delete)) = &mut self.deletion else {
            return RoutingEffect::None;
        };
        match code {
            KeyCode::Down | KeyCode::Up | KeyCode::Char('j' | 'k') => *delete = !*delete,
            KeyCode::Enter if *delete => {
                return RoutingEffect::Save(RoutingChange::DeleteChain(name.clone()));
            }
            KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') => self.deletion = None,
            _ => {}
        }
        RoutingEffect::None
    }

    /// What the keys of the chains tab that change a chain do.
    fn handle_chain_key(&mut self, code: KeyCode) {
        let Some(view) = &self.view else {
            return;
        };
        let known = view.known_targets.clone();
        let selected = view.chains.get(self.chain);
        match (code, selected) {
            (KeyCode::Char('n'), _) => {
                self.notice = None;
                let taken = view.chains.iter().map(|chain| chain.name.clone()).collect();
                self.editor = Some(editor::ChainEditor::create(known, taken));
            }
            (KeyCode::Enter | KeyCode::Char('d'), Some(chain)) if chain.built_in => {
                self.notice =
                    Some("A built-in chain cannot be changed. Press n for your own.".to_owned());
            }
            (KeyCode::Enter, Some(chain)) => {
                self.notice = None;
                self.editor = Some(editor::ChainEditor::of(
                    chain.name.to_string(),
                    chain.targets.clone(),
                    known,
                ));
            }
            (KeyCode::Char('d'), Some(chain)) => {
                self.notice = None;
                self.deletion = Some((chain.name.clone(), false));
            }
            _ => {}
        }
    }

    /// Handles one key.
    pub(super) fn handle_key(&mut self, code: KeyCode, modifiers: KeyModifiers) -> RoutingEffect {
        if modifiers.contains(KeyModifiers::CONTROL) {
            return if code == KeyCode::Char('c') {
                RoutingEffect::Quit
            } else {
                RoutingEffect::None
            };
        }
        // Every key is text while a name is typed, `q` and `?` included.
        if self.editor.is_some() {
            return self.handle_editor_key(code);
        }
        if self.deletion.is_some() {
            return self.handle_deletion_key(code);
        }
        let closes = matches!(code, KeyCode::Char('q') | KeyCode::Esc);
        if self.help {
            self.help = !(closes || code == KeyCode::Char('?'));
            return RoutingEffect::None;
        }
        if self.chooser.is_some() {
            return self.handle_chooser_key(code);
        }
        if closes {
            return RoutingEffect::Back;
        }
        match code {
            KeyCode::Char('?') => self.help = true,
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Left | KeyCode::Right => {
                self.notice = None;
                self.tab = match self.tab {
                    Tab::Settings => Tab::Chains,
                    Tab::Chains => Tab::Settings,
                };
            }
            KeyCode::Down | KeyCode::Char('j') => self.step(true),
            KeyCode::Up | KeyCode::Char('k') => self.step(false),
            KeyCode::Enter if self.tab == Tab::Settings => self.open_chooser(),
            code if self.tab == Tab::Chains => self.handle_chain_key(code),
            _ => {}
        }
        RoutingEffect::None
    }

    fn step(&mut self, forward: bool) {
        let Some(view) = &self.view else {
            return;
        };
        match self.tab {
            Tab::Settings => {
                self.setting = stepped(self.setting, view.settings().len(), forward);
            }
            Tab::Chains => self.chain = stepped(self.chain, view.chains.len(), forward),
        }
    }

    fn open_chooser(&mut self) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(setting) = view.settings().get(self.setting).copied() else {
            return;
        };
        let (choices, current) = view.choices(setting);
        self.notice = None;
        self.chooser = Some(Chooser {
            setting,
            choices,
            current,
            cursor: current,
        });
    }
}
