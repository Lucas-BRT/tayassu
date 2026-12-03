//! The agents that can be run from the current directory and where each one would go now.

use crate::app::App;
use crate::run::decision::Selection;
use crate::run::routing::RunRequest;
use std::path::Path;
use toly_core::{AccountId, AccountRouter, ChainName, ProviderKind};
use toly_store::{ProjectConfig, RuntimeState};

/// What `toly run` is asked for, without naming an account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AgentTarget {
    Provider(ProviderKind),
    /// A fallback chain from `config.toml`.
    Chain(ChainName),
}

impl AgentTarget {
    /// The command line name of the agent.
    pub(crate) fn name(&self) -> String {
        match self {
            Self::Provider(provider) => provider.to_string(),
            Self::Chain(name) => format!("chain {name}"),
        }
    }

    /// The request `toly run <target>` makes, with failover.
    pub(crate) fn request(&self, dry_run: bool) -> RunRequest {
        let (provider, chain) = match self {
            Self::Provider(provider) => (Some(*provider), None),
            Self::Chain(name) => (None, Some(name.clone())),
        };
        RunRequest {
            account: None,
            provider,
            chain,
            model: None,
            policy: None,
            autocompact: None,
            dry_run,
            require_quota: false,
            failover: true,
            resume: None,
            args: Vec::new(),
        }
    }
}

impl RunRequest {
    /// The request `toly run --account <id>` makes. A named account never fails over.
    pub(crate) fn on_account(account: AccountId) -> Self {
        Self {
            account: Some(account),
            provider: None,
            chain: None,
            model: None,
            policy: None,
            autocompact: None,
            dry_run: false,
            require_quota: false,
            failover: false,
            resume: None,
            args: Vec::new(),
        }
    }
}

/// An agent and the account routing would give it, or why it has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentRoute {
    pub(crate) target: AgentTarget,
    pub(crate) selection: Result<Selection, String>,
}

