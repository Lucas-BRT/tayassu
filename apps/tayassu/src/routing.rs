use crate::app::App;
use crate::commands::login::Login;
use crate::probing::probe_accounts;
use crate::session::{RECEIVED_INT, SessionGuard, any_sessions_stale, prune_all_sessions};
use crate::spawn::{SIGNAL_FALLBACK_EXIT_CODE, account_executable, spawn_capturing_stderr};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use std::env;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process;
use std::sync::atomic::Ordering;
use tayassu_core::{
    AccountConfig, AccountId, AccountRouter, AccountStatus, CooldownEntry, FallbackTarget,
    ModelBucket, ProviderKind, SelectionPolicy,
};
use tayassu_providers::AdapterRegistry;
use tayassu_store::{AppConfig, ProjectConfig, RuntimeState};
use tracing::{info, warn};

/// Maximum attempts allowed when `--failover` is enabled (primary + 1 fallback account).
const MAX_FAILOVER_ATTEMPTS: usize = 2;

/// Agy CLI model IDs used when selecting a measured quota family.
const AGY_CLAUDE_MODEL: &str = "claude-sonnet-5-5-medium";
const AGY_GEMINI_MODEL: &str = "gemini-4-carbon-medium";

/// CLI flags indicating the user is resuming an existing conversation in the current directory.
const RESUME_FLAGS: &[&str] = &["-c", "--continue", "-r", "--resume", "--conversation"];

pub(super) struct RunRequest {
    pub(super) account: Option<AccountId>,
    pub(super) provider: Option<ProviderKind>,
    pub(super) chain: Option<String>,
    pub(super) model: Option<ModelBucket>,
    pub(super) policy: Option<SelectionPolicy>,
    pub(super) dry_run: bool,
    pub(super) require_quota: bool,
    pub(super) failover: bool,
    pub(super) args: Vec<String>,
}

impl RunRequest {
    fn arguments_for(&self, provider: ProviderKind, bucket: &ModelBucket) -> Result<Vec<String>> {
        let use_model = self.require_quota
            && match provider {
                ProviderKind::Opencode => true,
                ProviderKind::Agy => matches!(bucket.as_str(), "claude" | "gemini"),
                ProviderKind::Claude => matches!(bucket.as_str(), "opus" | "sonnet" | "haiku"),
                _ => false,
            };
        if !use_model {
            return Ok(self.args.clone());
        }
        anyhow::ensure!(
            !self.args.iter().any(|arg| arg == "-m"
                || arg == "--model"
                || arg.starts_with("--model=")
                || arg.starts_with("-m=")),
            "an explicit agent model conflicts with the model selected by --require-quota"
        );
        let mut args = self.args.clone();
        let index = usize::from(
            provider == ProviderKind::Opencode && args.first().is_some_and(|arg| arg == "run"),
        );
        let model = match (provider, bucket.as_str()) {
            (ProviderKind::Agy, "claude") => AGY_CLAUDE_MODEL,
            (ProviderKind::Agy, "gemini") => AGY_GEMINI_MODEL,
            _ => bucket.as_str(),
        };
        args.splice(index..index, ["--model".to_owned(), model.to_owned()]);
        Ok(args)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionReason {
    Forced,
    Chain,
    Resume,
    ProjectPreference,
    Policy,
}

impl std::fmt::Display for SelectionReason {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Forced => "explicit account",
            Self::Chain => "first available fallback target, ranked by policy",
            Self::Resume => "previous account for this conversation",
            Self::ProjectPreference => "preferred account from .tayassu.toml",
            Self::Policy => "highest-ranked available account",
        })
    }
}

