use super::view::{DRY_RUN_ROWS, DryRunFrame, OptionsFrame, dry_run_rows};
use super::*;
use crate::app::App;
use crate::cli::Cli;
use crate::commands::Command;
use crate::run::decision::{RoutingDecision, RunPlan, Selection, SelectionReason, SkippedAccount};
use crate::tui::snapshots::{assert_centred, assert_snapshot};
use crate::tui::theme::Theme;
use crate::tui::view::render_backdrop;
use chrono::{DateTime, Utc};
use clap::Parser;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::path::PathBuf;
use toly_core::{QuotaWindow, RemainingPercent};
use toly_store::{AppConfig, RuntimeState, XdgPaths};

/// Fixed instant, so that countdowns do not change between runs.
const NOW: &str = "2026-01-15T12:00:00Z";
/// Remaining quota of the measured fixture account.
const REMAINING: u8 = 72;
/// A model bucket measured on one fixture account.
const MODEL: &str = "opus";
/// A fallback chain of the fixtures.
const CHAIN: &str = "work";

fn now() -> DateTime<Utc> {
    NOW.parse().expect("instant")
}

fn id(raw: &str) -> AccountId {
    raw.parse().expect("id")
}

struct Fixture {
    accounts: Vec<AccountConfig>,
    statuses: Vec<AccountStatus>,
    chains: Vec<ChainName>,
}

impl Fixture {
    fn new() -> Self {
        let accounts: Vec<_> = [
            ("claude-work", ProviderKind::Claude),
            ("claude-home", ProviderKind::Claude),
            ("codex-main", ProviderKind::Codex),
        ]
        .into_iter()
        .map(|(name, provider)| {
            AccountConfig::new(id(name), provider, name.parse().expect("label"))
        })
        .collect();
        let mut measured = AccountStatus::empty(id("claude-work"));
        for bucket in ["default", MODEL] {
            measured.windows.push(QuotaWindow {
                window_name: "5h".to_owned(),
                bucket: bucket.parse().expect("bucket"),
                remaining: Some(RemainingPercent::try_from(REMAINING).expect("percent")),
                resets_at: None,
            });
        }
        Self {
            accounts,
            statuses: vec![measured],
            chains: vec![CHAIN.parse().expect("chain")],
        }
    }

    fn data(&self) -> OptionsData<'_> {
        OptionsData {
            accounts: &self.accounts,
            statuses: &self.statuses,
            chains: &self.chains,
        }
    }

    fn open(&self) -> OptionsState {
        OptionsState::open(None, self.data()).expect("an account may run")
    }

    fn press(&self, state: &mut OptionsState, code: KeyCode) -> OptionsEffect {
        state.handle_key(code, KeyModifiers::NONE, self.data())
    }

    /// Moves the focus to `field` and presses `right` that many times.
    fn choose(&self, state: &mut OptionsState, field: Field, times: usize) {
        while state.focus != field {
            self.press(state, KeyCode::Down);
        }
        for _ in 0..times {
            self.press(state, KeyCode::Right);
        }
    }

    fn type_arguments(&self, state: &mut OptionsState, text: &str) {
        self.choose(state, Field::Arguments, 0);
        for letter in text.chars() {
            self.press(state, KeyCode::Char(letter));
        }
    }

    /// The request the real command line parser reads from `command`.
    fn parsed(&self, command: &str) -> RunRequest {
        let words = shlex::split(command).expect("a shell can split it");
        let cli = Cli::try_parse_from(words).expect("toly accepts it");
        let Some(Command::Run(run)) = cli.command else {
            panic!("not a run: {command}");
        };
        let mut config = AppConfig::default();
        for account in &self.accounts {
            config.upsert_account(account.clone());
        }
        let app = App {
            paths: XdgPaths::under(&PathBuf::from("/nonexistent")),
            config,
            state: RuntimeState::default(),
        };
        run.request(&app).expect("a request")
    }
}

