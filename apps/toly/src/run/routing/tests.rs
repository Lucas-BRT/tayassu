use super::*;
use crate::app::App;
use crate::run::decision::Selection;
use crate::run::handover::HandoverQuestion;
use crate::run::observer::{NoFailover, RunObserver};
use crate::run::paid_usage::PaidQuestion;
use crate::run::session::INTERRUPTS;
use crate::run::session::install_ctrlc_handler;
use crate::run::spawn::AgentExit;
use anyhow::Result;
use chrono::TimeDelta;
use chrono::Utc;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::thread;
use std::time::{Duration, Instant};
use tempfile::TempDir;
use toly_core::{AccountConfig, AccountId, CooldownEntry, ModelBucket, ProviderKind};
use toly_core::{
    Metric, MetricPeriod, MetricReading, MetricRole, MetricScope, Money, Priority, QuotaWindow,
    RemainingPercent,
};
use toly_store::XdgPaths;
use toly_store::{AppConfig, RuntimeState};

/// Executable file mode of the fake agent.
const SCRIPT_MODE: u32 = 0o755;
/// Longest wait for a signal sent to the test process to be recorded.
const SIGNAL_DEADLINE: Duration = Duration::from_secs(5);
/// Exit status of a fake agent that fails.
const AGENT_FAILURE_CODE: i32 = 7;

/// An application over temporary directories whose accounts run a script as the agent.
struct Host {
    dir: TempDir,
    app: App,
}

impl Host {
    fn new(agent: &str) -> Self {
        Self::with_accounts(&["work"], agent)
    }

    /// Accounts of one provider, preferred in the order given.
    fn with_accounts(ids: &[&str], agent: &str) -> Self {
        let dir = TempDir::new().expect("temp dir");
        let paths = XdgPaths::under(dir.path());
        fs::create_dir_all(&paths.home_dir).expect("create fake home");
        let script = dir.path().join("agent.sh");
        fs::write(&script, format!("#!/bin/sh\n{agent}\n")).expect("write agent");
        fs::set_permissions(&script, fs::Permissions::from_mode(SCRIPT_MODE))
            .expect("make executable");
        let mut config = AppConfig::default();
        for (priority, id) in (1..).zip(ids) {
            let mut account = AccountConfig::new(
                account_id(id),
                ProviderKind::Codex,
                (*id).to_owned().parse().expect("label"),
            );
            account.binary_override = Some(script.display().to_string());
            account.priority = Priority::new(priority);
            config.upsert_account(account);
        }
        config.save_atomic(&paths.config_file).expect("save config");
        Self {
            dir,
            app: App {
                paths,
                config,
                state: RuntimeState::default(),
            },
        }
    }

    /// A run of the first account, named explicitly.
    fn run(&mut self) -> AgentExit {
        let mut request = automatic();
        request.account = Some(account_id("work"));
        self.follow(&request, &mut Recorder::default())
    }

    fn follow(&mut self, request: &RunRequest, observer: &mut Recorder) -> AgentExit {
        self.app
            .run_agent(request, observer, &mut Vec::new())
            .expect("run agent")
    }

    fn recorded_sessions(&self) -> u32 {
        RuntimeState::load(&self.app.paths.state_file)
            .expect("load state")
            .status_for(&account_id("work"))
            .map_or(0, |status| status.sessions.count())
    }
}

fn account_id(id: &str) -> AccountId {
    id.parse().expect("id")
}

/// What `toly run codex` asks for.
fn automatic() -> RunRequest {
    RunRequest {
        account: None,
        provider: Some(ProviderKind::Codex),
        chain: None,
        model: None,
        policy: None,
        autocompact: None,
        dry_run: false,
        require_quota: false,
        failover: true,
        resume: None,
        args: Vec::new(),
    }
}

/// Writes down what a run reports, and answers the failover question.
#[derive(Default)]
struct Recorder {
    events: Vec<String>,
    refuse_failover: bool,
    accept_paid_usage: bool,
    accept_handover: bool,
}

