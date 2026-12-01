use super::view::{FailoverFrame, HandoffFrame, SummaryFrame};
use super::*;
use crate::tui::snapshots::{assert_centred, assert_snapshot};
use crate::tui::theme::Theme;
use crate::tui::view::render_backdrop;
use chrono::TimeDelta;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use toly_core::{AccountConfig, AccountStatus, ModelBucket, QuotaWindow, RemainingPercent};
use toly_mascot::{ColorMode, Mascot, Motion};

/// First screen row of the handoff sprite.
const SPRITE_TOP: usize = 6;
/// Fewer painted cells than this are a sliver, not an armadillo.
const BALL_CELLS: usize = 20;
/// Fixed instant, so that countdowns do not change between runs.
const NOW: &str = "2026-01-15T12:00:00Z";
/// Minutes until the limited account of the fixtures is available again.
const RESET_MINUTES: i64 = 299;
/// Status of an agent that fails.
const FAILURE: i32 = 7;
/// Length of the fixture session.
const TOOK: Duration = Duration::from_secs(42 * 60 + 10);

fn now() -> DateTime<Utc> {
    NOW.parse().expect("instant")
}

fn id(raw: &str) -> AccountId {
    raw.parse().expect("id")
}

fn limit(account: &str) -> Limit {
    Limit {
        account: id(account),
        resets_at: now() + TimeDelta::minutes(RESET_MINUTES),
    }
}

/// A run that launched `accounts` of which `limited` hit a limit.
fn ended(accounts: &[&str], limited: &[&str], code: i32) -> SessionEnd {
    SessionEnd {
        asked: "claude".to_owned(),
        record: SessionRecord {
            launches: accounts
                .iter()
                .map(|account| (id(account), ProviderKind::Claude))
                .collect(),
            limits: limited.iter().map(|account| limit(account)).collect(),
            no_failover: None,
            stopped: false,
        },
        result: Ok(AgentExit::from_code(code)),
        took: TOOK,
    }
}

#[test]
fn a_run_is_judged_by_how_its_last_agent_ended() {
    let completed = ended(&["work"], &[], 0);
    assert_eq!(completed.outcome(), Outcome::Completed);
    assert_eq!(completed.headline(), "claude exited normally");
    assert_eq!(completed.explanation(), Vec::<String>::new());

    // The fallback worked, whatever happened to the first account.
    assert_eq!(
        ended(&["work", "home"], &["work"], 0).outcome(),
        Outcome::Completed
    );
    let failed = ended(&["work"], &[], FAILURE);
    assert_eq!(failed.outcome(), Outcome::Failed(FAILURE));
    assert_eq!(failed.headline(), "claude exited with status 7");
    // An ordinary error after a failover is not the first account's limit.
    assert_eq!(
        ended(&["work", "home"], &["work"], FAILURE).outcome(),
        Outcome::Failed(FAILURE)
    );
    assert_eq!(
        ended(&["work"], &["work"], FAILURE).outcome(),
        Outcome::RateLimited
    );
}

#[test]
fn a_limit_says_why_nothing_else_was_tried() {
    for (reason, expected) in [
        (
            NoFailover::ForcedAccount,
            "A named account never fails over.",
        ),
        (
            NoFailover::ResumedConversation,
            "A resumed conversation stays on its account.",
        ),
        (
            NoFailover::TurnedOff,
            "Failover was turned off for this run.",
        ),
        (
            NoFailover::NoAttemptLeft,
            "The next account hit a limit too.",
        ),
        (
            NoFailover::NoAccount("every account is cooling".to_owned()),
            "No other account could take over.",
        ),
    ] {
        let mut end = ended(&["work"], &["work"], FAILURE);
        end.record.no_failover = Some(reason.clone());
        let explanation = end.explanation();
        assert_eq!(explanation[0], expected);
        assert_eq!(explanation[1], "Nothing else was started.");
        assert_eq!(
            explanation.len() > 2,
            matches!(reason, NoFailover::NoAccount(_))
        );
    }
    let mut stopped = ended(&["work"], &["work"], FAILURE);
    stopped.record.stopped = true;
    assert_eq!(stopped.explanation()[0], "You stopped the failover.");
}

