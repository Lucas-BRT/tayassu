use super::detail::sharing_lines;
use super::*;
use crate::ops::account::NewAccount;
use crate::ops::import::{ImportCandidate, ImportSource};
use crate::tui::quota::{quota_view_lines, summarize_buckets};
use crate::tui::theme::Theme;
use chrono::TimeDelta;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::collections::HashSet;
use toly_core::{
    CooldownEntry, Priority, ProbeFailure, QuotaWindow, RelativeLink, RemainingPercent,
    ShareBetweenAccounts, Sharing,
};

/// Models in the catalog fixture, three pages of them.
const MODELS: usize = QUOTA_PAGE_SIZE * 3;

/// Accounts with their statuses at one instant.
struct World {
    accounts: Vec<AccountConfig>,
    statuses: Vec<AccountStatus>,
    now: DateTime<Utc>,
}

impl World {
    fn new() -> Self {
        Self {
            accounts: Vec::new(),
            statuses: Vec::new(),
            now: Utc::now(),
        }
    }

    fn account(mut self, id: &str, provider: ProviderKind) -> Self {
        let account = AccountConfig::new(
            id.parse().expect("id"),
            provider,
            id.parse().expect("label"),
        );
        let mut status = AccountStatus::empty(account.id.clone());
        status.last_probed_at = Some(self.now);
        self.accounts.push(account);
        self.statuses.push(status);
        self
    }

    fn status(&mut self) -> &mut AccountStatus {
        self.statuses.last_mut().expect("an account")
    }

    fn window(mut self, name: &str, bucket: &str, left: Option<u8>) -> Self {
        self.status().windows.push(QuotaWindow {
            window_name: name.to_owned(),
            bucket: bucket.parse().expect("bucket"),
            remaining: left.map(|left| RemainingPercent::try_from(left).expect("percent")),
            resets_at: None,
        });
        self
    }

