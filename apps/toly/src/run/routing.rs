use crate::app::App;
use crate::integrations::statusline;
use crate::notice;
use crate::ops::login::sign_in;
use crate::probing::probe_accounts;
use crate::run::builtin_chains::{self, BuiltinChain};
use crate::run::decision::{
    RoutingDecision, RunPlan, Selection, SelectionReason, SkipCause, SkippedAccount,
};
use crate::run::handover::{Carried, HandoverQuestion};
use crate::run::observer::{NoFailover, RunObserver};
use crate::run::paid_usage::PaidQuestion;
use crate::run::session::{
    Console, INTERRUPTS, SessionGuard, any_sessions_stale, prune_all_sessions,
};
use crate::run::spawn::{AgentExit, spawn_capturing_stderr};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process;
use toly_core::{
    AccountConfig, AccountId, AccountRouter, AccountStatus, ChainName, CooldownEntry,
    FallbackTarget, ModelBucket, ProviderKind, SelectionPolicy,
};
use toly_providers::process::{account_executable, prepare_profile};
use toly_providers::{AdapterRegistry, LaunchRules, resumes_conversation};
use toly_store::{AppConfig, ProjectConfig, RuntimeState};
use tracing::{debug, info, warn};

/// Maximum attempts allowed when `--failover` is enabled (primary + 1 fallback account).
const MAX_FAILOVER_ATTEMPTS: usize = 2;