impl RunObserver for Recorder {
    fn launching(&mut self, selection: &Selection) {
        self.events.push(format!("launch {}", selection.account.id));
    }

    fn rate_limited(&mut self, account: &AccountId, _cooldown: &CooldownEntry) {
        self.events.push(format!("limit {account}"));
    }

    fn confirm_failover(&mut self, next: &Selection) -> Result<bool> {
        self.events.push(format!("ask {}", next.account.id));
        Ok(!self.refuse_failover)
    }

    fn confirm_handover(&mut self, question: &HandoverQuestion) -> Result<bool> {
        self.events.push(format!("hand over {}", question.account));
        Ok(self.accept_handover)
    }

    fn confirm_paid_usage(&mut self, question: &PaidQuestion) -> Result<bool> {
        self.events.push(format!("pay {}", question.account));
        Ok(self.accept_paid_usage)
    }

    fn no_failover(&mut self, reason: NoFailover) {
        self.events.push(match reason {
            NoFailover::NoAccount(_) => "stop: no account".to_owned(),
            other => format!("stop: {other:?}"),
        });
    }
}

#[test]
fn a_recorded_limit_keeps_the_model_the_agent_was_asked_for() {
    for (args, model) in [
        (vec!["-m", "gpt-test", "fix it"], Some("gpt-test")),
        (vec!["fix it"], None),
    ] {
        let mut host = Host::new(&limited_on("*"));
        let mut request = automatic();
        request.args = args.iter().map(|arg| (*arg).to_owned()).collect();

        let exit = host.follow(&request, &mut Recorder::default());

        assert_ne!(exit, AgentExit::SUCCESS);
        let state = RuntimeState::load(&host.app.paths.state_file).expect("load state");
        let status = state.status_for(&account_id("work")).expect("status");
        let ran: Vec<_> = status
            .cooldowns
            .iter()
            .map(|entry| entry.ran_model.as_ref().map(ModelBucket::as_str))
            .collect();
        assert_eq!(ran, [model], "{args:?}");
    }
}

/// A fake `opencode` whose run hits a limit and whose one session, changed far in the
/// future of the run, says which model failed.
fn opencode_failing_on(model_id: &str) -> String {
    let later = i64::MAX;
    format!(
        "case \"$1 $2\" in\n\
         'session list') printf '[{{\"id\":\"ses_a\",\"directory\":\"%s\",\"updated\":{later}}}]' \"$PWD\";;\n\
         'session export') echo '{{\"messages\":[{{\"finish\":\"error\",\"time\":{{\"created\":{later}}},\"model\":{{\"providerID\":\"openrouter\",\"id\":\"{model_id}\"}}}}]}}';;\n\
         *) echo 'Error: Rate limit exceeded. Please try again later.' >&2; exit {AGENT_FAILURE_CODE};;\n\
         esac"
    )
}

#[test]
fn a_limit_of_a_run_naming_no_model_takes_it_from_the_session_that_failed() {
    let mut host = Host::new(&opencode_failing_on("~vendor/latest"));
    host.app.config.accounts[0].provider = ProviderKind::Opencode;
    host.app
        .config
        .save_atomic(&host.app.paths.config_file)
        .expect("save config");
    let mut request = automatic();
    request.provider = Some(ProviderKind::Opencode);
    request.args = vec!["run".to_owned(), "fix it".to_owned()];

    let exit = host.follow(&request, &mut Recorder::default());

    assert_ne!(exit, AgentExit::SUCCESS);
    let state = RuntimeState::load(&host.app.paths.state_file).expect("load state");
    let status = state.status_for(&account_id("work")).expect("status");
    let ran: Vec<_> = status
        .cooldowns
        .iter()
        .map(|entry| entry.ran_model.as_ref().map(ModelBucket::as_str))
        .collect();
    assert_eq!(ran, [Some("openrouter/~vendor/latest")]);
}