    fn data(&self) -> AccountsData<'_> {
        AccountsData {
            accounts: &self.accounts,
            statuses: &self.statuses,
            now: self.now,
        }
    }

    fn press(&self, state: &mut AccountsState, code: KeyCode) -> AccountsEffect {
        state.handle_key(code, KeyModifiers::NONE, self.data())
    }

    fn order(&self, state: &AccountsState) -> Vec<&str> {
        state
            .visible(self.data())
            .into_iter()
            .map(|account| account.id.as_str())
            .collect()
    }

    fn screen(&self, state: &AccountsState, probed: Option<&HashSet<AccountId>>) -> String {
        let theme = Theme::default();
        let profile = |account: &AccountConfig| format!("~/profiles/{}", account.id);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        terminal
            .draw(|frame| {
                AccountsFrame {
                    state,
                    data: self.data(),
                    theme: &theme,
                    probed,
                    profile: &profile,
                    status: None,
                    telemetry: None,
                }
                .render(frame, frame.area());
            })
            .expect("draw");
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(80)
            .map(|row| {
                row.iter()
                    .map(ratatui::buffer::Cell::symbol)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The line of the screen that holds `text`.
    fn line_with(screen: &str, text: &str) -> String {
        screen
            .lines()
            .find(|line| line.contains(text))
            .unwrap_or_else(|| panic!("no `{text}` in:\n{screen}"))
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// A ready account and, with a higher selection priority, one that needs a login.
fn ready_and_logged_out() -> World {
    let mut world = World::new()
        .account("zeta", ProviderKind::Codex)
        .window("300m", "default", Some(47))
        .account("alpha", ProviderKind::Claude);
    world.accounts[0].priority = Priority::new(30);
    world.accounts[1].priority = Priority::new(10);
    world
        .status()
        .set_probe_failure(ProbeFailure::authentication("alpha is not logged in"));
    world
}

#[test]
fn problems_come_first_and_the_view_can_be_sorted_and_filtered() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    assert_eq!(world.order(&state), ["alpha", "zeta"]);
    world.press(&mut state, KeyCode::Char('s'));
    assert_eq!(world.order(&state), ["zeta", "alpha"]);
    world.press(&mut state, KeyCode::Char('s'));
    assert_eq!(world.order(&state), ["alpha", "zeta"]);

    world.press(&mut state, KeyCode::Char('f'));
    assert_eq!(world.order(&state), ["alpha"]);
    let screen = world.screen(&state, None);
    assert!(
        screen.contains("sort: priority   filter: problems"),
        "{screen}"
    );
    assert!(screen.contains("1 failed"), "{screen}");
    assert!(
        screen.contains("Sign-in needed. Press l to run provider login (leaves toly)."),
        "{screen}"
    );
    assert!(
        screen.contains("a add") && screen.contains("i import"),
        "accounts list must visibly advertise add/import even with existing accounts:\n{screen}"
    );
    assert!(!screen.contains("zeta"), "{screen}");

    world.press(&mut state, KeyCode::Char('f'));
    world.press(&mut state, KeyCode::Char('f'));
    world.press(&mut state, KeyCode::Char('p'));
    assert_eq!(world.order(&state), ["alpha"]);
    world.press(&mut state, KeyCode::Char('p'));
    assert_eq!(world.order(&state), ["zeta"]);
    world.press(&mut state, KeyCode::Char('p'));
    assert_eq!(world.order(&state).len(), 2);
}

#[test]
fn the_selection_follows_its_account_when_the_order_changes() {
    let mut world = ready_and_logged_out();
    let mut state = AccountsState::default();
    assert_eq!(world.order(&state), ["alpha", "zeta"]);
    world.press(&mut state, KeyCode::Char('j'));
    // A new login for one and a cooldown for the other swap the rows.
    world.statuses[1].clear_probe_failure();
    let resets_at = world.now + TimeDelta::hours(1);
    world.statuses[0] = AccountStatus::empty(world.accounts[0].id.clone());
    world.statuses[0].set_cooldown(CooldownEntry {
        bucket: ModelBucket::default_bucket(),
        resets_at,
        reason: "probe".to_owned(),
        ran_model: None,
    });
    assert_eq!(world.order(&state), ["zeta", "alpha"]);
    assert_eq!(
        world.press(&mut state, KeyCode::Char('l')),
        AccountsEffect::Login("zeta".parse().expect("id"))
    );
}

#[test]
fn the_columns_hold_the_five_hour_and_weekly_quota_of_each_provider() {
    let world = World::new()
        .account("codex-a", ProviderKind::Codex)
        .window("300m", "default", Some(72))
        .window("10080m", "default", Some(58))
        .account("claude-a", ProviderKind::Claude)
        .window("current session", "default", Some(41))
        .window("current week (all models)", "default", Some(80))
        // A model's own weekly window does not stand for the account's.
        .window("current week (opus only)", "opus", Some(2))
        .account("agy-a", ProviderKind::Agy)
        .window("5h", "gemini", Some(60))
        .window("5h", "claude", Some(10))
        .account("copilot-a", ProviderKind::Copilot)
        .window("premium-interactions-unlimited", "default", None);
    let screen = world.screen(&AccountsState::default(), None);
    for (account, cells) in [
        ("codex-a ", "72% 58%"),
        ("claude-a ", "41% 80%"),
        // Without a default window, the one that limits most is shown.
        ("agy-a ", "10% -"),
        ("copilot-a ", "unlimited -"),
    ] {
        let line = World::line_with(&screen, account);
        assert!(line.contains(cells), "{line}");
    }
}

#[test]
fn a_reading_from_a_failed_probe_is_marked_as_old() {
    let mut world =
        World::new()
            .account("codex-a", ProviderKind::Codex)
            .window("5h", "default", Some(72));
    world
        .status()
        .set_probe_failure(ProbeFailure::other("timed out"));
    let screen = world.screen(&AccountsState::default(), None);
    assert!(World::line_with(&screen, "> codex-a").contains("ERROR ~72%"));
    assert!(screen.contains("Probe error: timed out"), "{screen}");
}

#[test]
fn the_strip_keeps_every_bucket_cooldown_and_budget() {
    let mut world =
        World::new()
            .account("agy-a", ProviderKind::Agy)
            .window("5h", "gemini", Some(47));
    let now = world.now;
    world.status().set_cooldown(CooldownEntry {
        bucket: "claude".parse().expect("bucket"),
        resets_at: now + TimeDelta::minutes(90),
        reason: "probe".to_owned(),
        ran_model: None,
    });
    world.status().key_budget = Some(toly_core::KeyBudget {
        remaining_usd: "12.50".to_owned(),
        reset_interval: None,
    });
    world.status().metrics.push(toly_core::Metric {
        scope: toly_core::MetricScope::Account,
        period: None,
        reading: toly_core::MetricReading::Allowance {
            used: "18.50".to_owned(),
            limit: "25.00".to_owned(),
            resets_at: None,
        },
        role: toly_core::MetricRole::Cap { reached: false },
    });
    let screen = world.screen(&AccountsState::default(), None);
    for text in [
        "gemini:47%",
        "claude:unknown(1h30m)",
        "budget:$12.50",
        "cap:18.50/25.00",
    ] {
        assert!(screen.contains(text), "{text}: {screen}");
    }
    assert_eq!(
        summarize_buckets(world.statuses.first(), now).len(),
        4,
        "nothing is hidden behind a count"
    );

    let mut state = AccountsState::default();
    state.open(Some("agy-a".parse().expect("id")));
    let detail = world.screen(&state, None);
    assert!(
        detail.contains("cooldown claude for 1h30m: probe"),
        "{detail}"
    );
    assert!(detail.contains("5h gemini"), "{detail}");
    assert!(detail.contains("Allowance 18.50 / 25.00"), "{detail}");
}

#[test]
fn quota_bars_show_threshold_colors() {
    let world = World::new()
        .account("a", ProviderKind::Codex)
        .window("weekly", "critical", Some(9))
        .window("weekly", "low", Some(24))
        .window("weekly", "healthy", Some(25));
    let theme = Theme::default();
    let lines = quota_view_lines(None, world.statuses.first(), world.now, false, 0, &theme);
    assert_eq!(lines[0].spans[1].style.fg, theme.danger().fg);
    assert_eq!(lines[1].spans[1].style.fg, theme.warn().fg);
    assert_eq!(lines[2].spans[1].style.fg, theme.leaf().fg);
}

#[test]
fn windows_without_a_reading_say_why() {
    let line = |world: &World| {
        quota_view_lines(
            Some(world.accounts[0].provider),
            world.statuses.first(),
            world.now,
            false,
            0,
            &Theme::default(),
        )[0]
        .to_string()
    };
    let auth_only = World::new()
        .account("codex-auth", ProviderKind::Codex)
        .window("auth", "default", None);
    assert_eq!(line(&auth_only), "Authenticated, quota unmeasured");
    let shared_pool =
        World::new()
            .account("agy-pool", ProviderKind::Agy)
            .window("weekly", "claude", Some(50));
    assert!(line(&shared_pool).starts_with("week claude+gpt"));
    let unlimited = World::new()
        .account("copilot-a", ProviderKind::Copilot)
        .window("premium-interactions-unlimited", "default", None);
    assert!(line(&unlimited).ends_with("unlimited"));
}

#[test]
fn the_detail_pages_quota_and_the_model_catalog() {
    let mut world = World::new()
        .account("open-a", ProviderKind::Opencode)
        .window("auth", "gemini", None);
    for index in 0..MODELS {
        world.status().model_buckets.insert(
            format!("model-{index}").parse().expect("model"),
            "gemini".parse().expect("scope"),
        );
    }
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);
    world.press(&mut state, KeyCode::Char('m'));
    // Paging follows the rows of the last frame, so there is one before each key.
    world.screen(&state, None);
    world.press(&mut state, KeyCode::PageDown);
    let screen = world.screen(&state, None);
    assert!(screen.contains("MODELS: gemini  6-10 of 15"), "{screen}");
    // Paging past the end stays on the last page.
    for _ in 0..5 {
        world.screen(&state, None);
        world.press(&mut state, KeyCode::PageDown);
    }
    assert!(world.screen(&state, None).contains("11-15 of 15"));
}

#[test]
fn keys_enable_disable_log_in_and_probe() {
    let mut world = ready_and_logged_out();
    let alpha: AccountId = "alpha".parse().expect("id");
    let mut state = AccountsState::default();
    assert_eq!(
        world.press(&mut state, KeyCode::Char(' ')),
        AccountsEffect::SetEnabled(alpha.clone(), false)
    );
    assert_eq!(
        world.press(&mut state, KeyCode::Char('r')),
        AccountsEffect::Probe
    );
    world.accounts[1].enabled = false;
    state.open(Some(alpha.clone()));
    assert!(world.screen(&state, None).contains("Enable"));
    // A disabled account cannot be run on.
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert_eq!(
        state.notice.as_deref(),
        Some("Enable the account before running on it.")
    );
    world.press(&mut state, KeyCode::Char('j'));
    world.press(&mut state, KeyCode::Char('j'));
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::SetEnabled(alpha.clone(), true)
    );
    world.press(&mut state, KeyCode::Char('k'));
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::Login(alpha.clone())
    );
    world.accounts[1].enabled = true;
    state.open(Some(alpha.clone()));
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::Run(alpha)
    );
}