/// Has the user's say on going on to `next`: a question when arguments would be left
/// behind, and otherwise the failover confirmation when an agent already ran.
fn confirm_move(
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

/// The running toly binary, which status lines call back.
fn toly_executable() -> Result<PathBuf> {
    env::current_exe().context("cannot find the toly executable")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunRequest {
    pub(crate) account: Option<AccountId>,
    pub(crate) provider: Option<ProviderKind>,
    pub(crate) chain: Option<ChainName>,
    pub(crate) model: Option<ModelBucket>,
    pub(crate) policy: Option<SelectionPolicy>,
    pub(crate) dry_run: bool,
    pub(crate) require_quota: bool,
    pub(crate) failover: bool,
    pub(crate) args: Vec<String>,
}

impl RunRequest {
    fn arguments_for(&self, provider: ProviderKind, bucket: &ModelBucket) -> Result<Vec<String>> {
        let adapter = AdapterRegistry.adapter_for(provider);
        let selected = adapter
            .launch_rules()
            .filter(|_| self.require_quota)
            .and_then(|rules| Some((rules, rules.model_for_bucket(bucket)?)));
        let Some((rules, model)) = selected else {
            return Ok(self.args.clone());
        };
        anyhow::ensure!(
            !self.args.iter().any(|arg| arg == "-m"
                || arg == "--model"
                || arg.starts_with("--model=")
                || arg.starts_with("-m=")),
            "an explicit agent model conflicts with the model selected by --require-quota"
        );
        let mut args = self.args.clone();
        let index = rules.model_option_index(&args);
        args.splice(index..index, ["--model".to_owned(), model]);
        Ok(args)
    }
}

impl App {
    /// Routes `req` and runs the agent, failing over on a rate limit when allowed.
    ///
    /// Returns the status of the last agent that ran without ending this process, so that
    /// a host that outlives the agent can report it.
    #[expect(
        clippy::too_many_lines,
        reason = "Keep the launch and retry lifecycle together"
    )]
    pub(crate) fn run_agent(
        &mut self,
        req: &RunRequest,
        observer: &mut dyn RunObserver,
        mut out: &mut dyn Write,
    ) -> Result<AgentExit> {
        let cwd = env::current_dir().context("failed to resolve current directory")?;
        let project_cfg = ProjectConfig::discover(&cwd)
            .context("failed to load .toly.toml")?
            .map(|(_, cfg)| cfg);

        if let Some(provider) = req.provider
            && let Some(name) = AdapterRegistry
                .adapter_for(provider)
                .launch_rules()
                .and_then(LaunchRules::host_configuration_name)
            && req.account.is_none()
            && req.chain.is_none()
            && !req.require_quota
            && !self
                .config
                .accounts
                .iter()
                .any(|account| account.provider == provider)
        {
            let executable = toly_providers::HostDiscovery
                .resolve_executable(
                    provider.default_binary(),
                    &self.paths.home_dir,
                    env::var_os("PATH").as_deref(),
                )
                .with_context(|| format!("{name} executable not found"))?;
            if req.dry_run {
                writeln!(out, "selection: native {name} configuration")?;
                writeln!(out, "executable: {}", executable.display())?;
                return Ok(AgentExit::SUCCESS);
            }
            let mut command = process::Command::new(executable);
            command.args(&req.args);
            let status = command
                .status()
                .with_context(|| format!("failed to launch {name}"))?;
            return Ok(status.into());
        }

        let effective_policy = self.effective_policy(req, project_cfg.as_ref());
        let router = AccountRouter::new(effective_policy).require_quota(req.require_quota);
        let max_attempts = if req.failover {
            MAX_FAILOVER_ATTEMPTS
        } else {
            1
        };

        if req.dry_run {
            self.plan_run(req, project_cfg.as_ref(), &cwd, &self.state)?
                .write_to(&mut out, req)?;
            return Ok(AgentExit::SUCCESS);
        }
        self.prune_stale_sessions()?;

        let mut failed_accounts: Vec<(AccountId, AgentExit)> = Vec::new();
        for attempt in 1..=max_attempts {
            let selected =
                self.select_for_attempt(req, project_cfg.as_ref(), &cwd, router, &failed_accounts);
            // `Ctrl-C` can arrive while every probe still succeeds: never launch after it.
            if req.require_quota && INTERRUPTS.pending() {
                let _ = writeln!(io::stderr(), "toly: interrupted; no agent was launched");
                bail!("interrupted before launch");
            }
            let selection = match selected {
                Ok(selection) => selection,
                Err(error) => {
                    let paid = self.paid_selection(
                        req,
                        project_cfg.as_ref(),
                        &failed_accounts,
                        &self.state,
                    )?;
                    match (paid, failed_accounts.last()) {
                        (Some(selection), _) => selection,
                        (None, Some((_, exit))) => {
                            let _ = writeln!(io::stderr(), "toly: no fallback account: {error:#}");
                            observer.no_failover(NoFailover::NoAccount(format!("{error:#}")));
                            return Ok(*exit);
                        }
                        (None, None) => return Err(error),
                    }
                }
            };
            let handover = self.handover(req, project_cfg.as_ref(), &selection)?;
            let previous = failed_accounts.last().map(|(_, exit)| *exit);
            if !confirm_move(observer, handover.as_ref(), &selection, previous.is_some())? {
                if let Some(exit) = previous {
                    return Ok(exit);
                }
                bail!(
                    "'{}' was not launched: not every argument can be carried over to {}, and \
                     that was not accepted (toly asks only in a terminal)",
                    selection.account.id,
                    selection.account.provider
                );
            }
            if let Some(question) = self.paid_question(&selection)
                && !observer.confirm_paid_usage(&question)?
            {
                if let Some((_, exit)) = failed_accounts.last() {
                    return Ok(*exit);
                }
                bail!(
                    "'{}' was not launched: its plan limit is used up and paid usage was not \
                     accepted (toly asks only in a terminal)",
                    question.account
                );
            }
            observer.launching(&selection);
            let Selection {
                account,
                bucket,
                reason,
            } = selection;

            // Recorded before the profile is touched, so `rm` cannot delete it from under us.
            let session_guard = SessionGuard::acquire(&self.paths, &account)?;

            let adapter = AdapterRegistry.adapter_for(account.provider);
            let env_profile = self.prepare_profile_for_run(&account)?;
            if !failed_accounts.is_empty() {
                let _ = writeln!(io::stderr(), "toly: failing over to '{}'", account.id);
            }

            let provider = account.provider;
            let id_for_cwd = account.id.clone();
            self.update_state(|state| {
                state.record_cwd_account(&cwd, provider, id_for_cwd);
            })?;

            let executable = account_executable(&account, &self.paths.home_dir);
            info!(account = %account.id, executable = %executable.display(), "launching agent CLI");
            let arguments = match handover {
                Some(carried) => {
                    let _ = writeln!(
                        io::stderr(),
                        "toly: arguments rewritten for {}: {}",
                        account.provider,
                        carried.command()
                    );
                    RunRequest {
                        args: carried.translation.args,
                        ..req.clone()
                    }
                    .arguments_for(account.provider, &bucket)?
                }
                None => req.arguments_for(account.provider, &bucket)?,
            };
            if let Some(rules) = adapter.launch_rules() {
                rules.before_launch(&env_profile, &arguments);
            }
            let arguments = self.with_status_line(&account, &cwd, arguments);
            let outcome = spawn_capturing_stderr(
                &account,
                &executable,
                &env_profile,
                &self.paths,
                &arguments,
            )?;

            let exit = AgentExit::from(outcome.status);
            // A clean exit never signals a limit; stderr noise must not cool the account down.
            let rate_limit_hit = if outcome.status.success() {
                None
            } else {
                adapter.detect_rate_limit(&account, &bucket, &outcome.captured_stderr, Utc::now())
            };

            if let Some(cooldown) = rate_limit_hit {
                self.record_rate_limit(&account.id, cooldown.clone())?;
                observer.rate_limited(&account.id, &cooldown);

                match reason {
                    SelectionReason::Forced => observer.no_failover(NoFailover::ForcedAccount),
                    SelectionReason::Resume => {
                        observer.no_failover(NoFailover::ResumedConversation);
                    }
                    _ if !req.failover => observer.no_failover(NoFailover::TurnedOff),
                    _ if attempt >= max_attempts => {
                        observer.no_failover(NoFailover::NoAttemptLeft);
                    }
                    _ => {
                        drop(session_guard);
                        failed_accounts.push((account.id.clone(), exit));
                        continue;
                    }
                }
            }

            return Ok(exit);
        }

        Ok(AgentExit::SUCCESS)
    }

    /// The provider the arguments of `req` were written for: the first its targets
    /// name. A named account gets them as they are.
    fn written_for(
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
    fn handover(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        next: &Selection,
    ) -> Result<Option<Carried>> {
        Ok(self.written_for(req, project_cfg)?.and_then(|from| {
            Carried::between(&self.config, from, next.account.provider, &req.args)
        }))
    }

    /// Sets up the status line bridge for one launch, returning the arguments to use.
    /// A launch never fails for it.
    fn with_status_line(
        &self,
        account: &AccountConfig,
        cwd: &Path,
        arguments: Vec<String>,
    ) -> Vec<String> {
        let added = match account.provider {
            ProviderKind::Claude if self.config.statusline_bridge => toly_executable()
                .and_then(|toly| {
                    let added =
                        statusline::add_bridge(&toly, &self.paths, account, cwd, &arguments)?;
                    if added.is_none() {
                        debug!(account = %account.id, "own --settings given; status line left alone");
                    }
                    Ok(added)
                }),
            ProviderKind::Agy => self.set_agy_status_line(account).map(|()| None),
            _ => return arguments,
        };
        match added {
            Ok(Some(added)) => added,
            Ok(None) => arguments,
            Err(error) => {
                warn!(account = %account.id, %error, "status line bridge unavailable");
                arguments
            }
        }
    }

    /// `agy` only takes a status line from its settings, so the profile gets the
    /// bridge while the user wants it and its own entry back afterwards.
    fn set_agy_status_line(&self, account: &AccountConfig) -> Result<()> {
        let line = statusline::agy_profile_line(&self.paths, account);
        if !self.config.statusline_bridge {
            line.restore()?;
        } else if !line.install(&statusline::bridge_command(
            &toly_executable()?,
            &account.id,
        )?)? {
            debug!(account = %account.id, "agy settings left alone");
        }
        Ok(())
    }

    /// What to ask before `selection` runs, if it would go on at the user's cost.
    fn paid_question(&self, selection: &Selection) -> Option<PaidQuestion> {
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
    fn paid_selection(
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

    /// The policy `req` routes with: its own, else the project's, else the global one.
    pub(crate) fn effective_policy(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
    ) -> SelectionPolicy {
        req.policy
            .or_else(|| project_cfg.and_then(|cfg| cfg.default_policy))
            .unwrap_or(self.config.default_policy)
    }

    fn prepare_profile_for_run(
        &mut self,
        account: &AccountConfig,
    ) -> Result<toly_providers::ProfileEnvironment> {
        let interactive = io::stdin().is_terminal();
        let needs_auth = self
            .state
            .status_for(&account.id)
            .is_some_and(AccountStatus::needs_login);
        if needs_auth && interactive {
            self.redirect_to_login(account, "account requires authentication")?;
        }
        Ok(prepare_profile(
            account,
            &self.paths.profiles_dir,
            &self.paths.home_dir,
            &Console,
        )?)
    }

    fn redirect_to_login(&mut self, account: &AccountConfig, reason: &str) -> Result<()> {
        let mut stderr = io::stderr();
        writeln!(
            stderr,
            "toly: '{}' ({reason}); redirecting to 'toly login {}'...",
            account.id, account.id
        )?;
        stderr.flush()?;
        sign_in(self, account, &mut stderr)?;
        Ok(())
    }

    /// Chooses the account for one launch attempt, leaving out those that already failed.
    ///
    /// With `--require-quota` the choice only sees quota fetched by this call.
    fn select_for_attempt(
        &mut self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        router: AccountRouter,
        failed_accounts: &[(AccountId, AgentExit)],
    ) -> Result<Selection> {
        if req.require_quota {
            // The previous agent may have run for hours: probing an account removed
            // meanwhile would recreate its profile.
            self.config.accounts = AppConfig::load(&self.paths.config_file)
                .with_context(|| format!("failed to load {}", self.paths.config_file.display()))?
                .accounts;
        }
        let candidates: Vec<_> = self
            .config
            .accounts
            .iter()
            .filter(|account| !failed_accounts.iter().any(|(id, _)| id == &account.id))
            .cloned()
            .collect();
        let measured;
        let state = if req.require_quota {
            measured = self.refresh_routing_quota(req, project_cfg, cwd, &candidates)?;
            &measured
        } else {
            &self.state
        };
        self.resolve_run_target(req, project_cfg, cwd, router, &candidates, state)
    }

    /// Probes every candidate that routing could select and returns a state whose account
    /// statuses are only those measured now, so no cached reading can satisfy the router.
    fn refresh_routing_quota(
        &mut self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        candidates: &[AccountConfig],
    ) -> Result<RuntimeState> {
        let targets = self.run_targets(req, project_cfg, &self.state)?;
        // A resumed conversation returns to its account even when that one is disabled.
        let resume_owner = Self::resume_owner(req, project_cfg, cwd, &targets, &self.state);
        let accounts: Vec<_> = candidates
            .iter()
            .filter(|account| {
                resume_owner.as_ref() == Some(&account.id)
                    || account.enabled
                        && targets
                            .iter()
                            .any(|target| target.provider == account.provider)
            })
            .cloned()
            .collect();
        let mut measured = Vec::new();
        if !accounts.is_empty() {
            probe_accounts(
                &accounts,
                &self.config.accounts,
                &self.paths,
                &mut self.state,
                false,
                None,
                &mut |progress| measured.extend(progress.measured.cloned()),
            )
            .context("failed to refresh quota")?;
        }
        // Another session may have hit a limit while slower probes were still running.
        for status in &mut measured {
            if let Some(latest) = self.state.status_for(&status.account_id) {
                status.adopt_passive_cooldowns(latest);
            }
        }
        Ok(RuntimeState {
            statuses: measured,
            ..self.state.clone()
        })
    }

    /// Returns the account owning the conversation being resumed in `cwd`, if this request
    /// would be routed back to it.
    fn resume_owner(
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        targets: &[FallbackTarget],
        state: &RuntimeState,
    ) -> Option<AccountId> {
        if req.account.is_some() || Self::chain_name(req, project_cfg).is_some() {
            return None;
        }
        let provider = targets.first()?.provider;
        if !resumes_conversation(provider, &req.args) {
            return None;
        }
        state.last_cwd_account(cwd, provider).cloned()
    }

    fn record_rate_limit(&mut self, account: &AccountId, cooldown: CooldownEntry) -> Result<()> {
        let resets_at = cooldown.resets_at;
        let bucket = cooldown.bucket.clone();
        let id = account.clone();
        self.update_state(|state| {
            state.status_for_mut(&id).set_cooldown(cooldown);
        })?;

        warn!(%account, %bucket, resets_at = %resets_at.to_rfc3339(), "rate limit detected; cooldown recorded");
        let _ = writeln!(
            io::stderr(),
            "toly: rate limit detected on '{account}' (bucket '{bucket}'); cooldown set until {}",
            resets_at.to_rfc3339()
        );
        Ok(())
    }

    fn prune_stale_sessions(&mut self) -> Result<()> {
        if !any_sessions_stale(&self.state) {
            return Ok(());
        }
        self.update_state(prune_all_sessions)?;
        Ok(())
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

    fn chain_name<'a>(
        req: &'a RunRequest,
        project_cfg: Option<&'a ProjectConfig>,
    ) -> Option<&'a ChainName> {
        req.chain.as_ref().or_else(|| {
            req.provider
                .is_none()
                .then(|| project_cfg.and_then(|cfg| cfg.fallback_chain.as_ref()))
                .flatten()
        })
    }

    /// The targets of `req`, in the order they are tried when routing from `state`.
    fn run_targets(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        state: &RuntimeState,
    ) -> Result<Vec<FallbackTarget>> {
        let bucket = req.model.clone().unwrap_or_default();
        if let Some(id) = &req.account {
            let account = self
                .config
                .find_account(id)
                .with_context(|| format!("account '{id}' not found"))?;
            account.ensure_provider(req.provider)?;
            return Ok(vec![FallbackTarget::new(account.provider, bucket)]);
        }
        if let Some(name) = Self::chain_name(req, project_cfg) {
            if let Some(chain) = BuiltinChain::named(&self.config, name.as_str()) {
                let router = AccountRouter::new(self.effective_policy(req, project_cfg))
                    .require_quota(req.require_quota);
                return Ok(chain.targets(
                    &self.config.accounts,
                    &state.statuses,
                    router,
                    Utc::now(),
                ));
            }
            return self
                .config
                .fallback_chains
                .get(name)
                .cloned()
                .with_context(|| format!("fallback chain '{name}' not found in config.toml"));
        }
        let provider = req
            .provider
            .context("specify a provider, `--account <id>`, or `--chain <name>`")?;
        Ok(vec![FallbackTarget::new(provider, bucket)])
    }

    fn unavailable_summary(
        state: &RuntimeState,
        accounts: &[AccountConfig],
        targets: &[FallbackTarget],
        now: DateTime<Utc>,
        require_quota: bool,
    ) -> String {
        let router = AccountRouter::new(SelectionPolicy::default()).require_quota(require_quota);
        let mut reasons = Vec::new();
        let mut next_release = None;
        for target in targets {
            for account in accounts
                .iter()
                .filter(|account| account.provider == target.provider)
            {
                let status = state.status_for(&account.id);
                if let Some(cause) = router.unavailability(account, status, &target.bucket, now) {
                    let skipped = SkippedAccount::for_target(
                        account.id.clone(),
                        target.clone(),
                        SkipCause::Unavailable(cause),
                    );
                    reasons.push(skipped.to_string());
                }
                if !require_quota
                    && account.enabled
                    && state
                        .status_for(&account.id)
                        .and_then(|status| status.paid_usage_offer(&target.bucket, now))
                        .is_some()
                {
                    reasons.push(format!(
                        "'{}' could go on with paid usage, which toly only uses after asking \
                         in a terminal",
                        account.id
                    ));
                }
                if account.enabled
                    && let Some(reset) = state
                        .status_for(&account.id)
                        .filter(|status| !status.needs_login())
                        .and_then(|status| status.next_available_at(&target.bucket, now))
                {
                    next_release =
                        Some(next_release.map_or(reset, |known: DateTime<Utc>| known.min(reset)));
                }
            }
        }
        if reasons.is_empty() {
            return "no accounts configured for the requested targets".to_owned();
        }
        if let Some(reset) = next_release {
            reasons.push(format!("next known availability: {}", reset.to_rfc3339()));
        }
        reasons.join("; ")
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::run::session::install_ctrlc_handler;
    use chrono::TimeDelta;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::thread;
    use std::time::{Duration, Instant};
    use tempfile::TempDir;
    use toly_core::{
        Metric, MetricPeriod, MetricReading, MetricRole, MetricScope, Money, Priority, QuotaWindow,
        RemainingPercent,
    };
    use toly_store::XdgPaths;

    /// Executable file mode of the fake agent.
    const SCRIPT_MODE: u32 = 0o755;
    /// Longest wait for a signal sent to the test process to be recorded.
    const SIGNAL_DEADLINE: Duration = Duration::from_secs(5);
    /// Exit status of a fake agent that fails.
    const AGENT_FAILURE_CODE: i32 = 7;

    /// An application over temporary directories whose accounts run a script as the agent.
    struct Host {
        dir: TempDir,
        app: App,
    }

    impl Host {
        fn new(agent: &str) -> Self {
            Self::with_accounts(&["work"], agent)
        }

        /// Accounts of one provider, preferred in the order given.
        fn with_accounts(ids: &[&str], agent: &str) -> Self {
            let dir = TempDir::new().expect("temp dir");
            let paths = XdgPaths::under(dir.path());
            fs::create_dir_all(&paths.home_dir).expect("create fake home");
            let script = dir.path().join("agent.sh");
            fs::write(&script, format!("#!/bin/sh\n{agent}\n")).expect("write agent");
            fs::set_permissions(&script, fs::Permissions::from_mode(SCRIPT_MODE))
                .expect("make executable");
            let mut config = AppConfig::default();
            for (priority, id) in (1..).zip(ids) {
                let mut account = AccountConfig::new(
                    account_id(id),
                    ProviderKind::Codex,
                    (*id).to_owned().parse().expect("label"),
                );
                account.binary_override = Some(script.display().to_string());
                account.priority = Priority::new(priority);
                config.upsert_account(account);
            }
            config.save_atomic(&paths.config_file).expect("save config");
            Self {
                dir,
                app: App {
                    paths,
                    config,
                    state: RuntimeState::default(),
                },
            }
        }

        /// A run of the first account, named explicitly.
        fn run(&mut self) -> AgentExit {
            let mut request = automatic();
            request.account = Some(account_id("work"));
            self.follow(&request, &mut Recorder::default())
        }

        fn follow(&mut self, request: &RunRequest, observer: &mut Recorder) -> AgentExit {
            self.app
                .run_agent(request, observer, &mut Vec::new())
                .expect("run agent")
        }

        fn recorded_sessions(&self) -> u32 {
            RuntimeState::load(&self.app.paths.state_file)
                .expect("load state")
                .status_for(&account_id("work"))
                .map_or(0, |status| status.sessions.count())
        }
    }

    fn account_id(id: &str) -> AccountId {
        id.parse().expect("id")
    }

    /// What `toly run codex` asks for.
    fn automatic() -> RunRequest {
        RunRequest {
            account: None,
            provider: Some(ProviderKind::Codex),
            chain: None,
            model: None,
            policy: None,
            dry_run: false,
            require_quota: false,
            failover: true,
            args: Vec::new(),
        }
    }

    /// Writes down what a run reports, and answers the failover question.
    #[derive(Default)]
    struct Recorder {
        events: Vec<String>,
        refuse_failover: bool,
        accept_paid_usage: bool,
        accept_handover: bool,
    }

    impl RunObserver for Recorder {
        fn launching(&mut self, selection: &Selection) {
            self.events.push(format!("launch {}", selection.account.id));
        }

        fn rate_limited(&mut self, account: &AccountId, _cooldown: &CooldownEntry) {
            self.events.push(format!("limit {account}"));
        }

        fn confirm_failover(&mut self, next: &Selection) -> Result<bool> {
            self.events.push(format!("ask {}", next.account.id));
            Ok(!self.refuse_failover)
        }

        fn confirm_handover(&mut self, question: &HandoverQuestion) -> Result<bool> {
            self.events.push(format!("hand over {}", question.account));
            Ok(self.accept_handover)
        }

        fn confirm_paid_usage(&mut self, question: &PaidQuestion) -> Result<bool> {
            self.events.push(format!("pay {}", question.account));
            Ok(self.accept_paid_usage)
        }

        fn no_failover(&mut self, reason: NoFailover) {
            self.events.push(match reason {
                NoFailover::NoAccount(_) => "stop: no account".to_owned(),
                other => format!("stop: {other:?}"),
            });
        }
    }

    /// A fake agent that hits a rate limit on the accounts matched by `limited`.
    fn limited_on(limited: &str) -> String {
        format!(
            "case \"$CODEX_HOME\" in {limited}) \
             echo 'Error 429: usage limit reached, try again in 45 minutes' >&2; \
             exit {AGENT_FAILURE_CODE};; esac"
        )
    }

    #[test]
    fn a_normal_exit_reports_one_launch_and_nothing_else() {
        let mut host = Host::with_accounts(&["work", "spare"], "exit 0");
        let mut seen = Recorder::default();

        assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

        assert_eq!(seen.events, ["launch work"]);
    }

    #[test]
    fn an_ordinary_error_is_neither_a_limit_nor_a_failover() {
        let mut host =
            Host::with_accounts(&["work", "spare"], &format!("exit {AGENT_FAILURE_CODE}"));
        let mut seen = Recorder::default();

        let exit = host.follow(&automatic(), &mut seen);

        assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
        assert_eq!(seen.events, ["launch work"]);
    }

    #[test]
    fn a_rate_limit_asks_before_the_other_account_is_launched() {
        let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*/work*"));
        let mut seen = Recorder::default();

        assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

        assert_eq!(
            seen.events,
            ["launch work", "limit work", "ask spare", "launch spare"]
        );
    }

    #[test]
    fn a_refused_failover_launches_nothing_and_keeps_the_agent_status() {
        let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*/work*"));
        let mut seen = Recorder {
            refuse_failover: true,
            ..Recorder::default()
        };

        let exit = host.follow(&automatic(), &mut seen);

        assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
        assert_eq!(seen.events, ["launch work", "limit work", "ask spare"]);
        assert!(!host.dir.path().join("profiles/codex/spare").exists());
        assert_eq!(host.recorded_sessions(), 0);
    }

    #[test]
    fn a_rate_limit_without_another_account_says_why_it_stopped() {
        let mut host = Host::new(&limited_on("*"));
        let mut seen = Recorder::default();

        let exit = host.follow(&automatic(), &mut seen);

        assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
        assert_eq!(
            seen.events,
            ["launch work", "limit work", "stop: no account"]
        );
    }

    #[test]
    fn a_second_rate_limit_ends_the_run() {
        let mut host = Host::with_accounts(&["work", "spare", "third"], &limited_on("*"));
        let mut seen = Recorder::default();

        let exit = host.follow(&automatic(), &mut seen);

        assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
        assert_eq!(
            seen.events,
            [
                "launch work",
                "limit work",
                "ask spare",
                "launch spare",
                "limit spare",
                "stop: NoAttemptLeft"
            ]
        );
    }

    /// A Codex account that hits its limit and, next in a chain, a Claude one that
    /// writes down the arguments it gets.
    fn codex_then_claude() -> Host {
        let agent = format!(
            "{}\n[ -n \"$CLAUDE_CONFIG_DIR\" ] && printf '%s\\n' \"$@\" > \"$CLAUDE_CONFIG_DIR/args\"\nexit 0",
            limited_on("*/work*")
        );
        let mut host = Host::with_accounts(&["work", "spare"], &agent);
        let spare = account_id("spare");
        let account = host.app.config.find_account_mut(&spare).expect("spare");
        account.provider = ProviderKind::Claude;
        let targets = ["codex", "claude"].map(|target| target.parse().expect("target"));
        host.app
            .config
            .fallback_chains
            .insert("both".parse().expect("chain"), targets.to_vec());
        host.app
            .config
            .save_atomic(&host.app.paths.config_file)
            .expect("save config");
        host
    }

    fn over_both(args: &[&str]) -> RunRequest {
        RunRequest {
            provider: None,
            chain: Some("both".parse().expect("chain")),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..automatic()
        }
    }

    fn arguments_of_claude(host: &Host) -> Option<String> {
        fs::read_to_string(host.dir.path().join("profiles/claude/spare/args")).ok()
    }

    #[test]
    fn a_failover_that_would_drop_an_argument_stays_put_unless_accepted() {
        let mut host = codex_then_claude();
        let mut seen = Recorder::default();

        let exit = host.follow(&over_both(&["--sandbox", "read-only", "fix it"]), &mut seen);

        assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
        assert_eq!(
            seen.events,
            [
                "launch work",
                "limit work",
                "hand over spare",
                "stop: HandoverDeclined"
            ]
        );
        assert!(!host.dir.path().join("profiles/claude/spare").exists());
    }

    #[test]
    fn an_accepted_handover_launches_the_rewritten_arguments_without_a_countdown() {
        let mut host = codex_then_claude();
        let mut seen = Recorder {
            accept_handover: true,
            ..Recorder::default()
        };

        let exit = host.follow(&over_both(&["--sandbox", "read-only", "fix it"]), &mut seen);

        assert_eq!(exit, AgentExit::SUCCESS);
        assert_eq!(
            seen.events,
            [
                "launch work",
                "limit work",
                "hand over spare",
                "launch spare"
            ]
        );
        assert_eq!(arguments_of_claude(&host).as_deref(), Some("--\nfix it\n"));
    }

    #[test]
    fn a_failover_that_keeps_everything_only_rewrites_the_arguments() {
        let mut host = codex_then_claude();
        let mut seen = Recorder::default();

        let exit = host.follow(&over_both(&["exec", "fix it"]), &mut seen);

        assert_eq!(exit, AgentExit::SUCCESS);
        assert_eq!(
            seen.events,
            ["launch work", "limit work", "ask spare", "launch spare"]
        );
        assert_eq!(
            arguments_of_claude(&host).as_deref(),
            Some("-p\n--\nfix it\n")
        );
    }

    #[test]
    fn a_dry_run_shows_what_each_other_provider_would_be_given() {
        let mut host = codex_then_claude();
        let mut request = over_both(&["--sandbox", "read-only", "fix it"]);
        request.dry_run = true;
        let mut out = Vec::new();

        let exit = host
            .app
            .run_agent(&request, &mut Recorder::default(), &mut out)
            .expect("dry run");

        assert_eq!(exit, AgentExit::SUCCESS);

        let printed = String::from_utf8(out).expect("text");
        assert!(
            printed.contains("failover to claude: claude -- 'fix it'\n"),
            "{printed}"
        );
        assert!(
            printed.contains("asks first, not carried over: --sandbox read-only: it held"),
            "{printed}"
        );
    }

    /// Leaves the Codex account of [`codex_then_claude`] cooling down, so that a run
    /// starts on the Claude one.
    fn cool_codex_down(host: &mut Host) {
        let work = account_id("work");
        host.app
            .update_state(|state| {
                state.status_for_mut(&work).cooldowns.push(CooldownEntry {
                    bucket: ModelBucket::default_bucket(),
                    resets_at: Utc::now() + TimeDelta::hours(1),
                    reason: "test".to_owned(),
                });
            })
            .expect("save state");
    }

    #[test]
    fn a_run_starting_on_a_later_provider_of_the_chain_hands_over_too() {
        let mut host = codex_then_claude();
        cool_codex_down(&mut host);
        let mut seen = Recorder::default();
        let request = over_both(&["--sandbox", "read-only", "fix it"]);

        let refused = host.app.run_agent(&request, &mut seen, &mut Vec::new());

        let error = refused.expect_err("not launched").to_string();
        assert!(error.contains("'spare' was not launched"), "{error}");
        assert_eq!(seen.events, ["hand over spare"]);
        assert!(!host.dir.path().join("profiles/claude/spare").exists());

        let mut seen = Recorder {
            accept_handover: true,
            ..Recorder::default()
        };
        assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
        assert_eq!(seen.events, ["hand over spare", "launch spare"]);
        assert_eq!(arguments_of_claude(&host).as_deref(), Some("--\nfix it\n"));
    }

    #[test]
    fn a_start_that_keeps_everything_asks_nothing_and_the_dry_run_shows_it() {
        let mut host = codex_then_claude();
        cool_codex_down(&mut host);
        let mut request = over_both(&["exec", "fix it"]);
        request.dry_run = true;
        let mut out = Vec::new();
        let exit = host
            .app
            .run_agent(&request, &mut Recorder::default(), &mut out)
            .expect("dry run");
        assert_eq!(exit, AgentExit::SUCCESS);
        let printed = String::from_utf8(out).expect("text");
        assert!(
            printed.contains("args rewritten from codex: claude -p -- 'fix it'\n"),
            "{printed}"
        );
        assert!(!printed.contains("failover to"), "{printed}");

        request.dry_run = false;
        let mut seen = Recorder::default();
        assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
        assert_eq!(seen.events, ["launch spare"]);
        assert_eq!(
            arguments_of_claude(&host).as_deref(),
            Some("-p\n--\nfix it\n")
        );
    }

    #[test]
    fn a_built_in_chain_runs_unconfigured_and_hands_over_from_the_best_priority() {
        let mut host = codex_then_claude();
        let spare = account_id("spare");
        host.app
            .update_state(|state| {
                state.status_for_mut(&spare).windows = vec![QuotaWindow {
                    window_name: "weekly".to_owned(),
                    bucket: ModelBucket::default_bucket(),
                    remaining: Some(RemainingPercent::try_from(90).expect("percent")),
                    resets_at: None,
                }];
            })
            .expect("save state");
        let mut request = over_both(&["exec", "fix it"]);

        // By priority the Codex account comes first and gets the arguments as written.
        request.chain = Some("all-priority".parse().expect("chain"));
        let mut seen = Recorder::default();
        assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
        assert_eq!(
            seen.events,
            ["launch work", "limit work", "ask spare", "launch spare"]
        );

        // By quota the Claude one comes first, and still reads them as Codex arguments.
        request.chain = Some("all-quota".parse().expect("chain"));
        let mut seen = Recorder::default();
        assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
        assert_eq!(seen.events, ["launch spare"]);
        assert_eq!(
            arguments_of_claude(&host).as_deref(),
            Some("-p\n--\nfix it\n")
        );
    }

    #[test]
    fn a_forced_account_and_a_resumed_conversation_never_move() {
        let mut forced = automatic();
        forced.account = Some(account_id("work"));
        let mut resumed = automatic();
        resumed.args = vec!["resume".to_owned(), "--last".to_owned()];
        let mut turned_off = automatic();
        turned_off.failover = false;

        for (request, reason) in [
            (forced, "stop: ForcedAccount"),
            (resumed, "stop: ResumedConversation"),
            (turned_off, "stop: TurnedOff"),
        ] {
            let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*"));
            let cwd = env::current_dir().expect("current directory");
            host.app
                .state
                .record_cwd_account(&cwd, ProviderKind::Codex, account_id("work"));
            let mut seen = Recorder::default();

            let exit = host.follow(&request, &mut seen);

            assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE), "{reason}");
            assert_eq!(seen.events, ["launch work", "limit work", reason]);
        }
    }

    /// The agent stands in for a terminal, which signals it and `toly` together.
    /// Installing the handler is process-wide; nextest runs each test in its own process.
    #[test]
    fn a_host_can_forget_a_ctrl_c_received_while_the_agent_ran() {
        install_ctrlc_handler();
        let mut host = Host::new("kill -INT $PPID");

        assert_eq!(host.run(), AgentExit::SUCCESS);

        // A test does not run on the main thread, which may be the one that takes a
        // signal sent to the process, so the record can trail the agent's exit here.
        let deadline = Instant::now() + SIGNAL_DEADLINE;
        while !INTERRUPTS.pending() {
            assert!(Instant::now() < deadline, "the CLI must see the press");
            thread::yield_now();
        }
        INTERRUPTS.clear();
        assert!(!INTERRUPTS.pending(), "the host must not end");
    }

    /// A host that outlives the agent, such as the TUI, must get the status back.
    #[test]
    fn run_agent_returns_a_failed_status_to_its_caller_and_releases_the_session() {
        let mut host = Host::new(&format!(
            "touch \"$CODEX_HOME/ran\"\nexit {AGENT_FAILURE_CODE}"
        ));

        for _ in 0..2 {
            assert_eq!(host.run(), AgentExit::from_code(AGENT_FAILURE_CODE));
            assert_eq!(host.recorded_sessions(), 0);
        }
        assert!(host.dir.path().join("profiles/codex/work/ran").exists());
    }

    /// Uses up the included limit of `id`, leaving it paid usage to go on with.
    fn use_up(host: &mut Host, id: &str) {
        let id = account_id(id);
        host.app
            .update_state(|state| {
                let status = state.status_for_mut(&id);
                status.windows = vec![QuotaWindow {
                    window_name: "current session".to_owned(),
                    bucket: ModelBucket::default_bucket(),
                    remaining: Some(RemainingPercent::try_from(0).expect("percent")),
                    resets_at: Some(Utc::now() + TimeDelta::hours(1)),
                }];
                status.metrics = vec![Metric {
                    scope: MetricScope::Account,
                    period: Some(MetricPeriod::Month),
                    reading: MetricReading::Spend {
                        used: Money {
                            minor: 0,
                            currency: "USD".to_owned(),
                            exponent: 2,
                        },
                        limit: None,
                    },
                    role: MetricRole::Reserve { usable: true },
                }];
            })
            .expect("save state");
    }

    #[test]
    fn paid_usage_is_not_asked_about_while_another_account_has_included_quota() {
        let mut host = Host::with_accounts(&["work", "spare"], "exit 0");
        use_up(&mut host, "work");
        let mut seen = Recorder::default();

        assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

        assert_eq!(seen.events, ["launch spare"]);
    }

    #[test]
    fn with_every_limit_used_up_an_account_runs_on_paid_usage_only_after_a_yes() {
        let mut host = Host::new("touch \"$CODEX_HOME/ran\"");
        use_up(&mut host, "work");
        let ran = host.dir.path().join("profiles/codex/work/ran");
        let mut named = automatic();
        named.account = Some(account_id("work"));

        for request in [automatic(), named] {
            let mut seen = Recorder::default();
            let refused = host.app.run_agent(&request, &mut seen, &mut Vec::new());
            let message = refused.expect_err("refused").to_string();
            assert!(message.contains("paid usage"), "{message}");
            assert_eq!(seen.events, ["pay work"]);
            assert!(!ran.exists());
        }

        let mut seen = Recorder {
            accept_paid_usage: true,
            ..Recorder::default()
        };
        assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

        assert_eq!(seen.events, ["pay work", "launch work"]);
        assert!(ran.exists());
        assert_eq!(host.recorded_sessions(), 0);
    }
}
