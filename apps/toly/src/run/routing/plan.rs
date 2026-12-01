//! What a run would do, without doing it.

use crate::app::App;
use crate::notice;
use crate::run::decision::{
    RoutingDecision, RunPlan, Selection, SelectionReason, SkipCause, SkippedAccount,
};
use crate::run::handover::Carried;
use crate::run::routing::request::RunRequest;
use anyhow::Context;
use anyhow::Result;
use chrono::Utc;
use std::io;
use std::io::Write;
use std::path::Path;
use toly_core::{AccountConfig, AccountRouter};
use toly_providers::AdapterRegistry;
use toly_providers::process::account_executable;
use toly_store::{ProjectConfig, RuntimeState};

impl App {
    /// What `req` would be planned to use: the routed account or, when none has
    /// included quota left, one that would be asked about before running on paid usage.
    pub(crate) fn planned_target(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        router: AccountRouter,
        state: &RuntimeState,
    ) -> Result<Selection> {
        match self.resolve_run_target(req, project_cfg, cwd, router, &self.config.accounts, state) {
            Ok(selection) => Ok(selection),
            Err(error) => self
                .paid_selection(req, project_cfg, &[], state)?
                .ok_or(error),
        }
    }

    /// What `req` would launch, from the accounts configured and the quota in `state`.
    /// Nothing is fetched, written or launched.
    pub(crate) fn plan_run(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        state: &RuntimeState,
    ) -> Result<RunPlan> {
        let decision = self.routing_decision(req, project_cfg, cwd, state)?;
        let Selection {
            account, bucket, ..
        } = &decision.selection;
        let executable = account_executable(account, &self.paths.home_dir);
        let adapter = AdapterRegistry.adapter_for(account.provider);
        let environment = adapter
            .build_environment(account, &self.paths.profiles_dir)
            .env_vars;
        let start = self.handover(req, project_cfg, &decision.selection)?;
        let arguments = match &start {
            Some(carried) => RunRequest {
                args: carried.translation.args.clone(),
                ..req.clone()
            }
            .arguments_for(account.provider, bucket)?,
            None => req.arguments_for(account.provider, bucket)?,
        };
        let asks_for_paid_usage = state
            .status_for(&account.id)
            .is_some_and(|status| status.paid_usage_offer(bucket, Utc::now()).is_some());
        let mut handovers: Vec<Carried> = Vec::new();
        if req.failover
            && let Some(from) = self.written_for(req, project_cfg)?
        {
            let planned = decision.selection.account.provider;
            for target in self.run_targets(req, project_cfg, state)? {
                if target.provider != planned
                    && handovers.iter().all(|known| known.to != target.provider)
                {
                    handovers.extend(Carried::between(
                        &self.config,
                        from,
                        target.provider,
                        &req.args,
                    ));
                }
            }
        }
        Ok(RunPlan {
            decision,
            executable,
            environment,
            arguments,
            asks_for_paid_usage,
            start,
            handovers,
        })
    }

    /// Decides which account `req` would use from `state`, and why not the others.
    fn routing_decision(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        state: &RuntimeState,
    ) -> Result<RoutingDecision> {
        let policy = self.effective_policy(req, project_cfg);
        let router = AccountRouter::new(policy).require_quota(req.require_quota);
        let selection = self.planned_target(req, project_cfg, cwd, router, state)?;
        let chain = (selection.reason == SelectionReason::Chain)
            .then(|| Self::chain_name(req, project_cfg).cloned())
            .flatten();
        let project_preference = project_cfg
            .and_then(|cfg| cfg.preferred_account_for(selection.account.provider))
            .cloned();
        let targets = self.run_targets(req, project_cfg, state)?;
        let now = Utc::now();
        let mut skipped = Vec::new();
        for other in self
            .config
            .accounts
            .iter()
            .filter(|other| other.id != selection.account.id)
        {
            let mut matching = targets
                .iter()
                .filter(|target| target.provider == other.provider)
                .peekable();
            if matching.peek().is_none() {
                skipped.push(SkippedAccount::outside_targets(other.id.clone()));
            }
            for target in matching {
                let status = state.status_for(&other.id);
                let cause = router
                    .unavailability(other, status, &target.bucket, now)
                    .map_or(SkipCause::Outranked, SkipCause::Unavailable);
                skipped.push(SkippedAccount::for_target(
                    other.id.clone(),
                    target.clone(),
                    cause,
                ));
            }
        }
        Ok(RoutingDecision {
            selection,
            policy,
            chain,
            project_preference,
            skipped,
        })
    }