#[test]
fn the_options_start_on_the_agent_or_chain_that_was_asked() {
    let fixture = Fixture::new();
    let start = |asked: Option<AgentTarget>| {
        OptionsState::open(asked.as_ref(), fixture.data()).expect("options")
    };

    assert_eq!(start(None).asked(), "claude");
    assert_eq!(
        start(Some(AgentTarget::Provider(ProviderKind::Codex))).asked(),
        "codex"
    );
    assert_eq!(
        start(Some(AgentTarget::Chain(CHAIN.parse().expect("chain")))).asked(),
        "chain work"
    );
    let mut disabled = Fixture::new();
    for account in &mut disabled.accounts {
        account.enabled = false;
    }
    assert!(OptionsState::open(None, disabled.data()).is_none());
}

#[test]
fn the_default_choices_ask_what_toly_run_asks() {
    let fixture = Fixture::new();
    let request = fixture.open().request().expect("request");

    assert_eq!(
        request,
        AgentTarget::Provider(ProviderKind::Claude).request(false)
    );
    assert_eq!(shell_command(&request), "toly run claude");
}

#[test]
fn every_choice_is_in_the_command_and_the_command_asks_for_the_same_run() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.choose(&mut state, Field::Model, 1);
    fixture.choose(&mut state, Field::Policy, 3);
    fixture.type_arguments(&mut state, "-p 'fix the \"login\" bug' --resume");
    fixture.choose(&mut state, Field::Failover, 1);
    fixture.choose(&mut state, Field::RequireQuota, 1);

    let request = state.request().expect("request");
    assert_eq!(
        request.args,
        ["-p", "fix the \"login\" bug", "--resume"].map(str::to_owned)
    );
    assert_eq!(request.model, Some(MODEL.parse().expect("bucket")));
    assert_eq!(request.policy, Some(SelectionPolicy::SoonestReset));
    assert!(!request.failover);
    assert!(request.require_quota);
    assert_eq!(fixture.parsed(&shell_command(&request)), request);
}

#[test]
fn a_named_account_drops_what_does_not_apply_to_it() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.choose(&mut state, Field::Policy, 1);
    fixture.choose(&mut state, Field::RequireQuota, 1);
    // Going back up, the next choice after automatic is the first account.
    while state.focus != Field::Target {
        fixture.press(&mut state, KeyCode::Up);
    }
    fixture.press(&mut state, KeyCode::Right);

    let request = state.request().expect("request");
    assert_eq!(request.account, Some(id("claude-work")));
    assert_eq!(request.policy, None);
    assert!(!request.failover && !request.require_quota);
    assert_eq!(
        shell_command(&request),
        "toly run claude --account claude-work"
    );
    assert_eq!(fixture.parsed(&shell_command(&request)), request);
    // A line that does not apply does not change.
    fixture.choose(&mut state, Field::Failover, 1);
    assert!(state.failover);
}

#[test]
fn a_chain_names_its_own_agents_and_models() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.choose(&mut state, Field::Model, 1);
    while state.focus != Field::Target {
        fixture.press(&mut state, KeyCode::Up);
    }
    // To the left of automatic is the last choice, the chain.
    fixture.press(&mut state, KeyCode::Left);

    let request = state.request().expect("request");
    assert_eq!(request.chain.as_ref().map(ChainName::as_str), Some(CHAIN));
    assert_eq!((request.provider, request.model.clone()), (None, None));
    assert_eq!(fixture.parsed(&shell_command(&request)), request);
    assert!(state.not_applicable(Field::Agent).is_some());
}

#[test]
fn changing_the_agent_forgets_the_target_and_model_of_the_other() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.choose(&mut state, Field::Target, 1);
    while state.focus != Field::Agent {
        fixture.press(&mut state, KeyCode::Up);
    }
    fixture.press(&mut state, KeyCode::Right);

    assert_eq!(
        state.request().expect("request"),
        AgentTarget::Provider(ProviderKind::Codex).request(false)
    );
}

