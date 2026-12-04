use super::model::{Action, MAX_SUGGESTIONS};
use super::*;
use crate::run::agents::{AgentRoute, AgentTarget};
use crate::run::decision::{Selection, SelectionReason};
use crate::tui::snapshots::{assert_centred, assert_snapshot};
use crate::tui::testing::rows_drawn;
use crate::tui::theme::Theme;
use crate::tui::view::render_backdrop;
use chrono::{DateTime, TimeDelta, Utc};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::collections::HashSet;
use toly_core::{
    AccountConfig, AccountStatus, CooldownEntry, ModelBucket, ProbeFailure, ProviderKind,
    QuotaWindow, RemainingPercent,
};
use toly_mascot::{ColorMode, Mascot, Motion, Posture};

/// Fixed instant, so that ages and countdowns do not change between runs.
const NOW: &str = "2026-01-15T12:00:00Z";
/// Remaining quota of a comfortable account.
const PLENTY: u8 = 72;
/// Remaining quota that is running out.
const LOW: u8 = 8;
/// Minutes since the fixture accounts were last probed.
const PROBE_AGE_MINUTES: i64 = 12;
/// Duration of a page scroll.
const SCROLL: Duration = Duration::from_millis(320);
/// The project line of the fixtures.
const PROJECT: &str = "~/Projects/demo, main, policy most-quota (project)";

fn now() -> DateTime<Utc> {
    NOW.parse().expect("instant")
}

/// Accounts and what is known about them, from which a home is built.
#[derive(Default)]
struct World {
    accounts: Vec<AccountConfig>,
    statuses: Vec<AccountStatus>,
    routes: Vec<AgentRoute>,
    probed: Option<HashSet<toly_core::AccountId>>,
    update: Option<&'static str>,
}

impl World {
    /// Adds an account connected a day ago, after those already added.
    fn account(mut self, id: &str, provider: ProviderKind) -> Self {
        let mut account = AccountConfig::new(
            id.parse().expect("id"),
            provider,
            id.parse().expect("label"),
        );
        let order = i64::try_from(self.accounts.len()).expect("count");
        account.connected_at = Some(now() - TimeDelta::days(1) + TimeDelta::seconds(order));
        self.statuses.push(AccountStatus::empty(account.id.clone()));
        self.accounts.push(account);
        self
    }

    fn status(&mut self) -> &mut AccountStatus {
        self.statuses.last_mut().expect("an account")
    }

    fn quota(mut self, left: u8) -> Self {
        let status = self.status();
        status.last_probed_at = Some(now() - TimeDelta::minutes(PROBE_AGE_MINUTES));
        for window in ["5h", "weekly"] {
            status.windows.push(QuotaWindow {
                window_name: window.to_owned(),
                bucket: ModelBucket::default_bucket(),
                remaining: Some(RemainingPercent::try_from(left).expect("percent")),
                resets_at: None,
            });
        }
        self
    }

    fn logged_out(mut self) -> Self {
        self.status().last_probe_error = Some(ProbeFailure::authentication("login expired"));
        self
    }

    fn cooling(mut self) -> Self {
        self.status().set_cooldown(CooldownEntry {
            bucket: ModelBucket::default_bucket(),
            resets_at: now() + TimeDelta::hours(1),
            reason: "probe".to_owned(),
            ran_model: None,
        });
        self
    }

    /// Routes `provider` to `account`, or to nothing.
    fn route(mut self, provider: ProviderKind, account: Option<&str>) -> Self {
        let selection = account.map_or_else(
            || Err("no available account".to_owned()),
            |id| {
                let account = self
                    .accounts
                    .iter()
                    .find(|account| account.id.as_str() == id)
                    .expect("routed account")
                    .clone();
                Ok(Selection {
                    account,
                    bucket: ModelBucket::default_bucket(),
                    reason: SelectionReason::Policy,
                })
            },
        );
        self.routes.push(AgentRoute {
            target: AgentTarget::Provider(provider),
            selection,
        });
        self
    }

    fn model(&self) -> HomeModel {
        HomeModel::new(HomeData {
            accounts: &self.accounts,
            statuses: &self.statuses,
            routes: &self.routes,
            probed: self.probed.as_ref(),
            update: self.update,
            now: now(),
        })
    }
}

/// A ready claude account and a logged out codex account.
fn two_accounts() -> World {
    World::default()
        .account("claude-work", ProviderKind::Claude)
        .quota(PLENTY)
        .account("codex-main", ProviderKind::Codex)
        .quota(PLENTY)
        .route(ProviderKind::Claude, Some("claude-work"))
        .route(ProviderKind::Codex, Some("codex-main"))
}