#[test]
fn a_run_that_toly_could_not_carry_out_reports_why() {
    let mut end = ended(&[], &[], 0);
    end.result = Err("no available account".to_owned());

    assert_eq!(end.headline(), "claude did not start");
    assert_eq!(end.explanation(), ["no available account"]);
}

#[test]
fn going_home_is_what_the_summary_offers_first_and_what_escape_does() {
    for end in [
        ended(&["work"], &[], 0),
        ended(&["work"], &["work"], FAILURE),
        ended(&["work"], &[], FAILURE),
    ] {
        let mut state = SummaryState::default();
        assert_eq!(
            state.handle_key(KeyCode::Enter, &end),
            Some(SummaryAction::Home)
        );
        assert_eq!(state.handle_key(KeyCode::Down, &end), None);
        assert_eq!(
            state.handle_key(KeyCode::Esc, &end),
            Some(SummaryAction::Home)
        );
        assert_eq!(
            state.handle_key(KeyCode::Enter, &end),
            Some(SummaryAction::RunAgain)
        );
    }
}

#[test]
fn the_third_choice_opens_the_account_worth_a_look() {
    let mut state = SummaryState::default();
    let end = ended(&["work", "home"], &["work"], 0);
    state.handle_key(KeyCode::Up, &end);

    assert_eq!(SummaryState::actions(&end)[2].0, "View cooldown");
    assert_eq!(
        state.handle_key(KeyCode::Enter, &end),
        Some(SummaryAction::Accounts(Some(id("work"))))
    );
}

#[test]
fn only_escape_and_ctrl_c_stop_a_failover() {
    let none = KeyModifiers::NONE;
    assert!(stops_failover(KeyCode::Esc, none));
    assert!(stops_failover(KeyCode::Char('c'), KeyModifiers::CONTROL));
    for stray in [KeyCode::Enter, KeyCode::Char('q'), KeyCode::Char('c')] {
        assert!(!stops_failover(stray, none), "{stray:?}");
    }
}

#[test]
fn the_countdown_counts_whole_seconds_down_and_then_ends() {
    let after = |millis| seconds_left(Duration::from_millis(millis));
    assert_eq!(after(0), Some(3));
    assert_eq!(after(1), Some(3));
    assert_eq!(after(1000), Some(2));
    assert_eq!(after(2999), Some(1));
    assert_eq!(after(3000), None);
    assert_eq!(after(9000), None);
}