#[test]
fn manual_cooldown_clearing_is_gone_and_later_actions_name_their_command() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    assert_eq!(
        world.press(&mut state, KeyCode::Char('c')),
        AccountsEffect::None
    );
}

#[test]
fn escape_goes_back_one_screen_at_a_time() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);
    state.show_progress();
    assert_eq!(world.press(&mut state, KeyCode::Esc), AccountsEffect::None);
    assert!(state.detail.is_some() && !state.progress);
    assert_eq!(world.press(&mut state, KeyCode::Esc), AccountsEffect::None);
    assert!(state.detail.is_none());
    assert_eq!(world.press(&mut state, KeyCode::Esc), AccountsEffect::Back);
}

#[test]
fn a_long_list_scrolls_to_keep_the_selection_in_view() {
    let world = (0..12).fold(World::new(), |world, index| {
        world.account(&format!("account-{index:02}"), ProviderKind::Codex)
    });
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::End);
    let screen = world.screen(&state, None);
    assert!(screen.contains("> account-11"), "{screen}");
    assert!(!screen.contains("account-03 "), "{screen}");
}

#[test]
fn the_detail_says_what_an_account_shares() {
    let account = |provider| {
        AccountConfig::new(
            "a".parse().expect("id"),
            provider,
            "A".parse().expect("label"),
        )
    };
    let mut shared = account(ProviderKind::Claude);
    shared.sharing = Sharing::Allowlist;
    assert_eq!(
        sharing_lines(&shared),
        ["sharing  isolated login: provider login is separate; other tools shared"]
    );
    shared.isolate_tools = true;
    assert!(sharing_lines(&shared)[0].contains("provider login and gh are separate"));
    let mut older = account(ProviderKind::Codex);
    older.sharing = Sharing::Legacy;
    assert!(sharing_lines(&older)[0].contains("legacy profile"));
}

