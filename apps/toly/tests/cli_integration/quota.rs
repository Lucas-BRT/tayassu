//! Routing that measures quota first, and failing over.

use std::fs;
use std::process::Output;

use crate::support::*;

/// Exit status of the fake agent that hits a rate limit.
#[cfg(unix)]
const RATE_LIMITED_EXIT_CODE: i32 = 7;

/// Codex stand-in whose behaviour is driven by files in the test directory.
///
/// `used-<account>` holds the used percentage reported by the quota server; without that file
/// the probe fails. `on-probe-<account>` is sourced before the quota server answers and
/// `on-launch-<account>` while the agent runs. Probes and agent launches are appended to
/// `probes.log` and `launches.log`.
#[cfg(unix)]
const SCRIPTED_QUOTA_CLI: &str = r#"#!/bin/bash
root='@ROOT@'
account="${CODEX_HOME##*/}"
if [[ "${1:-}" == app-server ]]; then
  echo "$account" >> "$root/probes.log"
  IFS= read -r _
  printf '%s\n' '{"id":1,"result":{}}'
  IFS= read -r _
  IFS= read -r _
  [[ -e "$root/on-probe-$account" ]] && . "$root/on-probe-$account"
  [[ -e "$root/used-$account" ]] || exit 2
  printf '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":%s,"resetsAt":4102444800}}}}\n' "$(< "$root/used-$account")"
