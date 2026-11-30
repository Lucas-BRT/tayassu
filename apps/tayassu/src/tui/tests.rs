use super::probe::{PendingProbe, sync_dashboard_state};
use super::quota::*;
use super::state::*;
use super::theme::Theme;
use super::*;
use crate::probing::ProbeProgress;
use chrono::TimeDelta;
use chrono::Utc;
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use tayassu_core::{AccountConfig, AccountId, AccountStatus, ModelBucket};
use tayassu_core::{CooldownEntry, ProbeFailure, ProviderKind, QuotaWindow, RemainingPercent};
use tayassu_store::RuntimeState;

/// Upper bound on the gated dashboard probe, so a regression fails instead of hanging.
const PROBE_GATE_TIMEOUT: Duration = Duration::from_secs(10);

/// Virtual terminal width for `TestBackend` rendering checks.
const TEST_TERM_WIDTH: u16 = 100;

/// Virtual terminal height for `TestBackend` rendering checks.
const TEST_TERM_HEIGHT: u16 = 20;

/// Wider terminal used to verify quota cells are not clipped.
const WIDE_TEST_TERM_WIDTH: u16 = 120;

/// Narrow terminal used to verify quota cells survive reduced layouts.
const NARROW_TEST_TERM_WIDTH: u16 = 80;

/// Gemini remaining quota fixture percentage.
const TEST_GEMINI_PCT: u8 = 31;

/// Claude remaining quota fixture percentage.
const TEST_CLAUDE_PCT: u8 = 50;

/// Cooldown duration in minutes used in TUI rendering tests.
const TEST_COOLDOWN_MINUTES: i64 = 90;

/// Remaining quota fixture percentage.
const TEST_REMAINING_PCT: u8 = 47;

#[test]
fn dashboard_renders_accounts_and_cooldowns_into_test_backend() {
    let now = Utc::now();
    let account = AccountConfig::new(
        "agy-student".parse().expect("id"),
        ProviderKind::Agy,
        "Student Plan",
    );
    let mut status = AccountStatus::empty(account.id.clone());
    status.last_probed_at = Some(now);
    status.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: "gemini".parse().expect("bucket"),
        remaining: Some(RemainingPercent::try_from(TEST_REMAINING_PCT).expect("pct")),
        resets_at: None,
    });
    status.set_cooldown(CooldownEntry {
        bucket: "claude".parse().expect("bucket"),
        resets_at: now + TimeDelta::minutes(TEST_COOLDOWN_MINUTES),
        reason: "agy-probe:5h".to_owned(),
    });

    let state = DashboardState::default();
    let backend = TestBackend::new(TEST_TERM_WIDTH, TEST_TERM_HEIGHT);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let accounts = [account];
    let statuses = [status];

    terminal
        .draw(|frame| state.render(frame, &accounts, &statuses, now))
        .expect("draw frame");

    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();

    assert!(rendered.contains("agy-student"));
    assert!(rendered.contains("PARTIAL"));
    assert!(rendered.contains("gemini:47%"));
    assert!(rendered.contains("claude:unknown(1h30m)"));
}

#[test]
fn dashboard_keeps_full_quota_text_for_exhausted_agy_accounts() {
    let now = Utc::now();
    let account = AccountConfig::new("agy-host".parse().expect("id"), ProviderKind::Agy, "Host");
    let mut status = AccountStatus::empty(account.id.clone());
    status.last_probed_at = Some(now);

    for (bucket, pct) in [("gemini", TEST_GEMINI_PCT), ("claude", TEST_CLAUDE_PCT)] {
        let bucket: ModelBucket = bucket.parse().expect("bucket");
        status.windows.push(QuotaWindow {
            window_name: "weekly".to_owned(),
            bucket: bucket.clone(),
            remaining: Some(RemainingPercent::try_from(pct).expect("pct")),
            resets_at: None,
        });
        status.set_cooldown(CooldownEntry {
            bucket,
            resets_at: now + TimeDelta::minutes(TEST_COOLDOWN_MINUTES),
            reason: "agy-probe:5h".to_owned(),
        });
    }

    let state = DashboardState::default();
    let backend = TestBackend::new(WIDE_TEST_TERM_WIDTH, TEST_TERM_HEIGHT);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    let accounts = [account];
    let statuses = [status];

    terminal
        .draw(|frame| state.render(frame, &accounts, &statuses, now))
        .expect("draw frame");

    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();

    assert!(rendered.contains("claude:50%(1h30m)"), "{rendered}");
    assert!(rendered.contains("gemini:31%(1h30m)"), "{rendered}");
    assert!(rendered.contains("0 ready"));
    assert!(rendered.contains("0 partial"));
    assert!(rendered.contains("1 unavailable"));
    assert!(rendered.contains("EXHAUSTED"));
    assert!(!rendered.contains("Press 'r' to probe accounts"));

    let backend = TestBackend::new(NARROW_TEST_TERM_WIDTH, TEST_TERM_HEIGHT);
    let mut terminal = Terminal::new(backend).expect("narrow test terminal");
    terminal
        .draw(|frame| state.render(frame, &accounts, &statuses, now))
        .expect("draw narrow frame");

    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();

    assert!(rendered.contains("claude:50%(1h30m)"), "{rendered}");
    assert!(rendered.contains("gemini:31%(1h30m)"), "{rendered}");
}