#[test]
fn paging_a_crowded_detail_skips_no_line() {
    const WINDOWS: usize = 12;
    let mut world = World::new().account("agy-a", ProviderKind::Agy);
    for index in 0..WINDOWS {
        world = world.window("weekly", &format!("bucket-{index:02}"), Some(50));
    }
    // Cooldowns and a failure leave fewer rows for the quota.
    let resets_at = world.now + TimeDelta::hours(1);
    for bucket in ["one", "two", "three"] {
        world.status().set_cooldown(CooldownEntry {
            bucket: bucket.parse().expect("bucket"),
            resets_at,
            reason: "probe".to_owned(),
            ran_model: None,
        });
    }
    world
        .status()
        .set_probe_failure(ProbeFailure::other("timed out"));
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);

    let mut seen = HashSet::new();
    let mut pages = Vec::new();
    for _ in 0..WINDOWS {
        let screen = world.screen(&state, None);
        seen.extend((0..WINDOWS).filter(|i| screen.contains(&format!("week bucket-{i:02}"))));
        pages.push(screen);
        world.press(&mut state, KeyCode::PageDown);
    }
    assert_eq!(seen.len(), WINDOWS, "{}", pages[0]);
    // One step back from past the end already shows the page before the last.
    let last = pages.last().expect("a page").clone();
    world.press(&mut state, KeyCode::PageUp);
    assert_ne!(world.screen(&state, None), last);
}