elif [[ $# -eq 0 || "$1" == --* || "$1" == resume ]]; then
  echo "$account" >> "$root/launches.log"
  [[ -e "$root/on-launch-$account" ]] && . "$root/on-launch-$account"
  exit 0
else
  exit 1
fi
"#;

/// Codex accounts in decreasing order of remaining quota, so `first` is selected first.
/// `first` hits a rate limit as soon as it runs.
#[cfg(unix)]
struct QuotaFailover {
    env: TestEnv,
}

#[cfg(unix)]
impl QuotaFailover {
    /// Account ids paired with the used percentage their probes report at first.
    const ACCOUNTS: [(&'static str, u8); 3] = [("first", 10), ("second", 40), ("third", 70)];
    /// Used percentage of an exhausted account.
    const EXHAUSTED: u8 = 100;

    fn new(accounts: usize) -> Self {
        let env = TestEnv::new();
        let root = env.dir.path().display().to_string();
        let cli = env.write_mock_script("codex", &SCRIPTED_QUOTA_CLI.replace("@ROOT@", &root));
        let fixture = Self { env };
        for (id, used) in Self::ACCOUNTS.into_iter().take(accounts) {
            fixture
                .env
                .run_ok(&["add", "codex", id, "--no-login", "--binary", &cli]);
            fixture.set_used(id, used);
        }
        fixture.on_first_launch("");
        fixture
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.env.dir.path().join(name)
    }

    fn write(&self, name: &str, contents: &str) {
        fs::write(self.path(name), contents).expect("write fixture file");
    }

    fn set_used(&self, account: &str, used: u8) {
        self.write(&format!("used-{account}"), &used.to_string());
    }

    /// Runs `script` while `first` is working, right before it reports the rate limit.
    fn on_first_launch(&self, script: &str) {
        self.write(
            "on-launch-first",
            &format!(
                "{script}\necho 'Error 429: usage limit reached, try again in 45 minutes' >&2\nexit {RATE_LIMITED_EXIT_CODE}\n"
            ),
        );
    }

    /// Runs `script` inside the quota probes of `account` made after an agent was launched.
    fn on_failover_probe(&self, account: &str, script: &str) {
        self.write(
            &format!("on-probe-{account}"),
            &format!("if [[ -e \"$root/launches.log\" ]]; then\n{script}\nfi\n"),
        );
    }

    fn lines(&self, name: &str) -> Vec<String> {
        fs::read_to_string(self.path(name))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn launches(&self) -> Vec<String> {
        self.lines("launches.log")
    }

    fn probes_of(&self, account: &str) -> usize {
        self.lines("probes.log")
            .iter()
            .filter(|line| *line == account)
            .count()
    }

    fn run(&self) -> Output {
        self.env.run_cli(&["run", "codex", "--require-quota"])
    }

    /// Asserts that the run ended with the first agent's status and launched nothing else.
    fn assert_no_fallback(&self, output: &Output) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(self.launches(), ["first"], "{stderr}");
        assert_eq!(
            output.status.code(),
            Some(RATE_LIMITED_EXIT_CODE),
            "{stderr}"
        );
        assert!(stderr.contains("no fallback account"), "{stderr}");
    }
}

/// Sends `SIGINT` to `toly` from inside a probe that then answers successfully.
#[cfg(unix)]
const INTERRUPT_DURING_PROBE: &str = "kill -INT $PPID\nsleep 0.2";

#[cfg(unix)]
#[test]
fn strict_routing_probes_each_profile_and_skips_unknown_or_exhausted_quota() {
    let env = TestEnv::new();
    let mock_codex = env.write_mock_script(
        "codex-quota",
        r#"#!/bin/bash
set -eu
if [[ "${1:-}" == app-server ]]; then
  IFS= read -r initialize
  [[ "$initialize" == *'"method":"initialize"'* ]]
  printf '%s\n' '{"id":1,"result":{}}'
  IFS= read -r initialized
  [[ "$initialized" == *'"method":"initialized"'* ]]
  IFS= read -r quota
  [[ "$quota" == *'"method":"account/rateLimits/read"'* ]]
  case "$CODEX_HOME" in
    */codex-full) used=100 ;;
    */codex-available) used=27 ;;
    *) exit 2 ;;
  esac
  printf '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":%s,"resetsAt":4102444800}}}}\n' "$used"
else
  printf 'ran %s\n' "${CODEX_HOME##*/}"
fi
"#,
    );
    let mock_claude =
        env.write_mock_script("claude-auth", "#!/bin/sh\nprintf '{\"loggedIn\":true}\n'\n");
    for (id, provider, priority, binary) in [
        ("codex-full", "codex", "10", &mock_codex),
        ("codex-available", "codex", "20", &mock_codex),
        ("claude-unknown", "claude", "1", &mock_claude),
    ] {
        env.run_ok(&[
            "add",
            provider,
            id,
            "--no-login",
            "--priority",
            priority,
            "--binary",
            binary,
        ]);
    }
    let config = env.dir.path().join("config/toly/config.toml");
    let contents = fs::read_to_string(&config).expect("read config");
    fs::write(
        &config,
        contents.replace(
            "[fallback_chains]",
            "[fallback_chains]\nauto = [\"claude\", \"codex\"]",
        ),
    )
    .expect("configure chain");

    let launch = env.run_ok(&["run", "--chain", "auto", "--require-quota"]);
    assert!(launch.contains("ran codex-available"));
    let automatic = env.run_ok(&["auto", "run"]);
    assert!(automatic.contains("ran codex-available"));
    fs::write(&config, contents).expect("remove configured chain");
    let automatic = env.run_ok(&["auto", "run"]);
    assert!(automatic.contains("ran codex-available"));
    fs::write(
        &config,
        fs::read_to_string(&config).expect("config").replace(
            "[fallback_chains]",
            "[fallback_chains]\nauto = [\"claude\", \"codex\"]",
        ),
    )
    .expect("restore chain");
    let status = env.run_ok(&["ls"]);
    assert!(status.contains("default:73%"));
    assert!(status.contains("EXHAUSTED"));

    let preview = env.run_ok(&["run", "--chain", "auto", "--require-quota", "--dry-run"]);
    assert!(preview.contains("account: codex-available"));
}

#[cfg(unix)]
#[test]
fn opencode_strict_routing_uses_the_catalog_and_passes_the_measured_model() {
    let env = TestEnv::new();
    let mock_opencode = env.write_mock_script(
        "opencode-catalog",
        r#"#!/bin/sh
case "$1" in
  auth) printf '%s\n' '[{"id":"github-copilot","connections":[{"id":"linked"}]},{"id":"google","connections":[{"id":"unknown"}]}]' ;;
  models) printf '%s\n' 'github-copilot/gpt-test' 'google/gemini-test' ;;
  *) printf '%s\n' "$*" ;;