#[test]
fn letters_are_typed_into_the_arguments_and_move_elsewhere() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.type_arguments(&mut state, "qjkhl? ");
    assert_eq!(state.arguments(), "qjkhl? ");
    fixture.press(&mut state, KeyCode::Backspace);
    assert_eq!(state.arguments(), "qjkhl?");
    fixture.press(&mut state, KeyCode::Left);
    fixture.press(&mut state, KeyCode::Left);
    fixture.press(&mut state, KeyCode::Char('X'));
    assert_eq!(state.arguments(), "qjkhXl?");
    fixture.press(&mut state, KeyCode::Delete);
    assert_eq!(state.arguments(), "qjkhX?");
    fixture.press(&mut state, KeyCode::Home);
    fixture.press(&mut state, KeyCode::Char('!'));
    assert_eq!(state.arguments(), "!qjkhX?");
    fixture.press(&mut state, KeyCode::End);
    fixture.press(&mut state, KeyCode::Char(' '));
    fixture.press(&mut state, KeyCode::Char('z'));
    state.handle_key(KeyCode::Char('w'), KeyModifiers::CONTROL, fixture.data());
    assert_eq!(state.arguments(), "!qjkhX? ");
    state.handle_key(KeyCode::Char('u'), KeyModifiers::CONTROL, fixture.data());
    assert_eq!(state.arguments(), "");

    fixture.press(&mut state, KeyCode::Down);
    assert_eq!(
        fixture.press(&mut state, KeyCode::Char('q')),
        OptionsEffect::Back
    );
}

#[test]
fn help_overlay_blocks_field_edits_and_ctrl_c_still_quits() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    assert_eq!(
        fixture.press(&mut state, KeyCode::Char('?')),
        OptionsEffect::None
    );
    assert!(state.help);
    let before = state.focus;
    assert_eq!(
        fixture.press(&mut state, KeyCode::Down),
        OptionsEffect::None
    );
    assert_eq!(
        fixture.press(&mut state, KeyCode::Right),
        OptionsEffect::None
    );
    assert_eq!(state.focus, before);
    assert_eq!(
        state.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL, fixture.data()),
        OptionsEffect::Quit
    );
    assert_eq!(fixture.press(&mut state, KeyCode::Esc), OptionsEffect::None);
    assert!(!state.help);
}

#[test]
fn footer_enter_hints_match_each_focused_field() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    let enter_hint = |state: &OptionsState| {
        state
            .footer_keys()
            .into_iter()
            .find_map(|(k, action)| (k == "enter").then_some(action))
            .expect("enter hint")
    };
    let expected = [
        (Field::Agent, "next"),
        (Field::Target, "next"),
        (Field::Model, "next"),
        (Field::Policy, "next"),
        (Field::Arguments, "next"),
        (Field::Failover, "toggle"),
        (Field::RequireQuota, "toggle"),
        (Field::Launch, "launch"),
        (Field::DryRun, "dry run"),
        (Field::Cancel, "cancel"),
    ];
    for (field, want) in expected {
        state.focus = field;
        assert_eq!(enter_hint(&state), want, "{field:?}");
    }
    // Disabled toggles on a named account move on with Enter instead of toggling.
    state.choose_account(id("claude-work"));
    state.focus = Field::Failover;
    assert_eq!(enter_hint(&state), "next");
    fixture.press(&mut state, KeyCode::Enter);
    assert_eq!(state.focus, Field::RequireQuota);
}

#[test]
fn presentation_clarifies_failover_quota_group_cached_choice_and_policy() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.choose(&mut state, Field::Policy, 1);
    let drawn = draw_options(&state, &Ok(plan()));
    for expected in [
        "Quota group",
        "model quota group",
        "highest remaining quota first",
        "start new run on next account if rate-limited",
        "CACHED CHOICE",
    ] {
        assert!(
            drawn.contains(expected),
            "missing `{expected}` in:\n{drawn}"
        );
    }
}

#[test]
fn an_unclosed_quote_is_reported_instead_of_guessed() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.type_arguments(&mut state, "-p 'unfinished");

    assert!(state.request().expect_err("no request").contains("quote"));
}