fn many_accounts(count: usize) -> World {
    (0..count)
        .fold(World::default(), |world, index| {
            world
                .account(&format!("claude-{index}"), ProviderKind::Claude)
                .quota(PLENTY)
        })
        .route(ProviderKind::Claude, Some("claude-0"))
}

fn labels(model: &HomeModel) -> Vec<&str> {
    model
        .suggestions
        .iter()
        .map(|entry| entry.label.as_str())
        .collect()
}

fn press(home: &mut HomeState, model: &HomeModel, code: KeyCode) -> HomeEffect {
    home.handle_key(code, KeyModifiers::NONE, model, Duration::ZERO, true)
}

fn type_text(home: &mut HomeState, model: &HomeModel, text: &str) {
    for letter in text.chars() {
        press(home, model, KeyCode::Char(letter));
    }
}

fn screen(home: &HomeState, model: &HomeModel) -> String {
    let theme = Theme::default();
    let lines: Vec<String> = rows_drawn(|frame| {
        assert!(render_backdrop(frame, &theme));
        HomeFrame {
            state: home,
            model,
            theme: &theme,
            mascot: Mascot::new(Motion::Off, ColorMode::TrueColor),
            project: PROJECT,
            status: None,
            elapsed: Duration::ZERO,
        }
        .render(frame, frame.area());
    })
    .into_iter()
    .map(|row| row.trim_end().to_owned())
    .collect();
    format!("{}\n", lines.join("\n"))
}

#[test]
fn enter_runs_the_recommended_agent_when_an_account_is_ready() {
    let model = two_accounts().model();
    assert_eq!(
        labels(&model),
        [
            "Run claude on claude-work",
            "Browse sessions",
            "Run another agent...",
            "Probe quotas",
            "Accounts"
        ]
    );
    assert_eq!(model.suggestions[0].detail, "5h 72% left, week 72% left");
    assert_eq!(
        model.suggestions[1].action,
        Action::Sessions(Some("claude-work".parse().expect("id")))
    );
    assert_eq!(model.suggestions[3].detail, "checked 12m ago");
    assert_eq!(
        press(&mut HomeState::default(), &model, KeyCode::Enter),
        HomeEffect::Run(AgentTarget::Provider(ProviderKind::Claude))
    );
    assert_snapshot("home-ready", &screen(&HomeState::default(), &model));
}

#[test]
fn the_run_line_names_windows_alike_for_every_provider() {
    for names in [
        ["5h", "weekly"],
        ["300m", "10080m"],
        ["current session", "current week (all models)"],
    ] {
        let mut world = two_accounts();
        for (window, name) in world.statuses[0].windows.iter_mut().zip(names) {
            name.clone_into(&mut window.window_name);
        }
        assert_eq!(
            world.model().suggestions[0].detail,
            "5h 72% left, week 72% left",
            "{names:?}"
        );
    }
}

#[test]
fn a_login_follows_the_recommendation_that_still_has_an_account() {
    let world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .quota(PLENTY)
        .account("codex-main", ProviderKind::Codex)
        .logged_out()
        .route(ProviderKind::Claude, Some("claude-work"))
        .route(ProviderKind::Codex, None);
    let model = world.model();
    assert_eq!(
        labels(&model)[..2],
        ["Run claude on claude-work", "Log in to codex-main"]
    );
    assert_eq!(model.summary, "1 ready, 1 needs login");
    assert_eq!(
        model.alert.as_deref(),
        Some("codex-main logged out. One sign-in fixes it.")
    );
    assert_snapshot("home-alert", &screen(&HomeState::default(), &model));
}

#[test]
fn the_fix_is_what_enter_does_when_the_recommended_agent_has_no_account() {
    let world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .logged_out()
        .account("codex-main", ProviderKind::Codex)
        .quota(PLENTY)
        .route(ProviderKind::Claude, None)
        .route(ProviderKind::Codex, Some("codex-main"));
    let model = world.model();
    assert_eq!(
        labels(&model)[..2],
        ["Log in to claude-work", "Run codex on codex-main"]
    );
    assert!(model.suggestions.len() <= MAX_SUGGESTIONS);
    assert_eq!(
        press(&mut HomeState::default(), &model, KeyCode::Enter),
        HomeEffect::Login("claude-work".parse().expect("id"))
    );
}

#[test]
fn without_a_fix_the_next_ready_agent_is_offered() {
    let world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .cooling()
        .account("codex-main", ProviderKind::Codex)
        .quota(PLENTY)
        .route(ProviderKind::Claude, None)
        .route(ProviderKind::Codex, Some("codex-main"));
    assert_eq!(labels(&world.model())[0], "Run codex on codex-main");
}

