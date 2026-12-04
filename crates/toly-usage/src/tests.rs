use super::*;
use crate::agy::AgyUsage;
use crate::claude::status::ClaudeUsage;
use crate::codex::CodexUsage;
use crate::copilot::CopilotUsage;
use crate::opencode::OpencodeUsage;
use chrono::{TimeZone, Utc};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use toly_core::{AccountConfig, ProviderKind, RemainingPercent};
use toly_providers::process::Caller;
use toly_providers::{CopilotAdapter, ProviderAdapter};
use toly_store::XdgPaths;

/// Real `agy --print=/usage` output captured on 2026-11-26.
const AGY_USAGE_FIXTURE: &str = "\
Quota:
Gemini Models          Weekly Limit Remaining     43%  2026-12-03 06:02 -03
Gemini Models          Five Hour Limit Remaining  47%  2026-11-26 23:00 -03
Claude and GPT models  Weekly Limit Remaining     50%  2026-12-03 16:38 -03
Claude and GPT models  Five Hour Limit Remaining  0%   2026-11-26 21:38 -03
";

/// Tab-separated `agy --print=/usage` output captured on 2026-11-27 (agy 1.5.18).
const AGY_TAB_USAGE_FIXTURE: &str = "\
Gemini Models\tWeekly Limit Remaining\t31%\t2026-12-03T09:02:27Z
Gemini Models\tFive Hour Limit Remaining\t0%\t2026-11-27T02:00:14Z
Claude and GPT models\tWeekly Limit Remaining\t50%\t2026-12-03T19:38:57Z
Claude and GPT models\tFive Hour Limit Remaining\t0%\t2026-11-27T00:38:57Z
";

/// Expected number of quota rows parsed from [`AGY_USAGE_FIXTURE`].
const EXPECTED_AGY_WINDOWS: usize = 4;

/// Expected Gemini weekly remaining percentage in [`AGY_USAGE_FIXTURE`].
const EXPECTED_GEMINI_WEEKLY_PCT: u8 = 43;

/// Expected Gemini weekly remaining percentage in [`AGY_TAB_USAGE_FIXTURE`].
const EXPECTED_AGY_TAB_GEMINI_PCT: u8 = 31;

/// The shape of `agy --print=/usage --output-format json` (agy 1.5.20), with
/// invented values.
const AGY_JSON_FIXTURE: &str = r#"{"status":"SUCCESS",
        "response":"Gemini Models\tWeekly Limit Remaining\t77%\t2026-12-03T09:00:00Z\n",
        "command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[
            {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly",
             "remaining_fraction":0.004,"reset_time":"2026-12-03T09:00:00Z"},
            {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h",
             "remaining_fraction":0,"reset_time":"2026-12-03T09:00:00Z"}]},
        {"name":"Claude and GPT models","buckets":[
            {"id":"3p-5h","name":"Five Hour Limit Remaining","window":"5h",
             "remaining_fraction":1,"disabled":true}]}]}}}"#;

fn parse_agy(output: &str) -> Result<ProbeOutput, UsageError> {
    let account = AccountConfig::new(
        "g".parse().expect("id"),
        ProviderKind::Agy,
        "g".parse().expect("label"),
    );
    let now = Utc
        .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
        .single()
        .expect("time");
    quota_source(ProviderKind::Agy).parse_usage_output(&account, output, now)
}

fn agy_readings(output: &ProbeOutput) -> Vec<(&str, &str, u8)> {
    output
        .windows
        .iter()
        .map(|window| {
            (
                window.bucket.as_str(),
                window.window_name.as_str(),
                window.remaining.expect("remaining").value(),
            )
        })
        .collect()
}

#[test]
fn agy_json_is_read_from_its_typed_limits() {
    let output =
        parse_agy(&format!("{AGY_JSON_FIXTURE}\nsome error stream text")).expect("typed limits");

    // The small remainder is not exhausted and the disabled limit is not full.
    assert_eq!(
        agy_readings(&output),
        [("gemini", "weekly", 1), ("gemini", "5h", 0)]
    );
    assert_eq!(output.cooldowns.len(), 1);
}

#[test]
fn agy_json_of_another_shape_falls_back_to_its_text() {
    let answer =
        r#"{"response":"Gemini Models\tWeekly Limit Remaining\t77%\t2026-12-03T09:00:00Z\n"}"#;

    let output = parse_agy(answer).expect("response text");

    assert_eq!(agy_readings(&output), [("gemini", "weekly", 77)]);
}

