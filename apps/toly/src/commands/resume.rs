//! List and resume saved or active sessions across all providers (`toly resume`).

use crate::app::{App, Execute};
use crate::integrations::shell::run_target_candidates;
use crate::ops::sessions::{
    DEFAULT_SESSION_LIMIT, ListedSession, SessionFilter, list_sessions, resolve_last_session,
    resume_request_for,
};
use crate::run::observer::Unattended;
use crate::run::routing::RunRequest;
use crate::run::session::Console;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use clap::Args;
use clap_complete::ArgValueCandidates;
use serde::Serialize;
use std::env;
use std::io::{self, IsTerminal, Write};
use toly_core::{AccountId, ProviderKind, ResumeMode, SessionId};

/// List or resume saved and active sessions across all configured accounts.
#[derive(Debug, Args)]
#[command(visible_alias = "sessions")]
#[allow(clippy::struct_excessive_bools)]
pub struct Resume {
    /// Optional provider (`agy`, `claude`, `codex`, `copilot`, `opencode`), account id, or session id.
    #[arg(
        value_name = "PROVIDER|ACCOUNT|SESSION_ID",
        add = ArgValueCandidates::new(run_target_candidates)
    )]
    target: Option<String>,
    /// Specific session id to resume when `target` names a provider or account.
    #[arg(value_name = "SESSION_ID")]
    session_id: Option<SessionId>,
    /// Resume the most recent session in this folder (across all providers if none named).
    #[arg(short = 'c', long)]
    last: bool,
    /// Print the session table without launching an agent.
    #[arg(short = 'l', long)]
    list: bool,
    /// Include sessions from all folders instead of filtering to the current directory.
    #[arg(short = 'a', long)]
    all: bool,
    /// Maximum sessions to inspect per account.
    #[arg(long, default_value_t = DEFAULT_SESSION_LIMIT)]
    limit: usize,
    /// Output the session list as JSON.
    #[arg(long)]
    json: bool,
    /// Extra arguments passed to the underlying agent CLI (after `--`).
    #[arg(last = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

#[derive(Serialize)]
struct JsonSession<'a> {
    provider: &'static str,
    account: &'a str,
    session_id: &'a str,
    status: &'static str,
    updated_at: String,
    title: Option<&'a str>,
    directory: Option<String>,
}

impl Execute for Resume {
    fn execute(self, app: &mut App, mut out: &mut dyn Write) -> Result<()> {
        let cwd = env::current_dir().context("failed to resolve current directory")?;
        let (provider, account, session_id) = resolve_target(app, self.target, self.session_id)?;
        let filter = SessionFilter {
            provider,
            account: account.clone(),
            directory: (!self.all).then(|| cwd.clone()),
            limit_per_account: self.limit,
        };

        if self.json
            || self.list
            || (!self.last && session_id.is_none() && !io::stdout().is_terminal())
        {
            let report = list_sessions(&app.config, &app.state, &app.paths, &filter, &Console);
            for (acc, msg) in &report.warnings {
                let _ = writeln!(io::stderr(), "toly: {acc}: {msg}");
            }
            if self.json {
                let items: Vec<JsonSession<'_>> = report
                    .sessions
                    .iter()
                    .map(|item| JsonSession {
                        provider: item.provider.as_str(),
                        account: item.account_id.as_str(),
                        session_id: item.session.id.as_str(),
                        status: if item.is_active() { "active" } else { "open" },
                        updated_at: item.session.updated_at.to_rfc3339(),
                        title: item.session.title.as_deref(),
                        directory: item
                            .session
                            .directory
                            .as_ref()
                            .map(|d| d.display().to_string()),
                    })
                    .collect();
                writeln!(out, "{}", serde_json::to_string_pretty(&items)?)?;
            } else {
                write_table(&report.sessions, self.all, out)?;
            }
            return Ok(());
        }

        if self.last {
            let request = resolve_last_session(
                &app.config,
                &app.state,
                &app.paths,
                &filter,
                self.args,
                &Console,
            )?;
            app.run_agent(&request, &mut Unattended, &mut out)?
                .exit_process_if_failed();
            return Ok(());
        }

        if let Some(id) = session_id {
            let request = if account.is_some() || provider.is_some() {
                RunRequest {
                    account,
                    provider,
                    chain: None,
                    model: None,
                    policy: None,
                    dry_run: false,
                    require_quota: false,
                    failover: false,
                    resume: Some(ResumeMode::Id(id)),
                    args: self.args,
                }
            } else {
                let scan_filter = SessionFilter {
                    provider: None,
                    account: None,
                    directory: None,
                    limit_per_account: self.limit.max(50),
                };
                let report =
                    list_sessions(&app.config, &app.state, &app.paths, &scan_filter, &Console);
                let found = report
                    .sessions
                    .iter()
                    .find(|item| item.session.id == id)
                    .with_context(|| {
                        format!("session '{id}' was not found in any configured account")
                    })?;
                resume_request_for(found, self.args)
            };
            app.run_agent(&request, &mut Unattended, &mut out)?
                .exit_process_if_failed();
            return Ok(());
        }

        super::dash::open_sessions(app, filter, self.args)
    }
}

fn resolve_target(
    app: &App,
    target: Option<String>,
    session_id: Option<SessionId>,
) -> Result<(Option<ProviderKind>, Option<AccountId>, Option<SessionId>)> {
    let Some(raw) = target else {
        return Ok((None, None, session_id));
    };
    if let Ok(provider) = raw.parse::<ProviderKind>() {
        return Ok((Some(provider), None, session_id));
    }
    if let Ok(account_id) = raw.parse::<AccountId>()
        && app.config.find_account(&account_id).is_some()
    {
        return Ok((None, Some(account_id), session_id));
    }
    if session_id.is_none()
        && let Ok(parsed_id) = raw.parse::<SessionId>()
    {
        return Ok((None, None, Some(parsed_id)));
    }
    bail!("unknown provider, account, or session id '{raw}'");
}

fn write_table(sessions: &[ListedSession], show_dir: bool, out: &mut dyn Write) -> Result<()> {
    if sessions.is_empty() {
        writeln!(out, "No resumable sessions found.")?;
        return Ok(());
    }
    let now = Utc::now();
    if show_dir {
        writeln!(
            out,
            "{:<9} {:<18} {:<8} {:<8} {:<38} TITLE / DIR",
            "PROVIDER", "ACCOUNT", "STATUS", "UPDATED", "SESSION"
        )?;
    } else {
        writeln!(
            out,
            "{:<9} {:<18} {:<8} {:<8} {:<38} TITLE",
            "PROVIDER", "ACCOUNT", "STATUS", "UPDATED", "SESSION"
        )?;
    }
    for item in sessions {
        let status = if item.is_active() { "active" } else { "open" };
        let secs = (now - item.session.updated_at).num_seconds().max(0);
        let age = if secs < 60 {
            format!("{secs}s")
        } else if secs < 3600 {
            format!("{}m", secs / 60)
        } else if secs < 86_400 {
            format!("{}h", secs / 3600)
        } else {
            format!("{}d", secs / 86_400)
        };
        let mut label = item.session.title.clone().unwrap_or_else(|| "-".to_owned());
        if show_dir && let Some(dir) = &item.session.directory {
            label = format!("{label} ({})", dir.display());
        }
        writeln!(
            out,
            "{:<9} {:<18} {:<8} {:<8} {:<38} {}",
            item.provider.as_str(),
            item.account_id.as_str(),
            status,
            age,
            item.session.id.as_str(),
            label
        )?;
    }
    Ok(())
}
