//! Plan usage of Claude Code: asked for as data, or else read from its usage screen.

mod control;
pub(crate) mod status;
pub(crate) mod statusline;

use crate::{ProbeOutput, UsageError, wait};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};
use toly_core::{MAX_REMAINING_PERCENT, ModelBucket, QuotaWindow, RemainingPercent};
use toly_providers::process::Caller;

/// Terminal dimensions that keep labels and reset times on a single rendered line.
const ROWS: u16 = 60;
const COLS: u16 = 120;
/// Budget for startup and the Claude Code usage request.
const DEADLINE: Duration = Duration::from_secs(12);

/// Options that keep the user's settings, hooks, tools and MCP servers out of a probe.
const ISOLATION_ARGS: [&str; 9] = [
    "--setting-sources",
    "",
    "--strict-mcp-config",
    "--mcp-config",
    r#"{"mcpServers":{}}"#,
    "--settings",
    r#"{"disableAllHooks":true}"#,
    "--tools",
    "",
];

/// The plan windows and paid usage of the account of `profile`. The usage screen, which
/// only gives windows, is read when the request fails or its answer cannot be trusted.
///
/// # Errors
///
/// Fails if neither way gives a reading.
pub(crate) fn read(
    executable: &Path,
    profile: &toly_providers::ProfileEnvironment,
    now: DateTime<Utc>,
    caller: &dyn Caller,
) -> Result<ProbeOutput, UsageError> {
    match requested(executable, profile, now, caller) {
        Ok(output) => Ok(output),
        Err(error) if error.is_interrupted() => Err(error),
        Err(error) => {
            tracing::debug!(%error, "Claude usage request unavailable; reading the usage screen");
            Ok(ProbeOutput {
                windows: read_screen(executable, profile, now, caller)?,
                ..ProbeOutput::default()
            })
        }
    }
}

fn requested(
    executable: &Path,
    profile: &toly_providers::ProfileEnvironment,
    now: DateTime<Utc>,
    caller: &dyn Caller,
) -> Result<ProbeOutput, UsageError> {
    let answer = control::request_usage(executable, profile, caller)?;
    let output = crate::parse_quota_snapshot(toly_core::ProviderKind::Claude, &answer)?;
    // The CLI can hand out an old reading without saying so; a window that should
    // already have reset gives it away.
    if output.windows.iter().any(|window| window.has_reset_at(now)) {
        return Err(UsageError::unusable(
            "Claude usage answer is older than one of its resets",
        ));
    }
    Ok(output)
}

/// Let the async usage panel settle before reading all visible windows.
const SCREEN_SETTLE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy)]
enum Phase {
    Prompt,
    ProbeTrust,
    Menu,
    Panel,
}

impl Phase {
    /// What to type on `screen` in this phase, and the phase that follows. `None` while
    /// the screen asks for nothing.
    fn answer(self, screen: &str) -> Option<(&'static [u8], Self)> {
        let has_line = |wanted: &str| screen.lines().any(|line| line.trim() == wanted);
        match self {
            // Only accept trust for the empty, private directory the probe runs in.
            Self::Prompt
                if screen.contains("Accessing workspace:")
                    && has_line("❯ No, exit")
                    && has_line("Yes, I trust this folder") =>
            {
                Some((b"\x1b[B", Self::ProbeTrust))
            }
            Self::ProbeTrust if has_line("❯ Yes, I trust this folder") => {
                Some((b"\r", Self::Prompt))
            }
            Self::Prompt if has_line("❯") && !screen.contains("Do you trust") => {
                Some((b"/usage", Self::Menu))
            }
            Self::Menu if confirms_usage_command(screen) => Some((b"\r", Self::Panel)),
            _ => None,
        }
    }
}

