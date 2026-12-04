//! Drawing the routing screen inside the 80x24 minimum.

use super::editor::ChainEditor;
use super::{Chooser, RoutingState, RoutingView, Setting, Tab};
use crate::tui::theme::Theme;
use crate::tui::view::{
    choice_line, padded, panel, policy_description, render_footer, render_keys, scroll_offset,
    truncate_start,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

/// Rows of the answer to a choice.
const NOTICE_ROWS: u16 = 2;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;
/// Columns of the name of a setting.
const NAME_WIDTH: usize = 18;
/// Columns of the name of a chain.
const CHAIN_WIDTH: usize = 16;
/// Maximum columns shown for the chain name text field.
const CHAIN_NAME_INPUT_WIDTH: usize = 36;
/// Reserved header/footer rows inside the chains tab list.
const CHAIN_LIST_CHROME_ROWS: usize = 4;
/// Reserved header rows inside the chooser list.
const CHOOSER_CHROME_ROWS: usize = 3;

/// Every key of the screen.
const KEYS: &[(&str, &str)] = &[
    ("tab, h/l, arrows", "switch between settings and chains"),
    ("j k, arrows", "select a line"),
    ("home / end", "jump to first / last row"),
    ("enter", "edit selected setting or custom chain"),
    ("n / d", "new global chain / delete custom chain"),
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
        frame.render_widget(Paragraph::new(self.tab_line()), padded(tabs));
        let lines = match &self.state.view {
            None => Vec::new(),
            Some(view) if self.state.editor.is_some() || self.state.deletion.is_some() => {
                self.overlay_lines(view, usize::from(body.height))
            }
            Some(view) => match (&self.state.chooser, self.state.tab) {
                (Some(chooser), _) => self.chooser_lines(
                    view,
                    chooser,
                    usize::from(body.height),
                    usize::from(padded(body).width),
                ),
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

    fn setting_lines(&self, view: &RoutingView, width: usize) -> Vec<Line<'static>> {
        let named = |name: &str, path: &str| {
            let room = width.saturating_sub(name.len());
            format!("{name}{}", truncate_start(path, room))
        };
        let mut lines = vec![
            Line::styled(
                named("PROJECT (this folder)  ", &view.directory),
                self.theme.heading(),
            ),
            Line::styled(
                named(
                    if view.file_exists {
                        "writes .toly.toml: "
                    } else {
                        "creates .toly.toml: "
                    },
                    &view.file,
                ),
                self.theme.muted(),
            ),
        ];
        for (at, setting) in view.settings().into_iter().enumerate() {
            if setting == Setting::GlobalPolicy {
                lines.push(Line::raw(""));
                lines.push(Line::styled(
                    "GLOBAL (every project · config.toml)",
                    self.theme.heading(),
                ));
            }
            let (name, value) = described(view, setting);
            lines.push(choice_line(
                self.theme,
                at == self.state.setting,
                &format!("{name:<NAME_WIDTH$}{value}"),
            ));
        }
        if view.file_exists {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                "Project edits rewrite .toly.toml; comments in it are not kept.",
                self.theme.muted(),
            ));
        }
        lines
    }

    /// The chains around the selected one, as many as `rows` hold with the header and note.
    fn chain_lines(&self, view: &RoutingView, rows: usize) -> Vec<Line<'static>> {
        let shown = rows.saturating_sub(CHAIN_LIST_CHROME_ROWS).max(1);
        let first = scroll_offset(self.state.chain, shown);
        let mut lines = vec![
            Line::styled(
                "GLOBAL (every project · config.toml fallback_chains)",
                self.theme.heading(),
            ),
            Line::raw(""),
        ];
        lines.extend(
            view.chains
                .iter()
                .enumerate()
                .skip(first)
                .take(shown)
                .map(|(at, chain)| {
                    let built_in = if chain.built_in {
                        "built-in (read-only): "
                    } else {
                        ""
                    };
                    let targets = if chain.targets.is_empty() {
                        "no enabled account".to_owned()
                    } else {
                        chain.targets.join(", ")
                    };
                    choice_line(
                        self.theme,
                        at == self.state.chain,
                        &format!("{:<CHAIN_WIDTH$}{built_in}{targets}", chain.name),
                    )
                }),
        );
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            "Custom chain edits write global config.toml and affect every project.",
            self.theme.muted(),
        ));
        lines
    }

    /// The chain editor or the question about deleting a chain, in place of the tabs.
    fn overlay_lines(&self, view: &RoutingView, rows: usize) -> Vec<Line<'static>> {
        if let Some(editor) = &self.state.editor {
            return self.editor_lines(editor, rows);
        }
        let Some((name, delete)) = &self.state.deletion else {
            return Vec::new();
        };
        let mut lines = vec![
            Line::styled(
                format!("Delete global chain: {name}  (config.toml)"),
                self.theme.heading(),
            ),
            Line::raw(""),
        ];
        if view.project_chain.as_ref() == Some(name) {
            lines.push(Line::styled(
                "This project uses it, so its runs will fail until you change that.",
                self.theme.danger(),
            ));
        }
        lines.push(Line::styled(
            "Removes this chain from global config.toml; other projects using it are not checked.",
            self.theme.muted(),
        ));
        lines.push(Line::raw(""));
        lines.push(choice_line(self.theme, !delete, "Cancel"));
        lines.push(choice_line(
            self.theme,
            *delete,
            "Delete global chain from config.toml",
        ));
        lines
    }

    fn editor_lines(&self, editor: &ChainEditor, rows: usize) -> Vec<Line<'static>> {
        let title = if editor.new {
            "New global chain (config.toml)"
        } else {
            "Edit global chain (config.toml)"
        };
        if editor.naming {
            let shown = editor.name.visible_window(CHAIN_NAME_INPUT_WIDTH, true);
            return vec![
                Line::styled(title, self.theme.heading()),
                Line::styled(
                    "Global edit: saved under fallback_chains in config.toml.",
                    self.theme.muted(),
                ),
                Line::raw(""),
                Line::raw(format!("name  [{shown}]")).style(self.theme.selected()),
            ];
        }
        let mut lines = vec![
            Line::styled(
                format!("{title}: {}", editor.name.as_str()),
                self.theme.heading(),
            ),
            Line::raw(""),
        ];
        let shown = rows.saturating_sub(lines.len()).max(1);
        if let Some(cursor) = editor.adding {
            lines[1] = Line::styled("Add a target (global chain)", self.theme.muted());
            let first = scroll_offset(cursor, shown);
            lines.extend(
                editor
                    .addable()
                    .into_iter()
                    .enumerate()
                    .skip(first)
                    .take(shown)
                    .map(|(at, target)| choice_line(self.theme, at == cursor, target)),
            );
        } else if editor.targets.is_empty() {
            lines.push(Line::raw("No target yet. Press a to add one."));
        } else {
            let first = scroll_offset(editor.cursor, shown);
            lines.extend(
                editor
                    .targets
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take(shown)
                    .map(|(at, target)| {
                        choice_line(
                            self.theme,
                            at == editor.cursor,
                            &format!("{}  {target}", at + 1),
                        )
                    }),
            );
        }
        lines
    }

    /// The values around the one under the cursor, as many as `rows` hold with the title.
    fn chooser_lines(
        &self,
        view: &RoutingView,
        chooser: &Chooser,
        rows: usize,
        width: usize,
    ) -> Vec<Line<'static>> {
        let shown = rows.saturating_sub(CHOOSER_CHROME_ROWS).max(1);
        let first = scroll_offset(chooser.cursor, shown);
        let (name, _) = described(view, chooser.setting);
        let (scope_heading, target_note) = if chooser.setting.is_global() {
            (
                format!("{name} · GLOBAL (every project)"),
                "Global edit: writes config.toml for every project.".to_owned(),
            )
        } else {
            let verb = if view.file_exists {
                "Project edit: writes "
            } else {
                "Project edit: creates "
            };
            let room = width.saturating_sub(verb.len());
            (
                format!("{name} · PROJECT (this folder)"),
                format!("{verb}{}", truncate_start(&view.file, room)),
            )
        };
        let mut lines = vec![
            Line::styled(scope_heading, self.theme.heading()),
            Line::styled(target_note, self.theme.muted()),
            Line::raw(""),
        ];
        let visible = chooser.choices.iter().enumerate().skip(first).take(shown);
        lines.extend(visible.map(|(at, (label, _))| {
            let now = if at == chooser.current { "  (now)" } else { "" };
            choice_line(self.theme, at == chooser.cursor, &format!("{label}{now}"))
        }));
        lines
    }

    fn render_footer(&self, frame: &mut Frame<'_>, area: Rect) {
        let editor_keys = self.state.editor.as_ref().map(|editor| {
            let keys: &[(&str, &str)] = if editor.naming {
                &[
                    ("type", "name"),
                    ("ctrl+u", "clear"),
                    ("enter", "next"),
                    ("esc", "discard"),
                ]
            } else if editor.adding.is_some() {
                &[("j/k", "choose"), ("enter", "add"), ("esc", "cancel")]
            } else {
                &[
                    ("a", "add"),
                    ("d", "remove"),
                    ("K/J", "move"),
                    ("enter", "save global"),
                    ("esc", "discard"),
                ]
            };
            keys
        });
        let keys: &[(&str, &str)] = if let Some(keys) = editor_keys {
            keys
        } else if let Some((_, delete)) = self.state.deletion {
            if delete {
                &[
                    ("j/k", "choose"),
                    ("enter", "delete global"),
                    ("esc", "cancel"),
                ]
            } else {
                &[("j/k", "choose"), ("enter", "cancel"), ("esc", "cancel")]
            }
        } else if let Some(chooser) = &self.state.chooser {
            if chooser.setting.is_global() {
                &[
                    ("j/k", "choose"),
                    ("enter", "save global"),
                    ("esc", "cancel"),
                ]
            } else {
                &[
                    ("j/k", "choose"),
                    ("enter", "save project"),
                    ("esc", "cancel"),
                ]
            }
        } else if self.state.tab == Tab::Settings {
            &[
                ("tab", "chains"),
                ("enter", "change"),
                ("?", "help"),
                ("esc", "back"),
            ]
        } else {
            &[
                ("tab", "settings"),
                ("enter", "edit"),
                ("n", "new global"),
                ("d", "delete"),
                ("?", "help"),
                ("esc", "back"),
            ]
        };
        render_footer(frame, area, keys, self.theme);
    }
}

/// The name of a setting and the value it has now.
fn described(view: &RoutingView, setting: Setting) -> (String, String) {
    match setting {
        Setting::ProjectPolicy => (
            "policy".to_owned(),
            view.project_policy.map_or_else(
                || format!("{}  (from global)", view.global_policy),
                |policy| format!("{policy}  (project override)"),
            ),
        ),
        Setting::ProjectChain => (
            "chain".to_owned(),
            view.project_chain
                .as_ref()
                .map_or_else(|| "none".to_owned(), ToString::to_string),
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
        Setting::GlobalPolicy => (
            "global policy".to_owned(),
            format!(
                "{} — {}",
                view.global_policy,
                policy_description(view.global_policy)
            ),
        ),
    }
}