fn typed(world: &World, state: &mut AccountsState, text: &str) {
    for letter in text.chars() {
        assert_eq!(
            world.press(state, KeyCode::Char(letter)),
            AccountsEffect::None
        );
    }
}

#[test]
fn editing_in_the_detail_saves_only_what_changed() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);
    world.press(&mut state, KeyCode::Char('e'));

    // Keys that act on the detail are text while the form is open.
    typed(&world, &mut state, " qejk?");
    let screen = world.screen(&state, None);
    assert_eq!(
        World::line_with(&screen, "label"),
        "│ label [alpha qejk?_] │"
    );
    assert!(screen.contains("enter save"), "{screen}");

    let saved = world.press(&mut state, KeyCode::Enter);
    assert_eq!(
        saved,
        AccountsEffect::Edit(AccountChange {
            account: "alpha".parse().expect("id"),
            label: Some("alpha qejk?".to_owned().parse().expect("label")),
            priority: None,
        })
    );
    assert!(state.edit.is_none() && state.detail.is_some());
}

#[test]
fn an_invalid_priority_keeps_the_form_open_and_escape_discards_it() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);
    world.press(&mut state, KeyCode::Char('e'));
    world.press(&mut state, KeyCode::Tab);
    // The priority opens as 10; letters and a fourth digit are not typed.
    typed(&world, &mut state, "x99");
    assert_eq!(state.edit.as_ref().expect("form").priority, "109");
    world.press(&mut state, KeyCode::Backspace);
    typed(&world, &mut state, "0");
    world.press(&mut state, KeyCode::Backspace);
    typed(&world, &mut state, "0");
    assert_eq!(state.edit.as_ref().expect("form").priority, "100");
    world.press(&mut state, KeyCode::Backspace);
    world.press(&mut state, KeyCode::Backspace);
    world.press(&mut state, KeyCode::Backspace);

    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(state.edit.is_some());
    assert!(state.notice.as_deref().expect("why").contains("0 to 255"));
    typed(&world, &mut state, "999");
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(state.edit.is_some());

    assert_eq!(world.press(&mut state, KeyCode::Esc), AccountsEffect::None);
    assert!(state.edit.is_none() && state.detail.is_some());
    assert_eq!(state.notice, None);
}

#[test]
fn saving_without_a_change_does_nothing_and_a_long_label_keeps_its_end_in_view() {
    let mut world = ready_and_logged_out();
    world.accounts[1].label = format!("{}end", "long ".repeat(30)).parse().expect("label");
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);
    world.press(&mut state, KeyCode::Char('e'));

    assert!(world.screen(&state, None).contains("long end_]"));
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(state.edit.is_none());
}

/// Opens the removal question of the first account.
fn removing(world: &World) -> AccountsState {
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Enter);
    world.press(&mut state, KeyCode::Up);
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::MeasureProfile("alpha".parse().expect("id"))
    );
    state
}

fn removal(purge: bool) -> AccountsEffect {
    AccountsEffect::Remove(Removal {
        account: "alpha".parse().expect("id"),
        purge,
    })
}

#[test]
fn removal_starts_on_cancel_and_the_profile_can_be_kept() {
    let world = ready_and_logged_out();
    let mut state = removing(&world);
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(state.removal.is_none() && state.detail.is_some());

    let mut state = removing(&world);
    world.press(&mut state, KeyCode::Down);
    assert_eq!(world.press(&mut state, KeyCode::Enter), removal(false));
}