fn read_screen(
    executable: &Path,
    profile: &toly_providers::ProfileEnvironment,
    now: DateTime<Utc>,
    caller: &dyn Caller,
) -> Result<Vec<QuotaWindow>, UsageError> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: ROWS,
            cols: COLS,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(UsageError::terminal)?;
    let cwd = tempfile::tempdir().map_err(UsageError::step(
        "failed to create isolated Claude probe directory",
    ))?;
    let mut command = CommandBuilder::new(executable);
    command.cwd(cwd.path());
    command.args(ISOLATION_ARGS);
    for key in &profile.env_remove {
        command.env_remove(key);
    }
    for (key, value) in &profile.env_vars {
        command.env(key, value);
    }
    command.env("TERM", "xterm-256color");
    command.env("LANG", "C.UTF-8");
    command.env("TZ", "UTC");
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(UsageError::terminal)?;
    let mut writer = pair.master.take_writer().map_err(UsageError::terminal)?;
    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(UsageError::terminal)?;
    drop(pair.slave);

    let (sender, receiver) = sync_channel(16);
    let reader_handle = std::thread::spawn(move || {
        let mut buffer = [0; 8192];
        while let Ok(count) = reader.read(&mut buffer) {
            if count == 0 || sender.send(buffer[..count].to_vec()).is_err() {
                break;
            }
        }
    });
    let result = (|| {
        let start = Instant::now();
        let mut terminal = vt100::Parser::new(ROWS, COLS, 0);
        let mut phase = Phase::Prompt;
        while let Some(time_left) = DEADLINE.checked_sub(start.elapsed()) {
            let wait_for = if matches!(phase, Phase::Panel) {
                time_left.min(SCREEN_SETTLE)
            } else {
                time_left
            };
            match wait::receive(&receiver, wait_for, "Claude usage screen", caller)? {
                Ok(bytes) => terminal.process(&bytes),
                Err(RecvTimeoutError::Timeout) if matches!(phase, Phase::Panel) => {
                    if let Some(windows) = parse_screen(&terminal.screen().contents(), now)? {
                        return Ok(windows);
                    }
                    continue;
                }
                Err(_) => break,
            }
            if let Some((keys, next)) = phase.answer(&terminal.screen().contents()) {
                writer.write_all(keys)?;
                writer.flush()?;
                phase = next;
            }
        }
        Err(UsageError::unusable(
            "Claude Code did not return an identifiable plan-usage screen",
        ))
    })();

    drop(writer);
    drop(pair.master);
    let _ = child.kill();
    child
        .wait()
        .map_err(UsageError::step("failed to reap Claude Code usage probe"))?;
    let _ = reader_handle.join();
    result
}

fn confirms_usage_command(screen: &str) -> bool {
    screen.lines().map(str::trim_start).any(|line| {
        line.strip_prefix("❯ /usage").is_some_and(|description| {
            description.starts_with(char::is_whitespace)
                && description
                    .split_whitespace()
                    .take(3)
                    .eq(["Show", "session", "cost,"])
        })
    })
}

fn resolve_claude_bucket(label: &str) -> Option<ModelBucket> {
    if label.contains("opus") {
        "opus".parse().ok()
    } else if label.contains("sonnet") {
        "sonnet".parse().ok()
    } else if label.contains("haiku") {
        "haiku".parse().ok()
    } else if !label.contains('(') || label.contains("all models") {
        Some(ModelBucket::default_bucket())
    } else {
        let (_, after_open) = label.split_once('(')?;
        let (inside, _) = after_open.split_once(')')?;
        let slug: String = inside
            .trim()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        slug.trim_matches('-').parse().ok()
    }
}

fn parse_screen(screen: &str, now: DateTime<Utc>) -> Result<Option<Vec<QuotaWindow>>, UsageError> {
    if screen.contains("Showing last-known usage") {
        return Err(UsageError::unusable(
            "Claude Code reported a cached usage snapshot",
        ));
    }

    let mut windows = Vec::new();
    let mut current = None;
    for line in screen.lines().map(str::trim) {
        let label = line.to_ascii_lowercase();
        if label.starts_with("current session") || label.starts_with("current week") {
            let Some(bucket) = resolve_claude_bucket(&label) else {
                continue;
            };
            current = Some((label, bucket, None));
        }
        let Some((name, bucket, reading)) = current.as_mut() else {
            continue;
        };
        if let Some((remaining, unit)) = parse_percentage(line) {
            *reading = Some(if unit == "used" {
                MAX_REMAINING_PERCENT - remaining
            } else {
                remaining
            });
        }
        if let (Some(remaining), Some(reset)) = (*reading, line.strip_prefix("Resets ")) {
            let resets_at = parse_reset(reset, now).ok_or_else(|| {
                UsageError::unusable(format!("unknown Claude Code reset format: {reset}"))
            })?;
            windows.push(QuotaWindow {
                window_name: name.clone(),
                bucket: bucket.clone(),
                remaining: Some(RemainingPercent::try_from(remaining)?),
                resets_at: Some(resets_at),
            });
            current = None;
        }
    }

    Ok((!windows.is_empty() && !screen.contains("Refreshing usage")).then_some(windows))
}

