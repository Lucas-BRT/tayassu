//! Launching the agent, and going on to another account after a rate limit.

use crate::app::App;
use crate::integrations::statusline;
use crate::ops::login::sign_in;
use crate::run::decision::{Selection, SelectionReason};
use crate::run::handover::Carried;
use crate::run::observer::{NoFailover, RunObserver};
use crate::run::routing::handover::confirm_move;
use crate::run::routing::request::RunRequest;
use crate::run::session::{
    Console, INTERRUPTS, SessionGuard, any_sessions_stale, prune_all_sessions,
};
use crate::run::spawn::{AgentExit, RunOutcome, spawn_capturing_output, spawn_capturing_stderr};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::{env, process};
use toly_core::{
    AccountConfig, AccountId, AccountRouter, AccountStatus, CooldownEntry, ModelBucket,
    ProviderKind,
};
use toly_providers::process::{account_executable, prepare_profile};
use toly_providers::{AdapterRegistry, FailedRun, LaunchRules, model_asked_for};
use toly_store::ProjectConfig;
use tracing::{debug, info, warn};

/// Maximum attempts allowed when `--failover` is enabled (primary + 1 fallback account).
const MAX_FAILOVER_ATTEMPTS: usize = 2;

/// What stays the same through the attempts of one run.
struct Run<'a> {
    request: &'a RunRequest,
    project: Option<&'a ProjectConfig>,
    cwd: PathBuf,
    router: AccountRouter,
}

/// Which attempt of a run an account gets, counting from one.
#[derive(Debug, Clone, Copy)]
struct Attempt {
    number: usize,
    of: usize,
}

impl Attempt {
    /// Whether an earlier account stopped at a rate limit.
    const fn is_failover(self) -> bool {
        self.number > 1
    }

    const fn is_last(self) -> bool {
        self.number >= self.of
    }
}

/// Full result of one single-account launch attempt, for callers such as `toly task` that
/// decide retries, handoffs or stage failure without exiting the process.
#[allow(dead_code)] // Consumed by upcoming `toly task` stage runner (#55).
pub(crate) struct AttemptOutcome {
    pub(crate) account: AccountId,
    pub(crate) exit: AgentExit,
    pub(crate) run: RunOutcome,
    pub(crate) cooldown: Option<CooldownEntry>,
}

/// An agent that stopped at a rate limit and left the run to another account.
struct Limited {
    account: AccountId,
    exit: AgentExit,
}

/// What an attempt did with the run.
enum Outcome {
    Ended(AgentExit),
    MovesOn(Limited),
}

/// The account of the next attempt, if there is one.
enum Next {
    Account(Selection),
    /// No other account can take over; the run ends as the last agent did.
    NoOne(AgentExit),
}

/// Why a run stopped by a rate limit stays on its account, if it does.
fn failover_obstacle(
    reason: SelectionReason,
    request: &RunRequest,
    attempt: Attempt,
) -> Option<NoFailover> {
    match reason {
        SelectionReason::Forced => Some(NoFailover::ForcedAccount),
        SelectionReason::Resume => Some(NoFailover::ResumedConversation),
        _ if !request.failover => Some(NoFailover::TurnedOff),
        _ if attempt.is_last() => Some(NoFailover::NoAttemptLeft),
        _ => None,
    }
}

/// The running toly binary, which status lines call back.
fn toly_executable() -> Result<PathBuf> {
    let path = env::current_exe().context("cannot find the toly executable")?;
    statusline_executable(path)
}

fn statusline_executable(path: PathBuf) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path);
    }
    #[cfg(target_os = "linux")]
    {
        /// Suffix reported by procfs after the running executable is replaced.
        const DELETED_SUFFIX: &str = " (deleted)";
        if let Some(name) = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .and_then(|name| name.strip_suffix(DELETED_SUFFIX))
            && !name.is_empty()
        {
            let replacement = path.with_file_name(name);
            if replacement.is_file() {
                return Ok(replacement);
            }
        }
    }
    bail!("status line executable is unavailable: {}", path.display())
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn statusline_resolves_a_replaced_executable() {
    let dir = tempfile::tempdir().expect("tempdir");
    let reported = dir.path().join("toly (deleted)");
    let replacement = dir.path().join("toly");
    assert!(statusline_executable(reported.clone()).is_err());
    std::fs::write(&replacement, []).expect("replacement");
    assert_eq!(
        statusline_executable(reported.clone()).unwrap(),
        replacement
    );
    std::fs::write(&reported, []).expect("literal filename");
    assert_eq!(statusline_executable(reported.clone()).unwrap(), reported);
}