#[test]
fn dashboard_sorts_filters_and_surfaces_auth_failures() {
    let now = Utc::now();
    let mut ready = AccountConfig::new("zeta".parse().expect("id"), ProviderKind::Codex, "Ready");
    ready.priority = 30;
    let mut failed = AccountConfig::new(
        "alpha".parse().expect("id"),
        ProviderKind::Claude,
        "Needs login",
    );
    failed.priority = 10;

    let mut failed_status = AccountStatus::empty(failed.id.clone());

    failed_status.last_probed_at = Some(now);
    failed_status.set_probe_failure(ProbeFailure::authentication(
        "account 'alpha' is not logged in",
    ));

    let accounts = [ready, failed];
    let statuses = [failed_status];
    let mut state = DashboardState::default();

    let visible = state.visible_accounts(&accounts, &statuses, now);
    assert_eq!(
        visible.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["zeta", "alpha"]
    );

    assert_eq!(
        state.handle_key(KeyCode::Char('s'), KeyModifiers::NONE, 2),
        DashAction::None
    );
    let visible = state.visible_accounts(&accounts, &statuses, now);
    assert_eq!(
        visible.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["alpha", "zeta"]
    );

    state.handle_key(KeyCode::Char('f'), KeyModifiers::NONE, 2);
    let visible = state.visible_accounts(&accounts, &statuses, now);
    assert_eq!(
        visible.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
        ["alpha"]
    );

    let backend = TestBackend::new(WIDE_TEST_TERM_WIDTH, TEST_TERM_HEIGHT);
    let mut terminal = Terminal::new(backend).expect("test terminal");
    terminal
        .draw(|frame| state.render(frame, &accounts, &statuses, now))
        .expect("draw frame");

    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();

    assert!(rendered.contains("AUTH"), "{rendered}");
    assert!(rendered.contains("Probe error:"), "{rendered}");
    assert!(rendered.contains("1 failed"), "{rendered}");
    assert!(rendered.contains("sort: priority"), "{rendered}");
    assert!(rendered.contains("filter: problems"), "{rendered}");
    assert!(!rendered.contains("zeta"), "{rendered}");
}

#[test]
fn quota_bars_show_threshold_colors() {
    let now = Utc::now();
    let mut status = AccountStatus::empty("test".parse().expect("id"));
    status.last_probed_at = Some(now);
    for (name, percent) in [("critical", 9), ("low", 24), ("healthy", 25)] {
        status.windows.push(QuotaWindow {
            window_name: "weekly".to_owned(),
            bucket: name.parse().expect("model"),
            remaining: Some(RemainingPercent::try_from(percent).expect("percent")),
            resets_at: None,
        });
    }
    let lines = quota_view_lines(None, Some(&status), now, false, 0, &Theme::default());
    assert_eq!(lines[0].spans[0].style.fg, Theme::default().danger().fg);
    assert_eq!(lines[1].spans[0].style.fg, Theme::default().warn().fg);
    assert_eq!(lines[2].spans[0].style.fg, Theme::default().leaf().fg);
}

#[test]
fn quota_windows_show_each_period_and_catalog_is_paged() {
    let now = Utc::now();
    let mut status = AccountStatus::empty("test".parse().expect("id"));
    status.last_probed_at = Some(now);
    for (name, pct) in [("weekly", TEST_GEMINI_PCT), ("5h", TEST_CLAUDE_PCT)] {
        status.windows.push(QuotaWindow {
            window_name: name.to_owned(),
            bucket: "gemini".parse().expect("bucket"),
            remaining: Some(RemainingPercent::try_from(pct).expect("percent")),
            resets_at: None,
        });
    }
    for i in 0..(QUOTA_PAGE_SIZE * 3) {
        status.model_buckets.insert(
            format!("model-{i}").parse().expect("model"),
            "gemini".parse().expect("scope"),
        );
    }
    let lines = quota_view_lines(
        Some(ProviderKind::Agy),
        Some(&status),
        now,
        false,
        0,
        &Theme::default(),
    );
    assert_eq!(lines.len(), 2);
    assert!(lines[0].to_string().contains("gemini/weekly"));
    assert!(lines[1].to_string().contains("gemini/5h"));
    let mut dashboard = DashboardState::default();
    dashboard.handle_key(KeyCode::Char('m'), KeyModifiers::NONE, 1);
    assert!(dashboard.show_models);
    dashboard.handle_key(KeyCode::PageDown, KeyModifiers::NONE, 1);
    assert_eq!(usize::from(dashboard.detail_scroll), QUOTA_PAGE_SIZE);
    let account = AccountConfig::new("test".parse().expect("id"), ProviderKind::Agy, "");
    let mut terminal =
        Terminal::new(TestBackend::new(TEST_TERM_WIDTH, TEST_TERM_HEIGHT)).expect("terminal");
    terminal
        .draw(|frame| dashboard.render(frame, &[account], &[status], now))
        .expect("draw");
    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(rendered.contains("Models: gemini 6-10/15"), "{rendered}");
}

