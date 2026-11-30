//! The status line toly gives Claude Code, when asked to: it records the quota Claude Code
//! reports and shows the user's own status line as if toly were not there.

use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use toly_core::{AccountConfig, AccountId, ProviderKind, QuotaWindow};
use toly_providers::{AdapterRegistry, parse_claude_statusline};
use toly_store::{AppConfig, RuntimeState, XdgPaths};

/// Hidden command Claude Code runs as its status line.
pub(crate) const COMMAND_NAME: &str = "__statusline";
/// Claude Code option that adds settings to one session.
const SETTINGS_OPTION: &str = "--settings";
/// Settings key of the status line.
const STATUS_LINE_KEY: &str = "statusLine";
/// Largest input read; Claude Code sends a few kilobytes.
const MAX_INPUT: u64 = 1024 * 1024;
/// The directory of Claude Code settings in a project and in the home directory.
const SETTINGS_DIR: &str = ".claude";
const SETTINGS_FILE: &str = "settings.json";
const LOCAL_SETTINGS_FILE: &str = "settings.local.json";

/// Where the user may have configured a status line, the one Claude Code would use first.
fn settings_files(paths: &XdgPaths, account: &AccountConfig, project: &Path) -> Vec<PathBuf> {
    let profile = AdapterRegistry
        .adapter_for(account.provider)
        .build_environment(account, &paths.profiles_dir)
        .profile_dir;
    let mut files = vec![
        project.join(SETTINGS_DIR).join(LOCAL_SETTINGS_FILE),
        project.join(SETTINGS_DIR).join(SETTINGS_FILE),
        profile.join(SETTINGS_FILE),
    ];
    // Everything but the login is shared unless the account asks for isolation.
    if !account.isolate_tools {
        files.push(paths.home_dir.join(SETTINGS_DIR).join(SETTINGS_FILE));
    }
    files
}

/// The status line settings the user chose. A file that cannot be read is passed over,
/// as is a status line that is toly's own.
fn users_status_line(files: &[PathBuf]) -> Option<Map<String, Value>> {
    files.iter().find_map(|file| {
        let text = fs::read_to_string(file).ok()?;
        let settings: Value = serde_json::from_str(&text).ok()?;
        let line = settings[STATUS_LINE_KEY].as_object()?;
        let command = line.get("command")?.as_str()?;
        (!command.contains(COMMAND_NAME)).then(|| line.clone())
    })
}

/// `arguments` with toly's status line added for this session, keeping the user's other
/// status line options; `None` when the user passes settings of their own.
pub(crate) fn add_bridge(
    toly: &Path,
    paths: &XdgPaths,
    account: &AccountConfig,
    project: &Path,
    arguments: &[String],
) -> Result<Option<Vec<String>>> {
    let own_settings = arguments.iter().any(|argument| {
        argument
            .strip_prefix(SETTINGS_OPTION)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('='))
    });
    if own_settings {
        return Ok(None);
    }
    let toly = toly.to_str().context("the toly path is not valid UTF-8")?;
    let command = shlex::try_join([toly, COMMAND_NAME, account.id.as_str()])
        .context("cannot quote the status line command")?;
    let mut line = users_status_line(&settings_files(paths, account, project)).unwrap_or_default();
    line.insert("type".to_owned(), json!("command"));
    line.insert("command".to_owned(), json!(command));
    let settings = json!({ STATUS_LINE_KEY: line }).to_string();
    let mut added = vec![SETTINGS_OPTION.to_owned(), settings];
    added.extend_from_slice(arguments);
    Ok(Some(added))
}

/// Shows the status line of one session of an account and records what it reports.
#[derive(Debug, clap::Args)]
pub struct Statusline {
    account: AccountId,
}

impl Statusline {
    /// Runs as Claude Code's status line. It loads only what it needs and writes nothing
    /// else, because it runs after every response.
    ///
    /// Returns the exit code of the user's status line.
    ///
    /// # Errors
    ///
    /// Returns an error if the input, the configuration or the user's command fails.
    pub(crate) fn run(&self, out: &mut dyn Write) -> Result<i32> {
        let mut input = Vec::new();
        std::io::stdin()
            .take(MAX_INPUT)
            .read_to_end(&mut input)
            .context("failed to read the status line input")?;
        let paths = XdgPaths::from_env().context("failed to resolve XDG directories")?;
        let config = AppConfig::load(&paths.config_file)
            .with_context(|| format!("failed to load {}", paths.config_file.display()))?;
        let account = config
            .accounts
            .iter()
            .find(|account| account.id == self.account && account.provider == ProviderKind::Claude)
            .with_context(|| format!("no claude account '{}'", self.account))?;
        let reported: Value = serde_json::from_slice(&input).unwrap_or_default();
        let windows = parse_claude_statusline(&reported);

        let project = reported["workspace"]["project_dir"]
            .as_str()
            .or_else(|| reported["cwd"].as_str())
            .unwrap_or(".");
        let files = settings_files(&paths, account, Path::new(project));
        let code = if let Some(line) = users_status_line(&files) {
            show(line.get("command").and_then(Value::as_str), &input)?
        } else {
            writeln!(out, "{}", own_line(&account.id, &windows))?;
            0
        };
        if config.statusline_bridge
            && let Err(error) = record(&paths.state_file, &account.id, windows)
        {
            tracing::debug!(account = %account.id, %error, "status line quota not saved");
        }
        Ok(code)
    }
}

/// Runs the user's status line with the same input, its output going where ours would.
fn show(command: Option<&str>, input: &[u8]) -> Result<i32> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command.unwrap_or_default())
        .stdin(Stdio::piped())
        .spawn()
        .context("failed to run your status line")?;
    if let Some(mut stdin) = child.stdin.take() {
        // A command that does not read its input may close the pipe first.
        let _ = stdin.write_all(input);
    }
    let status = child
        .wait()
        .context("failed to wait for your status line")?;
    Ok(status.code().unwrap_or(1))
}

/// What is shown when the user has no status line of their own.
fn own_line(account: &AccountId, windows: &[QuotaWindow]) -> String {
    let mut parts = vec![account.to_string()];
    for window in windows {
        let Some(left) = window.remaining else {
            continue;
        };
        let name = window.period().map_or("quota", |period| period.label());
        parts.push(format!("{name} {}% left", left.value()));
    }
    parts.join(" | ")
}

/// Saves what moved forward, without writing when nothing did.
fn record(state_file: &Path, account: &AccountId, windows: Vec<QuotaWindow>) -> Result<()> {
    if windows.is_empty() {
        return Ok(());
    }
    let now = Utc::now();
    let mut preview = RuntimeState::load(state_file)?;
    if !preview
        .status_for_mut(account)
        .advance_windows(windows.clone(), now)
    {
        return Ok(());
    }
    RuntimeState::update_locked(state_file, |state| {
        state.status_for_mut(account).advance_windows(windows, now)
    })?;
    Ok(())
}