impl App {
    /// Every agent of the project in `cwd`, the recommended one first.
    ///
    /// A project fallback chain comes first. Providers follow: those the project pins an
    /// account for, then those already run in `cwd`, then the rest, each group in the
    /// order the accounts were connected. Routing is the one `toly where` uses.
    pub(crate) fn agent_routes(
        &self,
        state: &RuntimeState,
        project: Option<&ProjectConfig>,
        cwd: &Path,
    ) -> Vec<AgentRoute> {
        let mut providers: Vec<ProviderKind> = Vec::new();
        for account in self.config.accounts_by_connection() {
            if account.enabled && !providers.contains(&account.provider) {
                providers.push(account.provider);
            }
        }
        // The sort is stable, so connection order holds within each group.
        providers.sort_by_key(|&provider| {
            if project.is_some_and(|cfg| cfg.preferred_account_for(provider).is_some()) {
                0
            } else if state.last_cwd_account(cwd, provider).is_some() {
                1
            } else {
                2
            }
        });
        let chain = project
            .and_then(|cfg| cfg.fallback_chain.clone())
            .map(AgentTarget::Chain);
        chain
            .into_iter()
            .chain(providers.into_iter().map(AgentTarget::Provider))
            .map(|target| {
                let request = target.request(true);
                let router = AccountRouter::new(self.effective_policy(&request, project));
                let selection = self
                    .planned_target(&request, project, cwd, router, state)
                    .map_err(|error| format!("{error:#}"));
                AgentRoute { target, selection }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, Utc};
    use std::env;
    use std::fs;
    use tempfile::TempDir;
    use toly_core::{AccountConfig, AccountId, CooldownEntry, ModelBucket, SelectionPolicy};
    use toly_store::{AppConfig, PROJECT_CONFIG_FILE_NAME, XdgPaths};

    /// A project with a fallback chain, a pinned codex account and its own policy.
    const PROJECT: &str = r#"
default_policy = "priority"
fallback_chain = "work"

[preferred_accounts]
codex = "codex-b"
"#;

    fn id(name: &str) -> AccountId {
        name.parse().expect("id")
    }

    /// Two accounts of each of three providers, connected in this order.
    fn app(dir: &TempDir) -> App {
        let mut config = AppConfig::default();
        let connected = Utc::now() - TimeDelta::days(1);
        for (position, (name, provider)) in [
            ("claude-a", ProviderKind::Claude),
            ("claude-b", ProviderKind::Claude),
            ("codex-a", ProviderKind::Codex),
            ("codex-b", ProviderKind::Codex),
            ("agy-a", ProviderKind::Agy),
            ("agy-b", ProviderKind::Agy),
        ]
        .into_iter()
        .enumerate()
        {
            let mut account = AccountConfig::new(id(name), provider, name.parse().expect("label"));
            let order = i64::try_from(position).expect("position");
            account.connected_at = Some(connected + TimeDelta::seconds(order));
            config.upsert_account(account);
        }
        config.fallback_chains.insert(
            "work".parse().expect("chain"),
            vec!["agy:default".parse().expect("target")],
        );
        App {
            paths: XdgPaths::under(dir.path()),
            config,
            state: RuntimeState::default(),
        }
    }

    /// What `toly where` prints for `request`: the account it names, if any.
    fn where_account(app: &mut App, request: &RunRequest) -> Option<String> {
        let mut out = Vec::new();
        if app
            .run_agent(request, &mut crate::run::observer::Unattended, &mut out)
            .is_err()
        {
            return None;
        }
        String::from_utf8(out)
            .expect("utf-8")
            .lines()
            .find_map(|line| line.strip_prefix("account: ").map(str::to_owned))
    }

    fn chosen(route: &AgentRoute) -> Option<String> {
        route
            .selection
            .as_ref()
            .ok()
            .map(|selection| selection.account.id.to_string())
    }

    /// Each test runs in its own process under nextest, so it may change directory.
    #[test]
    fn every_route_names_the_account_toly_where_names_on_the_same_data() {
        let dir = TempDir::new().expect("temp dir");
        let project_dir = dir.path().join("project");
        fs::create_dir_all(&project_dir).expect("project dir");
        fs::write(project_dir.join(PROJECT_CONFIG_FILE_NAME), PROJECT).expect("project config");
        env::set_current_dir(&project_dir).expect("enter project");
        let cwd = env::current_dir().expect("cwd");
        let project = ProjectConfig::discover(&cwd)
            .expect("discover")
            .map(|(_, config)| config)
            .expect("a project");

        let mut app = app(&dir);
        // The first account of two providers is cooling down.
        for cooling in ["claude-a", "agy-a"] {
            app.state
                .status_for_mut(&id(cooling))
                .set_cooldown(CooldownEntry {
                    bucket: ModelBucket::default_bucket(),
                    resets_at: Utc::now() + TimeDelta::hours(1),
                    reason: "probe".to_owned(),
                    ran_model: None,
                });
        }

        for policy in [SelectionPolicy::Priority, SelectionPolicy::default()] {
            app.config.default_policy = policy;
            let routes = app.agent_routes(&app.state, Some(&project), &cwd);
            assert_eq!(routes.len(), 4);
            for route in &routes {
                assert_eq!(
                    chosen(route),
                    where_account(&mut app, &route.target.request(true)),
                    "{:?}",
                    route.target
                );
            }
            // The first is the project's chain, which a bare `toly where` follows.
            let mut bare = routes[0].target.request(true);
            bare.chain = None;
            assert_eq!(chosen(&routes[0]), where_account(&mut app, &bare));
            assert_eq!(chosen(&routes[0]).as_deref(), Some("agy-b"));
        }
    }

    #[test]
    fn pinned_agents_come_first_then_those_used_here_then_by_connection() {
        let dir = TempDir::new().expect("temp dir");
        let app = app(&dir);
        let order = |state: &RuntimeState, project: Option<&ProjectConfig>| {
            app.agent_routes(state, project, dir.path())
                .into_iter()
                .map(|route| route.target.name())
                .collect::<Vec<_>>()
        };
        let mut state = RuntimeState::default();
        assert_eq!(order(&state, None), ["claude", "codex", "agy"]);

        state.record_cwd_account(dir.path(), ProviderKind::Agy, id("agy-a"));
        assert_eq!(order(&state, None), ["agy", "claude", "codex"]);

        let mut project = ProjectConfig::default();
        project
            .preferred_accounts
            .insert("codex".to_owned(), id("codex-b"));
        assert_eq!(order(&state, Some(&project)), ["codex", "agy", "claude"]);
    }
}