#[test]
fn deleting_the_profile_takes_typing_the_account_name() {
    let world = ready_and_logged_out();
    let mut state = removing(&world);
    state.set_profile_size(
        &"alpha".parse().expect("id"),
        FolderSize {
            bytes: 1_572_864,
            partial: true,
        },
    );
    let screen = world.screen(&state, None);
    assert!(screen.contains("at least 1.5 MiB"), "{screen}");
    assert!(screen.contains("~/profiles/alpha"), "{screen}");
    world.press(&mut state, KeyCode::Up);
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(world.screen(&state, None).contains("cannot be undone"));

    // Keys that move or leave elsewhere are part of the name here.
    typed(&world, &mut state, "alphq");
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(
        state
            .notice
            .as_deref()
            .expect("why")
            .contains("Nothing was removed")
    );
    world.press(&mut state, KeyCode::Backspace);
    typed(&world, &mut state, "a");
    assert_eq!(world.press(&mut state, KeyCode::Enter), removal(true));
    assert!(state.removal.is_none());
}

#[test]
fn escape_leaves_the_name_for_the_choices_and_then_the_question() {
    let world = ready_and_logged_out();
    let mut state = removing(&world);
    world.press(&mut state, KeyCode::Up);
    world.press(&mut state, KeyCode::Enter);
    world.press(&mut state, KeyCode::Esc);
    assert!(
        state
            .removal
            .as_ref()
            .is_some_and(|form| form.typed.is_none())
    );
    world.press(&mut state, KeyCode::Esc);
    assert!(state.removal.is_none() && state.detail.is_some());
}

fn press_all(world: &World, state: &mut AccountsState, codes: &[KeyCode]) {
    for code in codes {
        world.press(state, *code);
    }
}

fn added(effect: AccountsEffect) -> Addition {
    match effect {
        AccountsEffect::Add(addition) => addition,
        other => panic!("nothing added: {other:?}"),
    }
}

#[test]
fn choosing_a_provider_and_enter_is_enough_to_add_an_account() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    assert_eq!(
        world.press(&mut state, KeyCode::Char('a')),
        AccountsEffect::PreviewAdd(ProviderKind::Claude, None)
    );
    assert_eq!(
        world.press(&mut state, KeyCode::Right),
        AccountsEffect::PreviewAdd(ProviderKind::Codex, None)
    );

    let addition = added(world.press(&mut state, KeyCode::Enter));

    assert_eq!(
        addition,
        Addition {
            account: NewAccount {
                provider: ProviderKind::Codex,
                id: None,
                label: String::new().parse().expect("label"),
                priority: toly_core::DEFAULT_ACCOUNT_PRIORITY,
                binary: None,
                share: Vec::new(),
                isolate_tools: false,
                isolate_keyring: false,
                share_between_accounts: ShareBetweenAccounts::all(),
                replace_login: false,
            },
            log_in: true,
        }
    );
    // A refused addition leaves the form as it was filled in.
    assert!(state.add.is_some());
    state.added("zeta".parse().expect("id"));
    assert!(state.add.is_none() && state.detail.is_some());
}

#[test]
fn the_form_shows_the_default_name_the_limit_and_a_leftover_profile() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Char('a'));
    // From claude back to opencode.
    world.press(&mut state, KeyCode::Left);
    state.set_add_preview(AddPreview {
        default_id: "opencode-2".parse().expect("id"),
        saved_login: true,
    });

    let screen = world.screen(&state, None);

    assert!(screen.contains("< opencode >"), "{screen}");
    assert!(screen.contains("opencode-2"), "{screen}");
    assert!(screen.contains("limit: system keyring"), "{screen}");
    assert!(
        screen.contains("keep existing (pick another name)"),
        "{screen}"
    );

    // Enter alone does not delete the login; only the choice about it does.
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );
    assert!(
        state
            .notice
            .as_deref()
            .expect("why")
            .contains("login is saved")
    );
    press_all(&world, &mut state, &[KeyCode::Down, KeyCode::Down]);
    world.press(&mut state, KeyCode::Char(' '));
    assert!(
        added(world.press(&mut state, KeyCode::Enter))
            .account
            .replace_login
    );

    // Another name starts over.
    press_all(&world, &mut state, &[KeyCode::Up, KeyCode::Char('x')]);
    assert_eq!(
        state.add.as_ref().expect("form").old_login,
        super::add::OldLogin::Keep
    );
}

