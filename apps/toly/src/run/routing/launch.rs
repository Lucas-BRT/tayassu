//! Launching the agent, and going on to another account after a rate limit.

use crate::app::App;
use crate::integrations::statusline;
use crate::ops::login::sign_in;
use crate::run::decision::{Selection, SelectionReason};
use crate::run::observer::{NoFailover, RunObserver};
use crate::run::routing::handover::confirm_move;
use crate::run::routing::request::RunRequest;
use crate::run::session::{
    Console, INTERRUPTS, SessionGuard, any_sessions_stale, prune_all_sessions,
};
use crate::run::spawn::{AgentExit, spawn_capturing_stderr};
use anyhow::Context;
use anyhow::{Result, bail};
use chrono::Utc;
use std::io::IsTerminal;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::{env, io, process};
use toly_core::{
    AccountConfig, AccountId, AccountRouter, AccountStatus, CooldownEntry, ProviderKind,
};
use toly_providers::process::{account_executable, prepare_profile};
use toly_providers::{AdapterRegistry, LaunchRules};
use toly_store::ProjectConfig;
use tracing::{debug, info, warn};

/// Maximum attempts allowed when `--failover` is enabled (primary + 1 fallback account).
const MAX_FAILOVER_ATTEMPTS: usize = 2;

/// The running toly binary, which status lines call back.
fn toly_executable() -> Result<PathBuf> {
    env::current_exe().context("cannot find the toly executable")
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
}