#[test]
fn with_nothing_ready_the_first_line_is_a_probe() {
    let world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .cooling()
        .route(ProviderKind::Claude, None);
    let model = world.model();
    assert_eq!(
        labels(&model),
        ["Probe quotas", "Browse sessions", "Accounts"]
    );
    assert_eq!(
        model.alert.as_deref(),
        Some("No account is ready right now.")
    );
}

#[test]
fn without_accounts_the_commands_to_get_one_are_shown() {
    let model = World::default().model();
    assert_eq!(model.summary, "no accounts");
    assert_eq!(labels(&model), ["Import installed CLIs", "Add account"]);
    let mut home = HomeState::default();
    assert_snapshot("home-empty", &screen(&home, &model));
    assert_eq!(press(&mut home, &model, KeyCode::Enter), HomeEffect::Import);
}

#[test]
fn the_mascot_says_one_thing_by_priority() {
    let alert = |world: &World| world.model().alert;
    let mut world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .quota(LOW)
        .route(ProviderKind::Claude, Some("claude-work"));
    world.update = Some("9.9.9");
    assert_eq!(
        alert(&world).as_deref(),
        Some("claude-work is running out: 8% left.")
    );

    let mut world = world.account("codex-main", ProviderKind::Codex);
    world.status().last_probe_error = Some(ProbeFailure::other("timed out"));
    assert_eq!(
        alert(&world).as_deref(),
        Some("codex-main: the last probe failed.")
    );

    let world = world.account("agy-a", ProviderKind::Agy).logged_out();
    assert_eq!(
        alert(&world).as_deref(),
        Some("agy-a logged out. One sign-in fixes it.")
    );

    let mut world = two_accounts();
    assert_eq!(alert(&world), None);
    world.update = Some("9.9.9");
    assert_eq!(
        alert(&world).as_deref(),
        Some("toly 9.9.9 is out. Run /update or toly update")
    );
}

#[test]
fn each_enabled_account_is_one_armadillo_from_the_first_connected() {
    let mut world = many_accounts(3);
    world.accounts[1].enabled = false;
    // The file order says nothing about which was connected first.
    world.accounts.reverse();
    let herd = world.model().herd;
    let ids: Vec<_> = herd.iter().map(|member| member.id.as_str()).collect();
    assert_eq!(ids, ["claude-0", "claude-2"]);
    assert_eq!(herd[0].coat, toly_mascot::Coat::natural());
    assert_ne!(herd[1].coat, toly_mascot::Coat::natural());
}

#[test]
fn postures_follow_the_account_and_the_probe() {
    let mut world = World::default()
        .account("claude-a", ProviderKind::Claude)
        .quota(PLENTY)
        .account("claude-b", ProviderKind::Claude)
        .cooling()
        .account("codex-a", ProviderKind::Codex)
        .logged_out()
        .account("codex-b", ProviderKind::Codex)
        .quota(PLENTY);
    world.accounts[3].connected_at = Some(now());
    let postures = |world: &World| {
        world
            .model()
            .herd
            .iter()
            .map(|member| member.posture)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        postures(&world),
        [
            Posture::Open,
            Posture::Ball,
            Posture::Peeking,
            Posture::Rolling
        ]
    );
    // An account trots until the running probe has measured it.
    world.probed = Some(HashSet::from([world.accounts[0].id.clone()]));
    assert_eq!(
        postures(&world),
        [Posture::Open, Posture::Trot, Posture::Trot, Posture::Trot]
    );
}

/// Presses `code` that many times.
fn press_times(home: &mut HomeState, model: &HomeModel, code: KeyCode, times: usize) {
    for _ in 0..times {
        press(home, model, code);
        home.clamp(model, Duration::ZERO);
    }
}

#[test]
fn the_page_follows_the_selection_and_scrolls_when_it_leaves() {
    let model = many_accounts(12).model();
    let mut home = HomeState::default();
    assert_snapshot("home-pages", &screen(&home, &model));

    // The five companions of the first page are reached without turning.
    press_times(&mut home, &model, KeyCode::Char('l'), 5);
    assert_eq!((home.member(&model), home.scroll.page()), (5, 0));
    press(&mut home, &model, KeyCode::Char('l'));
    assert_eq!((home.member(&model), home.scroll.page()), (6, 1));
    let start = home.scroll.offset(Duration::ZERO);
    let middle = home.scroll.offset(SCROLL / 2);
    let end = home.scroll.offset(SCROLL);
    assert_eq!(start, 0);
    // Easing out covers more than half of the way in half of the time.
    assert!(middle > end / 2 && middle < end, "{middle} of {end}");
    assert!(home.scroll.next_frame(SCROLL / 2).is_some());
    assert_eq!(home.scroll.next_frame(SCROLL), None);

    // Going back in the middle of a scroll starts from where it had got to.
    home.handle_key(KeyCode::Left, KeyModifiers::NONE, &model, SCROLL / 2, true);
    assert_eq!(home.scroll.offset(SCROLL / 2), middle);
    assert_eq!(home.scroll.offset(SCROLL * 2), 0);

    // The last account is the end of the row.
    press_times(&mut home, &model, KeyCode::Right, 20);
    assert_eq!((home.member(&model), home.scroll.page()), (11, 2));
    // Drawn once the scroll is over.
    let mut still = HomeState {
        account: home.account.clone(),
        ..HomeState::default()
    };
    still.clamp(&model, Duration::ZERO);
    assert_snapshot("home-selected", &screen(&still, &model));
}