fn parse_percentage(line: &str) -> Option<(u8, &str)> {
    let (before, after) = line.split_once('%')?;
    let number = before.split_whitespace().next_back()?.parse::<u8>().ok()?;
    let unit = after.split_whitespace().next()?;
    (number <= MAX_REMAINING_PERCENT && matches!(unit, "used" | "left" | "remaining"))
        .then_some((number, unit))
}

fn parse_reset(raw: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let value = raw.strip_suffix("(UTC)")?.trim();
    let lower = value.to_ascii_lowercase();
    let (date, time) = lower
        .split_once(',')
        .map_or((None, lower.as_str()), |(date, time)| (Some(date), time));
    let time = time.trim();
    let time = if time.contains(':') {
        chrono::NaiveTime::parse_from_str(time, "%l:%M%P").ok()?
    } else {
        let (hour, period) = time.split_at_checked(time.len().checked_sub(2)?)?;
        chrono::NaiveTime::parse_from_str(&format!("{hour}:00{period}"), "%l:%M%P").ok()?
    };
    if let Some(date) = date {
        for year in [now.year(), now.year().checked_add(1)?] {
            let Ok(parsed_date) = NaiveDate::parse_from_str(&format!("{year} {date}"), "%Y %b %e")
            else {
                continue;
            };
            let reset = parsed_date.and_time(time).and_utc();
            if reset > now {
                return Some(reset);
            }
        }
        None
    } else {
        let same_day = now.date_naive().and_time(time).and_utc();
        Some(if same_day > now {
            same_day
        } else {
            same_day + chrono::TimeDelta::days(1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_shared_and_family_limits_with_both_percentage_directions() {
        let now = "2026-12-31T23:00:00Z".parse().expect("test time");
        let screen = "\
Current session
████                 20% used
Resets 1:30am (UTC)
Current week (all models)
████                 65% used
Resets Jan 2, 7:59am (UTC)
Current week (Opus)
███                  5% remaining
Resets Jan 2, 7:59am (UTC)";
        let windows = parse_screen(screen, now)
            .expect("parse usage")
            .expect("windows");
        assert_eq!(windows.len(), 3);
        assert_eq!(windows[0].remaining.map(RemainingPercent::value), Some(80));
        assert_eq!(windows[1].remaining.map(RemainingPercent::value), Some(35));
        assert_eq!(windows[2].bucket.as_str(), "opus");
        assert_eq!(windows[2].remaining.map(RemainingPercent::value), Some(5));
        assert_eq!(
            windows[2].resets_at,
            Some("2027-01-02T07:59:00Z".parse().expect("reset"))
        );
    }

    #[test]
    fn each_screen_is_answered_only_in_its_own_phase() {
        let trust = "Accessing workspace:\n❯ No, exit\n  Yes, I trust this folder";
        let steps: [(Phase, &str, &[u8]); 4] = [
            (Phase::Prompt, trust, b"\x1b[B"),
            (Phase::ProbeTrust, "❯ Yes, I trust this folder", b"\r"),
            (Phase::Prompt, "❯", b"/usage"),
            (
                Phase::Menu,
                "❯ /usage    Show session cost, plan usage, and activity stats",
                b"\r",
            ),
        ];

        for (phase, screen, keys) in steps {
            let (typed, _) = phase.answer(screen).expect(screen);
            assert_eq!(typed, keys, "{screen}");
            assert!(Phase::Panel.answer(screen).is_none(), "{screen}");
        }
        assert!(Phase::Prompt.answer("Do you trust this?\n❯").is_none());
    }

    #[test]
    fn handles_feb_29_rollover_from_non_leap_year() {
        let now = "2027-12-31T23:00:00Z".parse().expect("test time");
        let reset = parse_reset("Feb 29, 8:00am (UTC)", now).expect("leap year rollover");
        assert_eq!(
            reset,
            "2028-02-29T08:00:00Z".parse::<DateTime<Utc>>().unwrap()
        );
    }

    #[test]
    fn rejects_stale_panel_and_confirms_only_builtin_slash_entry() {
        let now = Utc::now();
        assert!(parse_screen("Showing last-known usage from 5 minutes ago", now).is_err());
        assert!(!confirms_usage_command("❯ /usage"));
        assert!(confirms_usage_command(
            "  ❯ /usage    Show session cost, plan usage, and activity stats"
        ));
    }
}
