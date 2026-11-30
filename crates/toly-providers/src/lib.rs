//! Provider adapters and Linux profile isolation for `toly`.

pub mod adapter;
mod agy_statusline;
#[cfg(target_os = "linux")]
mod codex_daemon;
pub mod error;
pub mod isolation;
pub mod migration;
pub mod mirror;
pub mod process;
pub mod provider;
mod quota_snapshot;
mod translation;

pub use adapter::{
    AGY_PROBE_TIMEOUT_SECS, AdapterRegistry, AgyAdapter, AllowlistSpec, CLAUDE_CONFIG_DIR_ENV,
    CODEX_HOME_ENV, COPILOT_HOME_ENV, ClaudeAdapter, CodexAdapter, CopilotAdapter, CustomAdapter,
    HostMigrationSpec, OpencodeAdapter, ProbeCommand, ProbeOutput, ProviderAdapter, ProviderSpec,
};
pub use agy_statusline::AgyStatusLine;
pub use error::ProviderError;
pub use isolation::{
    DEFAULT_SHARED_HOME_LINKS, ENV_HOME, ENV_XDG_CACHE_HOME, ENV_XDG_CONFIG_HOME,
    ENV_XDG_DATA_HOME, ENV_XDG_STATE_HOME, FAKE_HOME_SUBDIR, IsolationStrategy, JsonKeyMerge,
    ProfileEnvironment, SharedLink, validate_relative_link,
};
pub use migration::{
    DiscoveredAgent, HostDiscovery, MigrationFile, MigrationMode, MigrationSummary,
};
pub use provider::{
    AuthFlow, CredentialTransfer, HostToken, LaunchRules, Provider, QuotaServer, QuotaSource,
    StructuredReading,
};
pub use quota_snapshot::{parse_agy_statusline, parse_claude_statusline, parse_quota_snapshot};
pub use translation::{
    ArgDialect, LaunchIntent, Loss, LossKind, Translation, resumes_conversation, translate,
};

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};
    use std::fs;
    use tempfile::TempDir;
    use toly_core::{AccountConfig, ModelBucket, ProviderKind, RemainingPercent};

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

    fn parse_agy(output: &str) -> Result<ProbeOutput, ProviderError> {
        let account = AccountConfig::new("g".parse().expect("id"), ProviderKind::Agy, "g");
        let now = Utc
            .with_ymd_and_hms(2026, 12, 1, 0, 0, 0)
            .single()
            .expect("time");
        AdapterRegistry
            .adapter_for(ProviderKind::Agy)
            .quota_source()
            .expect("quota source")
            .parse_usage_output(&account, output, now)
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
        let output = parse_agy(&format!("{AGY_JSON_FIXTURE}\nsome error stream text"))
            .expect("typed limits");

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
            Err(ProviderError::ParseUsage { .. })
        ));
    }

    #[test]
    fn claude_and_codex_use_native_env_vars() {
        let profiles_root = TempDir::new().expect("temp dir");
        let registry = AdapterRegistry;

        let claude = AccountConfig::new(
            "claude-pro".parse().expect("id"),
            ProviderKind::Claude,
            "Claude Pro",
        );
        let claude_env = registry
            .adapter_for(ProviderKind::Claude)
            .build_environment(&claude, profiles_root.path());
        assert_eq!(claude_env.env_vars[0].0, CLAUDE_CONFIG_DIR_ENV);

        let codex = AccountConfig::new(
            "codex-work".parse().expect("id"),
            ProviderKind::Codex,
            "Codex Work",
        );
        let codex_env = registry
            .adapter_for(ProviderKind::Codex)
            .build_environment(&codex, profiles_root.path());
        assert_eq!(codex_env.env_vars[0].0, CODEX_HOME_ENV);
    }

    #[test]
    fn agy_prepares_fake_home_with_shared_symlinks() {
        let real_home = TempDir::new().expect("real home");
        let profiles_root = TempDir::new().expect("profiles root");
        fs::write(real_home.path().join(".gitconfig"), "[user]\nname = test\n")
            .expect("write gitconfig");
        fs::create_dir_all(real_home.path().join(".local/bin")).expect("mkdir .local/bin");
        fs::create_dir_all(real_home.path().join(".gemini/antigravity-cli/skills"))
            .expect("mkdir skills");

        let account = AccountConfig::new(
            "agy-student".parse().expect("id"),
            ProviderKind::Agy,
            "Student",
        );
        let env = AdapterRegistry
            .adapter_for(ProviderKind::Agy)
            .build_environment(&account, profiles_root.path());

        env.prepare(real_home.path()).expect("prepare profile");

        let fake_home = env.profile_dir.join(FAKE_HOME_SUBDIR);
        assert!(fake_home.join(".gitconfig").symlink_metadata().is_ok());
        assert!(fake_home.join(".local/bin").symlink_metadata().is_ok());
        assert!(
            fake_home
                .join(".gemini/antigravity-cli/skills")
                .symlink_metadata()
                .is_ok()
        );
        assert_eq!(env.env_vars[0].0, ENV_HOME);
    }

    #[test]
    fn agy_parses_real_usage_output_and_extracts_claude_cooldown() {
        let account = AccountConfig::new(
            "agy-student".parse().expect("id"),
            ProviderKind::Agy,
            "Student",
        );
        let now = Utc
            .with_ymd_and_hms(2026, 11, 26, 22, 30, 0)
            .single()
            .expect("valid utc instant");

        let parsed = AgyAdapter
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
        let account =
            AccountConfig::new("agy-host".parse().expect("id"), ProviderKind::Agy, "Host");
        let now = Utc
            .with_ymd_and_hms(2026, 11, 27, 0, 10, 0)
            .single()
            .expect("valid utc instant");

        let parsed = AgyAdapter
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
        let account =
            AccountConfig::new("agy-host".parse().expect("id"), ProviderKind::Agy, "Host");
        let now = Utc::now();
        let disabled = "Claude and GPT models\tFHour Limit Remaining\tdisabled";
        let measured = "Claude and GPT models\tWeekly Limit Remaining\t35%";
        let fixture = format!("{measured}\n{disabled}");
        let parsed = AgyAdapter
            .parse_usage_output(&account, &fixture, now)
            .expect("mixed windows");
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(parsed.windows[0].window_name, "weekly");
        assert_eq!(parsed.cooldowns, []);

        let parsed = AgyAdapter
            .parse_usage_output(&account, disabled, now)
            .expect("disabled only");
        assert_eq!(parsed.windows, []);

        let malformed = "Claude and GPT models\tFHour Limit Remaining\t35%%";
        assert!(
            AgyAdapter
                .parse_usage_output(&account, malformed, now)
                .is_err()
        );
    }

    #[test]
    fn agy_detects_unauthenticated_profile() {
        let account = AccountConfig::new(
            "agy-new".parse().expect("id"),
            ProviderKind::Agy,
            "New Account",
        );
        let err = AgyAdapter
            .parse_usage_output(
                &account,
                "Authentication required. Please visit the URL to log in:",
                Utc::now(),
            )
            .expect_err("unauthenticated output must error");

        assert!(matches!(
            err,
            ProviderError::AuthenticationRequired {
                provider: ProviderKind::Agy,
                ..
            }
        ));
    }

    #[test]
    fn passive_rate_limit_detection_records_cooldown() {
        let account = AccountConfig::new("agy-pro".parse().expect("id"), ProviderKind::Agy, "Pro");
        let now = Utc::now();
        let entry = AgyAdapter
            .detect_rate_limit(
                &account,
                &ModelBucket::default_bucket(),
                "Error: HTTP 429 rate limit exceeded",
                now,
            )
            .expect("rate limit should be detected");

        assert!(entry.is_active(now));
        assert_eq!(
            entry.resets_at.signed_duration_since(now).num_seconds(),
            toly_core::DEFAULT_FALLBACK_COOLDOWN_SECS
        );

        let parsed_duration = ClaudeAdapter
            .detect_rate_limit(
                &account,
                &ModelBucket::default_bucket(),
                "Usage limit reached. Please try again in 2h 30m.",
                now,
            )
            .expect("duration hint should be parsed");
        assert_eq!(
            parsed_duration
                .resets_at
                .signed_duration_since(now)
                .num_minutes(),
            150
        );
    }

    #[test]
    fn rate_limit_detection_ignores_embedded_429_and_prefers_retry_hint() {
        const FIVE_HOURS_PLUS_RETRY_MINUTES: i64 = 20;
        const RETRY_AFTER_SECS: i64 = 120;
        let account = AccountConfig::new("c".parse().expect("id"), ProviderKind::Claude, "C");
        let now = Utc::now();
        let bucket = ModelBucket::default_bucket();
        let detect = |text: &str| ClaudeAdapter.detect_rate_limit(&account, &bucket, text, now);

        assert!(detect("listening on port 4291 id=a429b").is_none());
        assert!(detect("status: 429").is_some());

        let hint = detect("5 hour limit reached. Try again in 20 minutes").expect("hint");
        assert_eq!(
            hint.resets_at.signed_duration_since(now).num_minutes(),
            FIVE_HOURS_PLUS_RETRY_MINUTES
        );
        let bare = detect("429 Too Many Requests, retry-after: 120").expect("bare");
        assert_eq!(
            bare.resets_at.signed_duration_since(now).num_seconds(),
            RETRY_AFTER_SECS
        );
        let unrelated = detect("operation took 1s\nHTTP status: 429").expect("status");
        assert_eq!(
            unrelated.resets_at.signed_duration_since(now).num_seconds(),
            toly_core::DEFAULT_FALLBACK_COOLDOWN_SECS,
        );
        for invalid in [
            "retry-after: -120",
            "retry-after: 1.5",
            "try again in 2 weeks",
        ] {
            let detected = detect(&format!("429 Too Many Requests, {invalid}")).expect("status");
            assert_eq!(
                detected.resets_at.signed_duration_since(now).num_seconds(),
                toly_core::DEFAULT_FALLBACK_COOLDOWN_SECS,
                "{invalid}",
            );
        }
        let days = detect("usage limit reached, resets in 2 days").expect("days");
        assert_eq!(days.resets_at.signed_duration_since(now).num_hours(), 48);
    }

    #[test]
    fn opencode_gets_stable_service_port_and_keeps_user_override() {
        const OVERRIDE_PORT: u64 = 51_234;
        let profiles_root = tempfile::tempdir().expect("profiles");
        let real_home = tempfile::tempdir().expect("home");
        let account = AccountConfig::new(
            "opencode-a".parse().expect("id"),
            ProviderKind::Opencode,
            "A",
        );
        let adapter = AdapterRegistry.adapter_for(ProviderKind::Opencode);
        let env = adapter.build_environment(&account, profiles_root.path());
        let port = env.service_port.expect("port");
        assert!((50_000..60_000).contains(&port));
        assert_eq!(
            Some(port),
            adapter
                .build_environment(&account, profiles_root.path())
                .service_port
        );

        env.prepare(real_home.path()).expect("prepare");
        let config = env
            .profile_dir
            .join(FAKE_HOME_SUBDIR)
            .join(".config/opencode/service.json");
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config).expect("read")).expect("json");
        assert_eq!(written["port"], u64::from(port));

        std::fs::write(&config, format!(r#"{{"port":{OVERRIDE_PORT}}}"#)).expect("override");
        env.prepare(real_home.path()).expect("prepare again");
        let kept: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config).expect("read")).expect("json");
        assert_eq!(kept["port"], OVERRIDE_PORT);
    }

    #[test]
    fn copilot_uses_native_env_and_opencode_isolates_home_and_xdg() {
        let profiles_root = TempDir::new().expect("temp dir");
        let registry = AdapterRegistry;

        let copilot = AccountConfig::new(
            "copilot-work".parse().expect("id"),
            ProviderKind::Copilot,
            "Copilot Work",
        );
        let copilot_adapter = registry.adapter_for(ProviderKind::Copilot);
        let copilot_env = copilot_adapter.build_environment(&copilot, profiles_root.path());
        let copilot_keys: Vec<&str> = copilot_env
            .env_vars
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(copilot_keys, vec![COPILOT_HOME_ENV]);
        assert_eq!(copilot_adapter.login_args(), vec!["login"]);

        let opencode = AccountConfig::new(
            "opencode-main".parse().expect("id"),
            ProviderKind::Opencode,
            "OpenCode",
        );
        let opencode_adapter = registry.adapter_for(ProviderKind::Opencode);
        let opencode_env = opencode_adapter.build_environment(&opencode, profiles_root.path());
        let env_keys: Vec<&str> = opencode_env
            .env_vars
            .iter()
            .map(|(key, _)| key.as_str())
            .collect();
        assert_eq!(
            env_keys,
            vec![
                ENV_HOME,
                ENV_XDG_CONFIG_HOME,
                ENV_XDG_DATA_HOME,
                ENV_XDG_STATE_HOME,
                ENV_XDG_CACHE_HOME
            ]
        );
        assert_eq!(opencode_adapter.login_args(), vec!["auth", "login"]);
    }

    #[test]
    fn agy_parser_rejects_empty_or_malformed_usage_output() {
        let account = AccountConfig::new("agy-bad".parse().expect("id"), ProviderKind::Agy, "Bad");
        let empty_err = AgyAdapter
            .parse_usage_output(&account, "Quota:\n", Utc::now())
            .expect_err("empty table must fail");
        assert!(matches!(empty_err, ProviderError::ParseUsage { .. }));

        let bad_pct = AgyAdapter
            .parse_usage_output(
                &account,
                "Gemini Models  Weekly Limit Remaining  150%  2026-12-03 06:02 -03\n",
                Utc::now(),
            )
            .expect_err("percentage > 100 must fail");
        assert!(matches!(bad_pct, ProviderError::ParseUsage { .. }));
    }

    #[test]
    fn claude_parses_auth_status_json_and_detects_logged_out() {
        let account = AccountConfig::new(
            "claude-pro".parse().expect("id"),
            ProviderKind::Claude,
            "Claude Pro",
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
        let parsed = ClaudeAdapter
            .parse_usage_output(&account, fixture, now)
            .expect("claude json should parse");
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(parsed.windows[0].window_name, "auth:pro");
        assert!(parsed.windows[0].resets_at.is_some());

        let logged_out = ClaudeAdapter
            .parse_usage_output(&account, r#"{"loggedIn": false}"#, now)
            .expect_err("logged out must fail");
        assert!(matches!(
            logged_out,
            ProviderError::AuthenticationRequired {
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
            "Codex",
        );
        let now = Utc::now();

        let parsed = CodexAdapter
            .parse_usage_output(&account, "Logged in using ChatGPT\n", now)
            .expect("codex logged in should parse");
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(parsed.windows[0].window_name, "auth");

        let unrelated =
            CodexAdapter.parse_usage_output(&account, "Checking whether you are logged in", now);
        assert!(matches!(unrelated, Err(ProviderError::ParseUsage { .. })));

        let logged_out = CodexAdapter
            .parse_usage_output(&account, "Not logged in\n", now)
            .expect_err("not logged in must fail");
        assert!(matches!(
            logged_out,
            ProviderError::AuthenticationRequired {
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
            "OpenCode",
        );
        let fixture = "\
GitHub Copilot  GitHub Copilot              stored
Google          Google                      stored
OpenRouter      OpenRouter 2                stored
OpenRouter      OpenRouter                  stored
";
        let parsed = OpencodeAdapter
            .parse_usage_output(&account, fixture, Utc::now())
            .expect("opencode auth list should parse");
        let buckets: Vec<&str> = parsed
            .windows
            .iter()
            .map(|win| win.bucket.as_str())
            .collect();
        assert_eq!(buckets, vec!["github-copilot", "google", "openrouter"]);

        let empty_err = OpencodeAdapter
            .parse_usage_output(&account, "", Utc::now())
            .expect_err("empty auth list must require auth");
        assert!(matches!(
            empty_err,
            ProviderError::AuthenticationRequired {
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
            "Copilot",
        );
        let env = CopilotAdapter.build_environment(&account, profiles_root.path());
        env.prepare(real_home.path()).expect("prepare");

        fs::write(env.profile_dir.join("config.json"), "{}").expect("write config");
        assert!(matches!(
            CopilotAdapter.probe_local(&account, &env, Utc::now()),
            Some(Err(ProviderError::AuthenticationUnverified { .. }))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn host_discovery_and_move_auth_preserves_binaries_and_settings() {
        use std::os::unix::fs::PermissionsExt;

        let real_home = TempDir::new().expect("real home");
        let profiles_root = TempDir::new().expect("profiles root");

        let bin_dir = real_home.path().join(".local/bin");
        fs::create_dir_all(&bin_dir).expect("mkdir bin");
        let codex_bin = bin_dir.join("codex");
        fs::write(&codex_bin, "#!/bin/sh\n").expect("write codex bin");
        fs::set_permissions(&codex_bin, fs::Permissions::from_mode(0o755)).expect("chmod");

        let codex_dir = real_home.path().join(".codex");
        let packages_dir = codex_dir.join("packages/standalone");
        fs::create_dir_all(&packages_dir).expect("mkdir packages");
        fs::write(codex_dir.join("auth.json"), "{\"token\":\"ok\"}").expect("write auth");
        fs::write(codex_dir.join("config.toml"), "model = \"o3\"\n").expect("write cfg");
        fs::write(packages_dir.join("marker"), "keep").expect("write marker");

        let discovered = HostDiscovery.discover_all(real_home.path(), None);
        assert_eq!(discovered.len(), 1);
        let agent = &discovered[0];
        assert_eq!(agent.provider, ProviderKind::Codex);
        assert!(!agent.requires_relogin);

        let account = AccountConfig::new(
            agent.default_account_id.clone(),
            agent.provider,
            "Codex Imported",
        );
        let env = CodexAdapter.build_environment(&account, profiles_root.path());
        let summary = agent
            .apply(&env, real_home.path(), MigrationMode::MoveAuth)
            .expect("apply migration");

        assert_eq!(summary.copied_files, 2);
        assert_eq!(summary.removed_source_files, 1);
        // Auth moved into profile, but config.toml and updater packages dir remain intact on host!
        assert!(env.profile_dir.join("auth.json").is_file());
        assert!(env.profile_dir.join("config.toml").is_file());
        assert!(!codex_dir.join("auth.json").exists());
        assert!(codex_dir.join("config.toml").is_file());
        assert!(packages_dir.join("marker").is_file());
    }

    #[test]
    fn clear_auth_removes_credentials_and_preserves_settings() {
        let profiles_root = TempDir::new().expect("profiles root");
        let registry = AdapterRegistry;

        for (provider, auth_rel) in [
            (ProviderKind::Agy, ".local/share/keyrings/login.keyring"),
            (ProviderKind::Claude, ".credentials.json"),
            (ProviderKind::Codex, "auth.json"),
            (ProviderKind::Copilot, "hosts.json"),
            (ProviderKind::Opencode, ".local/share/opencode/auth.json"),
        ] {
            let account = AccountConfig::new(
                format!("{provider}-test").parse().expect("id"),
                provider,
                "Test",
            );
            let adapter = registry.adapter_for(provider);
            let env = adapter.build_environment(&account, profiles_root.path());
            assert!(!env.env_remove.is_empty(), "{provider} must strip host env");

            let auth_path = env.state_root().join(auth_rel);
            fs::create_dir_all(auth_path.parent().expect("parent")).expect("mkdir");
            assert!(!adapter.holds_login(&env).expect("inspect"), "{provider}");
            fs::write(&auth_path, "secret").expect("write auth");
            assert!(adapter.holds_login(&env).expect("inspect"), "{provider}");

            adapter.clear_auth(&env).expect("clear auth");
            assert!(!auth_path.exists(), "{provider} auth should be removed");
            assert!(!adapter.holds_login(&env).expect("inspect"), "{provider}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn claude_native_profile_links_skills_and_merges_mcp_without_leaking_auth() {
        let real_home = TempDir::new().expect("real home");
        let profiles_root = TempDir::new().expect("profiles");
        fs::create_dir_all(real_home.path().join(".claude/skills/my-skill")).expect("mkdir skill");
        fs::write(real_home.path().join(".claude/CLAUDE.md"), "# Rules\n").expect("write rules");
        fs::write(
            real_home.path().join(".claude.json"),
            r#"{"oauthAccount":{"email":"host@example.com"},"mcpServers":{"neon":{"command":"npx"}}}"#,
        )
        .expect("write host .claude.json");

        let account = AccountConfig::new(
            "claude-clone".parse().expect("id"),
            ProviderKind::Claude,
            "Clone",
        );
        let env = ClaudeAdapter.build_environment(&account, profiles_root.path());
        env.prepare(real_home.path()).expect("prepare claude");

        assert!(env.profile_dir.join("skills/my-skill").is_dir());
        assert!(env.profile_dir.join("CLAUDE.md").is_file());
        let merged: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(env.profile_dir.join(".claude.json")).expect("read merged"),
        )
        .expect("parse merged");
        assert!(merged.get("oauthAccount").is_none());
        assert_eq!(merged["mcpServers"]["neon"]["command"], "npx");
    }

    #[cfg(unix)]
    #[test]
    fn agy_fake_home_links_global_gemini_config_mcp_and_hooks() {
        let real_home = TempDir::new().expect("real home");
        let profiles_root = TempDir::new().expect("profiles");
        fs::create_dir_all(real_home.path().join(".gemini/config/plugins")).expect("mkdir plugins");
        fs::write(
            real_home.path().join(".gemini/config/mcp_config.json"),
            r#"{"mcpServers":{"ai-memory":{"command":"ai-memory-mcp"}}}"#,
        )
        .expect("write mcp_config.json");
        fs::write(real_home.path().join(".gemini/config/hooks.json"), "{}")
            .expect("write hooks.json");

        let account =
            AccountConfig::new("agy-main".parse().expect("id"), ProviderKind::Agy, "Main");
        let env = AgyAdapter.build_environment(&account, profiles_root.path());
        env.prepare(real_home.path()).expect("prepare agy");

        let fake_home = env.profile_dir.join("home");
        assert!(fake_home.join(".gemini/config/mcp_config.json").is_file());
        assert!(fake_home.join(".gemini/config/hooks.json").is_file());
        assert!(fake_home.join(".gemini/config/plugins").is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn fake_home_extends_links_replaces_empty_dirs_and_cleans_removed_links() {
        let real_home = TempDir::new().expect("real home");
        let profiles_root = TempDir::new().expect("profiles");
        fs::create_dir_all(real_home.path().join(".config/gh")).expect("mkdir gh");
        fs::create_dir_all(real_home.path().join(".custom-tool")).expect("mkdir custom");

        let mut account = AccountConfig::new(
            "agy-custom".parse().expect("id"),
            ProviderKind::Agy,
            "Custom",
        );
        account.shared_home_links = vec![".custom-tool".to_owned()];
        // Without the rest of the home, a declared path is the only way to reach it.
        account.isolate_tools = true;

        let fake_home = profiles_root.path().join("agy/agy-custom/home");
        // Pre-create an empty skills directory before host skills exist, then populate host skills.
        fs::create_dir_all(fake_home.join(".gemini/antigravity-cli/skills")).expect("empty dir");
        fs::create_dir_all(real_home.path().join(".gemini/antigravity-cli/skills/demo"))
            .expect("host skill");

        let env = AgyAdapter.build_environment(&account, profiles_root.path());
        env.prepare(real_home.path()).expect("prepare");
        assert!(fake_home.join(".config/gh").symlink_metadata().is_err());
        assert!(fake_home.join(".custom-tool").symlink_metadata().is_ok());
        assert!(
            fake_home
                .join(".gemini/antigravity-cli/skills/demo")
                .is_dir()
        );
        assert!(
            env.env_remove
                .iter()
                .any(|key| key == "GNOME_KEYRING_CONTROL"),
            "isolated agy profile should strip GNOME_KEYRING_CONTROL"
        );
        assert!(
            env.env_vars
                .iter()
                .any(|(key, value)| key == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE" && value == "1"),
            "isolated agy profile should force file-based token storage"
        );

        // Removing `.custom-tool` from `shared_home_links` cleans up the stale managed symlink.
        account.shared_home_links.clear();
        let env2 = AgyAdapter.build_environment(&account, profiles_root.path());
        env2.prepare(real_home.path()).expect("re-prepare");
        assert!(fake_home.join(".custom-tool").symlink_metadata().is_err());
    }

    #[test]
    fn rate_limit_detector_handles_multibyte_utf8_and_later_retry_anchors() {
        let account = AccountConfig::new("c".parse().expect("id"), ProviderKind::Claude, "C");
        let now = Utc::now();
        let bucket = ModelBucket::default_bucket();
        let text = "─── ❯ Atenção: operação falhou ─── Error: rate limit — please wait for output, try again in 5m";
        let entry = ClaudeAdapter
            .detect_rate_limit(&account, &bucket, text, now)
            .expect("must not panic on multibyte UTF-8 and must detect limit");
        assert_eq!(entry.resets_at.signed_duration_since(now).num_minutes(), 5);
    }
}
