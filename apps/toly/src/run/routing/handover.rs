//! What has to be said yes to before a run moves: lost arguments or paid usage.

use crate::app::App;
use crate::run::builtin_chains;
use crate::run::builtin_chains::BuiltinChain;
use crate::run::decision::{Selection, SelectionReason};
use crate::run::handover::{Carried, HandoverQuestion};
use crate::run::observer::{NoFailover, RunObserver};
use crate::run::paid_usage::PaidQuestion;
use crate::run::routing::request::RunRequest;
use crate::run::spawn::AgentExit;
use anyhow::Result;
use chrono::Utc;
use std::io;
use std::io::Write;
use toly_core::{AccountId, ProviderKind};
use toly_store::{ProjectConfig, RuntimeState};

/// Has the user's say on going on to `next`: a question when arguments would be left
/// behind, and otherwise the failover confirmation when an agent already ran.
pub(in crate::run::routing) fn confirm_move(
    observer: &mut dyn RunObserver,
    handover: Option<&Carried>,
    next: &Selection,
    failing_over: bool,
) -> Result<bool> {
    let Some(carried) = handover.filter(|carried| carried.drops_something()) else {
        return if failing_over {
            observer.confirm_failover(next)
        } else {
            Ok(true)
        };
    };
    let question = HandoverQuestion {
        account: next.account.id.clone(),
        carried: carried.clone(),
    };
    if observer.confirm_handover(&question)? {
        return Ok(true);
    }
    if failing_over {
        let _ = writeln!(
            io::stderr(),
            "toly: not switching to '{}': not every argument can be carried over (toly asks \
             only in a terminal)",
            question.account
        );
        observer.no_failover(NoFailover::HandoverDeclined);
    }
    Ok(false)
}

impl App {
    /// The provider the arguments of `req` were written for: the first its targets
    /// name. A named account gets them as they are.
    pub(in crate::run::routing) fn written_for(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
    ) -> Result<Option<ProviderKind>> {
        if req.account.is_some() {
            return Ok(None);
        }
        let builtin = Self::chain_name(req, project_cfg)
            .and_then(|name| BuiltinChain::named(&self.config, name.as_str()));
        // The order of a built-in chain moves with the quota, so the arguments are
        // taken as written for the provider with the best priority.
        if builtin.is_some() {
            return Ok(builtin_chains::by_priority(&self.config.accounts)
                .first()
                .copied());
        }
        Ok(self
            .run_targets(req, project_cfg, &self.state)?
            .first()
            .map(|target| target.provider))
    }

    /// How the arguments of `req` change for `next`, whether the run starts there or
    /// fails over to it.
    pub(in crate::run::routing) fn handover(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        next: &Selection,
    ) -> Result<Option<Carried>> {
        Ok(self.written_for(req, project_cfg)?.and_then(|from| {
            Carried::between(&self.config, from, next.account.provider, &req.args)
        }))
    }

    /// What to ask before `selection` runs, if it would go on at the user's cost.
    pub(in crate::run::routing) fn paid_question(
        &self,
        selection: &Selection,
    ) -> Option<PaidQuestion> {
        let account = &selection.account.id;
        let offer = self
            .state
            .status_for(account)?
            .paid_usage_offer(&selection.bucket, Utc::now())?;
        Some(PaidQuestion {
            account: account.clone(),
            offer,
        })
    }

    /// The account to offer when routing found none with included quota left: the first
    /// target with one that could go on at the user's cost, by priority.
    /// `--require-quota` asks for included quota, so it gets no offer.
    pub(in crate::run::routing) fn paid_selection(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        failed_accounts: &[(AccountId, AgentExit)],
        state: &RuntimeState,
    ) -> Result<Option<Selection>> {
        if req.require_quota || req.account.is_some() {
            return Ok(None);
        }
        let now = Utc::now();
        Ok(self
            .run_targets(req, project_cfg, state)?
            .iter()
            .find_map(|target| {
                self.config
                    .accounts
                    .iter()
                    .filter(|account| account.enabled && account.provider == target.provider)
                    .filter(|account| !failed_accounts.iter().any(|(id, _)| id == &account.id))
                    .filter(|account| {
                        state
                            .status_for(&account.id)
                            .and_then(|status| status.paid_usage_offer(&target.bucket, now))
                            .is_some()
                    })
                    .min_by_key(|account| (account.priority, account.id.clone()))
                    .map(|account| Selection {
                        account: account.clone(),
                        bucket: target.bucket.clone(),
                        reason: SelectionReason::PaidUsage,
                    })
            }))
    }
}
