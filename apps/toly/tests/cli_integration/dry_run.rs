//! What a dry run says about routing.

use std::fs;

use crate::support::*;

/// Reset instant far enough ahead for its cooldown to stay active.
const FAR_RESET: &str = "2099-01-01T00:00:00+00:00";

/// Claude accounts covering every reason to be skipped, plus an account of another provider.
/// Configuration order is the order of the explanation.
fn env_with_every_skip_reason() -> TestEnv {
    let env = TestEnv::new();
    for (provider, id, priority) in [
        ("claude", "chosen", "10"),
        ("claude", "spare", "20"),
        ("claude", "off", "30"),
        ("claude", "signed-out", "40"),
        ("claude", "cooling", "50"),
        ("claude", "spent", "60"),
        ("codex", "other", "70"),
    ] {
        env.run_ok(&["add", provider, id, "--no-login", "--priority", priority]);
    }
    env.run_ok(&["disable", "off"]);
    let state = serde_json::json!({ "statuses": [
        {
            "account_id": "signed-out",
            "last_probed_at": null,
            "last_probe_error": { "kind": "authentication", "message": "not logged in" },
        },
        {
            "account_id": "cooling",
            "last_probed_at": null,
            "cooldowns": [{ "bucket": "default", "resets_at": FAR_RESET, "reason": "manual" }],
        },
        {
            "account_id": "spent",
            "last_probed_at": null,
            "windows": [
                { "window_name": "weekly", "bucket": "default", "remaining": 0, "resets_at": null },
            ],
        },
    ]});
    let state_dir = env.dir.path().join("state/toly");
    fs::create_dir_all(&state_dir).expect("create state dir");
    fs::write(state_dir.join("state.json"), state.to_string()).expect("write state");
    env
}

#[test]
fn dry_run_explains_routing_without_writes_and_reports_next_release() {
    let env = TestEnv::new();
    env.run_ok(&["add", "codex", "work", "--no-login", "--priority", "10"]);
    env.run_ok(&["add", "codex", "personal", "--no-login"]);
    env.run_ok(&["disable", "personal"]);

    let profile_root = env.dir.path().join("data/toly/profiles");
    fs::remove_dir_all(&profile_root).expect("remove test profiles");
    let preview = env.run_ok(&["run", "codex", "--dry-run"]);
    assert!(preview.contains("account: work"));
    assert!(preview.contains("policy: most-quota"));
    assert!(preview.contains("skipped personal (codex:default): disabled"));
    assert!(!profile_root.exists());
    assert!(!env.dir.path().join("state").exists());

    env.run_ok(&["cooldown", "set", "work"]);
    let blocked = env.run_cli(&["run", "codex", "--dry-run"]);
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("next known availability:"));

    let incompatible = env.run_cli(&["run", "--account", "work", "--no-failover"]);
    assert!(!incompatible.status.success());
    assert!(String::from_utf8_lossy(&incompatible.stderr).contains("cannot be used with"));
}

#[test]
fn dry_run_prints_the_whole_routing_explanation() {
    let env = env_with_every_skip_reason();
    let profile = env.dir.path().join("data/toly/profiles/claude/chosen");

    let output = env.run_ok(&[
        "run",
        "claude",
        "--policy",
        "priority",
        "--dry-run",
        "--",
        "--verbose",
    ]);

    let explanation = format!(
        "account: chosen
policy: priority
selection: highest-ranked available account
skipped spare (claude:default): eligible; selection precedence or policy favored the chosen account
skipped off (claude:default): disabled
skipped signed-out (claude:default): login required (toly login signed-out)
skipped cooling (claude:default): blocked until {FAR_RESET}
skipped spent (claude:default): quota exhausted; reset time unknown
skipped other: outside routing targets
target: claude:default
executable: "
    );
    assert!(output.starts_with(&explanation), "{output}");
    assert!(
        output.contains(&format!("env: CLAUDE_CONFIG_DIR={}\n", profile.display())),
        "{output}"
    );
    assert!(output.ends_with("args: [\"--verbose\"]\n"), "{output}");
}

#[test]
fn dry_run_explains_chains_preferences_and_forced_accounts() {
    let env = env_with_every_skip_reason();
    let config = env.dir.path().join("config/toly/config.toml");
    let raw = fs::read_to_string(&config).expect("read config");
    assert!(raw.contains("[fallback_chains]"), "{raw}");
    fs::write(
        &config,
        raw.replace(
            "[fallback_chains]",
            "[fallback_chains]\nmine = [\"claude:default\", \"claude:opus\"]",
        ),
    )
    .expect("write chain");
    fs::write(
        env.dir.path().join(".toly.toml"),
        "[preferred_accounts]\nclaude = \"spare\"\n",
    )
    .expect("write project config");

    let output = env.run_ok(&[
        "run",
        "--chain",
        "mine",
        "--policy",
        "priority",
        "--dry-run",
    ]);

    assert!(
        output.starts_with(
            "account: chosen
policy: priority
selection: first available fallback target, ranked by policy
chain: mine
project preference for claude: spare
skipped spare (claude:default): eligible; selection precedence or policy favored the chosen account
skipped spare (claude:opus): eligible; selection precedence or policy favored the chosen account
skipped off (claude:default): disabled
skipped off (claude:opus): disabled
"
        ),
        "{output}"
    );

    let forced = env.run_ok(&["run", "--account", "spare", "--dry-run"]);
    assert!(
        forced.starts_with(
            "account: spare
policy: most-quota
selection: explicit account
project preference for claude: spare
skipped chosen (claude:default): eligible; selection precedence or policy favored the chosen account
"
        ),
        "{forced}"
    );
}

#[test]
fn routing_failure_lists_every_reason_and_the_next_release() {
    let env = env_with_every_skip_reason();
    env.run_ok(&["disable", "chosen"]);
    env.run_ok(&["disable", "spare"]);

    let output = env.run_cli(&["run", "claude", "--dry-run"]);

    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected = format!(
        "chosen (claude:default): disabled; spare (claude:default): disabled; off (claude:default): disabled; signed-out (claude:default): login required (toly login signed-out); cooling (claude:default): blocked until {FAR_RESET}; spent (claude:default): quota exhausted; reset time unknown; next known availability: {FAR_RESET}; inspect with `toly ls claude` and `toly doctor`"
    );
    assert!(stderr.contains(&expected), "{stderr}");
}