#[test]
fn dashboard_shows_each_probe_result_before_the_run_finishes() {
    let dir = tempfile::TempDir::new().expect("temp dir");
    let state_file = dir.path().join("state.json");
    let account_id: AccountId = "fast".parse().expect("account id");
    let (reported_sender, reported) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    let worker_state_file = state_file.clone();
    let worker_account = account_id.clone();
    let probe = Arc::new(
        move |state: &mut RuntimeState, on_result: &mut dyn FnMut(&ProbeProgress<'_>)| {
            let (saved, ()) = RuntimeState::update_locked(&worker_state_file, |saved| {
                saved.status_for_mut(&worker_account).last_probed_at = Some(Utc::now());
            })?;
            *state = saved;
            on_result(&ProbeProgress {
                account_id: &worker_account,
                completed: 1,
                total: 2,
                state,
                measured: None,
            });
            reported_sender.send(()).expect("report");
            gate.lock()
                .expect("gate lock")
                .recv_timeout(PROBE_GATE_TIMEOUT)?;
            Ok("Probe complete".to_owned())
        },
    );
    let mut runtime_state = RuntimeState::default();
    let mut pending = Some(PendingProbe::start(probe, runtime_state.clone()));
    let mut last_seen_mtime = None;
    let mut ui = DashboardState::default();
    reported
        .recv_timeout(PROBE_GATE_TIMEOUT)
        .expect("first result");

    sync_dashboard_state(
        &mut pending,
        &mut runtime_state,
        &state_file,
        &mut last_seen_mtime,
        &mut ui,
    );

    assert!(runtime_state.status_for(&account_id).is_some());
    let running = pending.as_ref().expect("probe still running");
    assert_eq!(
        running.status_line('*'),
        "* Probing accounts (1/2, last: fast)"
    );

    release.send(()).expect("release probe");
    let deadline = std::time::Instant::now() + PROBE_GATE_TIMEOUT;
    while pending.is_some() {
        assert!(std::time::Instant::now() < deadline, "probe did not finish");
        sync_dashboard_state(
            &mut pending,
            &mut runtime_state,
            &state_file,
            &mut last_seen_mtime,
            &mut ui,
        );
        std::thread::yield_now();
    }
    assert_eq!(ui.status_message, "Probe complete");
}

#[test]
fn dashboard_key_navigation_and_actions() {
    let mut state = DashboardState::default();
    assert_eq!(
        state.handle_key(KeyCode::Char('j'), KeyModifiers::NONE, 2),
        DashAction::None
    );
    assert_eq!(state.selected, 1);
    assert_eq!(
        state.handle_key(KeyCode::Char('r'), KeyModifiers::NONE, 2),
        DashAction::ProbeAll
    );
    assert_eq!(
        state.handle_key(KeyCode::Char('c'), KeyModifiers::NONE, 2),
        DashAction::ClearSelectedCooldowns
    );
    assert_eq!(
        state.handle_key(KeyCode::Char('q'), KeyModifiers::NONE, 2),
        DashAction::Quit
    );
}

#[test]
fn dashboard_renders_openrouter_budget_distinct_from_request_quota() {
    let now = Utc::now();
    let account = AccountConfig::new(
        "opencode-main".parse().expect("id"),
        ProviderKind::Opencode,
        "OpenRouter",
    );
    let mut status = AccountStatus::empty(account.id.clone());
    status.last_probed_at = Some(now);
    status.key_budget = Some(tayassu_core::KeyBudget {
        remaining_usd: "12.50".to_owned(),
        reset_interval: Some("monthly".to_owned()),
    });
    status.windows.push(QuotaWindow {
        window_name: "free_daily_requests".to_owned(),
        bucket: "openrouter".parse().expect("bucket"),
        remaining: Some(RemainingPercent::try_from(TEST_CLAUDE_PCT).expect("pct")),
        resets_at: None,
    });

    let state = DashboardState::default();
    let mut terminal =
        Terminal::new(TestBackend::new(WIDE_TEST_TERM_WIDTH, TEST_TERM_HEIGHT)).expect("term");
    terminal
        .draw(|frame| state.render(frame, &[account], &[status], now))
        .expect("draw");
    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(rendered.contains("READY"), "{rendered}");
    assert!(rendered.contains("openrouter:50%"), "{rendered}");
    assert!(rendered.contains("budget:$12.50"), "{rendered}");
    assert!(
        rendered.contains("OpenRouter budget $12.50 remaining (monthly)"),
        "{rendered}"
    );
}

