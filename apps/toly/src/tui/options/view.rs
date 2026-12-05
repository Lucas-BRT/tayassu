//! The run options and the dry run, inside the 80x24 minimum.

use super::{Field, OptionsData, OptionsState, Target, shell_command};
use crate::run::decision::RunPlan;
use crate::tui::quota::windows_left;
use crate::tui::theme::Theme;
use crate::tui::view::{FRAMED_ROWS, framed, policy_description, put_line, render_keys, stage};
use chrono::{DateTime, Utc};
use ratatui::Frame;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use toly_core::StatusLookup;

/// Columns before the names of the lines.
const MARGIN: usize = 3;
/// Width of the names of the lines.
const LABEL_WIDTH: usize = 14;
/// Columns a value may take.
const VALUE_WIDTH: usize = 59;
/// Rows the cached choice preview may take.
const ACCOUNT_ROWS: usize = 3;
/// Rows the equivalent command may take.
const COMMAND_ROWS: usize = 3;
/// Rows of the dry run above its buttons.
pub(in crate::tui) const DRY_RUN_ROWS: usize = 17;
/// Ellipsis appended when a wrapped block is cut at its row limit.
const CUT: &str = "...";

/// Help entries for the run options screen.
const OPTIONS_KEYS: &[(&str, &str)] = &[
    ("up/down, tab", "move between fields"),
    ("left/right", "change choice, or move text cursor"),
    ("space", "toggle option or cycle choice"),
    ("enter", "next field, toggle, or run button"),
    ("ctrl+u / ctrl+w", "clear arguments / delete word"),
    ("home / end", "jump cursor in arguments"),
    ("? or esc", "close this help"),
    ("q or esc", "back to home"),
    ("ctrl+c", "quit"),
];

/// `text` cut into at most `rows` pieces of [`VALUE_WIDTH`] columns, marking a cut.
fn wrapped(text: &str, rows: usize) -> Vec<String> {
    let mut pieces = pieces(text);
    if pieces.len() > rows {
        pieces.truncate(rows);
        if let Some(last) = pieces.last_mut() {
            let kept = last
                .chars()
                .count()
                .min(VALUE_WIDTH)
                .saturating_sub(CUT.len());
            *last = format!("{}{CUT}", last.chars().take(kept).collect::<String>());
        }
    }
    pieces
}

/// `text` in pieces of [`VALUE_WIDTH`] columns, broken between words where possible.
fn pieces(text: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest: Vec<char> = text.chars().collect();
    while rest.len() > VALUE_WIDTH {
        // A word longer than the column is cut where the column ends.
        let end = rest[..=VALUE_WIDTH]
            .iter()
            .rposition(|&c| c == ' ')
            .filter(|&space| space > 0)
            .unwrap_or(VALUE_WIDTH);
        let tail = rest.split_off(end);
        pieces.push(rest.iter().collect());
        rest = tail.into_iter().skip_while(|&c| c == ' ').collect();
    }
    pieces.push(rest.into_iter().collect());
    pieces
}

/// A name and its value, as spans of one line.
fn named<'a>(name: &str, value: String, style: Style, theme: &Theme) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("{:MARGIN$}{name:<LABEL_WIDTH$}", ""), theme.muted()),
        Span::styled(value, style),
    ])
}

/// The buttons in one line, the `selected` one marked.
fn buttons<'a>(names: &[&str], selected: Option<usize>, theme: &Theme) -> Line<'a> {
    let mut spans = vec![Span::raw(" ".repeat(MARGIN - 2))];
    for (index, name) in names.iter().enumerate() {
        let chosen = selected == Some(index);
        let marker = if chosen { "> " } else { "  " };
        let style = if chosen {
            theme.selected()
        } else {
            theme.ink()
        };
        spans.push(Span::styled(format!("{marker}{name} "), style));
        spans.push(Span::raw("   "));
    }
    Line::from(spans)
}

/// Everything one frame of the options is drawn from.
pub(in crate::tui) struct OptionsFrame<'a> {
    pub(in crate::tui) state: &'a OptionsState,
    pub(in crate::tui) data: OptionsData<'a>,
    pub(in crate::tui) theme: &'a Theme,
    /// What the choices would launch now, or why they would launch nothing.
    pub(in crate::tui) plan: &'a Result<RunPlan, String>,
    /// The policy used when the run names none, and where it comes from.
    pub(in crate::tui) default_policy: &'a str,
    pub(in crate::tui) now: DateTime<Utc>,
}