#[test]
fn a_limit_message_of_an_agent_that_succeeded_changes_nothing() {
    let mut host = Host::with_accounts(
        &["work", "spare"],
        "echo 'Error 429: usage limit reached, try again in 45 minutes' >&2",
    );
    let mut seen = Recorder::default();

    assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

    assert_eq!(seen.events, ["launch work"]);
    let state = RuntimeState::load(&host.app.paths.state_file).expect("load state");
    let cooling = state
        .status_for(&account_id("work"))
        .map_or(0, |status| status.cooldowns.len());
    assert_eq!(cooling, 0);
}

#[test]
fn a_run_without_a_usable_account_fails_before_anything_is_launched() {
    let mut host = Host::new("exit 0");
    cool_codex_down(&mut host);
    let mut seen = Recorder::default();

    let refused = host.app.run_agent(&automatic(), &mut seen, &mut Vec::new());

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(seen.events, Vec::<String>::new());
    assert!(!host.dir.path().join("profiles/codex/work").exists());
}

#[test]
fn paid_usage_refused_after_a_limit_keeps_the_status_of_the_first_agent() {
    let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*/work*"));
    use_up(&mut host, "spare");
    let mut seen = Recorder::default();

    let exit = host.follow(&automatic(), &mut seen);

    assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
    assert_eq!(
        seen.events,
        ["launch work", "limit work", "ask spare", "pay spare"]
    );
    assert!(!host.dir.path().join("profiles/codex/spare").exists());
    assert_eq!(host.recorded_sessions(), 0);
}

/// A fake agent that hits a rate limit on the accounts matched by `limited`.
fn limited_on(limited: &str) -> String {
    format!(
        "case \"$CODEX_HOME\" in {limited}) \
         echo 'Error 429: usage limit reached, try again in 45 minutes' >&2; \
         exit {AGENT_FAILURE_CODE};; esac"
    )
}

#[test]
fn a_normal_exit_reports_one_launch_and_nothing_else() {
    let mut host = Host::with_accounts(&["work", "spare"], "exit 0");
    let mut seen = Recorder::default();

    assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

    assert_eq!(seen.events, ["launch work"]);
}

#[test]
fn an_ordinary_error_is_neither_a_limit_nor_a_failover() {
    let mut host = Host::with_accounts(&["work", "spare"], &format!("exit {AGENT_FAILURE_CODE}"));
    let mut seen = Recorder::default();

    let exit = host.follow(&automatic(), &mut seen);

    assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
    assert_eq!(seen.events, ["launch work"]);
}

#[test]
fn a_rate_limit_asks_before_the_other_account_is_launched() {
    let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*/work*"));
    let mut seen = Recorder::default();

    assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

    assert_eq!(
        seen.events,
        ["launch work", "limit work", "ask spare", "launch spare"]
    );
}

#[test]
fn a_refused_failover_launches_nothing_and_keeps_the_agent_status() {
    let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*/work*"));
    let mut seen = Recorder {
        refuse_failover: true,
        ..Recorder::default()
    };

    let exit = host.follow(&automatic(), &mut seen);

    assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
    assert_eq!(seen.events, ["launch work", "limit work", "ask spare"]);
    assert!(!host.dir.path().join("profiles/codex/spare").exists());
    assert_eq!(host.recorded_sessions(), 0);
}

#[test]
fn a_rate_limit_without_another_account_says_why_it_stopped() {
    let mut host = Host::new(&limited_on("*"));
    let mut seen = Recorder::default();

    let exit = host.follow(&automatic(), &mut seen);

    assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
    assert_eq!(
        seen.events,
        ["launch work", "limit work", "stop: no account"]
    );
}

#[test]
fn a_second_rate_limit_ends_the_run() {
    let mut host = Host::with_accounts(&["work", "spare", "third"], &limited_on("*"));
    let mut seen = Recorder::default();

    let exit = host.follow(&automatic(), &mut seen);

    assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
    assert_eq!(
        seen.events,
        [
            "launch work",
            "limit work",
            "ask spare",
            "launch spare",
            "limit spare",
            "stop: NoAttemptLeft"
        ]
    );
}