    pub(crate) fn resolve_run_target(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        router: AccountRouter,
        accounts: &[AccountConfig],
        state: &RuntimeState,
    ) -> Result<Selection> {
        let now = Utc::now();

        if let Some(ref forced_id) = req.account {
            let account = self
                .config
                .find_account(forced_id)
                .with_context(|| format!("account '{forced_id}' not found"))?
                .clone();
            account.ensure_provider(req.provider)?;
            return Ok(Selection {
                account,
                bucket: req.model.clone().unwrap_or_default(),
                reason: SelectionReason::Forced,
            });
        }

        let targets = self.run_targets(req, project_cfg, state)?;
        if let Some(name) = Self::chain_name(req, project_cfg) {
            let (account, bucket) = router
                .select_from_chain(accounts, &state.statuses, &targets, now)
                .with_context(|| {
                    format!(
                        "no available account in fallback chain '{name}'; {}; inspect with `toly ls` and `toly doctor`",
                        Self::unavailable_summary(state, accounts, &targets, now, req.require_quota)
                    )
                })?;
            return Ok(Selection {
                account: account.clone(),
                bucket,
                reason: SelectionReason::Chain,
            });
        }

        let target = &targets[0];
        let provider = target.provider;
        let bucket = target.bucket.clone();

        if let Some(last_id) = Self::resume_owner(req, project_cfg, cwd, &targets, state)
            && let Some(account) = accounts.iter().find(|account| account.id == last_id)
        {
            if let Some(status) = state.status_for(&last_id)
                && !status.is_available(&bucket, now)
            {
                notice::tell(format_args!(
                    "resuming the conversation on '{last_id}', which is in cooldown"
                ));
            }
            if req.require_quota
                && (router
                    .resolve_bucket(provider, state.status_for(&last_id), &bucket, now)
                    .as_ref()
                    != Some(&bucket))
            {
                anyhow::bail!(
                    "account '{last_id}' owns this session but has no confirmed available quota"
                );
            }
            if !req.dry_run {
                let _ = writeln!(io::stderr(), "toly: resuming on account '{last_id}'");
            }
            return Ok(Selection {
                account: account.clone(),
                bucket,
                reason: SelectionReason::Resume,
            });
        }

        if let Some(preferred_id) = project_cfg.and_then(|cfg| cfg.preferred_account_for(provider))
            && let Some(account) = accounts.iter().find(|account| &account.id == preferred_id)
            && account.enabled
            && account.provider == provider
            && let Some(bucket) =
                router.resolve_bucket(provider, state.status_for(preferred_id), &bucket, now)
        {
            return Ok(Selection {
                account: account.clone(),
                bucket,
                reason: SelectionReason::ProjectPreference,
            });
        }

        let account = router
            .select(accounts, &state.statuses, provider, &bucket, now)
            .with_context(|| {
                format!(
                    "{}; inspect with `toly ls {provider}` and `toly doctor`",
                    Self::unavailable_summary(state, accounts, &targets, now, req.require_quota)
                )
            })?
            .clone();
        let bucket = router
            .resolve_bucket(provider, state.status_for(&account.id), &bucket, now)
            .context("selected model has no confirmed available quota")?;
        Ok(Selection {
            account,
            bucket,
            reason: SelectionReason::Policy,
        })
    }
}
