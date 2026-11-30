use super::*;
use crate::tui::theme::Theme;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn id(name: &str) -> AccountId {
    name.parse().expect("id")
}

fn view() -> RoutingView {
    let chain = |name: &str, built_in, targets: &[&str]| ChainSummary {
        name: name.to_owned(),
        built_in,
        targets: targets.iter().map(|target| (*target).to_owned()).collect(),
    };
    RoutingView {
        directory: "~/Projects/demo".to_owned(),
        file: "~/Projects/demo/.toly.toml".to_owned(),
        file_exists: true,
        project_policy: None,
        project_chain: Some("coding".to_owned()),
        preferences: vec![Preference {
            provider: ProviderKind::Claude,
            current: Some(id("work")),
            choices: vec![id("work"), id("home")],
        }],
        global_policy: SelectionPolicy::MostQuota,
        chains: vec![
            chain("coding", false, &["codex", "claude:opus"]),
            chain("all-priority", true, &["claude", "codex"]),
            chain("all-quota", true, &[]),
        ],
    }
}

fn opened() -> RoutingState {
    let mut state = RoutingState::default();
    state.open();
    state.show(view());
    state
}

fn press(state: &mut RoutingState, code: KeyCode) -> RoutingEffect {
    state.handle_key(code, KeyModifiers::NONE)
}

fn screen(state: &RoutingState) -> String {
    let theme = Theme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("test terminal");
    terminal
        .draw(|frame| {
            RoutingFrame {
                state,
                theme: &theme,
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
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn the_settings_show_each_value_and_where_the_policy_comes_from() {
    let shown = screen(&opened());

    for line in [
        "[settings] chains",
        "this project ~/Projects/demo",
        "> policy most-quota (global)",
        "chain coding",
        "prefer claude work",
        "every project",
        "global policy most-quota",
        "its comments are lost",
    ] {
        assert!(shown.contains(line), "no `{line}` in:\n{shown}");
    }
}

#[test]
fn a_chooser_starts_on_the_value_in_force_and_saves_only_another_one() {
    let mut state = opened();
    assert_eq!(press(&mut state, KeyCode::Enter), RoutingEffect::None);
    assert!(screen(&state).contains("> the global one (most-quota) (now)"));
    assert_eq!(press(&mut state, KeyCode::Enter), RoutingEffect::None);
    assert!(state.chooser.is_none());

    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Down);
    press(&mut state, KeyCode::Down);
    assert_eq!(
        press(&mut state, KeyCode::Enter),
        RoutingEffect::Save(RoutingChange::ProjectPolicy(Some(
            SelectionPolicy::Priority
        )))
    );

    press(&mut state, KeyCode::Enter);
    press(&mut state, KeyCode::Down);
    assert_eq!(press(&mut state, KeyCode::Esc), RoutingEffect::None);
    assert!(state.chooser.is_none());
}

#[test]
fn every_setting_can_be_changed_and_project_ones_cleared() {
    let mut state = opened();
    let mut pick = |downs: usize, ups: usize| {
        press(&mut state, KeyCode::Enter);
        for _ in 0..ups {
            press(&mut state, KeyCode::Up);
        }
        for _ in 0..downs {
            press(&mut state, KeyCode::Down);
        }
        let effect = press(&mut state, KeyCode::Enter);
        press(&mut state, KeyCode::Down);
        effect
    };

    // The policy follows the global one already; take the next one.
    assert_eq!(
        pick(1, 0),
        RoutingEffect::Save(RoutingChange::ProjectPolicy(Some(
            SelectionPolicy::MostQuota
        )))
    );
    assert_eq!(
        pick(0, 1),
        RoutingEffect::Save(RoutingChange::ProjectChain(None))
    );
    assert_eq!(
        pick(1, 0),
        RoutingEffect::Save(RoutingChange::Preferred(
            ProviderKind::Claude,
            Some(id("home"))
        ))
    );
    assert_eq!(
        pick(2, 0),
        RoutingEffect::Save(RoutingChange::GlobalPolicy(SelectionPolicy::SoonestReset))
    );
}

#[test]
fn the_chains_tab_lists_them_and_changes_nothing() {
    let mut state = opened();
    press(&mut state, KeyCode::Tab);

    let shown = screen(&state);

    for line in [
        "settings [chains]",
        "> coding codex, claude:opus",
        "all-priority built in: claude, codex",
        "all-quota built in: no enabled account",
    ] {
        assert!(shown.contains(line), "no `{line}` in:\n{shown}");
    }
    assert_eq!(press(&mut state, KeyCode::Enter), RoutingEffect::None);
    assert!(state.chooser.is_none());
    assert_eq!(press(&mut state, KeyCode::Esc), RoutingEffect::Back);
}

#[test]
fn more_chains_than_fit_scroll_with_the_selection() {
    let mut many = view();
    many.chains = (0..30)
        .map(|number| ChainSummary {
            name: format!("chain-{number:02}"),
            built_in: false,
            targets: vec!["codex".to_owned()],
        })
        .collect();
    let mut state = RoutingState::default();
    state.show(many);
    press(&mut state, KeyCode::Tab);
    press(&mut state, KeyCode::Up);

    let shown = screen(&state);

    assert!(shown.contains("> chain-29"), "{shown}");
    assert!(!shown.contains("chain-00"), "{shown}");
    assert!(shown.contains("under fallback_chains"), "{shown}");
}

#[test]
fn a_long_list_of_values_scrolls_with_the_cursor() {
    let mut many = view();
    many.preferences[0].choices = (0..30)
        .map(|number| id(&format!("account-{number:02}")))
        .collect();
    many.preferences[0].current = None;
    let mut state = RoutingState::default();
    state.show(many);
    for code in [KeyCode::Down, KeyCode::Down, KeyCode::Enter, KeyCode::Up] {
        press(&mut state, code);
    }

    let shown = screen(&state);

    assert!(shown.contains("> account-29"), "{shown}");
    assert!(shown.contains("prefer claude for this project"), "{shown}");
    assert!(!shown.contains("account-00"), "{shown}");
}

#[test]
fn a_long_path_keeps_its_end_in_view() {
    let mut long = view();
    long.file_exists = false;
    long.file = format!("/{}/demo/.toly.toml", "deep".repeat(30));
    let mut state = RoutingState::default();
    state.show(long);

    let shown = screen(&state);

    assert!(shown.contains("a change creates ..."), "{shown}");
    assert!(shown.contains("deep/demo/.toly.toml"), "{shown}");
}