#[test]
fn advanced_values_are_typed_in_add_form() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Char('a'));
    world.press(&mut state, KeyCode::Left);
    // name
    world.press(&mut state, KeyCode::Down);
    assert_eq!(
        world.press(&mut state, KeyCode::Char('m')),
        AccountsEffect::PreviewAdd(ProviderKind::Opencode, Some("m".parse().expect("id")))
    );
    // log in, tools, advanced
    press_all(
        &world,
        &mut state,
        &[
            KeyCode::Down,
            KeyCode::Char(' '),
            KeyCode::Down,
            KeyCode::Char(' '),
            KeyCode::Down,
            KeyCode::Char(' '),
            KeyCode::Down,
        ],
    );
    typed(&world, &mut state, "Mine");
    press_all(
        &world,
        &mut state,
        &[KeyCode::Down, KeyCode::Backspace, KeyCode::Backspace],
    );
    typed(&world, &mut state, "7");
    world.press(&mut state, KeyCode::Down);
    typed(&world, &mut state, "mycli");
    world.press(&mut state, KeyCode::Down);
    typed(&world, &mut state, "notes");

    let addition = added(world.press(&mut state, KeyCode::Enter));

    assert!(!addition.log_in);
    assert_eq!(addition.account.binary.as_deref(), Some("mycli"));
    assert_eq!(addition.account.label, "Mine".parse().expect("label"));
    assert_eq!(addition.account.priority, Priority::new(7));
    assert_eq!(
        addition.account.share,
        ["notes"].map(RelativeLink::declared)
    );
    assert!(addition.account.isolate_tools);
}

#[test]
fn a_name_that_cannot_be_used_is_refused_and_escape_closes_the_form() {
    let world = ready_and_logged_out();
    let mut state = AccountsState::default();
    world.press(&mut state, KeyCode::Char('a'));
    world.press(&mut state, KeyCode::Down);
    typed_into_form(&world, &mut state, "no way/");

    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );

    assert!(
        state
            .notice
            .as_deref()
            .expect("why")
            .contains("name cannot be used")
    );
    assert_eq!(world.press(&mut state, KeyCode::Esc), AccountsEffect::None);
    assert!(state.add.is_none() && state.detail.is_none());
}

/// Types where every letter may change the preview.
fn typed_into_form(world: &World, state: &mut AccountsState, text: &str) {
    for letter in text.chars() {
        world.press(state, KeyCode::Char(letter));
    }
}

fn candidate(
    provider: ProviderKind,
    source: ImportSource,
    replaces_login: bool,
) -> ImportCandidate {
    ImportCandidate {
        provider,
        id: format!("{provider}-host").parse().expect("id"),
        source,
        replaces_login,
    }
}

fn importing(world: &World) -> AccountsState {
    let mut state = AccountsState::default();
    assert_eq!(
        world.press(&mut state, KeyCode::Char('i')),
        AccountsEffect::ReadImport
    );
    state.set_import_candidates(vec![
        candidate(ProviderKind::Claude, ImportSource::Files(2), false),
        candidate(ProviderKind::Codex, ImportSource::Files(1), true),
        candidate(ProviderKind::Copilot, ImportSource::Registered, false),
        candidate(ProviderKind::Agy, ImportSource::Nothing, false),
        candidate(ProviderKind::Opencode, ImportSource::Export, false),
    ]);
    state
}