impl OptionsFrame<'_> {
    fn value(&self, field: Field) -> String {
        let state = self.state;
        if let Some(reason) = state.not_applicable(field) {
            return format!("n/a, {reason}");
        }
        let check = |on: bool| if on { "[x]" } else { "[ ]" };
        match field {
            Field::Agent => self
                .data
                .agents()
                .into_iter()
                .map(|agent| {
                    if agent == state.agent {
                        format!("< {agent} >")
                    } else {
                        agent.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("  "),
            Field::Target => match &state.target {
                Target::Automatic => "< automatic >".to_owned(),
                Target::Account(id) => format!("< account {id} >"),
                Target::Chain(name) => format!("< chain {name} >"),
            },
            Field::Model => state.model.as_ref().map_or_else(
                || "< default >  model quota group".to_owned(),
                |model| format!("< {model} >  model quota group"),
            ),
            Field::Policy => state.policy.map_or_else(
                || format!("< default >  {}", self.default_policy),
                |policy| format!("< {} >  {}", policy.as_str(), policy_description(policy)),
            ),
            Field::Arguments => {
                let room = VALUE_WIDTH - 2;
                let shown = state
                    .arguments
                    .visible_window(room, state.focus == Field::Arguments);
                format!("[{shown:<room$}]")
            }
            Field::Failover => format!(
                "{} start new run on next account if rate-limited",
                check(state.failover)
            ),
            Field::RequireQuota => format!(
                "{} probe live quota before choosing account",
                check(state.require_quota)
            ),
            Field::Launch | Field::DryRun | Field::Cancel => String::new(),
        }
    }

    fn cached_choice(&self) -> (String, Style) {
        match self.plan {
            Ok(plan) => {
                let selection = &plan.decision.selection;
                let id = &selection.account.id;
                let quota = self
                    .data
                    .statuses
                    .status_for(id)
                    .and_then(|status| windows_left(status, &selection.bucket, self.now))
                    .unwrap_or_else(|| "quota unmeasured".to_owned());
                let suffix = if self.state.require_quota {
                    " (re-probed on launch)"
                } else {
                    ""
                };
                (format!("{id}, {quota}{suffix}"), self.theme.ink())
            }
            Err(reason) if self.state.require_quota => (
                format!("will probe live quota first ({reason})"),
                self.theme.muted(),
            ),
            Err(reason) => (reason.clone(), self.theme.warn()),
        }
    }

    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>) {
        let keys = self.state.footer_keys();
        let body = stage(framed(frame, "toly > Run", &keys, self.theme), FRAMED_ROWS);
        let theme = self.theme;
        let lines = [
            (Field::Agent, "Agent"),
            (Field::Target, "Target"),
            (Field::Model, "Quota group"),
            (Field::Policy, "Policy"),
            (Field::Arguments, "Arguments"),
            (Field::Failover, "Failover"),
            (Field::RequireQuota, "Probe quota"),
        ];
        let mut row = 1;
        for (field, name) in lines {
            let style = if self.state.not_applicable(field).is_some() {
                theme.muted()
            } else {
                theme.ink()
            };
            let mut line = named(name, self.value(field), style, theme);
            if self.state.focus == field {
                if let Some(label) = line.spans.first_mut() {
                    label.content = format!(" > {name:<LABEL_WIDTH$}").into();
                }
                line = line.style(theme.selected());
            }
            put_line(frame, body, row, line);
            row += 1;
        }
        row += 1;
        let (account, style) = self.cached_choice();
        for (offset, piece) in wrapped(&account, ACCOUNT_ROWS).into_iter().enumerate() {
            let name = if offset == 0 { "CACHED CHOICE" } else { "" };
            put_line(frame, body, row, named(name, piece, style, theme));
            row += 1;
        }
        row += 1;
        let (command, command_style) = match self.state.request() {
            Ok(request) => (shell_command(&request), theme.leaf()),
            Err(error) => (error, theme.danger()),
        };
        for (offset, piece) in wrapped(&command, COMMAND_ROWS).into_iter().enumerate() {
            let name = if offset == 0 { "SHELL" } else { "" };
            put_line(frame, body, row, named(name, piece, command_style, theme));
            row += 1;
        }
        let selected = [Field::Launch, Field::DryRun, Field::Cancel]
            .iter()
            .position(|&button| button == self.state.focus);
        put_line(
            frame,
            body,
            15,
            buttons(&["Launch", "Dry run", "Cancel"], selected, theme),
        );
        if let Some(notice) = &self.state.notice {
            for (row, piece) in (17..).zip(wrapped(notice, 2)) {
                put_line(frame, body, row, named("", piece, theme.warn(), theme));
            }
        }
        if self.state.help {
            render_keys(frame, frame.area(), OPTIONS_KEYS, theme);
        }
    }
}

/// Everything the dry run says about `plan`, one screen row each.
pub(in crate::tui) fn dry_run_rows(plan: &RunPlan, measures_again: bool) -> Vec<(String, String)> {
    let decision = &plan.decision;
    let selection = &decision.selection;
    let mut facts: Vec<(&str, String)> = vec![
        (
            "ACCOUNT",
            format!(
                "{} ({}, quota group: {})",
                selection.account.id, selection.account.provider, selection.bucket
            ),
        ),
        ("WHY", selection.reason.to_string()),
        (
            "POLICY",
            format!(
                "{} ({})",
                decision.policy,
                policy_description(decision.policy)
            ),
        ),
        (
            "QUOTA",
            if measures_again {
                "cached now; launching probes live quota first".to_owned()
            } else {
                "cached choice from last recorded quota".to_owned()
            },
        ),
    ];
    if let Some(chain) = &decision.chain {
        facts.push(("CHAIN", chain.to_string()));
    }
    if let Some(preferred) = &decision.project_preference {
        facts.push(("PROJECT", format!("prefers {preferred}")));
    }
    if decision.skipped.is_empty() {
        facts.push(("SKIPPED", "none".to_owned()));
    }
    for (index, skipped) in decision.skipped.iter().enumerate() {
        let name = if index == 0 { "SKIPPED" } else { "" };
        facts.push((name, skipped.to_string()));
    }
    facts.push(("EXECUTABLE", plan.executable.display().to_string()));
    if plan.environment.is_empty() {
        facts.push(("ENVIRONMENT", "unchanged".to_owned()));
    }
    for (index, (key, value)) in plan.environment.iter().enumerate() {
        let name = if index == 0 { "ENVIRONMENT" } else { "" };
        facts.push((name, format!("{key}={value}")));
    }
    let arguments = if plan.arguments.is_empty() {
        "none".to_owned()
    } else {
        format!("{:?}", plan.arguments)
    };
    facts.push(("ARGUMENTS", arguments));
    facts
        .into_iter()
        .flat_map(|(name, value)| {
            pieces(&value)
                .into_iter()
                .enumerate()
                .map(move |(index, piece)| {
                    let name = if index == 0 { name } else { "" };
                    (name.to_owned(), piece)
                })
        })
        .collect()
}

/// The dry run of the chosen options.
pub(in crate::tui) struct DryRunFrame<'a> {
    pub(in crate::tui) theme: &'a Theme,
    pub(in crate::tui) rows: &'a [(String, String)],
    /// Rows scrolled past.
    pub(in crate::tui) scroll: usize,
    /// "Back" is selected instead of "Launch".
    pub(in crate::tui) back: bool,
}

impl DryRunFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>) {
        let scrolls = self.rows.len() > DRY_RUN_ROWS;
        let enter_hint = if self.back { "back" } else { "launch" };
        let mut keys = vec![("left/right", "button"), ("enter", enter_hint)];
        if scrolls {
            keys.push(("up/down", "scroll"));
        }
        keys.push(("esc", "back"));
        let body = stage(
            framed(frame, "toly > Run > Dry run", &keys, self.theme),
            FRAMED_ROWS,
        );
        for (row, (name, value)) in (0..).zip(self.rows.iter().skip(self.scroll).take(DRY_RUN_ROWS))
        {
            let line = named(name, value.clone(), self.theme.ink(), self.theme);
            put_line(frame, body, row + 1, line);
        }
        let last = self.scroll + DRY_RUN_ROWS;
        if scrolls {
            let position = format!(
                "{}-{} of {}",
                self.scroll + 1,
                last.min(self.rows.len()),
                self.rows.len()
            );
            put_line(
                frame,
                body,
                0,
                named("", position, self.theme.muted(), self.theme),
            );
        }
        put_line(
            frame,
            body,
            19,
            buttons(
                &["Launch", "Back"],
                Some(usize::from(self.back)),
                self.theme,
            ),
        );
    }
}