#[test]
fn reduced_motion_turns_the_page_at_once() {
    let model = many_accounts(7).model();
    let mut home = HomeState::default();
    for _ in 0..6 {
        home.handle_key(
            KeyCode::Right,
            KeyModifiers::NONE,
            &model,
            Duration::ZERO,
            false,
        );
    }
    assert_eq!(home.scroll.next_frame(Duration::ZERO), None);
    assert_ne!(home.scroll.offset(Duration::ZERO), 0);
}

#[test]
fn losing_accounts_brings_the_selection_and_the_page_back() {
    let mut home = HomeState::default();
    press_times(&mut home, &many_accounts(7).model(), KeyCode::Right, 6);
    let fewer = many_accounts(2).model();
    home.clamp(&fewer, Duration::ZERO);
    assert_eq!((home.member(&fewer), home.scroll.page()), (0, 0));
}

#[test]
fn the_selection_starts_on_the_recommendation_and_follows_it() {
    let mut world = two_accounts();
    let mut home = HomeState::default();
    assert_eq!(home.member(&world.model()), 0);

    // The recommendation moves while nothing was chosen.
    world.routes.reverse();
    assert_eq!(home.member(&world.model()), 1);

    // Moving away holds the account; coming back follows again.
    let model = world.model();
    press(&mut home, &model, KeyCode::Left);
    assert_eq!(home.account, Some(model.herd[0].id.clone()));
    press(&mut home, &model, KeyCode::Right);
    assert_eq!(home.account, None);
}

#[test]
fn on_the_recommended_account_enter_still_routes_automatically() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    press(&mut home, &model, KeyCode::Right);
    press(&mut home, &model, KeyCode::Left);

    assert_eq!(
        press(&mut home, &model, KeyCode::Enter),
        HomeEffect::Run(AgentTarget::Provider(ProviderKind::Claude))
    );
}

#[test]
fn on_another_account_the_lines_and_the_options_are_about_it() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    press(&mut home, &model, KeyCode::Right);
    let codex: toly_core::AccountId = "codex-main".parse().expect("id");

    let lines: Vec<_> = home.lines(&model).iter().map(|e| e.label.clone()).collect();
    assert_eq!(
        lines,
        [
            "Run codex on codex-main",
            "Continue last session",
            "Account details",
            "Add account",
            "Import installed CLIs",
            "Browse sessions",
            "Run options",
            "Probe quotas",
            "All accounts"
        ]
    );
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('o')),
        HomeEffect::Options(OptionsStart::Account(codex.clone()))
    );
    assert_eq!(
        press(&mut home, &model, KeyCode::Enter),
        HomeEffect::RunOn(codex)
    );

    // Running keeps the selection; escape goes back to the recommendation.
    assert_eq!(home.member(&model), 1);
    press(&mut home, &model, KeyCode::Esc);
    assert_eq!(home.member(&model), 0);
}

#[test]
fn a_logged_out_account_offers_the_login_and_a_cooling_one_says_when_it_is_back() {
    let world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .quota(PLENTY)
        .account("codex-main", ProviderKind::Codex)
        .logged_out()
        .account("agy-lab", ProviderKind::Agy)
        .cooling()
        .route(ProviderKind::Claude, Some("claude-work"));
    let model = world.model();

    assert_eq!(model.herd[1].alert(), Some("needs login"));
    assert_eq!(model.herd[1].detail, "codex-main | codex | needs login");
    assert_eq!(
        model.herd[1].actions[0].action,
        Action::Login("codex-main".parse().expect("id"))
    );
    assert_eq!(
        model.herd[2].detail,
        "agy-lab | agy | cooldown | back in 1h00m"
    );
    assert_eq!(model.herd[0].alert(), None);
}