#[test]
fn the_import_list_marks_only_what_brings_a_login_and_replaces_none() {
    let world = ready_and_logged_out();
    let mut state = importing(&world);

    let screen = world.screen(&state, None);

    let line = |text| World::line_with(&screen, text);
    assert!(
        line("claude ").contains("[x] claude found 2 auth files"),
        "{screen}"
    );
    assert!(
        line("codex ").contains("[ ] codex replaces saved toly login"),
        "{screen}"
    );
    assert!(
        line("copilot ").contains("copilot already imported in toly"),
        "{screen}"
    );
    assert!(!line("copilot ").contains('['), "{screen}");
    assert!(line("agy ").contains("[ ] agy no local login"), "{screen}");
    assert!(
        line("opencode ").contains("[x] opencode CLI exports credentials"),
        "{screen}"
    );
    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::Import(vec![ProviderKind::Claude, ProviderKind::Opencode])
    );
    assert!(state.import.is_none());
}

#[test]
fn an_empty_choice_imports_nothing_and_a_registered_one_cannot_be_marked() {
    let world = ready_and_logged_out();
    let mut state = importing(&world);
    world.press(&mut state, KeyCode::Char(' '));
    press_all(&world, &mut state, &[KeyCode::Up, KeyCode::Char(' ')]);
    // Two up from the last line is the registered one.
    press_all(
        &world,
        &mut state,
        &[KeyCode::Up, KeyCode::Up, KeyCode::Char(' ')],
    );

    assert_eq!(
        world.press(&mut state, KeyCode::Enter),
        AccountsEffect::None
    );

    assert!(
        state
            .notice
            .as_deref()
            .expect("why")
            .contains("Mark at least one")
    );
    assert_eq!(world.press(&mut state, KeyCode::Esc), AccountsEffect::None);
    assert!(state.import.is_none());
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn accounts_screen_invariants_hold_for_arbitrary_keys_and_sizes(
        keys in proptest::collection::vec(0usize..10, 0..32),
        viewport_idx in 0usize..2,
    ) {
        use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};

        let world = ready_and_logged_out();
        let mut state = AccountsState::default();
        let palette = [
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Enter,
            KeyCode::Char('t'),
            KeyCode::Char('/'),
            KeyCode::Char('a'),
            KeyCode::Char('i'),
            KeyCode::Char('?'),
            KeyCode::Esc,
            KeyCode::Tab,
        ];
        for idx in keys {
            let _ = world.press(&mut state, palette[idx]);
        }

        let theme = Theme::default();
        let profile = |account: &AccountConfig| format!("~/profiles/{}", account.id);
        let (w, h) = VIEWPORTS[viewport_idx];
        assert_frame_invariants(w, h, &["Accounts"], |frame| {
            AccountsFrame {
                state: &state,
                data: world.data(),
                theme: &theme,
                probed: None,
                profile: &profile,
                status: None,
                telemetry: None,
            }
            .render(frame, frame.area());
        });
    }

    #[test]
    fn accounts_selection_survives_sort_and_refresh_reordering(
        account_count in 2usize..=10,
        moves in 1usize..15,
        sort_presses in 0usize..8,
        flip_health_idx in 0usize..10,
    ) {
        let mut world = World::new();
        for idx in 0..account_count {
            let provider = ProviderKind::ALL[idx % ProviderKind::ALL.len()];
            world = world
                .account(&format!("acc-{idx:02}"), provider)
                .window("5h", "default", Some(u8::try_from((idx * 17) % 100).unwrap_or(50)));
            world.accounts[idx].priority = Priority::new(u8::try_from(100 - idx * 5).unwrap_or(10));
        }
        let mut state = AccountsState::default();
        for _ in 0..moves {
            let _ = world.press(&mut state, KeyCode::Down);
        }
        let chosen = state
            .current(world.data())
            .map(|account| account.id.clone())
            .expect("selected account");

        for _ in 0..sort_presses {
            let _ = world.press(&mut state, KeyCode::Char('s'));
        }
        let target = flip_health_idx % account_count;
        world.statuses[target]
            .set_probe_failure(ProbeFailure::authentication("expired during refresh"));

        let after = state
            .current(world.data())
            .map(|account| account.id.clone())
            .expect("account after refresh");
        proptest::prop_assert_eq!(after, chosen);
    }
}