#[test]
fn enter_launches_only_from_its_button() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    let mut effects = Vec::new();
    while state.focus != Field::Launch {
        let focus = state.focus;
        effects.push(fixture.press(&mut state, KeyCode::Enter));
        if state.focus == focus {
            // A toggle stays where it is.
            fixture.press(&mut state, KeyCode::Down);
        }
    }
    assert!(effects.iter().all(|effect| *effect == OptionsEffect::None));
    for expected in [
        OptionsEffect::Launch,
        OptionsEffect::DryRun,
        OptionsEffect::Back,
    ] {
        assert_eq!(fixture.press(&mut state, KeyCode::Enter), expected);
        fixture.press(&mut state, KeyCode::Right);
    }
}

#[test]
fn the_dry_run_scrolls_within_its_rows_and_launches_or_goes_back() {
    let rows = vec![(String::new(), "row".to_owned()); DRY_RUN_ROWS + 2];
    let mut state = DryRunState::new(rows);
    let press = |state: &mut DryRunState, code| state.handle_key(code, KeyModifiers::NONE);
    for _ in 0..5 {
        press(&mut state, KeyCode::Down);
    }
    assert_eq!(state.scroll, 2);
    assert_eq!(press(&mut state, KeyCode::Enter), OptionsEffect::Launch);
    press(&mut state, KeyCode::Right);
    assert_eq!(press(&mut state, KeyCode::Enter), OptionsEffect::Back);
    assert_eq!(press(&mut state, KeyCode::Esc), OptionsEffect::Back);
}

fn plan() -> RunPlan {
    let fixture = Fixture::new();
    RunPlan {
        asks_for_paid_usage: false,
        start: None,
        handovers: Vec::new(),
        decision: RoutingDecision {
            selection: Selection {
                account: fixture.accounts[0].clone(),
                bucket: ModelBucket::default_bucket(),
                reason: SelectionReason::Policy,
            },
            policy: SelectionPolicy::MostQuota,
            chain: None,
            project_preference: None,
            skipped: vec![
                SkippedAccount::outside_targets(id("claude-home")),
                SkippedAccount::outside_targets(id("codex-main")),
            ],
        },
        executable: PathBuf::from("/usr/local/bin/claude"),
        environment: vec![(
            "CLAUDE_CONFIG_DIR".to_owned(),
            "/home/user/.local/share/toly/profiles/claude/claude-work".to_owned(),
        )],
        arguments: vec!["--resume".to_owned()],
    }
}

fn draw(render: impl FnOnce(&mut ratatui::Frame<'_>, &Theme)) -> String {
    let theme = Theme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            if render_backdrop(frame, &theme) {
                render(frame, &theme);
            }
        })
        .expect("draw");
    let lines: Vec<String> = terminal
        .backend()
        .buffer()
        .content()
        .chunks(80)
        .map(|row| {
            let line: String = row.iter().map(ratatui::buffer::Cell::symbol).collect();
            line.trim_end().to_owned()
        })
        .collect();
    format!("{}\n", lines.join("\n"))
}