#[test]
fn vim_keys_choose_and_tab_focuses_search_without_shortcut_collisions() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    press(&mut home, &model, KeyCode::Char('j'));
    assert_eq!(home.selected, 1);
    press(&mut home, &model, KeyCode::Char('k'));
    assert_eq!(home.selected, 0);

    // Random letters in normal mode never start a partial search.
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('c')),
        HomeEffect::None
    );
    assert!(!home.typing);
    assert_eq!(home.query, "");

    // Shortcuts act directly in normal mode.
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('a')),
        HomeEffect::Add
    );
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('i')),
        HomeEffect::Import
    );
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('r')),
        HomeEffect::Probe
    );

    // Tab opens universal search where every letter types cleanly without collisions.
    press(&mut home, &model, KeyCode::Tab);
    type_text(&mut home, &model, "cod");
    assert!(home.typing);
    let found = model.search(&home.query);
    assert_eq!(found[0].label, "codex-main");
    assert!(
        found
            .iter()
            .any(|entry| entry.label.starts_with("Run codex"))
    );
    assert_snapshot("home-search", &screen(&home, &model));
    assert_eq!(
        press(&mut home, &model, KeyCode::Enter),
        HomeEffect::Accounts(Some("codex-main".parse().expect("id")))
    );
    assert!(!home.typing);

    // Shortcut letters (o, a, i, r, h, j, k, l, ?) are plain characters while typing.
    press(&mut home, &model, KeyCode::Tab);
    type_text(&mut home, &model, "oairhjkl?");
    assert_eq!(home.query, "oairhjkl?");
}

#[test]
fn commands_and_aliases_are_searchable_with_and_without_slash() {
    let model = two_accounts().model();
    for (query, expected) in [
        ("/theme", "/settings"),
        ("/prefs", "/settings"),
        ("/exit", "/quit"),
        ("/refresh", "/probe"),
        ("/auth", "/login"),
        ("/copy", "/import"),
        ("theme", "/settings"),
        ("exit", "/quit"),
        ("diagnose", "/doctor"),
    ] {
        let found = model.search(query);
        assert!(
            found.iter().any(|entry| entry.label == expected),
            "query `{query}` should match `{expected}`, got: {:?}",
            found.iter().map(|e| &e.label).collect::<Vec<_>>()
        );
    }
}

#[test]
fn urgent_global_alert_beats_ready_to_roll_and_explicit_account_alert_takes_focus() {
    let world = World::default()
        .account("claude-work", ProviderKind::Claude)
        .quota(PLENTY)
        .account("codex-main", ProviderKind::Codex)
        .logged_out()
        .account("agy-lab", ProviderKind::Agy)
        .cooling()
        .route(ProviderKind::Claude, Some("claude-work"))
        .route(ProviderKind::Codex, None);
    let model = world.model();

    // Default view on ready recommended account still surfaces the urgent login alert.
    let home = HomeState::default();
    let rendered = screen(&home, &model);
    assert!(
        rendered.contains("codex-main logged out. One sign-in fixes it."),
        "urgent login alert must not be shadowed by Ready to roll:\n{rendered}"
    );
    assert!(!rendered.contains("Ready to roll."), "{rendered}");

    // Explicitly moving to cooling agy-lab surfaces agy-lab's own actionable alert.
    let mut selected = HomeState::default();
    press_times(&mut selected, &model, KeyCode::Right, 2);
    let rendered_agy = screen(&selected, &model);
    assert!(
        rendered_agy.contains("Resting — back in 1h00m."),
        "explicitly selected cooling account should show its own alert:\n{rendered_agy}"
    );
}

#[test]
fn home_preserves_selected_action_and_account_intent_across_refresh() {
    let mut world = two_accounts();
    let model = world.model();
    let mut home = HomeState::default();

    // Highlight `Add account` (index 3) on claude-work.
    press_times(&mut home, &model, KeyCode::Down, 3);
    assert_eq!(home.lines(&model)[home.selected].action, Action::Add);

    // Background refresh shifts recommendation to codex-main and logs claude-work out.
    world.routes.reverse();
    world.statuses[0].last_probe_error = Some(ProbeFailure::authentication("expired"));
    let refreshed = world.model();
    home.clamp(&refreshed, Duration::ZERO);

    // User's pinned account (claude-work) and chosen action (Add) stay intact.
    assert_eq!(
        refreshed.herd[home.member(&refreshed)].id.as_str(),
        "claude-work"
    );
    assert_eq!(home.lines(&refreshed)[home.selected].action, Action::Add);

    // Esc explicitly returns to the live recommendation.
    press(&mut home, &refreshed, KeyCode::Esc);
    assert_eq!(
        refreshed.herd[home.member(&refreshed)].id.as_str(),
        "codex-main"
    );
    assert_eq!(home.selected, 0);
}