impl App {
    #[expect(
        clippy::too_many_lines,
        reason = "Keep the launch and retry lifecycle together"
    )]
    pub(crate) fn run_agent(&mut self, req: &RunRequest, out: &mut impl Write) -> Result<()> {
        let cwd = env::current_dir().context("failed to resolve current directory")?;
        let project_cfg = ProjectConfig::discover(&cwd)
            .context("failed to load .tayassu.toml")?
            .map(|(_, cfg)| cfg);

        let provider = ProviderKind::Opencode;
        if req.provider == Some(provider)
            && req.account.is_none()
            && req.chain.is_none()
            && !req.require_quota
            && !self
                .config
                .accounts
                .iter()
                .any(|account| account.provider == provider)
        {
            let executable = tayassu_providers::HostDiscovery
                .resolve_executable(
                    provider.default_binary(),
                    &self.paths.home_dir,
                    env::var_os("PATH").as_deref(),
                )
                .context("OpenCode executable not found")?;
            if req.dry_run {
                writeln!(out, "selection: native OpenCode configuration")?;
                writeln!(out, "executable: {}", executable.display())?;
                return Ok(());
            }
            let status = process::Command::new(executable)
                .args(&req.args)
                .status()
                .context("failed to launch OpenCode")?;
            if !status.success() {
                process::exit(status.code().unwrap_or(SIGNAL_FALLBACK_EXIT_CODE));
            }
            return Ok(());
        }

        let effective_policy = req
            .policy
            .or_else(|| project_cfg.as_ref().and_then(|cfg| cfg.default_policy))
            .unwrap_or(self.config.default_policy);
        let router = AccountRouter::new(effective_policy).require_quota(req.require_quota);
        let max_attempts = if req.failover {
            MAX_FAILOVER_ATTEMPTS
        } else {
            1
        };

        if req.dry_run {
            return self.preview_run(req, project_cfg.as_ref(), &cwd, out, effective_policy);
        }
        self.prune_stale_sessions()?;

        let mut failed_accounts: Vec<(AccountId, i32)> = Vec::new();
        for attempt in 1..=max_attempts {
            let selected =
                self.select_for_attempt(req, project_cfg.as_ref(), &cwd, router, &failed_accounts);
            // `Ctrl-C` can arrive while every probe still succeeds: never launch after it.
            if req.require_quota && RECEIVED_INT.load(Ordering::SeqCst) {
                let _ = writeln!(io::stderr(), "tayassu: interrupted; no agent was launched");
                bail!("interrupted before launch");
            }
            let (account, bucket, reason) = match (selected, failed_accounts.last()) {
                (Err(error), Some((_, code))) => {
                    let _ = writeln!(io::stderr(), "tayassu: no fallback account: {error:#}");
                    process::exit(*code);
                }
                (result, _) => result?,
            };

            // Recorded before the profile is touched, so `rm` cannot delete it from under us.
            let session_guard = SessionGuard::acquire(&self.paths, &account)?;

            let adapter = AdapterRegistry.adapter_for(account.provider);
            let env_profile = self.prepare_profile_for_run(&account)?;
            if !failed_accounts.is_empty() {
                let _ = writeln!(io::stderr(), "tayassu: failing over to '{}'", account.id);
            }

            let provider = account.provider;
            let id_for_cwd = account.id.clone();
            self.update_state(|state| {
                state.record_cwd_account(&cwd, provider, id_for_cwd);
            })?;

            let executable = account_executable(&account, &self.paths.home_dir);
            info!(account = %account.id, executable = %executable.display(), "launching agent CLI");
            let arguments = req.arguments_for(account.provider, &bucket)?;
            #[cfg(target_os = "linux")]
            if account.provider == ProviderKind::Codex
                && !arguments.iter().any(|arg| arg == "--no-daemon")
            {
                crate::codex_daemon::restore_missing_link(&env_profile.profile_dir);
            }
            let outcome = spawn_capturing_stderr(
                &account,
                &executable,
                &env_profile,
                &self.paths,
                &arguments,
            )?;

            let exit_code = outcome.status.code().unwrap_or(SIGNAL_FALLBACK_EXIT_CODE);
            // A clean exit never signals a limit; stderr noise must not cool the account down.
            let rate_limit_hit = if outcome.status.success() {
                None
            } else {
                adapter.detect_rate_limit(&account, &bucket, &outcome.captured_stderr, Utc::now())
            };

            if let Some(cooldown) = rate_limit_hit {
                self.record_rate_limit(&account.id, cooldown)?;

                if req.failover
                    && attempt < max_attempts
                    && !matches!(reason, SelectionReason::Forced | SelectionReason::Resume)
                {
                    drop(session_guard);
                    failed_accounts.push((account.id.clone(), exit_code));
                    continue;
                }
            }

            if !outcome.status.success() {
                // Release the session counter first: `exit` skips destructors.
                drop(session_guard);
                // Propagate the agent's own status so shell wrappers and scripts see it.
                process::exit(exit_code);
            }
            return Ok(());
        }

        Ok(())
    }

    fn prepare_profile_for_run(
        &mut self,
        account: &AccountConfig,
    ) -> Result<tayassu_providers::ProfileEnvironment> {
        let interactive = io::stdin().is_terminal();
        let needs_auth = self
            .state
            .status_for(&account.id)
            .is_some_and(AccountStatus::needs_login);
        if needs_auth && interactive {
            self.redirect_to_login(account, "account requires authentication")?;
        }
        crate::spawn::prepare_profile(account, &self.paths)
    }

    fn redirect_to_login(&mut self, account: &AccountConfig, reason: &str) -> Result<()> {
        let mut stderr = io::stderr();
        writeln!(
            stderr,
            "tayassu: '{}' ({reason}); redirecting to 'tayassu login {}'...",
            account.id, account.id
        )?;
        stderr.flush()?;
        Login::run(self, account, &mut stderr)?;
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
        failed_accounts: &[(AccountId, i32)],
    ) -> Result<(AccountConfig, ModelBucket, SelectionReason)> {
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
        let targets = self.run_targets(req, project_cfg)?;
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
        if req.account.is_some()
            || Self::chain_name(req, project_cfg).is_some()
            || !is_resume_invocation(&req.args)
        {
            return None;
        }
        state
            .last_cwd_account(cwd, targets.first()?.provider)
            .cloned()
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
            "tayassu: rate limit detected on '{account}' (bucket '{bucket}'); cooldown set until {}",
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

    fn preview_run(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        out: &mut impl Write,
        policy: SelectionPolicy,
    ) -> Result<()> {
        let (account, bucket, reason) = self.resolve_run_target(
            req,
            project_cfg,
            cwd,
            AccountRouter::new(policy).require_quota(req.require_quota),
            &self.config.accounts,
            &self.state,
        )?;
        self.write_routing_explanation(req, out, &account, (policy, reason), project_cfg)?;
        writeln!(out, "target: {}:{bucket}", account.provider)?;
        let executable = account_executable(&account, &self.paths.home_dir);
        writeln!(out, "executable: {}", executable.display())?;
        let adapter = AdapterRegistry.adapter_for(account.provider);
        let profile = adapter.build_environment(&account, &self.paths.profiles_dir);
        for (key, value) in &profile.env_vars {
            writeln!(out, "env: {key}={value}")?;
        }
        let arguments = req.arguments_for(account.provider, &bucket)?;
        if !arguments.is_empty() {
            writeln!(out, "args: {arguments:?}")?;
        }
        Ok(())
    }

    fn write_routing_explanation(
        &self,
        req: &RunRequest,
        out: &mut impl Write,
        account: &AccountConfig,
        (effective_policy, reason): (SelectionPolicy, SelectionReason),
        project_cfg: Option<&ProjectConfig>,
    ) -> Result<()> {
        writeln!(out, "account: {}", account.id)?;
        if req.require_quota {
            writeln!(out, "quota: last recorded measurement (dry-run)")?;
        }
        writeln!(out, "policy: {effective_policy}")?;
        writeln!(out, "selection: {reason}")?;
        if reason == SelectionReason::Chain
            && let Some(chain) = Self::chain_name(req, project_cfg)
        {
            writeln!(out, "chain: {chain}")?;
        }
        if let Some(preferred) = project_cfg
            .as_ref()
            .and_then(|cfg| cfg.preferred_account_for(account.provider))
        {
            writeln!(
                out,
                "project preference for {}: {preferred}",
                account.provider
            )?;
        }
        let targets = self.run_targets(req, project_cfg)?;
        for alternative in self
            .config
            .accounts
            .iter()
            .filter(|other| other.id != account.id)
        {
            let mut matching = targets
                .iter()
                .filter(|target| target.provider == alternative.provider)
                .peekable();
            if matching.peek().is_none() {
                writeln!(out, "skipped {}: outside routing targets", alternative.id)?;
            }
            for target in matching {
                let explanation = Self::routing_status(
                    &self.state,
                    alternative,
                    &target.bucket,
                    Utc::now(),
                    req.require_quota,
                )
                .unwrap_or_else(|| {
                    "eligible; selection precedence or policy favored the chosen account".to_owned()
                });
                writeln!(out, "skipped {} ({target}): {explanation}", alternative.id)?;
            }
        }
        Ok(())
    }

    fn resolve_run_target(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
        cwd: &Path,
        router: AccountRouter,
        accounts: &[AccountConfig],
        state: &RuntimeState,
    ) -> Result<(AccountConfig, ModelBucket, SelectionReason)> {
        let now = Utc::now();

        if let Some(ref forced_id) = req.account {
            let account = self
                .config
                .find_account(forced_id)
                .with_context(|| format!("account '{forced_id}' not found"))?
                .clone();
            account.ensure_provider(req.provider)?;
            return Ok((
                account,
                req.model.clone().unwrap_or_default(),
                SelectionReason::Forced,
            ));
        }

        let targets = self.run_targets(req, project_cfg)?;
        if let Some(name) = Self::chain_name(req, project_cfg) {
            let (account, bucket) = router
                .select_from_chain(accounts, &state.statuses, &targets, now)
                .with_context(|| {
                    format!(
                        "no available account in fallback chain '{name}'; {}; inspect with `tayassu ls` and `tayassu doctor`",
                        Self::unavailable_summary(state, accounts, &targets, now, req.require_quota)
                    )
                })?;
            return Ok((account.clone(), bucket, SelectionReason::Chain));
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
                warn!(
                    account = %last_id,
                    "resuming conversation on account currently in cooldown"
                );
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
                let _ = writeln!(io::stderr(), "tayassu: resuming on account '{last_id}'");
            }
            return Ok((account.clone(), bucket, SelectionReason::Resume));
        }

        if let Some(preferred_id) = project_cfg.and_then(|cfg| cfg.preferred_account_for(provider))
            && let Some(account) = accounts.iter().find(|account| &account.id == preferred_id)
            && account.enabled
            && account.provider == provider
            && let Some(bucket) =
                router.resolve_bucket(provider, state.status_for(preferred_id), &bucket, now)
        {
            return Ok((account.clone(), bucket, SelectionReason::ProjectPreference));
        }

        let account = router
            .select(accounts, &state.statuses, provider, &bucket, now)
            .with_context(|| {
                format!(
                    "{}; inspect with `tayassu ls {provider}` and `tayassu doctor`",
                    Self::unavailable_summary(state, accounts, &targets, now, req.require_quota)
                )
            })?
            .clone();
        let bucket = router
            .resolve_bucket(provider, state.status_for(&account.id), &bucket, now)
            .context("selected model has no confirmed available quota")?;
        Ok((account, bucket, SelectionReason::Policy))
    }

    fn chain_name<'a>(
        req: &'a RunRequest,
        project_cfg: Option<&'a ProjectConfig>,
    ) -> Option<&'a str> {
        req.chain.as_deref().or_else(|| {
            req.provider
                .is_none()
                .then(|| project_cfg.and_then(|cfg| cfg.fallback_chain.as_deref()))
                .flatten()
        })
    }

    fn run_targets(
        &self,
        req: &RunRequest,
        project_cfg: Option<&ProjectConfig>,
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

    fn routing_status(
        state: &RuntimeState,
        account: &AccountConfig,
        bucket: &ModelBucket,
        now: DateTime<Utc>,
        require_quota: bool,
    ) -> Option<String> {
        if !account.enabled {
            return Some("disabled".to_owned());
        }
        let status = state.status_for(&account.id);
        let router = AccountRouter::new(SelectionPolicy::default()).require_quota(require_quota);
        let unknown = || "available quota could not be confirmed".to_owned();
        let Some(status) = status else {
            return require_quota.then(unknown);
        };
        if status.needs_login() {
            return Some(format!("login required (tayassu login {})", account.id));
        }
        if status.is_available(bucket, now) {
            return router
                .resolve_bucket(account.provider, Some(status), bucket, now)
                .is_none()
                .then(unknown);
        }
        Some(status.next_available_at(bucket, now).map_or_else(
            || "quota exhausted; reset time unknown".to_owned(),
            |reset| format!("blocked until {}", reset.to_rfc3339()),
        ))
    }

    fn unavailable_summary(
        state: &RuntimeState,
        accounts: &[AccountConfig],
        targets: &[FallbackTarget],
        now: DateTime<Utc>,
        require_quota: bool,
    ) -> String {
        let mut reasons = Vec::new();
        let mut next_release = None;
        for target in targets {
            for account in accounts
                .iter()
                .filter(|account| account.provider == target.provider)
            {
                if let Some(reason) =
                    Self::routing_status(state, account, &target.bucket, now, require_quota)
                {
                    reasons.push(format!("{} ({target}): {reason}", account.id));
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

fn is_resume_invocation(args: &[String]) -> bool {
    args.iter().any(|arg| {
        RESUME_FLAGS
            .iter()
            .any(|flag| arg == flag || arg.starts_with(&format!("{flag}=")))
    })
}