fn draw(render: impl FnOnce(&mut ratatui::Frame<'_>, &Theme, Mascot)) -> String {
    let theme = Theme::default();
    let mascot = Mascot::new(Motion::Off, ColorMode::TrueColor);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            if render_backdrop(frame, &theme) {
                render(frame, &theme, mascot);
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

#[test]
fn the_handoff_names_the_agent_and_the_account() {
    let account = id("claude-work");
    assert_snapshot(
        "run-handoff",
        &draw(|frame, theme, mascot| {
            HandoffFrame {
                theme,
                mascot,
                asked: "claude",
                account: &account,
                elapsed: Duration::ZERO,
            }
            .render(frame);
        }),
    );
}

#[test]
fn the_failover_counts_down_and_says_it_is_a_new_run() {
    let from = limit("claude-work");
    let to = AccountConfig::new(
        id("claude-home"),
        ProviderKind::Claude,
        "Home".parse().expect("label"),
    );
    assert_snapshot(
        "run-failover",
        &draw(|frame, theme, mascot| {
            FailoverFrame {
                theme,
                mascot,
                from: &from,
                to: &to,
                now: now(),
                elapsed: Duration::from_secs(1),
                seconds: 2,
            }
            .render(frame);
        }),
    );
}

fn summary(end: &SessionEnd, status: Option<&AccountStatus>, checking: bool) -> String {
    let state = SummaryState::default();
    draw(|frame, theme, mascot| {
        SummaryFrame {
            state: &state,
            end,
            theme,
            mascot,
            status,
            checking,
            now: now(),
            elapsed: Duration::ZERO,
        }
        .render(frame);
    })
}

#[test]
fn the_summary_of_a_run_that_failed_over() {
    let mut status = AccountStatus::empty(id("claude-home"));
    status.last_probed_at = Some(now());
    status.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: Some(RemainingPercent::try_from(41).expect("percent")),
        resets_at: None,
    });
    let end = ended(&["claude-work", "claude-home"], &["claude-work"], 0);
    assert_snapshot("run-summary-failover", &summary(&end, Some(&status), false));
}

#[test]
fn the_summary_of_a_limit_nothing_could_take_over() {
    let mut end = ended(&["claude-work"], &["claude-work"], FAILURE);
    end.record.no_failover = Some(NoFailover::NoAccount(
        "claude-home (claude:default): cooling down for 1h02m; claude-lab (claude:default): \
         authentication required; inspect with `toly ls claude` and `toly doctor`"
            .to_owned(),
    ));
    assert_snapshot("run-summary-limit", &summary(&end, None, true));
}

/// Painted cells of the sprite's rows, as `(count, leftmost column)`.
fn handoff_sprite(elapsed: Duration) -> (usize, Option<usize>) {
    let account = id("claude-work");
    let theme = Theme::default();
    let mascot = Mascot::new(Motion::Full, ColorMode::TrueColor);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            HandoffFrame {
                theme: &theme,
                mascot,
                asked: "claude",
                account: &account,
                elapsed,
            }
            .render(frame);
        })
        .expect("draw");
    let painted: Vec<usize> = terminal
        .backend()
        .buffer()
        .content()
        .chunks(80)
        .skip(SPRITE_TOP)
        .take(usize::from(toly_mascot::SPRITE_ROWS))
        .flat_map(|row| {
            row.iter()
                .enumerate()
                .skip(1)
                .take(78)
                .filter(|(_, cell)| cell.symbol() != " ")
                .map(|(column, _)| column)
        })
        .collect();
    (painted.len(), painted.into_iter().min())
}

#[test]
fn the_armadillo_is_seen_rolling_away_for_the_whole_handoff() {
    let moments: Vec<_> = (0..=flow::HANDOFF.as_millis())
        .step_by(50)
        .map(|millis| handoff_sprite(Duration::from_millis(u64::try_from(millis).expect("ms"))))
        .collect();

    for (cells, _) in &moments {
        assert!(*cells >= BALL_CELLS, "{moments:?}");
    }
    let columns: Vec<_> = moments
        .iter()
        .map(|(_, column)| column.expect("seen"))
        .collect();
    assert!(columns.first() > columns.last(), "{columns:?}");
}

/// Rows of a run screen at the minimum size, above its footer rule.
const RUN_ROWS: std::ops::Range<usize> = 1..21;

#[test]
fn the_screens_of_a_run_stay_in_the_middle_of_a_large_terminal() {
    let mascot = Mascot::new(Motion::Off, ColorMode::TrueColor);
    let account = id("claude-work");
    assert_centred(RUN_ROWS, |frame, theme| {
        HandoffFrame {
            theme,
            mascot,
            asked: "claude",
            account: &account,
            elapsed: Duration::ZERO,
        }
        .render(frame);
    });
    let from = limit("claude-work");
    let to = AccountConfig::new(
        id("claude-home"),
        ProviderKind::Claude,
        "Home".parse().expect("label"),
    );
    assert_centred(RUN_ROWS, |frame, theme| {
        FailoverFrame {
            theme,
            mascot,
            from: &from,
            to: &to,
            now: now(),
            elapsed: Duration::ZERO,
            seconds: 3,
        }
        .render(frame);
    });
    let end = ended(&["work", "home"], &["work"], 0);
    assert_centred(RUN_ROWS, |frame, theme| {
        SummaryFrame {
            state: &SummaryState::default(),
            end: &end,
            theme,
            mascot,
            status: None,
            checking: true,
            now: now(),
            elapsed: Duration::ZERO,
        }
        .render(frame);
    });
}