#[test]
fn home_shows_add_import_and_scroll_indicators_even_with_existing_accounts() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    let initial = screen(&home, &model);
    assert!(initial.contains("Add account"), "{initial}");
    assert!(initial.contains("Import installed CLIs"), "{initial}");
    assert!(
        initial.contains("a add") && initial.contains("i import"),
        "{initial}"
    );
    assert!(initial.contains("↓ 4 more"), "{initial}");

    // Scrolling down keeps selection visible and shows the top indicator.
    press_times(&mut home, &model, KeyCode::Down, 6);
    let scrolled = screen(&home, &model);
    assert!(scrolled.contains("↑ 4 above"), "{scrolled}");
    assert!(scrolled.contains("> Run options"), "{scrolled}");
}

#[test]
fn the_palette_completes_runs_and_names_the_command_for_what_is_missing() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    type_text(&mut home, &model, "/");
    assert_eq!(model.search("/").len(), 17);
    assert_snapshot("home-palette", &screen(&home, &model));

    type_text(&mut home, &model, "setu");
    press(&mut home, &model, KeyCode::Tab);
    assert_eq!(home.query, "/setup");
    assert_eq!(
        press(&mut home, &model, KeyCode::Enter),
        HomeEffect::Maintenance(crate::tui::maintenance::MaintenanceStart::Setup)
    );

    type_text(&mut home, &model, "/uninstall");
    assert_eq!(
        press(&mut home, &model, KeyCode::Enter),
        HomeEffect::Maintenance(crate::tui::maintenance::MaintenanceStart::UninstallPreview)
    );

    type_text(&mut home, &model, "/login");
    assert_eq!(press(&mut home, &model, KeyCode::Enter), HomeEffect::None);
    assert_eq!(home.query, "log in ");
    press(&mut home, &model, KeyCode::Esc);

    type_text(&mut home, &model, "/run");
    press(&mut home, &model, KeyCode::Enter);
    assert_eq!(home.query, "run ");
    assert_eq!(
        press(&mut home, &model, KeyCode::Enter),
        HomeEffect::Run(AgentTarget::Provider(ProviderKind::Claude))
    );

    type_text(&mut home, &model, "/quit");
    assert_eq!(press(&mut home, &model, KeyCode::Enter), HomeEffect::Quit);
}

#[test]
fn every_palette_command_does_something() {
    let model = two_accounts().model();
    for entry in model.search("/") {
        assert!(
            !matches!(entry.action, Action::Explain(_)),
            "{}",
            entry.label
        );
    }
}

#[test]
fn escape_clears_and_only_control_c_quits() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    assert_eq!(press(&mut home, &model, KeyCode::Esc), HomeEffect::None);
    press(&mut home, &model, KeyCode::Tab);
    type_text(&mut home, &model, "j?q");
    assert_eq!(home.query, "j?q");
    press(&mut home, &model, KeyCode::Esc);
    assert!(!home.typing);
    press(&mut home, &model, KeyCode::Char('?'));
    assert!(home.help);
    assert_eq!(press(&mut home, &model, KeyCode::Enter), HomeEffect::None);
    press(&mut home, &model, KeyCode::Esc);
    assert!(!home.help);
    assert_eq!(
        home.handle_key(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL,
            &model,
            Duration::ZERO,
            true
        ),
        HomeEffect::Quit
    );
}

#[test]
fn o_opens_the_options_of_the_selected_run_line_and_is_a_letter_in_the_prompt() {
    let model = two_accounts().model();
    let mut home = HomeState::default();
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('o')),
        HomeEffect::Options(OptionsStart::Agent(AgentTarget::Provider(
            ProviderKind::Claude
        )))
    );

    // On a line that runs nothing, the options start on the recommendation.
    press(&mut home, &model, KeyCode::Up);
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('o')),
        HomeEffect::Options(OptionsStart::Recommended)
    );

    press(&mut home, &model, KeyCode::Tab);
    assert_eq!(
        press(&mut home, &model, KeyCode::Char('o')),
        HomeEffect::None
    );
    assert_eq!(home.query, "o");
}

#[test]
fn the_home_stays_in_the_middle_of_a_large_terminal() {
    for world in [two_accounts(), many_accounts(12), World::default()] {
        let model = world.model();
        let mut searching = HomeState::default();
        press(&mut searching, &model, KeyCode::Tab);
        type_text(&mut searching, &model, "run");
        for home in [HomeState::default(), searching] {
            // A search keeps the prompt where it was and lists below it.
            let rows = if home.typing { 1..5 } else { 1..18 };
            assert_centred(rows, |frame, theme| {
                HomeFrame {
                    state: &home,
                    model: &model,
                    theme,
                    mascot: Mascot::new(Motion::Off, ColorMode::TrueColor),
                    project: PROJECT,
                    status: None,
                    elapsed: Duration::ZERO,
                }
                .render(frame, frame.area());
            });
        }
    }
}