/// A Codex account that hits its limit and, next in a chain, a Claude one that
/// writes down the arguments it gets.
fn codex_then_claude() -> Host {
    let agent = format!(
        "{}\n[ -n \"$CLAUDE_CONFIG_DIR\" ] && printf '%s\\n' \"$@\" > \"$CLAUDE_CONFIG_DIR/args\"\nexit 0",
        limited_on("*/work*")
    );
    let mut host = Host::with_accounts(&["work", "spare"], &agent);
    let spare = account_id("spare");
    let account = host.app.config.find_account_mut(&spare).expect("spare");
    account.provider = ProviderKind::Claude;
    let targets = ["codex", "claude"].map(|target| target.parse().expect("target"));
    host.app
        .config
        .fallback_chains
        .insert("both".parse().expect("chain"), targets.to_vec());
    host.app
        .config
        .save_atomic(&host.app.paths.config_file)
        .expect("save config");
    host
}

fn over_both(args: &[&str]) -> RunRequest {
    RunRequest {
        provider: None,
        chain: Some("both".parse().expect("chain")),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        ..automatic()
    }
}

fn arguments_of_claude(host: &Host) -> Option<String> {
    fs::read_to_string(host.dir.path().join("profiles/claude/spare/args")).ok()
}

#[test]
fn a_failover_that_would_drop_an_argument_stays_put_unless_accepted() {
    let mut host = codex_then_claude();
    let mut seen = Recorder::default();

    let exit = host.follow(&over_both(&["--sandbox", "read-only", "fix it"]), &mut seen);

    assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE));
    assert_eq!(
        seen.events,
        [
            "launch work",
            "limit work",
            "hand over spare",
            "stop: HandoverDeclined"
        ]
    );
    assert!(!host.dir.path().join("profiles/claude/spare").exists());
}

#[test]
fn an_accepted_handover_launches_the_rewritten_arguments_without_a_countdown() {
    let mut host = codex_then_claude();
    let mut seen = Recorder {
        accept_handover: true,
        ..Recorder::default()
    };

    let exit = host.follow(&over_both(&["--sandbox", "read-only", "fix it"]), &mut seen);

    assert_eq!(exit, AgentExit::SUCCESS);
    assert_eq!(
        seen.events,
        [
            "launch work",
            "limit work",
            "hand over spare",
            "launch spare"
        ]
    );
    assert_eq!(arguments_of_claude(&host).as_deref(), Some("--\nfix it\n"));
}

#[test]
fn a_failover_that_keeps_everything_only_rewrites_the_arguments() {
    let mut host = codex_then_claude();
    let mut seen = Recorder::default();

    let exit = host.follow(&over_both(&["exec", "fix it"]), &mut seen);

    assert_eq!(exit, AgentExit::SUCCESS);
    assert_eq!(
        seen.events,
        ["launch work", "limit work", "ask spare", "launch spare"]
    );
    assert_eq!(
        arguments_of_claude(&host).as_deref(),
        Some("-p\n--\nfix it\n")
    );
}

#[test]
fn a_dry_run_shows_what_each_other_provider_would_be_given() {
    let mut host = codex_then_claude();
    let mut request = over_both(&["--sandbox", "read-only", "fix it"]);
    request.dry_run = true;
    let mut out = Vec::new();

    let exit = host
        .app
        .run_agent(&request, &mut Recorder::default(), &mut out)
        .expect("dry run");

    assert_eq!(exit, AgentExit::SUCCESS);

    let printed = String::from_utf8(out).expect("text");
    assert!(
        printed.contains("failover to claude: claude -- 'fix it'\n"),
        "{printed}"
    );
    assert!(
        printed.contains("asks first, not carried over: --sandbox read-only: it held"),
        "{printed}"
    );
}

/// Leaves the Codex account of [`codex_then_claude`] cooling down, so that a run
/// starts on the Claude one.
fn cool_codex_down(host: &mut Host) {
    let work = account_id("work");
    host.app
        .update_state(|state| {
            state.status_for_mut(&work).cooldowns.push(CooldownEntry {
                bucket: ModelBucket::default_bucket(),
                resets_at: Utc::now() + TimeDelta::hours(1),
                reason: "test".to_owned(),
                ran_model: None,
            });
        })
        .expect("save state");
}