#[test]
fn agy_json_with_an_unreadable_limit_fails_instead_of_dropping_it() {
    let answer = AGY_JSON_FIXTURE.replace("\"remaining_fraction\":0,", "");

    assert!(matches!(
        parse_agy(&answer),
        Err(UsageError::ParseUsage { .. })
    ));
}

#[test]
fn agy_parses_real_usage_output_and_extracts_claude_cooldown() {
    let account = AccountConfig::new(
        "agy-student".parse().expect("id"),
        ProviderKind::Agy,
        "Student".parse().expect("label"),
    );
    let now = Utc
        .with_ymd_and_hms(2026, 11, 26, 22, 30, 0)
        .single()
        .expect("valid utc instant");

    let parsed = AgyUsage
        .parse_usage_output(&account, AGY_USAGE_FIXTURE, now)
        .expect("fixture should parse");

    assert_eq!(parsed.windows.len(), EXPECTED_AGY_WINDOWS);
    assert_eq!(parsed.windows[0].bucket.as_str(), "gemini");
    assert_eq!(parsed.windows[0].window_name, "weekly");
    assert_eq!(
        parsed.windows[0].remaining.map(RemainingPercent::value),
        Some(EXPECTED_GEMINI_WEEKLY_PCT)
    );

    assert_eq!(parsed.cooldowns.len(), 1);
    assert_eq!(parsed.cooldowns[0].bucket.as_str(), "claude");
    assert_eq!(parsed.cooldowns[0].reason, "agy-probe:5h");
    assert!(parsed.cooldowns[0].is_active(now));
}

#[test]
fn agy_parses_tab_separated_usage_output() {
    let account = AccountConfig::new(
        "agy-host".parse().expect("id"),
        ProviderKind::Agy,
        "Host".parse().expect("label"),
    );
    let now = Utc
        .with_ymd_and_hms(2026, 11, 27, 0, 10, 0)
        .single()
        .expect("valid utc instant");

    let parsed = AgyUsage
        .parse_usage_output(&account, AGY_TAB_USAGE_FIXTURE, now)
        .expect("tab fixture should parse");

    assert_eq!(parsed.windows.len(), EXPECTED_AGY_WINDOWS);
    assert_eq!(parsed.windows[0].bucket.as_str(), "gemini");
    assert_eq!(
        parsed.windows[0].remaining.map(RemainingPercent::value),
        Some(EXPECTED_AGY_TAB_GEMINI_PCT)
    );
    assert_eq!(parsed.windows[2].bucket.as_str(), "claude");
}

#[test]
fn agy_accepts_disabled_windows_without_hiding_malformed_percentages() {
    let account = AccountConfig::new(
        "agy-host".parse().expect("id"),
        ProviderKind::Agy,
        "Host".parse().expect("label"),
    );
    let now = Utc::now();
    let disabled = "Claude and GPT models\tFHour Limit Remaining\tdisabled";
    let measured = "Claude and GPT models\tWeekly Limit Remaining\t35%";
    let fixture = format!("{measured}\n{disabled}");
    let parsed = AgyUsage
        .parse_usage_output(&account, &fixture, now)
        .expect("mixed windows");
    assert_eq!(parsed.windows.len(), 1);
    assert_eq!(parsed.windows[0].window_name, "weekly");
    assert_eq!(parsed.cooldowns, []);

    let parsed = AgyUsage
        .parse_usage_output(&account, disabled, now)
        .expect("disabled only");
    assert_eq!(parsed.windows, []);

    let malformed = "Claude and GPT models\tFHour Limit Remaining\t35%%";
    assert!(
        AgyUsage
            .parse_usage_output(&account, malformed, now)
            .is_err()
    );
}

#[test]
fn agy_detects_unauthenticated_profile() {
    let account = AccountConfig::new(
        "agy-new".parse().expect("id"),
        ProviderKind::Agy,
        "New Account".parse().expect("label"),
    );
    for output in [
        "Authentication required. Please visit the URL to log in:",
        "Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.",
    ] {
        let err = AgyUsage
            .parse_usage_output(&account, output, Utc::now())
            .expect_err("unauthenticated output must error");

        assert!(matches!(
            err,
            UsageError::AuthenticationRequired {
                provider: ProviderKind::Agy,
                ..
            }
        ));
    }
    assert_eq!(
        AgyUsage.probe_command().expect("probe command").args,
        ["usage", "--json"]
    );
    assert!(AgyUsage.failed_status_may_ask_for_login());
}