#[test]
fn as_text_only_nothing_stands_in_for_the_armadillos() {
    let model = two_accounts().model();
    let theme = Theme::default();
    let rows = |appearance| -> Vec<String> {
        let mut mascot = Mascot::new(Motion::Off, ColorMode::TrueColor);
        mascot.appearance = appearance;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
        terminal
            .draw(|frame| {
                HomeFrame {
                    state: &HomeState::default(),
                    model: &model,
                    theme: &theme,
                    mascot,
                    project: PROJECT,
                    status: None,
                    elapsed: Duration::ZERO,
                }
                .render(frame, frame.area());
            })
            .expect("draw");
        terminal
            .backend()
            .buffer()
            .content()
            .chunks(80)
            .map(|row| row.iter().map(ratatui::buffer::Cell::symbol).collect())
            .collect()
    };
    let drawn = rows(toly_mascot::Appearance::Armadillo);
    let text = rows(toly_mascot::Appearance::TextOnly);

    // Where the armadillos were is empty, and every other row is as it was.
    let sprite_rows: Vec<usize> = (0..drawn.len())
        .filter(|&at| drawn[at] != text[at])
        .collect();
    assert_ne!(sprite_rows, [] as [usize; 0]);
    for at in sprite_rows {
        let inside: String = text[at].chars().skip(1).take(78).collect();
        assert_eq!(inside.trim(), "", "row {at}");
    }
}

#[test]
fn recommended_account_menu_is_contextual_and_does_not_leak_other_logins() {
    let world = World::default()
        .account("agy-marilia", ProviderKind::Agy)
        .quota(PLENTY)
        .account("claude-kauandavi", ProviderKind::Claude)
        .logged_out()
        .route(ProviderKind::Agy, Some("agy-marilia"))
        .route(ProviderKind::Claude, None);
    let model = world.model();
    let home = HomeState::default();
    let lines: Vec<_> = home.lines(&model).iter().map(|e| e.label.clone()).collect();
    assert!(lines.contains(&"Continue last session".to_owned()));
    assert!(!lines.iter().any(|l| l.contains("claude-kauandavi")));
    assert_eq!(model.herd[0].balloon.as_deref(), Some("Ready to roll."));
    assert_eq!(
        model.herd[1].balloon.as_deref(),
        Some("Sign-in needed. Enter runs provider login.")
    );
}

