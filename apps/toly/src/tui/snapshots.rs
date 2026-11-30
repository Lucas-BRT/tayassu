//! Text snapshots of whole screens. Run with `UPDATE_SNAPSHOTS=1` to rewrite them after
//! an intended change, then review the difference.

use super::accounts::{AccountsData, AccountsEffect, AccountsFrame, AccountsState};
use super::theme::Theme;
use super::view::render_backdrop;
use chrono::{DateTime, TimeDelta, Utc};
use crossterm::event::{KeyCode, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::collections::HashSet;
use std::path::PathBuf;
use toly_core::{
    AccountConfig, AccountId, AccountStatus, CooldownEntry, ProviderKind, QuotaWindow,
    RemainingPercent,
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

fn screen(state: &AccountsState, size: (u16, u16)) -> String {
    let now: DateTime<Utc> = NOW.parse().expect("instant");
    let (accounts, statuses) = fixture(now);
    let data = AccountsData {
        accounts: &accounts,
        statuses: &statuses,
        now,
    };
    render(state, data, None, size)
}

fn render(
    state: &AccountsState,
    data: AccountsData<'_>,
    probed: Option<&HashSet<AccountId>>,
    (columns, rows): (u16, u16),
) -> String {
    let theme = Theme::default();
    let profile = |account: &AccountConfig| {
        format!(
            "~/.local/share/toly/profiles/{}/{}",
            account.provider, account.id
        )
    };
    let mut terminal = Terminal::new(TestBackend::new(columns, rows)).expect("test terminal");
    terminal
        .draw(|frame| {
            if render_backdrop(frame, &theme) {
                AccountsFrame {
                    state,
                    data,
                    theme: &theme,
                    probed,
                    profile: &profile,
                    status: None,
                }
                .render(frame, frame.area());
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
    format!("{}\n", lines.join("\n"))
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

fn press(state: &mut AccountsState, code: KeyCode) -> AccountsEffect {
    let now: DateTime<Utc> = NOW.parse().expect("instant");
    let (accounts, statuses) = fixture(now);
    state.handle_key(
        code,
        KeyModifiers::NONE,
        AccountsData {
            accounts: &accounts,
            statuses: &statuses,
            now,
        },
    )
}

#[test]
fn the_account_list_at_the_minimum_size() {
    assert_snapshot("accounts-list", &screen(&AccountsState::default(), MINIMUM));
}

#[test]
fn the_detail_of_an_account() {
    let mut state = AccountsState::default();
    state.open(Some("claude-work".parse().expect("id")));
    assert_snapshot("accounts-detail", &screen(&state, MINIMUM));
}

#[test]
fn the_progress_of_a_probe() {
    let now: DateTime<Utc> = NOW.parse().expect("instant");
    let (accounts, statuses) = fixture(now);
    let done = HashSet::from([accounts[0].id.clone()]);
    let mut state = AccountsState::default();
    state.show_progress();
    let data = AccountsData {
        accounts: &accounts,
        statuses: &statuses,
        now,
    };
    assert_snapshot(
        "accounts-progress",
        &render(&state, data, Some(&done), MINIMUM),
    );
}

#[test]
fn help_opens_over_the_list_and_escape_only_closes_it() {
    let mut state = AccountsState::default();
    assert_eq!(press(&mut state, KeyCode::Char('?')), AccountsEffect::None);
    assert_snapshot("help", &screen(&state, MINIMUM));
    // Keys behind the help window do nothing.
    assert_eq!(press(&mut state, KeyCode::Char('r')), AccountsEffect::None);
    assert_eq!(press(&mut state, KeyCode::Esc), AccountsEffect::None);
    assert_eq!(
        screen(&state, MINIMUM),
        screen(&AccountsState::default(), MINIMUM)
    );
    assert_eq!(press(&mut state, KeyCode::Esc), AccountsEffect::Back);
}

#[test]
fn a_small_terminal_shows_a_notice() {
    assert_snapshot("too-small", &screen(&AccountsState::default(), TOO_SMALL));
}