esac
"#,
    );
    let mock_copilot = env.write_mock_script(
        "copilot-quota",
        r#"#!/bin/bash
IFS= read -r header
IFS= read -r empty
length="${header#Content-Length: }"
IFS= read -r -N "${length//$'\r'/}" request
[[ "$request" == *'account.getQuota'* ]] || exit 2
response='{"jsonrpc":"2.0","id":2,"result":{"quotaSnapshots":{"premium_interactions":{"entitlementRequests":300,"remainingPercentage":42,"resetDate":"2099-01-01T00:00:00Z"}}}}'
printf 'Content-Length: %s\r\n\r\n%s' "${#response}" "$response"
"#,
    );
    env.run_ok(&[
        "add",
        "opencode",
        "open",
        "--no-login",
        "--binary",
        &mock_opencode,
    ]);
    env.run_ok(&[
        "add",
        "copilot",
        "copilot",
        "--no-login",
        "--binary",
        &mock_copilot,
    ]);
    let config = env.dir.path().join("config/toly/config.toml");
    let contents = fs::read_to_string(&config).expect("read config");
    let contents = contents.replace(
        "provider = \"opencode\"",
        "provider = \"opencode\"\nopencode_copilot_account = \"copilot\"",
    );
    fs::write(config, contents).expect("link matching Copilot profile");

    let launch = env.run_ok(&["run", "opencode", "--require-quota"]);
    assert!(launch.contains("--model github-copilot/gpt-test"));
    let models = env.run_ok(&["ls", "opencode", "--list-models"]);
    assert!(models.contains("github-copilot/gpt-test 42% github-copilot"));
    assert!(models.contains("google/gemini-test unknown google"));
    let unavailable = env.run_cli(&[
        "run",
        "opencode",
        "--require-quota",
        "--model",
        "google/gemini-test",
        "--dry-run",
    ]);
    assert!(!unavailable.status.success());
}

#[cfg(unix)]
#[test]
fn failover_skips_an_account_that_lost_its_quota_during_the_first_run() {
    let fixture = QuotaFailover::new(2);
    fixture.on_first_launch(&format!(
        "echo {} > \"$root/used-second\"",
        QuotaFailover::EXHAUSTED
    ));

    let output = fixture.run();

    fixture.assert_no_fallback(&output);
}

#[cfg(unix)]
#[test]
fn failover_probes_the_remaining_accounts_again_and_skips_one_whose_probe_fails() {
    let fixture = QuotaFailover::new(3);
    fixture.on_first_launch("rm \"$root/used-second\"");

    let output = fixture.run();

    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.launches(), ["first", "third"]);
    // The account that already failed cannot be chosen, so it is not probed again.
    for (account, probes) in [("first", 1), ("second", 2), ("third", 2)] {
        assert_eq!(fixture.probes_of(account), probes, "{account}");
    }
}

