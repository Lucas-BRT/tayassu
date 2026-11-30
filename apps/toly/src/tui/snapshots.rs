//! Text snapshots of whole screens. Run with `UPDATE_SNAPSHOTS=1` to rewrite them after
//! an intended change, then review the difference.

use super::state::{DashAction, DashboardState};
use super::view::render_backdrop;
use chrono::{DateTime, TimeDelta, Utc};
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::path::PathBuf;
use toly_core::{
    AccountConfig, AccountStatus, CooldownEntry, ProviderKind, QuotaWindow, RemainingPercent,
};

/// The minimum size of the interface.
const MINIMUM: (u16, u16) = (80, 24);
/// A terminal one column and one row short of the minimum.
const TOO_SMALL: (u16, u16) = (79, 23);
/// Fixed instant, so that clocks and countdowns do not change between runs.
const NOW: &str = "2026-01-15T12:00:00Z";
/// Remaining quota of the ready fixture account.
const REMAINING: u8 = 47;
/// Minutes left in the fixture cooldown.
const COOLDOWN_MINUTES: i64 = 90;

fn fixture(now: DateTime<Utc>) -> (Vec<AccountConfig>, Vec<AccountStatus>) {
    let account = |id: &str, provider, label: &str| {
        AccountConfig::new(id.parse().expect("id"), provider, label)
    };
    let accounts = vec![
        account("claude-work", ProviderKind::Claude, "Work"),
        account("codex-home", ProviderKind::Codex, "Home"),
    ];
    let mut ready = AccountStatus::empty(accounts[0].id.clone());
    ready.last_probed_at = Some(now);
    ready.windows.push(QuotaWindow {
        window_name: "5h".to_owned(),
        bucket: "default".parse().expect("bucket"),
        remaining: Some(RemainingPercent::try_from(REMAINING).expect("percent")),
        resets_at: None,
    });
    let mut cooling = AccountStatus::empty(accounts[1].id.clone());
    cooling.set_cooldown(CooldownEntry {
        bucket: "default".parse().expect("bucket"),
        resets_at: now + TimeDelta::minutes(COOLDOWN_MINUTES),
        reason: "probe".to_owned(),
    });
    (accounts, vec![ready, cooling])
}

fn screen(ui: &DashboardState, (columns, rows): (u16, u16)) -> String {
    let now: DateTime<Utc> = NOW.parse().expect("instant");
    let (accounts, statuses) = fixture(now);
    let mut terminal = Terminal::new(TestBackend::new(columns, rows)).expect("test terminal");
    terminal
        .draw(|frame| {
            if render_backdrop(frame, &ui.theme) {
                ui.render_accounts(frame, &accounts, &statuses, now);
            }
        })
        .expect("draw");
    let buffer = terminal.backend().buffer();
    let lines: Vec<String> = buffer
        .content()
        .chunks(usize::from(columns))
        .map(|row| {
            let line: String = row.iter().map(ratatui::buffer::Cell::symbol).collect();
            line.trim_end().to_owned()
        })
        .collect();
    // The version changes with every release.
    format!("{}\n", lines.join("\n")).replace(concat!("v", env!("CARGO_PKG_VERSION")), "vX.Y.Z")
}

pub(super) fn assert_snapshot(name: &str, actual: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/tui/snapshots")
        .join(format!("{name}.txt"));
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, actual).expect("write snapshot");
    }
    let expected = std::fs::read_to_string(&path).expect("read snapshot");
    assert_eq!(actual, expected, "snapshot {name} changed");
}

fn press(ui: &mut DashboardState, code: KeyCode) -> DashAction {
    ui.handle_key(code, KeyModifiers::NONE, 2)
}

#[test]
fn dashboard_at_the_minimum_size() {
    assert_snapshot("dashboard", &screen(&DashboardState::default(), MINIMUM));
}

#[test]
fn help_opens_over_the_dashboard_and_escape_only_closes_it() {
    let mut ui = DashboardState::default();
    assert_eq!(press(&mut ui, KeyCode::Char('?')), DashAction::None);
    assert_snapshot("help", &screen(&ui, MINIMUM));
    // Keys behind the help window do nothing.
    assert_eq!(press(&mut ui, KeyCode::Char('r')), DashAction::None);
    assert_eq!(press(&mut ui, KeyCode::Esc), DashAction::None);
    assert_eq!(
        screen(&ui, MINIMUM),
        screen(&DashboardState::default(), MINIMUM)
    );
    assert_eq!(press(&mut ui, KeyCode::Esc), DashAction::Back);
}

#[test]
fn a_small_terminal_shows_a_notice() {
    assert_snapshot("too-small", &screen(&DashboardState::default(), TOO_SMALL));
}