#[test]
fn detail_falls_back_to_active_window_bucket_instead_of_unmeasured() {
    let mut world = World::default()
        .account("agy-marilia", ProviderKind::Agy)
        .quota(PLENTY)
        .route(ProviderKind::Agy, Some("agy-marilia"));
    let non_default: toly_core::ModelBucket = "gemini-pro".parse().expect("bucket");
    for window in &mut world.statuses[0].windows {
        window.bucket = non_default.clone();
    }
    let model = world.model();
    assert!(!model.herd[0].detail.contains("quota unmeasured"));
    assert!(
        model.herd[0]
            .detail
            .contains("gemini-pro 5h ███░░ 72% left"),
        "detail was: {}",
        model.herd[0].detail
    );
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config::with_cases(24))]

    #[test]
    fn home_screen_invariants_hold_for_arbitrary_keys_and_sizes(
        keys in proptest::collection::vec(0usize..10, 0..32),
        viewport_idx in 0usize..2,
    ) {
        use crate::tui::testing::{VIEWPORTS, assert_frame_invariants};

        let model = two_accounts().model();
        let mut state = HomeState::default();
        let palette = [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::Tab,
            KeyCode::PageDown,
            KeyCode::PageUp,
            KeyCode::Char('/'),
            KeyCode::Char('?'),
            KeyCode::Esc,
        ];
        for idx in keys {
            let _ = press(&mut state, &model, palette[idx]);
        }

        let theme = Theme::default();
        let mascot = Mascot::new(Motion::Off, ColorMode::TrueColor);
        let (w, h) = VIEWPORTS[viewport_idx];
        assert_frame_invariants(w, h, &["toly"], |frame| {
            HomeFrame {
                state: &state,
                model: &model,
                theme: &theme,
                mascot,
                project: PROJECT,
                status: None,
                elapsed: Duration::ZERO,
            }
            .render(frame, frame.area());
        });
    }

    #[test]
    fn normal_mode_has_no_shortcut_search_collisions_and_typing_accepts_every_letter(
        letters in proptest::collection::vec(proptest::char::range('a', 'z'), 1..20),
    ) {
        let model = two_accounts().model();
        let mut normal = HomeState::default();
        for &ch in &letters {
            let _ = press(&mut normal, &model, KeyCode::Char(ch));
            proptest::prop_assert!(!normal.typing);
            proptest::prop_assert!(normal.query.is_empty());
        }

        let mut typing = HomeState::default();
        press(&mut typing, &model, KeyCode::Tab);
        for &ch in &letters {
            let effect = press(&mut typing, &model, KeyCode::Char(ch));
            proptest::prop_assert_eq!(effect, HomeEffect::None);
            proptest::prop_assert!(typing.typing);
        }
        let expected: String = letters.into_iter().collect();
        proptest::prop_assert_eq!(typing.query, expected);
    }

    #[test]
    fn search_never_panics_and_preserves_valid_sections(
        query in "[ -~]{0,24}",
    ) {
        let model = two_accounts().model();
        let results = model.search(&query);
        for entry in results {
            proptest::prop_assert!(matches!(entry.section, "ACCOUNTS" | "ACTIONS" | "COMMANDS"));
            proptest::prop_assert!(!entry.label.is_empty());
        }
    }

    #[test]
    fn intent_and_bounds_survive_arbitrary_refresh_mutations(
        account_count in 2usize..=12,
        right_moves in 0usize..12,
        down_moves in 0usize..10,
        flip_route in proptest::bool::ANY,
        log_out_idx in 0usize..12,
    ) {
        let mut world = many_accounts(account_count);
        let initial = world.model();
        let mut home = HomeState::default();
        press_times(&mut home, &initial, KeyCode::Right, right_moves);
        press_times(&mut home, &initial, KeyCode::Down, down_moves);

        let chosen_account = initial.herd[home.member(&initial)].id.clone();
        let chosen_action = home.selected_action.clone();
        let was_pinned = home.account.is_some();

        if flip_route {
            let last = format!("claude-{}", account_count - 1);
            world.routes.clear();
            world = world.route(ProviderKind::Claude, Some(&last));
        }
        world.statuses[log_out_idx % account_count].last_probe_error =
            Some(ProbeFailure::authentication("expired"));

        let refreshed = world.model();
        home.clamp(&refreshed, Duration::ZERO);

        proptest::prop_assert!(home.member(&refreshed) < refreshed.herd.len());
        proptest::prop_assert!(home.scroll.page() < herd::pages(refreshed.herd.len()));
        if !home.lines(&refreshed).is_empty() {
            proptest::prop_assert!(home.selected < home.lines(&refreshed).len());
        }
        if was_pinned {
            proptest::prop_assert_eq!(
                &refreshed.herd[home.member(&refreshed)].id,
                &chosen_account
            );
        }
        if let Some(wanted) = chosen_action
            && home.lines(&refreshed).iter().any(|e| e.action == wanted)
        {
            proptest::prop_assert_eq!(&home.lines(&refreshed)[home.selected].action, &wanted);
        }
    }

    #[test]
    fn alert_priority_never_lets_ready_to_roll_shadow_urgent_global_alerts(
        has_auth in proptest::bool::ANY,
        has_probe_err in proptest::bool::ANY,
        has_low_quota in proptest::bool::ANY,
        has_update in proptest::bool::ANY,
    ) {
        let mut world = World::default()
            .account("claude-work", ProviderKind::Claude)
            .quota(if has_low_quota { LOW } else { PLENTY })
            .route(ProviderKind::Claude, Some("claude-work"));
        if has_probe_err {
            world = world.account("codex-err", ProviderKind::Codex);
            world.status().last_probe_error = Some(ProbeFailure::other("timeout"));
        }
        if has_auth {
            world = world.account("agy-out", ProviderKind::Agy).logged_out();
        }
        if has_update {
            world.update = Some("9.9.9");
        }
        let model = world.model();
        let (_, text) = model.banner(model.recommended, false).expect("banner");
        if has_auth {
            proptest::prop_assert!(text.contains("logged out"), "got: {text}");
        } else if has_probe_err {
            proptest::prop_assert!(text.contains("probe failed"), "got: {text}");
        } else if has_low_quota {
            proptest::prop_assert!(text.contains("running out"), "got: {text}");
        } else if has_update {
            proptest::prop_assert!(text.contains("9.9.9"), "got: {text}");
        } else {
            proptest::prop_assert_eq!(text, "Ready to roll.");
        }
    }

    #[test]
    fn small_terminal_backdrop_never_panics_for_any_undersized_viewport(
        width in 1u16..80,
        height in 1u16..24,
    ) {
        let theme = Theme::default();
        let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
        terminal
            .draw(|frame| {
                assert!(!render_backdrop(frame, &theme));
            })
            .expect("draw");
    }
}