#[test]
fn dashboard_indicates_hidden_buckets_and_expands_selected_row() {
    let now = Utc::now();
    let first = AccountConfig::new(
        "claude-first".parse().expect("id"),
        ProviderKind::Claude,
        "First",
    );
    let second = AccountConfig::new(
        "claude-second".parse().expect("id"),
        ProviderKind::Claude,
        "Second",
    );
    let mut second_status = AccountStatus::empty(second.id.clone());
    second_status.last_probed_at = Some(now);
    for bucket in ["default", "haiku", "opus", "sonnet"] {
        second_status.windows.push(QuotaWindow {
            window_name: "weekly".to_owned(),
            bucket: bucket.parse().expect("bucket"),
            remaining: Some(RemainingPercent::try_from(TEST_REMAINING_PCT).expect("pct")),
            resets_at: None,
        });
    }

    let mut state = DashboardState::default();
    let accounts = [first, second];
    let statuses = [second_status];
    let mut terminal =
        Terminal::new(TestBackend::new(WIDE_TEST_TERM_WIDTH, TEST_TERM_HEIGHT)).expect("term");
    terminal
        .draw(|frame| state.render(frame, &accounts, &statuses, now))
        .expect("draw collapsed");
    let collapsed: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(collapsed.contains("(+2 more)"), "{collapsed}");

    state.handle_key(KeyCode::Char('j'), KeyModifiers::NONE, 2);
    terminal
        .draw(|frame| state.render(frame, &accounts, &statuses, now))
        .expect("draw expanded");
    let expanded: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(expanded.contains("opus:47%"), "{expanded}");
    assert!(expanded.contains("sonnet:47%"), "{expanded}");
}

#[test]
fn dashboard_renders_copilot_unlimited_auth_unmeasured_and_agy_shared_pool() {
    let now = Utc::now();
    let copilot = AccountConfig::new(
        "copilot-pro".parse().expect("id"),
        ProviderKind::Copilot,
        "Unlimited",
    );
    let mut copilot_status = AccountStatus::empty(copilot.id.clone());
    copilot_status.last_probed_at = Some(now);
    copilot_status.windows.push(QuotaWindow {
        window_name: "premium-interactions-unlimited".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: None,
        resets_at: None,
    });

    let state = DashboardState::default();
    let mut terminal =
        Terminal::new(TestBackend::new(WIDE_TEST_TERM_WIDTH, TEST_TERM_HEIGHT)).expect("term");
    terminal
        .draw(|frame| state.render(frame, &[copilot], &[copilot_status], now))
        .expect("draw copilot");
    let rendered: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(ratatui::buffer::Cell::symbol)
        .collect();
    assert!(rendered.contains("READY"), "{rendered}");
    assert!(rendered.contains("default:unlimited"), "{rendered}");
    assert!(rendered.contains("unlimited  default"), "{rendered}");
    assert!(rendered.contains("SESS"), "{rendered}");

    let mut auth_only = AccountStatus::empty("codex-auth".parse().expect("id"));
    auth_only.last_probed_at = Some(now);
    auth_only.windows.push(QuotaWindow {
        window_name: "auth".to_owned(),
        bucket: ModelBucket::default_bucket(),
        remaining: None,
        resets_at: None,
    });
    let auth_lines = quota_view_lines(
        Some(ProviderKind::Codex),
        Some(&auth_only),
        now,
        false,
        0,
        &Theme::default(),
    );
    assert!(
        auth_lines[0]
            .to_string()
            .contains("Authenticated, quota unmeasured")
    );

    let mut agy_status = AccountStatus::empty("agy-pool".parse().expect("id"));
    agy_status.last_probed_at = Some(now);
    agy_status.windows.push(QuotaWindow {
        window_name: "weekly".to_owned(),
        bucket: "claude".parse().expect("bucket"),
        remaining: Some(RemainingPercent::try_from(TEST_CLAUDE_PCT).expect("pct")),
        resets_at: None,
    });
    let agy_lines = quota_view_lines(
        Some(ProviderKind::Agy),
        Some(&agy_status),
        now,
        false,
        0,
        &Theme::default(),
    );
    assert!(agy_lines[0].to_string().contains("claude+gpt/weekly"));
}
