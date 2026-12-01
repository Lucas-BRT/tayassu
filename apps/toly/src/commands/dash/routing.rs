//! The routing settings as the dashboard shows and changes them.

use crate::app::App;
use crate::commands::use_;
use crate::run::builtin_chains;
use crate::run::builtin_chains::BuiltinChain;
use crate::tui;
use crate::tui::RoutingChange;
use anyhow::{Result, bail};
use chrono::Utc;
use std::collections::BTreeSet;
use toly_core::StatusLookup;
use toly_core::{AccountConfig, AccountRouter, ChainName, FallbackTarget, ModelBucket};
use toly_store::{ProjectConfig, RuntimeState};

/// `view` filled in with what the project, the configuration and the readings say.
pub(in crate::commands::dash) fn routing_view(
    app: &App,
    project: Option<&ProjectConfig>,
    state: &RuntimeState,
    mut view: tui::RoutingView,
) -> tui::RoutingView {
    view.project_policy = project.and_then(|project| project.default_policy);
    view.project_chain = project.and_then(|project| project.fallback_chain.clone());
    let accounts = &app.config.accounts;
    let mut providers: Vec<_> = accounts.iter().map(|account| account.provider).collect();
    providers.sort_unstable();
    providers.dedup();
    view.preferences = providers
        .into_iter()
        .map(|provider| tui::Preference {
            provider,
            current: project
                .and_then(|project| project.preferred_account_for(provider))
                .cloned(),
            choices: accounts
                .iter()
                .filter(|account| account.provider == provider)
                .map(|account| account.id.clone())
                .collect(),
        })
        .collect();
    let router = AccountRouter::new(view.project_policy.unwrap_or(app.config.default_policy));
    view.chains = builtin_chains::chain_names(&app.config)
        .into_iter()
        .map(|name| {
            let built_in = BuiltinChain::named(&app.config, name.as_str());
            let targets = built_in.map_or_else(
                || {
                    app.config
                        .fallback_chains
                        .get(&name)
                        .cloned()
                        .unwrap_or_default()
                },
                |chain| chain.targets(accounts, &state.statuses, router, Utc::now()),
            );
            tui::ChainSummary {
                targets: targets.iter().map(target_label).collect(),
                built_in: built_in.is_some(),
                name,
            }
        })
        .collect();
    view.known_targets = known_targets(accounts, state)
        .iter()
        .map(target_label)
        .collect();
    view
}

/// The targets a chain can usefully name: the default limit of each provider with an
/// account, and every other limit or model a reading of those accounts showed. The
/// default one of a provider comes first.
pub(in crate::commands::dash) fn known_targets(
    accounts: &[AccountConfig],
    state: &RuntimeState,
) -> Vec<FallbackTarget> {
    let default = ModelBucket::default_bucket();
    let mut known = BTreeSet::new();
    for account in accounts {
        let readings = state.statuses.status_for(&account.id);
        let buckets = readings.into_iter().flat_map(|status| {
            status
                .windows
                .iter()
                .map(|window| &window.bucket)
                .chain(status.model_buckets.keys())
        });
        for bucket in std::iter::once(&default).chain(buckets) {
            known.insert((account.provider, *bucket != default, bucket.clone()));
        }
    }
    known
        .into_iter()
        .map(|(provider, _, bucket)| FallbackTarget::new(provider, bucket))
        .collect()
}

/// Writes a chain of the user to the configuration as it is now.
pub(in crate::commands::dash) fn save_chain(
    app: &mut App,
    name: ChainName,
    targets: &[String],
    new: bool,
) -> Result<()> {
    let targets = targets
        .iter()
        .map(|target| target.parse())
        .collect::<Result<Vec<FallbackTarget>, _>>()?;
    if targets.is_empty() {
        bail!("a chain needs a target");
    }
    app.with_current_config(|locked| {
        if new {
            ChainName::for_new_chain(name.as_str())?;
            if builtin_chains::chain_names(&locked.config).contains(&name) {
                bail!("a chain called '{name}' already exists");
            }
        } else if !locked.config.fallback_chains.contains_key(&name) {
            bail!("the chain '{name}' is no longer configured");
        }
        locked.config.fallback_chains.insert(name, targets);
        locked.save_config()
    })
}

pub(in crate::commands::dash) fn delete_chain(app: &mut App, name: &ChainName) -> Result<()> {
    app.with_current_config(|locked| {
        if locked.config.fallback_chains.remove(name).is_none() {
            bail!("the chain '{name}' is no longer configured");
        }
        locked.save_config()
    })
}

/// A target as short as it can be written: the default bucket goes without saying.
fn target_label(target: &FallbackTarget) -> String {
    if target.bucket == ModelBucket::default_bucket() {
        target.provider.to_string()
    } else {
        target.to_string()
    }
}

/// Makes one change of the routing screen to a project file.
pub(in crate::commands::dash) fn apply_to_project(
    app: &App,
    project: &mut ProjectConfig,
    change: RoutingChange,
) -> Result<()> {
    match change {
        RoutingChange::ProjectPolicy(policy) => project.default_policy = policy,
        RoutingChange::ProjectChain(chain) => {
            if let Some(name) = &chain {
                use_::ensure_known_chain(&app.config, name)?;
            }
            project.fallback_chain = chain;
        }
        RoutingChange::Preferred(provider, Some(id)) => {
            app.account(&id)?.ensure_provider(Some(provider))?;
            project
                .preferred_accounts
                .insert(provider.as_str().to_owned(), id);
        }
        RoutingChange::Preferred(provider, None) => {
            project.preferred_accounts.remove(provider.as_str());
        }
        RoutingChange::GlobalPolicy(_)
        | RoutingChange::SaveChain { .. }
        | RoutingChange::DeleteChain(_) => bail!("not a project setting"),
    }
    Ok(())
}