impl App {
    /// Routes `req` and runs the agent, failing over on a rate limit when allowed.
    ///
    /// Returns the status of the last agent that ran without ending this process, so that
    /// a host that outlives the agent can report it.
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

        if let Some(exit) = self.run_with_host_configuration(req, &mut *out)? {
            return Ok(exit);
        }
        if req.dry_run {
            self.plan_run(req, project_cfg.as_ref(), &cwd, &self.state)?
                .write_to(&mut out, req)?;
            return Ok(AgentExit::SUCCESS);
        }
        self.prune_stale_sessions()?;

        let run = Run {
            request: req,
            project: project_cfg.as_ref(),
            router: AccountRouter::new(self.effective_policy(req, project_cfg.as_ref()))
                .require_quota(req.require_quota),
            cwd,
        };
        let attempts = if req.failover {
            MAX_FAILOVER_ATTEMPTS
        } else {
            1
        };
        let mut limited = Vec::new();
        for number in 1..=attempts {
            let selection = match self.next_account(&run, &limited, observer)? {
                Next::Account(selection) => selection,
                Next::NoOne(exit) => return Ok(exit),
            };
            let handover = self.handover(req, run.project, &selection)?;
            let last = limited.last().map(|(_, exit)| *exit);
            if let Some(exit) =
                self.ask_before_launch(observer, &selection, handover.as_ref(), last)?
            {
                return Ok(exit);
            }
            let attempt = Attempt {
                number,
                of: attempts,
            };
            match self.try_account(&run, attempt, selection, handover, observer)? {
                Outcome::Ended(exit) => return Ok(exit),
                Outcome::MovesOn(stopped) => limited.push((stopped.account, stopped.exit)),
            }
        }
        // The last attempt never moves on, so the run has ended above.
        Ok(AgentExit::SUCCESS)
    }

    /// Runs the CLI on the configuration the user already has, outside any profile,
    /// for a provider that allows it while toly has no account of it and the run asks
    /// for nothing that needs one. Returns `None` if the run has to be routed.
    fn run_with_host_configuration(
        &self,
        req: &RunRequest,
        out: &mut dyn Write,
    ) -> Result<Option<AgentExit>> {
        let Some(provider) = req.provider else {
            return Ok(None);
        };
        let Some(name) = AdapterRegistry
            .adapter_for(provider)
            .launch_rules()
            .and_then(LaunchRules::host_configuration_name)
        else {
            return Ok(None);
        };
        let needs_routing = req.account.is_some()
            || req.chain.is_some()
            || req.require_quota
            || self
                .config
                .accounts
                .iter()
                .any(|account| account.provider == provider);
        if needs_routing {
            return Ok(None);
        }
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
            return Ok(Some(AgentExit::SUCCESS));
        }
        let status = process::Command::new(executable)
            .args(&req.args)
            .status()
            .with_context(|| format!("failed to launch {name}"))?;
        Ok(Some(status.into()))
    }

    /// Chooses the account of the next attempt, after those in `limited`. When quota
    /// runs out everywhere, an account that goes on at a cost is still a choice.
    fn next_account(
        &mut self,
        run: &Run<'_>,
        limited: &[(AccountId, AgentExit)],
        observer: &mut dyn RunObserver,
    ) -> Result<Next> {
        let selected =
            self.select_for_attempt(run.request, run.project, &run.cwd, run.router, limited);
        // `Ctrl-C` can arrive while every probe still succeeds: never launch after it.
        if run.request.require_quota && INTERRUPTS.pending() {
            let _ = writeln!(io::stderr(), "toly: interrupted; no agent was launched");
            bail!("interrupted before launch");
        }
        let error = match selected {
            Ok(selection) => return Ok(Next::Account(selection)),
            Err(error) => error,
        };
        if let Some(paid) = self.paid_selection(run.request, run.project, limited, &self.state)? {
            return Ok(Next::Account(paid));
        }
        let Some((_, exit)) = limited.last() else {
            return Err(error);
        };
        let _ = writeln!(io::stderr(), "toly: no fallback account: {error:#}");
        observer.no_failover(NoFailover::NoAccount(format!("{error:#}")));
        Ok(Next::NoOne(*exit))
    }

    /// Asks what has to be accepted before `selection` is launched: moving to it, the
    /// arguments it would not get and paid usage. Nothing of the account is touched yet.
    ///
    /// Returns `None` to go on. A no ends the run with `last`, the status of the agent
    /// that ran before, and is an error if none did.
    fn ask_before_launch(
        &self,
        observer: &mut dyn RunObserver,
        selection: &Selection,
        handover: Option<&Carried>,
        last: Option<AgentExit>,
    ) -> Result<Option<AgentExit>> {
        if !confirm_move(observer, handover, selection, last.is_some())? {
            if last.is_some() {
                return Ok(last);
            }
            bail!(
                "'{}' was not launched: not every argument can be carried over to {}, and \
                 that was not accepted (toly asks only in a terminal)",
                selection.account.id,
                selection.account.provider
            );
        }
        if let Some(question) = self.paid_question(selection)
            && !observer.confirm_paid_usage(&question)?
        {
            if last.is_some() {
                return Ok(last);
            }
            bail!(
                "'{}' was not launched: its plan limit is used up and paid usage was not \
                 accepted (toly asks only in a terminal)",
                question.account
            );
        }
        Ok(None)
    }

    /// Launches the agent of `selection`, records a rate limit it stopped at and says
    /// whether the run goes on. The session is held until this returns.
    fn try_account(
        &mut self,
        run: &Run<'_>,
        attempt: Attempt,
        selection: Selection,
        handover: Option<Carried>,
        observer: &mut dyn RunObserver,
    ) -> Result<Outcome> {
        observer.launching(&selection);
        let reason = selection.reason;
        if attempt.is_failover() {
            let _ = writeln!(
                io::stderr(),
                "toly: failing over to '{}'",
                selection.account.id
            );
        }
        let result = self.launch_attempt(
            &run.cwd,
            run.request,
            run.project,
            selection,
            handover,
            false,
        )?;
        let Some(cooldown) = result.cooldown else {
            return Ok(Outcome::Ended(result.exit));
        };
        observer.rate_limited(&result.account, &cooldown);

        Ok(match failover_obstacle(reason, run.request, attempt) {
            Some(obstacle) => {
                observer.no_failover(obstacle);
                Outcome::Ended(result.exit)
            }
            None => Outcome::MovesOn(Limited {
                account: result.account,
                exit: result.exit,
            }),
        })
    }

    /// Executes a single account launch, recording any detected rate limit without deciding
    /// failover or ending the process.
    #[allow(dead_code)] // Consumed by upcoming `toly task` stage runner (#55).
    pub(crate) fn launch_attempt(
        &mut self,
        cwd: &Path,
        request: &RunRequest,
        project: Option<&ProjectConfig>,
        selection: Selection,
        handover: Option<Carried>,
        capture_stdout: bool,
    ) -> Result<AttemptOutcome> {
        let Selection {
            account,
            bucket,
            reason: _,
        } = selection;

        // Recorded before the profile is touched, so `rm` cannot delete it from under us.
        let _session = SessionGuard::acquire(&self.paths, &account)?;

        let adapter = AdapterRegistry.adapter_for(account.provider);
        let env_profile = self.prepare_profile_for_run(&account)?;

        let provider = account.provider;
        let id_for_cwd = account.id.clone();
        self.update_state(|state| {
            state.record_cwd_account(cwd, provider, id_for_cwd);
        })?;

        let executable = account_executable(&account, &self.paths.home_dir);
        info!(account = %account.id, executable = %executable.display(), "launching agent CLI");
        let arguments = Self::launch_arguments(request, handover, provider, &bucket)?;
        if let Some(rules) = adapter.launch_rules() {
            rules.before_launch(&env_profile, &arguments);
        }
        let resumed_session = crate::run::autocompact::evaluate_before_resume(
            &self.config,
            project,
            &account,
            request.autocompact,
            &env_profile,
            request.resume.as_ref(),
            Some(&self.paths.telemetry_file),
        );
        let ran_model = model_asked_for(provider, &arguments);
        let mut extra_compact = crate::run::autocompact::adaptive_autocompact_args(
            &self.config,
            project,
            &account,
            request.autocompact,
            ran_model.as_ref().map(ModelBucket::as_str),
            adapter.as_ref(),
            &arguments,
            Some(&self.paths.telemetry_file),
            &crate::run::autocompact::NativeCompactionLaunch {
                profile: &env_profile,
                cwd,
                executable: &executable,
                resume: request.resume.as_ref(),
                resumed_session: resumed_session.as_ref(),
            },
        );
        let arguments = if extra_compact.is_empty() {
            arguments
        } else {
            extra_compact.extend(arguments);
            extra_compact
        };
        let arguments = self.with_status_line(&account, cwd, arguments);
        let started_at = Utc::now();
        let run = if capture_stdout {
            spawn_capturing_output(&account, &executable, &env_profile, &self.paths, &arguments)?
        } else {
            spawn_capturing_stderr(&account, &executable, &env_profile, &self.paths, &arguments)?
        };

        crate::run::autocompact::record_native_compactions_after_exit(
            &self.config,
            project,
            &account,
            request.autocompact,
            &env_profile,
            started_at,
            &self.paths.telemetry_file,
        );
        let exit = AgentExit::from(run.status);
        // A clean exit never signals a limit; stderr noise must not cool the account down.
        let cooldown = if run.status.success() {
            None
        } else {
            adapter
                .detect_rate_limit(&account, &bucket, &run.captured_stderr, Utc::now())
                .map(|detected| {
                    // Arguments that name no model leave the choice to the CLI, which may record it.
                    let ran_model = ran_model.or_else(|| {
                        adapter.launch_rules()?.failed_model(&FailedRun {
                            executable: &executable,
                            profile: &env_profile,
                            directory: cwd,
                            started_at,
                            caller: &Console,
                        })
                    });
                    CooldownEntry {
                        ran_model,
                        ..detected
                    }
                })
        };
        if let Some(entry) = cooldown.as_ref() {
            self.record_rate_limit(&account.id, entry.clone())?;
        }

        Ok(AttemptOutcome {
            account: account.id,
            exit,
            run,
            cooldown,
        })
    }

    /// The arguments of one launch. Those carried over from another provider are
    /// announced and take the place of the ones given.
    fn launch_arguments(
        request: &RunRequest,
        handover: Option<Carried>,
        provider: ProviderKind,
        bucket: &ModelBucket,
    ) -> Result<Vec<String>> {
        let Some(carried) = handover else {
            return request.arguments_for(provider, bucket);
        };
        let _ = writeln!(
            io::stderr(),
            "toly: arguments rewritten for {provider}: {}",
            carried.command()
        );
        RunRequest {
            args: carried.translation.args,
            ..request.clone()
        }
        .arguments_for(provider, bucket)
    }

    /// Sets up the status line bridge for one launch, returning the arguments to use.
    /// A launch never fails for it.
    fn with_status_line(
        &self,
        account: &AccountConfig,
        cwd: &Path,
        arguments: Vec<String>,
    ) -> Vec<String> {
        let enabled = self
            .config
            .effective_statusline()
            .enabled_for(account.provider);
        let added = match account.provider {
            ProviderKind::Claude if enabled => toly_executable().and_then(|toly| {
                let added = statusline::add_bridge(&toly, &self.paths, account, cwd, &arguments)?;
                if added.is_none() {
                    debug!(account = %account.id, "own --settings given; status line left alone");
                }
                Ok(added)
            }),
            ProviderKind::Agy => self.set_agy_status_line(account, enabled).map(|()| None),
            ProviderKind::Codex => self.set_codex_status_line(account, enabled).map(|()| None),
            ProviderKind::Opencode => self
                .set_opencode_status_line(account, enabled)
                .map(|()| None),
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
    fn set_agy_status_line(&self, account: &AccountConfig, enabled: bool) -> Result<()> {
        let line = statusline::agy_profile_line(&self.paths, account);
        if !enabled {
            line.restore()?;
        } else if !line.install(&statusline::bridge_command(
            &toly_executable()?,
            &account.id,
        )?)? {
            debug!(account = %account.id, "agy settings left alone");
        }
        Ok(())
    }

    /// Codex reads its status line MCP provider from `config.toml`, so the profile gets
    /// `toly_statusline` while the bridge is enabled and its previous choice back afterwards.
    fn set_codex_status_line(&self, account: &AccountConfig, enabled: bool) -> Result<()> {
        let line = statusline::codex_profile_line(&self.paths, account);
        if enabled {
            let toly = toly_executable()?;
            let toly = toly.to_str().context("the toly path is not valid UTF-8")?;
            if !line.install(toly, &[statusline::CODEX_COMMAND_NAME, account.id.as_str()])? {
                debug!(account = %account.id, "codex settings left alone");
            }
        } else {
            line.restore()?;
        }
        Ok(())
    }

    /// `OpenCode` loads TUI plugins from `.config/opencode/cli.json`, so the profile gets
    /// `toly`'s hybrid plugin while enabled and restores `cli.json` when disabled.
    fn set_opencode_status_line(&self, account: &AccountConfig, enabled: bool) -> Result<()> {
        let line = statusline::opencode_profile_line(&self.paths, account);
        if enabled {
            let toly = toly_executable()?;
            if !line.install(
                &toly,
                &account.id,
                &self.paths.config_file,
                &self.paths.state_file,
            )? {
                debug!(account = %account.id, "opencode cli.json left alone");
            }
        } else {
            line.restore()?;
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