fn draw_options(state: &OptionsState, plan: &Result<RunPlan, String>) -> String {
    let fixture = Fixture::new();
    draw(|frame, theme| {
        OptionsFrame {
            state,
            data: fixture.data(),
            theme,
            plan,
            default_policy: "most-quota (project)",
            now: now(),
        }
        .render(frame);
    })
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(48))]

    #[test]
    fn options_navigation_editing_focus_and_frame_invariants_hold(
        keys in proptest::collection::vec(0usize..19, 0..48),
        viewport_idx in 0usize..2,
    ) {
        use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};

        let fixture = Fixture::new();
        let mut state = fixture.open();
        let palette = [
            (KeyCode::Down, KeyModifiers::NONE),
            (KeyCode::Up, KeyModifiers::NONE),
            (KeyCode::Tab, KeyModifiers::NONE),
            (KeyCode::BackTab, KeyModifiers::NONE),
            (KeyCode::Left, KeyModifiers::NONE),
            (KeyCode::Right, KeyModifiers::NONE),
            (KeyCode::Char(' '), KeyModifiers::NONE),
            (KeyCode::Enter, KeyModifiers::NONE),
            (KeyCode::Char('?'), KeyModifiers::NONE),
            (KeyCode::Char('q'), KeyModifiers::NONE),
            (KeyCode::Esc, KeyModifiers::NONE),
            (KeyCode::Char('a'), KeyModifiers::NONE),
            (KeyCode::Char('-'), KeyModifiers::NONE),
            (KeyCode::Backspace, KeyModifiers::NONE),
            (KeyCode::Delete, KeyModifiers::NONE),
            (KeyCode::Home, KeyModifiers::NONE),
            (KeyCode::End, KeyModifiers::NONE),
            (KeyCode::Char('u'), KeyModifiers::CONTROL),
            (KeyCode::Char('w'), KeyModifiers::CONTROL),
        ];
        for idx in keys {
            let (code, mods) = palette[idx];
            let was_button = state.focus.is_button();
            let was_help = state.help;
            let before_args = state.arguments().to_owned();
            let effect = state.handle_key(code, mods, fixture.data());
            if was_help {
                // Help overlay blocks edits and never launches.
                proptest::prop_assert_eq!(effect, OptionsEffect::None);
                proptest::prop_assert_eq!(state.arguments(), before_args.as_str());
            } else if was_button && matches!(code, KeyCode::Left | KeyCode::Right) {
                // Left/Right on buttons stays inside the button bar.
                proptest::prop_assert!(state.focus.is_button());
            }
            proptest::prop_assert!(state.arguments.cursor() <= state.arguments.len_chars());
            let enter_hint = state
                .footer_keys()
                .into_iter()
                .find_map(|(k, action)| (k == "enter").then_some(action));
            proptest::prop_assert!(enter_hint.is_some());
        }

        // Ctrl+C always quits regardless of focus, typing, or help overlay.
        proptest::prop_assert_eq!(
            state.handle_key(KeyCode::Char('c'), KeyModifiers::CONTROL, fixture.data()),
            OptionsEffect::Quit
        );

        let theme = Theme::default();
        let plan = Ok(plan());
        let (w, h) = VIEWPORTS[viewport_idx];
        assert_frame_invariants(w, h, &["toly > Run"], |frame| {
            OptionsFrame {
                state: &state,
                data: fixture.data(),
                theme: &theme,
                plan: &plan,
                default_policy: "most-quota (project)",
                now: now(),
            }
            .render(frame);
        });
    }
}

#[test]
fn the_options_show_who_would_run_and_the_same_command() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.type_arguments(&mut state, "--resume");

    assert_snapshot("run-options", &draw_options(&state, &Ok(plan())));
}

#[test]
fn the_options_of_a_named_account_say_what_does_not_apply_and_why_nothing_runs() {
    let fixture = Fixture::new();
    let mut state = fixture.open();
    fixture.choose(&mut state, Field::Target, 1);
    fixture.choose(&mut state, Field::Launch, 0);
    let reason = "no available account for claude: claude-work is cooling down for 1h30m, \
                  claude-home needs a login; inspect with `toly ls claude` and `toly doctor`"
        .to_owned();
    state.set_notice("Nothing would be launched.");

    assert_snapshot("run-options-account", &draw_options(&state, &Err(reason)));
}

#[test]
fn the_dry_run_explains_the_choice_and_what_would_be_launched() {
    let rows = dry_run_rows(&plan(), false);
    assert_snapshot(
        "run-dry",
        &draw(|frame, theme| {
            DryRunFrame {
                theme,
                rows: &rows,
                scroll: 0,
                back: false,
            }
            .render(frame);
        }),
    );
}

#[test]
fn the_options_and_the_dry_run_stay_in_the_middle_of_a_large_terminal() {
    let fixture = Fixture::new();
    let state = fixture.open();
    let planned = Ok(plan());
    assert_centred(1..21, |frame, theme| {
        OptionsFrame {
            state: &state,
            data: fixture.data(),
            theme,
            plan: &planned,
            default_policy: "most-quota (project)",
            now: now(),
        }
        .render(frame);
    });
    let rows = dry_run_rows(&plan(), false);
    assert_centred(1..21, |frame, theme| {
        DryRunFrame {
            theme,
            rows: &rows,
            scroll: 0,
            back: false,
        }
        .render(frame);
    });
}