#[test]
fn a_run_starting_on_a_later_provider_of_the_chain_hands_over_too() {
    let mut host = codex_then_claude();
    cool_codex_down(&mut host);
    let mut seen = Recorder::default();
    let request = over_both(&["--sandbox", "read-only", "fix it"]);

    let refused = host.app.run_agent(&request, &mut seen, &mut Vec::new());

    let error = refused.expect_err("not launched").to_string();
    assert!(error.contains("'spare' was not launched"), "{error}");
    assert_eq!(seen.events, ["hand over spare"]);
    assert!(!host.dir.path().join("profiles/claude/spare").exists());

    let mut seen = Recorder {
        accept_handover: true,
        ..Recorder::default()
    };
    assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
    assert_eq!(seen.events, ["hand over spare", "launch spare"]);
    assert_eq!(arguments_of_claude(&host).as_deref(), Some("--\nfix it\n"));
}

#[test]
fn a_start_that_keeps_everything_asks_nothing_and_the_dry_run_shows_it() {
    let mut host = codex_then_claude();
    cool_codex_down(&mut host);
    let mut request = over_both(&["exec", "fix it"]);
    request.dry_run = true;
    let mut out = Vec::new();
    let exit = host
        .app
        .run_agent(&request, &mut Recorder::default(), &mut out)
        .expect("dry run");
    assert_eq!(exit, AgentExit::SUCCESS);
    let printed = String::from_utf8(out).expect("text");
    assert!(
        printed.contains("args rewritten from codex: claude -p -- 'fix it'\n"),
        "{printed}"
    );
    assert!(!printed.contains("failover to"), "{printed}");

    request.dry_run = false;
    let mut seen = Recorder::default();
    assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
    assert_eq!(seen.events, ["launch spare"]);
    assert_eq!(
        arguments_of_claude(&host).as_deref(),
        Some("-p\n--\nfix it\n")
    );
}

#[test]
fn a_built_in_chain_runs_unconfigured_and_hands_over_from_the_best_priority() {
    let mut host = codex_then_claude();
    let spare = account_id("spare");
    host.app
        .update_state(|state| {
            state.status_for_mut(&spare).windows = vec![QuotaWindow {
                window_name: "weekly".to_owned(),
                bucket: ModelBucket::default_bucket(),
                remaining: Some(RemainingPercent::try_from(90).expect("percent")),
                resets_at: None,
            }];
        })
        .expect("save state");
    let mut request = over_both(&["exec", "fix it"]);

    // By priority the Codex account comes first and gets the arguments as written.
    request.chain = Some("all-priority".parse().expect("chain"));
    let mut seen = Recorder::default();
    assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
    assert_eq!(
        seen.events,
        ["launch work", "limit work", "ask spare", "launch spare"]
    );

    // By quota the Claude one comes first, and still reads them as Codex arguments.
    request.chain = Some("all-quota".parse().expect("chain"));
    let mut seen = Recorder::default();
    assert_eq!(host.follow(&request, &mut seen), AgentExit::SUCCESS);
    assert_eq!(seen.events, ["launch spare"]);
    assert_eq!(
        arguments_of_claude(&host).as_deref(),
        Some("-p\n--\nfix it\n")
    );
}

#[test]
fn a_forced_account_and_a_resumed_conversation_never_move() {
    let mut forced = automatic();
    forced.account = Some(account_id("work"));
    let mut resumed = automatic();
    resumed.args = vec!["resume".to_owned(), "--last".to_owned()];
    let mut turned_off = automatic();
    turned_off.failover = false;

    for (request, reason) in [
        (forced, "stop: ForcedAccount"),
        (resumed, "stop: ResumedConversation"),
        (turned_off, "stop: TurnedOff"),
    ] {
        let mut host = Host::with_accounts(&["work", "spare"], &limited_on("*"));
        let cwd = env::current_dir().expect("current directory");
        host.app
            .state
            .record_cwd_account(&cwd, ProviderKind::Codex, account_id("work"));
        let mut seen = Recorder::default();

        let exit = host.follow(&request, &mut seen);

        assert_eq!(exit, AgentExit::from_code(AGENT_FAILURE_CODE), "{reason}");
        assert_eq!(seen.events, ["launch work", "limit work", reason]);
    }
}

