//! Drawing the routing screen inside the 80x24 minimum.

use super::{Chooser, RoutingState, RoutingView, Setting, Tab};
use crate::tui::theme::Theme;
use crate::tui::view::{panel, render_keys};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

/// Rows of the answer to a choice.
const NOTICE_ROWS: u16 = 2;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;
/// Columns of the name of a setting.
const NAME_WIDTH: usize = 18;
/// Stands for the start of a path that does not fit.
const CUT: &str = "...";
/// Columns of the name of a chain.
const CHAIN_WIDTH: usize = 16;

/// Every key of the screen.
const KEYS: &[(&str, &str)] = &[
    ("tab, arrows", "switch between settings and chains"),
    ("j k, arrows", "select a line"),
    ("enter", "change the selected setting"),
    ("? or esc", "close this help"),
    ("q or esc", "back"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the routing screen is drawn from.
pub(in crate::tui) struct RoutingFrame<'a> {
    pub(in crate::tui) state: &'a RoutingState,
    pub(in crate::tui) theme: &'a Theme,
}

impl RoutingFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block = panel(" Routing ".to_owned(), true, self.theme).border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [tabs, _, body, notice, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(NOTICE_ROWS),
            Constraint::Length(BOTTOM_ROWS),
        ])
        .areas(inner);
        let padded = |area: Rect| {
            Rect::new(
                area.x + 2,
                area.y,
                area.width.saturating_sub(3),
                area.height,
            )
        };
        frame.render_widget(Paragraph::new(self.tab_line()), padded(tabs));
        let lines = match &self.state.view {
            None => Vec::new(),
            Some(view) => match (&self.state.chooser, self.state.tab) {
                (Some(chooser), _) => self.chooser_lines(view, chooser, usize::from(body.height)),
                (None, Tab::Settings) => self.setting_lines(view, usize::from(padded(body).width)),
                (None, Tab::Chains) => self.chain_lines(view, usize::from(body.height)),
            },
        };
        frame.render_widget(Paragraph::new(lines), padded(body));
        if let Some(text) = &self.state.notice {
            let paragraph = Paragraph::new(Line::styled(text.clone(), self.theme.ink()))
                .wrap(Wrap { trim: true });
            frame.render_widget(paragraph, padded(notice));
        }
        self.render_footer(frame, bottom);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn tab_line(&self) -> Line<'static> {
        let tab = |name: &str, tab: Tab| {
            if self.state.tab == tab {
                Span::styled(format!("[{name}]"), self.theme.heading())
            } else {
                Span::styled(format!(" {name} "), self.theme.muted())
            }
        };
        Line::from(vec![
            tab("settings", Tab::Settings),
            Span::raw("  "),
            tab("chains", Tab::Chains),
        ])
    }

    /// A line with the marker and style of the selection.
    fn choice_line(&self, selected: bool, text: &str) -> Line<'static> {
        let marker = if selected { "> " } else { "  " };
        let line = Line::raw(format!("{marker}{text}"));
        if selected {
            line.style(self.theme.selected())
        } else {
            line
        }
    }

    fn setting_lines(&self, view: &RoutingView, width: usize) -> Vec<Line<'static>> {
        let named = |name: &str, path: &str| {
            let room = width.saturating_sub(name.len());
            format!("{name}{}", ending(path, room))
        };
        let mut lines = vec![
            Line::styled(
                named("this project  ", &view.directory),
                self.theme.heading(),
            ),
            Line::styled(
                named(
                    if view.file_exists {
                        "file  "
                    } else {
                        "a change creates  "
                    },
                    &view.file,
                ),
                self.theme.muted(),
            ),
        ];
        for (at, setting) in view.settings().into_iter().enumerate() {
            if setting == Setting::GlobalPolicy {
                lines.push(Line::raw(""));
                lines.push(Line::styled("every project", self.theme.heading()));
            }
            let (name, value) = described(view, setting);
            lines.push(self.choice_line(
                at == self.state.setting,
                &format!("{name:<NAME_WIDTH$}{value}"),
            ));
        }
        if view.file_exists {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                "A project change rewrites the file, so its comments are lost.",
                self.theme.muted(),
            ));
        }
        lines
    }

    /// The chains around the selected one, as many as `rows` hold with the note.
    fn chain_lines(&self, view: &RoutingView, rows: usize) -> Vec<Line<'static>> {
        let shown = rows.saturating_sub(2).max(1);
        let first = self.state.chain.saturating_sub(shown - 1);
        let mut lines: Vec<_> = view
            .chains
            .iter()
            .enumerate()
            .skip(first)
            .take(shown)
            .map(|(at, chain)| {
                let built_in = if chain.built_in { "built in: " } else { "" };
                let targets = if chain.targets.is_empty() {
                    "no enabled account".to_owned()
                } else {
                    chain.targets.join(", ")
                };
                self.choice_line(
                    at == self.state.chain,
                    &format!("{:<CHAIN_WIDTH$}{built_in}{targets}", chain.name),
                )
            })
            .collect();
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Your own chains are written in config.toml, under fallback_chains.",
            self.theme.muted(),
        ));
        lines
    }

    /// The values around the one under the cursor, as many as `rows` hold with the title.
    fn chooser_lines(
        &self,
        view: &RoutingView,
        chooser: &Chooser,
        rows: usize,
    ) -> Vec<Line<'static>> {
        let shown = rows.saturating_sub(2).max(1);
        let first = chooser.cursor.saturating_sub(shown - 1);
        let (name, _) = described(view, chooser.setting);
        let scope = if chooser.setting == Setting::GlobalPolicy {
            "every project"
        } else {
            "this project"
        };
        let mut lines = vec![
            Line::styled(format!("{name} for {scope}"), self.theme.heading()),
            Line::raw(""),
        ];
        let visible = chooser.choices.iter().enumerate().skip(first).take(shown);
        lines.extend(visible.map(|(at, (label, _))| {
            let now = if at == chooser.current { "  (now)" } else { "" };
            self.choice_line(at == chooser.cursor, &format!("{label}{now}"))
        }));
        lines
    }

    fn render_footer(&self, frame: &mut Frame<'_>, area: Rect) {
        let keys: &[(&str, &str)] = if self.state.chooser.is_some() {
            &[("j/k", "choose"), ("enter", "save"), ("esc", "cancel")]
        } else if self.state.tab == Tab::Settings {
            &[
                ("tab", "chains"),
                ("enter", "change"),
                ("?", "help"),
                ("esc", "back"),
            ]
        } else {
            &[("tab", "settings"), ("?", "help"), ("esc", "back")]
        };
        let [rule, footer] =
            Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
        frame.render_widget(
            Block::default()
                .borders(Borders::TOP)
                .border_style(self.theme.line()),
            rule,
        );
        let spans: Vec<_> = keys
            .iter()
            .flat_map(|(key, action)| {
                [
                    Span::styled(format!(" {key} "), self.theme.heading()),
                    Span::raw(format!("{action} ")),
                ]
            })
            .collect();
        frame.render_widget(Paragraph::new(Line::from(spans)), footer);
    }
}