#[cfg(unix)]
#[test]
fn failover_keeps_the_agent_exit_code_when_the_refresh_cannot_be_saved() {
    let fixture = QuotaFailover::new(2);
    // A directory in place of the state file makes saving the probe result fail.
    fixture.on_failover_probe(
        "second",
        "mv \"$root/state/toly/state.json\" \"$root/state.backup\"\nmkdir \"$root/state/toly/state.json\"",
    );

    let output = fixture.run();

    fixture.assert_no_fallback(&output);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to refresh quota"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn interrupt_during_the_first_quota_refresh_launches_no_agent() {
    let fixture = QuotaFailover::new(2);
    fixture.write("on-probe-second", INTERRUPT_DURING_PROBE);

    let output = fixture.run();

    assert_eq!(output.status.code(), Some(SIGINT_EXIT_CODE), "{output:?}");
    assert_eq!(fixture.launches(), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn interrupt_during_the_failover_quota_refresh_launches_no_agent() {
    let fixture = QuotaFailover::new(2);
    fixture.on_failover_probe("second", INTERRUPT_DURING_PROBE);

    let output = fixture.run();

    assert_eq!(output.status.code(), Some(SIGINT_EXIT_CODE), "{output:?}");
    assert_eq!(fixture.launches(), ["first"]);
}

/// A background probe may finish after this run's refresh started although it queried the
/// provider before, so only the run's own result may decide.
#[cfg(unix)]
#[test]
fn failover_ignores_a_newer_reading_saved_by_another_process() {
    for own_result in [
        "echo 100 > \"$root/used-second\"",
        "rm \"$root/used-second\"",
    ] {
        let fixture = QuotaFailover::new(2);
        let other_reading = r#"{"statuses":[{"account_id":"second","last_probed_at":"2099-01-01T00:00:00Z","windows":[{"window_name":"primary","bucket":"default","remaining":90,"resets_at":null}]}]}"#;
        fixture.on_failover_probe(
            "second",
            &format!("echo '{other_reading}' > \"$root/state/toly/state.json\"\n{own_result}"),
        );

        let output = fixture.run();

        fixture.assert_no_fallback(&output);
        // The newer reading itself is still what stays persisted.
        let state = fs::read_to_string(fixture.path("state/toly/state.json")).expect("state");
        assert!(state.contains("2099-01-01T00:00:00Z"), "{state}");
    }
}

#[cfg(unix)]
#[test]
fn failover_does_not_recreate_an_account_removed_during_the_first_run() {
    let fixture = QuotaFailover::new(2);
    fixture.on_first_launch(&format!(
        "'{}' rm second --purge >&2",
        env!("CARGO_BIN_EXE_toly")
    ));

    let output = fixture.run();

    fixture.assert_no_fallback(&output);
    assert_eq!(fixture.probes_of("second"), 1);
    assert!(!fixture.path("data/toly/profiles/codex/second").exists());
}

#[cfg(unix)]
#[test]
fn resuming_on_a_disabled_account_requires_a_new_measurement() {
    let fixture = QuotaFailover::new(1);
    fixture.write("on-launch-first", "");
    let resume = ["run", "codex", "--require-quota", "--", "resume", "--last"];
    assert!(fixture.run().status.success());
    fixture.env.run_ok(&["disable", "first"]);

    fixture.env.run_ok(&resume);
    assert_eq!(fixture.probes_of("first"), 2);

    fixture.set_used("first", QuotaFailover::EXHAUSTED);
    let output = fixture.env.run_cli(&resume);

    assert!(!output.status.success(), "{output:?}");
    assert_eq!(fixture.launches(), ["first", "first"]);
}

#[cfg(unix)]
#[test]
fn quota_is_not_probed_without_require_quota_or_for_a_dry_run() {
    let fixture = QuotaFailover::new(2);
    // Accounts without a recorded reading are routable only without `--require-quota`.
    let output = fixture.env.run_cli(&["run", "codex"]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fixture.launches(), ["first", "second"]);
    let dry_run = fixture
        .env
        .run_cli(&["run", "codex", "--require-quota", "--dry-run"]);
    assert!(!dry_run.status.success(), "{dry_run:?}");
    assert_eq!(fixture.lines("probes.log"), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn auto_run_refreshes_once_and_does_not_fail_over() {
    let fixture = QuotaFailover::new(2);

    let output = fixture.env.run_cli(&["auto", "run"]);

    assert_eq!(output.status.code(), Some(RATE_LIMITED_EXIT_CODE));
    assert_eq!(fixture.launches(), ["first"]);
    for account in ["first", "second"] {
        assert_eq!(fixture.probes_of(account), 1, "{account}");
    }
}

#[cfg(unix)]
#[test]
fn required_quota_passes_agy_the_model_of_the_measured_family() {
    let env = TestEnv::new();
    let root = env.dir.path().display().to_string();
    let cli = env.write_mock_script(
        "agy.sh",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *usage*) printf '%s Models\\tWeekly Limit Remaining\\t43%%\\n' \"$(cat '{root}/family')\" ;;\n  *) echo \"agent $*\" ;;\nesac\n"
        ),
    );
    env.run_ok(&["add", "agy", "work", "--no-login", "--binary", &cli]);

    for (family, model) in [
        ("Gemini", "gemini-4-carbon-medium"),
        ("Claude", "claude-sonnet-5-5-medium"),
    ] {
        fs::write(env.dir.path().join("family"), family).expect("set family");

        let launched = env.run_ok(&["run", "agy", "--require-quota", "--", "-p", "hi"]);

        assert!(
            launched.contains(&format!("agent --model {model} -p hi\n")),
            "{launched}"
        );
        let conflict = env.run_cli(&["run", "agy", "--require-quota", "--", "-m", "other"]);
        assert!(!conflict.status.success(), "{conflict:?}");
        assert!(
            String::from_utf8_lossy(&conflict.stderr).contains("an explicit agent model conflicts"),
            "{conflict:?}"
        );
    }
}
