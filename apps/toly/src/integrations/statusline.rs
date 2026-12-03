//! The status line toly gives Claude Code, `agy` and Codex, when asked to: it records the
//! quota they report and shows the user's own status line as if toly were not there.

mod codex;
pub(crate) mod format;

pub(crate) use codex::{CODEX_COMMAND_NAME, CodexStatusline, codex_profile_line};
use format::{StatusLineModel, account_coat_rgb};
use toly_mascot::ColorMode;

use anyhow::{Context, Result};
use chrono::Utc;
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use toly_core::{AccountConfig, AccountId, ProviderKind, QuotaWindow};
use toly_providers::AdapterRegistry;
use toly_store::{AppConfig, RuntimeState, XdgPaths};
use toly_usage::{AgyStatusLine, parse_agy_statusline, parse_claude_statusline};

/// Hidden command Claude Code and `agy` run as their status line.
pub(crate) const COMMAND_NAME: &str = "__statusline";
/// Hidden command `OpenCode`'s TUI plugin runs to read the formatted status line JSON.
pub(crate) const JSON_COMMAND_NAME: &str = "__statusline-json";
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
    let command = bridge_command(toly, &account.id)?;
    let mut line = users_status_line(&settings_files(paths, account, project)).unwrap_or_default();
    line.insert("type".to_owned(), json!("command"));
    line.insert("command".to_owned(), json!(command));
    let settings = json!({ STATUS_LINE_KEY: line }).to_string();
    let mut added = vec![SETTINGS_OPTION.to_owned(), settings];
    added.extend_from_slice(arguments);
    Ok(Some(added))
}

/// The shell command that runs the bridge for `account`.
pub(crate) fn bridge_command(toly: &Path, account: &AccountId) -> Result<String> {
    let toly = toly.to_str().context("the toly path is not valid UTF-8")?;
    shlex::try_join([toly, COMMAND_NAME, account.as_str()])
        .context("cannot quote the status line command")
}

/// The status line entry of an `agy` account's profile.
pub(crate) fn agy_profile_line(paths: &XdgPaths, account: &AccountConfig) -> AgyStatusLine {
    let profile = AdapterRegistry
        .adapter_for(account.provider)
        .build_environment(account, &paths.profiles_dir);
    AgyStatusLine::new(&profile.profile_dir, &profile.state_root(), COMMAND_NAME)
}

/// The TUI status line plugin manager of an `OpenCode` account's profile.
pub(crate) fn opencode_profile_line(
    paths: &XdgPaths,
    account: &AccountConfig,
) -> toly_usage::OpencodeStatusLine {
    let profile = AdapterRegistry
        .adapter_for(account.provider)
        .build_environment(account, &paths.profiles_dir);
    toly_usage::OpencodeStatusLine::new(&profile.profile_dir, &profile.state_root())
}

/// What one status line call reported, and the command the user wants shown.
struct Report {
    windows: Vec<QuotaWindow>,
    users_command: Option<String>,
}

impl Report {
    /// `None` for a provider without a status line bridge.
    fn read(paths: &XdgPaths, account: &AccountConfig, input: &[u8]) -> Option<Self> {
        let reported: Value = serde_json::from_slice(input).unwrap_or_default();
        match account.provider {
            ProviderKind::Claude => {
                let project = reported["workspace"]["project_dir"]
                    .as_str()
                    .or_else(|| reported["cwd"].as_str())
                    .unwrap_or(".");
                let files = settings_files(paths, account, Path::new(project));
                let users_command = users_status_line(&files)
                    .and_then(|line| Some(line.get("command")?.as_str()?.to_owned()));
                Some(Self {
                    windows: parse_claude_statusline(&reported),
                    users_command,
                })
            }
            ProviderKind::Agy => Some(Self {
                windows: parse_agy_statusline(&reported),
                users_command: agy_profile_line(paths, account).users_command(),
            }),
            _ => None,
        }
    }
}

/// Shows the status line of one session of an account and records what it reports.
#[derive(Debug, clap::Args)]
pub struct Statusline {
    account: AccountId,
}

impl Statusline {
    /// Runs as a status line. It loads only what it needs and writes nothing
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
        let (account, report) = config
            .accounts
            .iter()
            .find(|account| account.id == self.account)
            .and_then(|account| Some((account, Report::read(&paths, account, &input)?)))
            .with_context(|| format!("no status line for account '{}'", self.account))?;
        let code = if let Some(command) = &report.users_command {
            show(command, &input)?
        } else {
            writeln!(
                out,
                "{}",
                own_line(&paths, &config, account, &report.windows)
            )?;
            0
        };
        if config.effective_statusline().enabled_for(account.provider)
            && let Err(error) = record(&paths.state_file, &account.id, report.windows)
        {
            tracing::debug!(account = %account.id, %error, "status line quota not saved");
        }
        Ok(code)
    }
}

/// Prints the formatted status line JSON payload for `account` (used by the `OpenCode` plugin).
#[derive(Debug, clap::Args)]
pub struct StatuslineJson {
    account: AccountId,
    /// Optional explicit `config.toml` path (used when `OpenCode` runs under a fake `HOME`).
    #[arg(long)]
    config: Option<PathBuf>,
    /// Optional explicit `state.json` path (used when `OpenCode` runs under a fake `HOME`).
    #[arg(long)]
    state: Option<PathBuf>,
}