/// `path` in `width` columns: its end, which says the most, with dots for the rest.
fn ending(path: &str, width: usize) -> String {
    let length = path.chars().count();
    if length <= width {
        return path.to_owned();
    }
    let kept = width.saturating_sub(CUT.len());
    let tail: String = path.chars().skip(length - kept.min(length)).collect();
    format!("{CUT}{tail}")
}

/// The name of a setting and the value it has now.
fn described(view: &RoutingView, setting: Setting) -> (String, String) {
    match setting {
        Setting::ProjectPolicy => (
            "policy".to_owned(),
            view.project_policy.map_or_else(
                || format!("{}  (global)", view.global_policy),
                |policy| format!("{policy}  (project)"),
            ),
        ),
        Setting::ProjectChain => (
            "chain".to_owned(),
            view.project_chain
                .clone()
                .unwrap_or_else(|| "none".to_owned()),
        ),
        Setting::Preferred(at) => {
            view.preferences
                .get(at)
                .map_or_else(Default::default, |preference| {
                    (
                        format!("prefer {}", preference.provider),
                        preference
                            .current
                            .as_ref()
                            .map_or_else(|| "none".to_owned(), ToString::to_string),
                    )
                })
        }
        Setting::GlobalPolicy => ("global policy".to_owned(), view.global_policy.to_string()),
    }
}