#[test]
fn agy_parser_rejects_empty_or_malformed_usage_output() {
    let account = AccountConfig::new(
        "agy-bad".parse().expect("id"),
        ProviderKind::Agy,
        "Bad".parse().expect("label"),
    );
    let empty_err = AgyUsage
        .parse_usage_output(&account, "Quota:\n", Utc::now())
        .expect_err("empty table must fail");
    assert!(matches!(empty_err, UsageError::ParseUsage { .. }));

    let bad_pct = AgyUsage
        .parse_usage_output(
            &account,
            "Gemini Models  Weekly Limit Remaining  150%  2026-12-03 06:02 -03\n",
            Utc::now(),
        )
        .expect_err("percentage > 100 must fail");
    assert!(matches!(bad_pct, UsageError::ParseUsage { .. }));
}

#[test]
fn claude_parses_auth_status_json_and_detects_logged_out() {
    let account = AccountConfig::new(
        "claude-pro".parse().expect("id"),
        ProviderKind::Claude,
        "Claude Pro".parse().expect("label"),
    );
    let now = Utc
        .with_ymd_and_hms(2026, 11, 26, 22, 0, 0)
        .single()
        .expect("valid utc");

    let fixture = r#"
diagnostic: {"event":"status requested"}
{
  "loggedIn": true,
  "authMethod": "claude.ai",
  "loginExpiresAt": "2026-12-06T03:29:58.541Z",
  "planTier": "pro"
}
diagnostic: finished {status}
"#;
    let parsed = ClaudeUsage
        .parse_usage_output(&account, fixture, now)
        .expect("claude json should parse");
    assert_eq!(parsed.windows.len(), 1);
    assert_eq!(parsed.windows[0].window_name, "auth:pro");
    assert!(parsed.windows[0].resets_at.is_some());

    let logged_out = ClaudeUsage
        .parse_usage_output(&account, r#"{"loggedIn": false}"#, now)
        .expect_err("logged out must fail");
    assert!(matches!(
        logged_out,
        UsageError::AuthenticationRequired {
            provider: ProviderKind::Claude,
            ..
        }
    ));
}

#[test]
fn codex_parses_login_status_logged_in_and_out() {
    let account = AccountConfig::new(
        "codex-main".parse().expect("id"),
        ProviderKind::Codex,
        "Codex".parse().expect("label"),
    );
    let now = Utc::now();

    let parsed = CodexUsage
        .parse_usage_output(&account, "Logged in using ChatGPT\n", now)
        .expect("codex logged in should parse");
    assert_eq!(parsed.windows.len(), 1);
    assert_eq!(parsed.windows[0].window_name, "auth");

    let unrelated =
        CodexUsage.parse_usage_output(&account, "Checking whether you are logged in", now);
    assert!(matches!(unrelated, Err(UsageError::ParseUsage { .. })));

    let logged_out = CodexUsage
        .parse_usage_output(&account, "Not logged in\n", now)
        .expect_err("not logged in must fail");
    assert!(matches!(
        logged_out,
        UsageError::AuthenticationRequired {
            provider: ProviderKind::Codex,
            ..
        }
    ));
}

#[test]
fn opencode_parses_stored_providers_and_rejects_empty() {
    let account = AccountConfig::new(
        "opencode-main".parse().expect("id"),
        ProviderKind::Opencode,
        "OpenCode".parse().expect("label"),
    );
    let fixture = "\
GitHub Copilot  GitHub Copilot              stored
Google          Google                      stored
OpenRouter      OpenRouter 2                stored
OpenRouter      OpenRouter                  stored
";
    let parsed = OpencodeUsage
        .parse_usage_output(&account, fixture, Utc::now())
        .expect("opencode auth list should parse");
    let buckets: Vec<&str> = parsed
        .windows
        .iter()
        .map(|win| win.bucket.as_str())
        .collect();
    assert_eq!(buckets, vec!["github-copilot", "google", "openrouter"]);

    let empty_err = OpencodeUsage
        .parse_usage_output(&account, "", Utc::now())
        .expect_err("empty auth list must require auth");
    assert!(matches!(
        empty_err,
        UsageError::AuthenticationRequired {
            provider: ProviderKind::Opencode,
            ..
        }
    ));
}

#[test]
fn copilot_local_probe_checks_profile_credentials() {
    let profiles_root = TempDir::new().expect("temp dir");
    let real_home = TempDir::new().expect("real home");
    let account = AccountConfig::new(
        "copilot-work".parse().expect("id"),
        ProviderKind::Copilot,
        "Copilot".parse().expect("label"),
    );
    let env = CopilotAdapter.build_environment(&account, profiles_root.path());
    env.prepare(real_home.path()).expect("prepare");

    fs::write(env.profile_dir.join("config.json"), "{}").expect("write config");
    assert!(matches!(
        CopilotUsage.probe_local(&account, &env, Utc::now()),
        Some(Err(UsageError::AuthenticationUnverified { .. }))
    ));
}

/// Exit status of the CLI that fails.
const FAILED_EXIT: u8 = 3;

/// A caller that never cancels.
pub(crate) struct Silent;

impl Caller for Silent {
    fn cancelled(&self) -> bool {
        false
    }

    fn notice(&self, _: &str) {}
}

/// Why reading a Claude account whose CLI is `executable` fails, with every cause, as
/// the application records it.
fn failure_with_cli(dir: &TempDir, executable: &std::path::Path) -> String {
    let error = read_with(dir, ProviderKind::Claude, executable, &Silent).expect_err("no reading");
    format!("{:#}", anyhow::Error::from(error))
}

/// Reads an account of `provider` whose CLI is `executable`, in an empty setup.
fn read_with(
    dir: &TempDir,
    provider: ProviderKind,
    executable: &std::path::Path,
    caller: &dyn Caller,
) -> Result<ProbeOutput, UsageError> {
    let mut account = AccountConfig::new(
        "work".parse().expect("id"),
        provider,
        "Work".parse().expect("label"),
    );
    account.binary_override = Some(executable.display().to_string());
    let paths = XdgPaths {
        home_dir: dir.path().join("home"),
        config_file: dir.path().join("config.toml"),
        state_file: dir.path().join("state.json"),
        telemetry_file: dir.path().join("telemetry.json"),
        profiles_dir: dir.path().join("profiles"),
    };
    fs::create_dir_all(&paths.home_dir).expect("home");
    read_account(&account, &[], &paths, Utc::now(), caller)
}

/// Longest a reading may take to give up after the user asks to stop. Well under the
/// deadline of each reading, which is what it waited for when it did not look.
const GIVES_UP_WITHIN: Duration = Duration::from_secs(4);

/// A caller that cancels once `started` exists.
struct CancelsOnce {
    started: PathBuf,
}

impl Caller for CancelsOnce {
    fn cancelled(&self) -> bool {
        self.started.exists()
    }

    fn notice(&self, _: &str) {}
}

#[test]
fn a_reading_that_waits_for_the_cli_ends_when_the_user_asks_to_stop() {
    // The status command answers. What reads the quota says it started and hangs.
    for (provider, quick) in [
        (
            ProviderKind::Claude,
            "'auth status') echo '{\"loggedIn\": true}';;",
        ),
        (ProviderKind::Codex, "'login status') echo 'Logged in';;"),
    ] {
        let dir = TempDir::new().expect("temp dir");
        let started = dir.path().join("started");
        let fake = dir.path().join("cli");
        let script = format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n{quick}\n*) : > '{}'; exec sleep 60;;\nesac\n",
            started.display()
        );
        fs::write(&fake, script).expect("write fake");
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod");
        let before = Instant::now();

        let reading = read_with(&dir, provider, &fake, &CancelsOnce { started });

        let error = reading.expect_err("a stopped reading is no reading");
        assert!(
            format!("{:#}", anyhow::Error::from(error)).contains("interrupted"),
            "{provider}"
        );
        assert!(before.elapsed() < GIVES_UP_WITHIN, "{provider}");
    }
}

#[test]
fn a_status_command_that_cannot_start_names_every_cause() {
    let dir = TempDir::new().expect("temp dir");
    let missing = dir.path().join("missing");

    assert_eq!(
        failure_with_cli(&dir, &missing),
        format!(
            "failed to run probe '{}' for account 'work': failed to start claude probe: \
             No such file or directory (os error 2)",
            missing.display()
        )
    );
}

#[test]
fn a_status_command_that_fails_reports_how_it_ended() {
    let dir = TempDir::new().expect("temp dir");
    let fake = dir.path().join("claude");
    fs::write(&fake, format!("#!/bin/sh\nexit {FAILED_EXIT}\n")).expect("write fake");
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).expect("chmod");

    assert_eq!(
        failure_with_cli(&dir, &fake),
        format!(
            "probe '{}' exited with exit status: {FAILED_EXIT}",
            fake.display()
        )
    );
}