/// The agent stands in for a terminal, which signals it and `toly` together.
/// Installing the handler is process-wide; nextest runs each test in its own process.
#[test]
fn a_host_can_forget_a_ctrl_c_received_while_the_agent_ran() {
    install_ctrlc_handler();
    let mut host = Host::new("kill -INT $PPID");

    assert_eq!(host.run(), AgentExit::SUCCESS);

    // A test does not run on the main thread, which may be the one that takes a
    // signal sent to the process, so the record can trail the agent's exit here.
    let deadline = Instant::now() + SIGNAL_DEADLINE;
    while !INTERRUPTS.pending() {
        assert!(Instant::now() < deadline, "the CLI must see the press");
        thread::yield_now();
    }
    INTERRUPTS.clear();
    assert!(!INTERRUPTS.pending(), "the host must not end");
}

/// A host that outlives the agent, such as the TUI, must get the status back.
#[test]
fn run_agent_returns_a_failed_status_to_its_caller_and_releases_the_session() {
    let mut host = Host::new(&format!(
        "touch \"$CODEX_HOME/ran\"\nexit {AGENT_FAILURE_CODE}"
    ));

    for _ in 0..2 {
        assert_eq!(host.run(), AgentExit::from_code(AGENT_FAILURE_CODE));
        assert_eq!(host.recorded_sessions(), 0);
    }
    assert!(host.dir.path().join("profiles/codex/work/ran").exists());
}

/// Uses up the included limit of `id`, leaving it paid usage to go on with.
fn use_up(host: &mut Host, id: &str) {
    let id = account_id(id);
    host.app
        .update_state(|state| {
            let status = state.status_for_mut(&id);
            status.windows = vec![QuotaWindow {
                window_name: "current session".to_owned(),
                bucket: ModelBucket::default_bucket(),
                remaining: Some(RemainingPercent::try_from(0).expect("percent")),
                resets_at: Some(Utc::now() + TimeDelta::hours(1)),
            }];
            status.metrics = vec![Metric {
                scope: MetricScope::Account,
                period: Some(MetricPeriod::Month),
                reading: MetricReading::Spend {
                    used: Money {
                        minor: 0,
                        currency: "USD".to_owned(),
                        exponent: 2,
                    },
                    limit: None,
                },
                role: MetricRole::Reserve { usable: true },
            }];
        })
        .expect("save state");
}

#[test]
fn paid_usage_is_not_asked_about_while_another_account_has_included_quota() {
    let mut host = Host::with_accounts(&["work", "spare"], "exit 0");
    use_up(&mut host, "work");
    let mut seen = Recorder::default();

    assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

    assert_eq!(seen.events, ["launch spare"]);
}

#[test]
fn with_every_limit_used_up_an_account_runs_on_paid_usage_only_after_a_yes() {
    let mut host = Host::new("touch \"$CODEX_HOME/ran\"");
    use_up(&mut host, "work");
    let ran = host.dir.path().join("profiles/codex/work/ran");
    let mut named = automatic();
    named.account = Some(account_id("work"));

    for request in [automatic(), named] {
        let mut seen = Recorder::default();
        let refused = host.app.run_agent(&request, &mut seen, &mut Vec::new());
        let message = refused.expect_err("refused").to_string();
        assert!(message.contains("paid usage"), "{message}");
        assert_eq!(seen.events, ["pay work"]);
        assert!(!ran.exists());
    }

    let mut seen = Recorder {
        accept_paid_usage: true,
        ..Recorder::default()
    };
    assert_eq!(host.follow(&automatic(), &mut seen), AgentExit::SUCCESS);

    assert_eq!(seen.events, ["pay work", "launch work"]);
    assert!(ran.exists());
    assert_eq!(host.recorded_sessions(), 0);
}
