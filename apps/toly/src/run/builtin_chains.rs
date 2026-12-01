//! The fallback chains toly has without configuration. Each tries every provider that
//! has an enabled account, in an order worked out when it is used. A configured chain
//! with one of their names replaces it.

use chrono::{DateTime, Utc};
use toly_core::{
    AccountConfig, AccountRouter, AccountStatus, ChainName, FallbackTarget, ModelBucket,
    ProviderKind, RemainingPercent, StatusLookup,
};
use toly_store::AppConfig;

/// A chain toly works out from the accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BuiltinChain {
    /// Providers by their best selection priority.
    Priority,
    /// Providers by the most quota left on one of their accounts, at the last reading.
    Quota,
}

/// How much an account has left, in the order the quota chain ranks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Left {
    /// Nothing the router could use, or no reading.
    Unknown,
    Percent(RemainingPercent),
    Unlimited,
}

impl BuiltinChain {
    const ALL: [Self; 2] = [Self::Priority, Self::Quota];

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Priority => "all-priority",
            Self::Quota => "all-quota",
        }
    }

    /// The name as chains are named.
    pub(crate) fn chain_name(self) -> ChainName {
        self.name().parse().expect("a valid chain name")
    }

    /// The built-in chain `name` stands for in `config`, if no configured chain has it.
    pub(crate) fn named(config: &AppConfig, name: &str) -> Option<Self> {
        (!config.fallback_chains.contains_key(name))
            .then(|| Self::ALL.into_iter().find(|chain| chain.name() == name))
            .flatten()
    }

    /// The targets of the chain as `statuses` stand.
    pub(crate) fn targets(
        self,
        accounts: &[AccountConfig],
        statuses: &[AccountStatus],
        router: AccountRouter,
        now: DateTime<Utc>,
    ) -> Vec<FallbackTarget> {
        let mut providers = by_priority(accounts);
        if self == Self::Quota {
            // The sort is stable, so ties keep the priority order.
            providers.sort_by_cached_key(|provider| {
                std::cmp::Reverse(most_left(*provider, accounts, statuses, router, now))
            });
        }
        providers
            .into_iter()
            .map(|provider| FallbackTarget::new(provider, ModelBucket::default_bucket()))
            .collect()
    }
}

/// The providers with an enabled account, the one with the best priority first. Equal
/// priorities keep the order of the configuration.
pub(crate) fn by_priority(accounts: &[AccountConfig]) -> Vec<ProviderKind> {
    let mut enabled: Vec<_> = accounts.iter().filter(|account| account.enabled).collect();
    enabled.sort_by_key(|account| account.priority);
    let mut providers = Vec::new();
    for account in enabled {
        if !providers.contains(&account.provider) {
            providers.push(account.provider);
        }
    }
    providers
}

fn most_left(
    provider: ProviderKind,
    accounts: &[AccountConfig],
    statuses: &[AccountStatus],
    router: AccountRouter,
    now: DateTime<Utc>,
) -> Left {
    accounts
        .iter()
        .filter(|account| account.enabled && account.provider == provider)
        .filter_map(|account| {
            let status = statuses.status_for(&account.id)?;
            let bucket = router.resolve_bucket(
                provider,
                Some(status),
                &ModelBucket::default_bucket(),
                now,
            )?;
            if status.has_unlimited_quota(&bucket) {
                return Some(Left::Unlimited);
            }
            status
                .lowest_remaining_percent(&bucket, now)
                .map(Left::Percent)
        })
        .max()
        .unwrap_or(Left::Unknown)
}

/// The names a run can be given: the configured chains, then the built-in ones.
pub(crate) fn chain_names(config: &AppConfig) -> Vec<ChainName> {
    config
        .fallback_chains
        .keys()
        .cloned()
        .chain(
            BuiltinChain::ALL
                .into_iter()
                .filter(|chain| BuiltinChain::named(config, chain.name()).is_some())
                .map(BuiltinChain::chain_name),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_core::{Priority, QuotaWindow, SelectionPolicy};

    fn account(id: &str, provider: ProviderKind, priority: u8) -> AccountConfig {
        let mut account = AccountConfig::new(
            id.parse().expect("id"),
            provider,
            id.parse().expect("label"),
        );
        account.priority = Priority::new(priority);
        account
    }

    /// A status of `account` with `left` percent, or an unlimited one with `None`.
    fn reading(account: &AccountConfig, left: Option<u8>) -> AccountStatus {
        let mut status = AccountStatus::empty(account.id.clone());
        status.windows.push(QuotaWindow {
            window_name: match left {
                Some(_) => "weekly".to_owned(),
                None => "chat-unlimited".to_owned(),
            },
            bucket: ModelBucket::default_bucket(),
            remaining: left.map(|left| RemainingPercent::try_from(left).expect("percent")),
            resets_at: None,
        });
        status
    }

    fn order(
        chain: BuiltinChain,
        accounts: &[AccountConfig],
        statuses: &[AccountStatus],
    ) -> Vec<ProviderKind> {
        let router = AccountRouter::new(SelectionPolicy::default());
        chain
            .targets(accounts, statuses, router, Utc::now())
            .into_iter()
            .map(|target| target.provider)
            .collect()
    }

    #[test]
    fn the_priority_chain_takes_each_provider_once_by_its_best_account() {
        let mut off = account("off", ProviderKind::Agy, 0);
        off.enabled = false;
        let accounts = [
            account("codex-late", ProviderKind::Codex, 90),
            account("claude", ProviderKind::Claude, 20),
            account("copilot", ProviderKind::Copilot, 20),
            account("codex-first", ProviderKind::Codex, 10),
            off,
        ];

        assert_eq!(
            order(BuiltinChain::Priority, &accounts, &[]),
            [
                ProviderKind::Codex,
                ProviderKind::Claude,
                ProviderKind::Copilot
            ]
        );
    }

    #[test]
    fn the_quota_chain_ranks_by_the_best_reading_and_then_by_priority() {
        let accounts = [
            account("unread", ProviderKind::Agy, 1),
            account("low", ProviderKind::Claude, 2),
            account("claude-more", ProviderKind::Claude, 3),
            account("codex", ProviderKind::Codex, 4),
            account("copilot", ProviderKind::Copilot, 5),
            account("opencode", ProviderKind::Opencode, 6),
        ];
        let statuses = [
            reading(&accounts[1], Some(10)),
            reading(&accounts[2], Some(60)),
            reading(&accounts[3], Some(60)),
            reading(&accounts[4], None),
            reading(&accounts[5], Some(0)),
        ];

        assert_eq!(
            order(BuiltinChain::Quota, &accounts, &statuses),
            [
                ProviderKind::Copilot,
                ProviderKind::Claude,
                ProviderKind::Codex,
                ProviderKind::Agy,
                ProviderKind::Opencode,
            ]
        );
    }

    fn listed(config: &AppConfig) -> Vec<String> {
        chain_names(config).into_iter().map(String::from).collect()
    }

    #[test]
    fn a_configured_chain_replaces_the_built_in_one_of_its_name() {
        let mut config = AppConfig::default();
        assert_eq!(listed(&config), ["all-priority", "all-quota"]);

        config
            .fallback_chains
            .insert("all-quota".parse().expect("chain"), Vec::new());

        assert_eq!(listed(&config), ["all-quota", "all-priority"]);
        assert_eq!(BuiltinChain::named(&config, "all-quota"), None);
        assert_eq!(BuiltinChain::named(&config, "other"), None);
    }
}