impl StatuslineJson {
    /// Reads `config.toml` and `state.json` and writes one JSON object to `out`.
    ///
    /// # Errors
    ///
    /// Returns an error if XDG paths, configuration, or writing fails.
    pub(crate) fn run(&self, out: &mut dyn Write) -> Result<()> {
        let (config_file, state_file) =
            if let (Some(config), Some(state)) = (&self.config, &self.state) {
                (config.clone(), state.clone())
            } else {
                let paths = XdgPaths::from_env().context("failed to resolve XDG directories")?;
                (
                    self.config.clone().unwrap_or(paths.config_file),
                    self.state.clone().unwrap_or(paths.state_file),
                )
            };
        let config = AppConfig::load(&config_file)
            .with_context(|| format!("failed to load {}", config_file.display()))?;
        let account = config
            .accounts
            .iter()
            .find(|account| account.id == self.account)
            .with_context(|| format!("unknown account '{}'", self.account))?;
        let settings = effective_statusline_for(&config, account.provider);
        if !settings.enabled_for(account.provider) {
            writeln!(
                out,
                "{{\"segments\":[],\"compact_segments\":[],\"sidebar_lines\":[]}}"
            )?;
            return Ok(());
        }
        let windows = RuntimeState::load(&state_file)
            .ok()
            .and_then(|state| state.status_for(&account.id).map(|s| s.windows.clone()))
            .unwrap_or_default();
        let coat = account_coat_rgb(&config, &account.id, account.provider);
        let paths = XdgPaths::from_env().ok();
        let telemetry = paths
            .as_ref()
            .and_then(|p| latest_session_telemetry(p, account, settings));
        let model_profile = config.autocompact.resolve_model_profile(
            account.provider,
            telemetry.as_ref().and_then(|s| s.model.as_deref()),
        );
        let model = StatusLineModel::build_with_profile(
            &account.id,
            coat,
            &windows,
            telemetry.as_ref(),
            &model_profile,
            settings,
            Utc::now(),
        );
        serde_json::to_writer(&mut *out, &model.render_json_payload())?;
        writeln!(out)?;
        Ok(())
    }
}

/// Runs the user's status line with the same input, its output going where ours would.
fn show(command: &str, input: &[u8]) -> Result<i32> {
    let mut child = Command::new("sh")
        .arg("-c")
        .arg(command)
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

/// Reads the newest session's telemetry when `show_telemetry` or `show_compact_warning` is enabled.
pub(super) fn latest_session_telemetry(
    paths: &XdgPaths,
    account: &AccountConfig,
    settings: toly_store::StatuslineSettings,
) -> Option<toly_core::SessionTelemetrySummary> {
    if !settings.collects_session_telemetry() {
        return None;
    }
    let profile = AdapterRegistry
        .adapter_for(account.provider)
        .build_environment(account, &paths.profiles_dir);
    toly_usage::collect_account_telemetry(account, &profile, 1)
        .recent_sessions
        .into_iter()
        .next()
}

/// Enables the BRT manual-compaction warning chip automatically for `agy` (which cannot
/// auto-compact mid-session) unless the user explicitly configured `compact_warning.enabled`.
fn effective_statusline_for(
    config: &AppConfig,
    provider: ProviderKind,
) -> toly_store::StatuslineSettings {
    let mut settings = config.effective_statusline();
    if provider == ProviderKind::Agy
        && config.autocompact.mode != toly_core::AutocompactMode::Native
        && settings.telemetry_metrics.compact_warning.enabled.is_none()
    {
        settings.show_compact_warning = true;
    }
    settings
}

/// What is shown when the user has no status line of their own.
fn own_line(
    paths: &XdgPaths,
    config: &AppConfig,
    account: &AccountConfig,
    windows: &[QuotaWindow],
) -> String {
    let settings = effective_statusline_for(config, account.provider);
    let coat = account_coat_rgb(config, &account.id, account.provider);
    let telemetry = latest_session_telemetry(paths, account, settings);
    let model_profile = config.autocompact.resolve_model_profile(
        account.provider,
        telemetry.as_ref().and_then(|s| s.model.as_deref()),
    );
    let model = StatusLineModel::build_with_profile(
        &account.id,
        coat,
        windows,
        telemetry.as_ref(),
        &model_profile,
        settings,
        Utc::now(),
    );
    let mode = ColorMode::detect(|name| std::env::var_os(name));
    model.render_ansi(mode)
}

/// Saves what moved forward, without writing when nothing did.
pub(super) fn record(
    state_file: &Path,
    account: &AccountId,
    windows: Vec<QuotaWindow>,
) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::effective_statusline_for;
    use toly_core::{AutocompactMode, ProviderKind};
    use toly_store::AppConfig;

    #[test]
    fn agy_enables_compact_warning_when_autocompact_is_not_off() {
        let mut config = AppConfig::default();
        config.autocompact.mode = AutocompactMode::Adaptive;
        assert!(effective_statusline_for(&config, ProviderKind::Agy).show_compact_warning);
        assert!(!effective_statusline_for(&config, ProviderKind::Codex).show_compact_warning);

        config.statusline.telemetry_metrics.compact_warning.enabled = Some(false);
        assert!(!effective_statusline_for(&config, ProviderKind::Agy).show_compact_warning);

        config.statusline.telemetry_metrics.compact_warning.enabled = None;
        config.autocompact.mode = AutocompactMode::Native;
        assert!(!effective_statusline_for(&config, ProviderKind::Agy).show_compact_warning);
    }
}
