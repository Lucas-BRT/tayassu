use crate::app::{App, Execute};
use crate::integrations::shell::{
    chain_candidates, model_candidates, run_account_candidates, run_target_candidates,
};
use crate::ops::sessions::{DEFAULT_SESSION_LIMIT, SessionFilter};
use crate::run::observer::Unattended;
use crate::run::routing::RunRequest;
use anyhow::{Context, Result, bail};
use clap::Args;
use clap_complete::ArgValueCandidates;
use std::io::{IsTerminal, Write};
use toly_core::{
    AccountId, AutocompactMode, ChainName, ModelBucket, ProviderKind, ResumeMode, SelectionPolicy,
    SessionId,
};

/// How to pick the account: explicit id, fallback chain, or provider routing.
#[derive(Debug, Args)]
pub struct Target {
    /// Provider (`agy`, `claude`, `codex`, `copilot`, `opencode`) or account id.
    /// Optional when `--account` or `--chain` (or `.toly.toml` `fallback_chain`) is used.
    #[arg(
        value_name = "PROVIDER|ACCOUNT",
        add = ArgValueCandidates::new(run_target_candidates)
    )]
    provider_or_account: Option<String>,
    /// Account id for the selected provider (shorthand for `--account <id>`).
    #[arg(
        value_name = "ACCOUNT",
        conflicts_with = "account",
        add = ArgValueCandidates::new(run_account_candidates)
    )]
    account_arg: Option<AccountId>,
    /// Force a specific account id instead of routing automatically.
    #[arg(long, add = ArgValueCandidates::new(run_account_candidates))]
    account: Option<AccountId>,
    /// Use a named cross-provider fallback chain from `config.toml`.
    #[arg(long, add = ArgValueCandidates::new(chain_candidates))]
    chain: Option<ChainName>,
    /// Model bucket to check cooldowns against (defaults to `default`).
    #[arg(long, add = ArgValueCandidates::new(model_candidates))]
    model: Option<ModelBucket>,
    /// Override the configured account selection policy.
    #[arg(long)]
    policy: Option<SelectionPolicy>,
}

impl Target {
    fn resolve(self, app: &App) -> Result<(Option<ProviderKind>, Option<AccountId>)> {
        let Some(raw) = self.provider_or_account else {
            return Ok((None, self.account.or(self.account_arg)));
        };
        if let Ok(provider) = raw.parse::<ProviderKind>() {
            return Ok((Some(provider), self.account.or(self.account_arg)));
        }
        if let Some(extra) = self.account_arg {
            bail!(
                "'{raw}' is not a provider; unexpected extra argument '{extra}' (pass CLI arguments after `--`)"
            );
        }
        if self.account.is_some() {
            bail!("'{raw}' is not a provider; pass a provider name or omit it with `--account`");
        }
        let account_id: AccountId = raw
            .parse()
            .map_err(|_| anyhow::anyhow!("unknown provider or account '{raw}'"))?;
        if app.config.find_account(&account_id).is_none() {
            bail!("unknown provider or account '{raw}'");
        }
        Ok((None, Some(account_id)))
    }
}

/// Select the best account for a provider (or chain) and invoke its CLI, failing over on rate limits.
#[derive(Debug, Args)]
#[allow(clippy::struct_excessive_bools, clippy::option_option)]
pub struct Run {
    #[command(flatten)]
    target: Target,
    /// Print the chosen account and isolated environment without spawning the CLI.
    #[arg(long = "dry-run")]
    dry: bool,
    /// Refresh usage before launch and select only an account with measured quota remaining.
    #[arg(long, conflicts_with_all = ["account", "account_arg"])]
    require_quota: bool,
    /// Do not retry on the next available account when the first hits a rate limit.
    #[arg(long, conflicts_with_all = ["account", "account_arg"])]
    no_failover: bool,
    /// Continue the most recent conversation in this folder.
    #[arg(short = 'c', long = "continue", conflicts_with = "resume")]
    continue_last: bool,
    /// Resume a specific session id, or open the interactive session picker when omitted.
    #[arg(short = 'r', long = "resume", num_args = 0..=1, value_name = "SESSION_ID")]
    resume: Option<Option<SessionId>>,
    /// Override autocompact mode for this run (`native`, `observe`, `adaptive`).
    #[arg(long)]
    autocompact: Option<AutocompactMode>,
    /// Extra arguments passed verbatim to the underlying agent CLI (after `--`).
    #[arg(last = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

impl Run {
    /// What the command line asks for.
    ///
    /// # Errors
    ///
    /// Returns an error if the target is unknown or the options do not go together.
    pub(crate) fn request(self, app: &App) -> Result<RunRequest> {
        let chain = self.target.chain.clone();
        let model = self.target.model.clone();
        let policy = self.target.policy;
        let (provider, account) = self.target.resolve(app)?;
        if account.is_some() && (self.require_quota || self.no_failover) {
            bail!("`--require-quota` and `--no-failover` cannot be used with an explicit account");
        }
        let resume = if self.continue_last {
            Some(ResumeMode::Last)
        } else {
            match self.resume {
                Some(Some(id)) => Some(ResumeMode::Id(id)),
                Some(None) => Some(ResumeMode::Picker),
                None => None,
            }
        };
        if resume.is_some() && chain.is_some() {
            bail!("`--continue` and `--resume` cannot be used with `--chain`");
        }
        Ok(RunRequest {
            // A named account or resumed session never fails over.
            failover: account.is_none() && !self.no_failover && resume.is_none(),
            account,
            provider,
            chain,
            model,
            policy,
            autocompact: self.autocompact,
            dry_run: self.dry,
            require_quota: self.require_quota,
            resume,
            args: self.args,
        })
    }
}

impl Execute for Run {
    fn execute(self, app: &mut App, mut out: &mut dyn Write) -> Result<()> {
        let request = self.request(app)?;
        if !request.dry_run {
            crate::ops::autocompact::maybe_run_scheduled_calibration(app);
        }
        if request.resume == Some(ResumeMode::Picker) {
            if request.dry_run || !std::io::stdout().is_terminal() {
                bail!("`--resume` without a session id requires an interactive terminal");
            }
            let cwd = std::env::current_dir().context("failed to resolve current directory")?;
            return super::dash::open_sessions(
                app,
                SessionFilter {
                    provider: request.provider,
                    account: request.account,
                    directory: Some(cwd),
                    limit_per_account: DEFAULT_SESSION_LIMIT,
                },
                request.args,
            );
        }
        app.run_agent(&request, &mut Unattended, &mut out)?
            .exit_process_if_failed();
        Ok(())
    }
}

/// Show which account would be used right now, with its executable and isolated environment.
#[derive(Debug, Args)]
pub struct Where {
    #[command(flatten)]
    target: Target,
}

impl Execute for Where {
    fn execute(self, app: &mut App, mut out: &mut dyn Write) -> Result<()> {
        let chain = self.target.chain.clone();
        let model = self.target.model.clone();
        let policy = self.target.policy;
        let (provider, account) = self.target.resolve(app)?;
        app.run_agent(
            &RunRequest {
                account,
                provider,
                chain,
                model,
                policy,
                autocompact: None,
                dry_run: true,
                require_quota: false,
                failover: false,
                resume: None,
                args: Vec::new(),
            },
            &mut Unattended,
            &mut out,
        )?
        .exit_process_if_failed();
        Ok(())
    }
}
