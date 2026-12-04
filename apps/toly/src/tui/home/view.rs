//! Drawing the home inside the 80x24 minimum.

use super::HomeState;
use super::herd::{self, HERD_ROWS, Herd, state_style};
use super::model::{AlertLevel, Entry, HomeModel};
use crate::tui::theme::Theme;
use crate::tui::view::{render_keys, stage};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use std::time::Duration;
use toly_mascot::Mascot;

/// Blank columns left of the prompt and the suggestions.
const INDENT: u16 = 8;
/// Width of a line's label before its detail.
const LABEL_WIDTH: usize = 29;
/// Rows of the prompt box.
const PROMPT_ROWS: u16 = 3;
/// Rows for the answer to a choice or the progress of a probe.
const NOTICE_ROWS: u16 = 2;
/// Rows above the project line at the minimum size, which larger terminals centre.
const STAGE_ROWS: u16 = 19;
/// Rows of the project line, the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 3;
/// Minimum rows needed before drawing top/bottom scroll indicators.
const MIN_INDICATOR_ROWS: usize = 3;

/// Every key of the home.
const HELP_KEYS: &[(&str, &str)] = &[
    ("up down, j k", "choose an action"),
    ("enter", "do the selected action"),
    ("left right, h l", "select an account"),
    ("tab", "search accounts, actions and commands"),
    ("/", "command palette (tab completes)"),
    ("a / i", "add account / import installed CLIs"),
    ("o / r", "run options / probe quotas"),
    ("esc", "close search; back to recommendation"),
    ("? / q / esc", "close this help"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the home is drawn from.
pub(in crate::tui) struct HomeFrame<'a> {
    pub(in crate::tui) state: &'a HomeState,
    pub(in crate::tui) model: &'a HomeModel,
    pub(in crate::tui) theme: &'a Theme,
    pub(in crate::tui) mascot: Mascot,
    /// Where routing is being asked from.
    pub(in crate::tui) project: &'a str,
    /// Progress or result of a probe.
    pub(in crate::tui) status: Option<&'a str>,
    /// Time since the interface opened, which the animations follow.
    pub(in crate::tui) elapsed: Duration,
}

impl HomeFrame<'_> {
    fn herd(&self) -> Herd<'_> {
        Herd {
            members: &self.model.herd,
            selected: self.state.member(self.model),
            scroll: self.state.scroll,
            mascot: self.mascot,
            now: self.elapsed,
        }
    }

    /// How long until the home changes by itself; `None` while the armadillos are hidden.
    pub(in crate::tui) fn next_change(&self) -> Option<Duration> {
        if self.state.typing || self.state.help {
            None
        } else {
            self.herd().next_change()
        }
    }

    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(self.theme.line())
            .title(Span::styled(" toly ", self.theme.heading()))
            .title(Line::raw(format!(" {} ", self.model.summary)).alignment(Alignment::Right));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        // The lines take the rows of the notice while there is nothing to say.
        let notice_rows = if self.state.notice.is_none() && self.status.is_none() {
            0
        } else {
            NOTICE_ROWS
        };
        let [content, bottom] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(BOTTOM_ROWS)]).areas(inner);
        let mut middle = stage(content, STAGE_ROWS);
        if self.state.typing {
            // The prompt stays where the screen starts, and the matches get every row below.
            middle.height = content.bottom().saturating_sub(middle.y);
        }
        let [body, notice] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(notice_rows)]).areas(middle);
        if self.state.typing {
            self.render_search(frame, body);
        } else {
            self.render_rest(frame, body);
        }
        self.render_notice(frame, notice);
        self.render_bottom(frame, bottom);
        if self.state.help {
            render_keys(frame, area, HELP_KEYS, self.theme);
        }
    }

    /// The armadillos, the prompt and the suggestions.
    fn render_rest(&self, frame: &mut Frame<'_>, area: Rect) {
        let [alert, _, sprites, detail, prompt, lines] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(HERD_ROWS),
            Constraint::Length(1),
            Constraint::Length(PROMPT_ROWS),
            Constraint::Min(0),
        ])
        .areas(area);
        let selected = self.state.member(self.model);
        if let Some((level, text)) = self
            .model
            .banner(selected, self.state.account.is_some())
        {
            let (formatted, style) = match level {
                AlertLevel::Danger => (
                    format!("! {text}"),
                    self.theme.danger().add_modifier(Modifier::BOLD),
                ),
                AlertLevel::Warn => (
                    format!("! {text}"),
                    self.theme.warn().add_modifier(Modifier::BOLD),
                ),
                AlertLevel::Notice => (format!("( {text} )"), self.theme.accent()),
                AlertLevel::Info => (format!("( {text} )"), self.theme.muted()),
            };
            frame.render_widget(
                Paragraph::new(Line::styled(formatted, style)).centered(),
                alert,
            );
        }
        self.herd().render(sprites, self.theme, frame.buffer_mut());
        self.render_detail(frame, detail);
        self.render_prompt(frame, prompt);
        self.render_lines(frame, lines, &self.state.lines(self.model), false);
    }

    /// The prompt on top and every match under it.
    fn render_search(&self, frame: &mut Frame<'_>, area: Rect) {
        let [_, prompt, lines] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(PROMPT_ROWS),
            Constraint::Min(0),
        ])
        .areas(area);
        self.render_prompt(frame, prompt);
        let found = self.model.search(&self.state.query);
        if found.is_empty() {
            let nothing = Line::styled("Nothing matches. esc clears.", self.theme.muted());
            frame.render_widget(Paragraph::new(nothing), indented(lines));
        } else {
            // The palette lists only commands, so it needs no section names.
            let sections = !self.state.query.starts_with('/');
            self.render_lines(frame, lines, &found, sections);
        }
    }

    /// The selected account, emphasized and framed by page navigation arrows when paged.
    fn render_detail(&self, frame: &mut Frame<'_>, area: Rect) {
        let selected = self.state.member(self.model);
        let Some(member) = self.model.herd.get(selected) else {
            return;
        };
        let total_pages = herd::pages(self.model.herd.len());
        let page = self.state.scroll.page();
        let before = if page > 0 { "< " } else { "" };
        let after = if page + 1 < total_pages { " >" } else { "" };
        let mut spans = Vec::new();
        if !before.is_empty() {
            spans.push(Span::styled(before, self.theme.heading()));
        }
        spans.push(Span::styled(member.id.to_string(), self.theme.heading()));
        spans.push(Span::styled(" | ", self.theme.muted()));
        spans.push(Span::styled(member.provider.to_string(), self.theme.muted()));
        spans.push(Span::styled(" | ", self.theme.muted()));
        spans.push(Span::styled(
            member.state,
            state_style(member.state, self.theme),
        ));
        if let Some(extra) = &member.detail_extra {
            spans.push(Span::styled(" | ", self.theme.muted()));
            spans.push(Span::styled(extra.clone(), self.theme.ink()));
        }
        if total_pages > 1 {
            spans.push(Span::styled(
                format!("  [{}/{}]", page + 1, total_pages),
                self.theme.muted(),
            ));
        }
        if !after.is_empty() {
            spans.push(Span::styled(after, self.theme.heading()));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)).centered(), area);
    }

    fn render_prompt(&self, frame: &mut Frame<'_>, area: Rect) {
        let boxed = indented(area);
        let mut block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(if self.state.typing {
                self.theme.accent()
            } else {
                self.theme.line()
            });
        if self.state.typing {
            let label = if self.state.query.starts_with('/') {
                " Commands "
            } else {
                " Search "
            };
            block = block.title(Span::styled(label, self.theme.heading()));
        }
        let text = if self.state.typing {
            Line::styled(
                format!("> {}_", self.state.query),
                self.theme.ink().add_modifier(Modifier::BOLD),
            )
        } else {
            Line::styled("> press Tab to search, / for commands", self.theme.muted())
        };
        frame.render_widget(Paragraph::new(text).block(block), boxed);
    }

    /// Draws `entries`, with section names when `sections`, keeping the selection in view and
    /// indicating when more rows exist above or below so no action is silently clipped.
    fn render_lines(&self, frame: &mut Frame<'_>, area: Rect, entries: &[&Entry], sections: bool) {
        // Search results use the whole width; suggestions line up with the prompt.
        let list_area = if self.state.typing {
            Rect::new(
                area.x + 1,
                area.y,
                area.width.saturating_sub(1),
                area.height,
            )
        } else {
            indented(area)
        };
        let list_width = usize::from(list_area.width);
        let mut lines = Vec::new();
        let mut selected_row = 0;
        let mut section = "";
        for (index, entry) in entries.iter().enumerate() {
            if sections && entry.section != section {
                section = entry.section;
                lines.push(Line::styled(format!("  {section}"), self.theme.muted()));
            }
            let selected = index == self.state.selected;
            if selected {
                selected_row = lines.len();
            }
            let marker = if selected { "> " } else { "  " };
            let label: String = entry.label.chars().take(LABEL_WIDTH).collect();
            let prefix = format!("{marker}{label:<LABEL_WIDTH$} ");
            let detail_room = list_width.saturating_sub(prefix.chars().count());
            let detail = truncate(&entry.detail, detail_room);
            if selected {
                let text = format!("{prefix}{detail}");
                let pad = list_width.saturating_sub(text.chars().count());
                lines.push(Line::styled(
                    format!("{text}{}", " ".repeat(pad)),
                    self.theme.selected(),
                ));
            } else {
                lines.push(Line::from(vec![
                    Span::raw(prefix),
                    Span::styled(detail, self.theme.muted()),
                ]));
            }
        }
        let rows = usize::from(list_area.height);
        let shown = windowed_lines(lines, selected_row, rows, self.theme);
        frame.render_widget(Paragraph::new(shown), list_area);
    }

    fn render_notice(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(text) = self.state.notice.as_deref().or(self.status) else {
            return;
        };
        let paragraph = Paragraph::new(Line::styled(text.to_owned(), self.theme.ink()))
            .wrap(Wrap { trim: true });
        let padded = Rect::new(
            area.x + 1,
            area.y,
            area.width.saturating_sub(2),
            area.height,
        );
        frame.render_widget(paragraph, padded);
    }

    fn render_bottom(&self, frame: &mut Frame<'_>, area: Rect) {
        let [project, rule, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        frame.render_widget(
            Paragraph::new(Line::styled(
                format!(" {}", self.project),
                self.theme.muted(),
            )),
            project,
        );
        frame.render_widget(
            Block::default()
                .borders(Borders::TOP)
                .border_style(self.theme.line()),
            rule,
        );
        let enter_verb = self
            .state
            .lines(self.model)
            .get(self.state.selected)
            .map_or("open", |entry| entry.action.enter_label());
        let mut keys = vec![("↑↓", "choose")];
        if self.state.typing {
            keys.push(("enter", enter_verb));
            if self.state.query.starts_with('/') {
                keys.push(("tab", "complete"));
            }
            keys.push(("esc", "close"));
        } else {
            let several = self.model.herd.len() > 1;
            if several {
                keys.push(("←→", "account"));
            }
            keys.push(("enter", enter_verb));
            if !self.model.herd.is_empty() {
                keys.push(("o", "opts"));
            }
            keys.extend([
                ("a", "add"),
                ("i", "import"),
                ("/", "cmd"),
                ("?", "help"),
            ]);
            if !several {
                keys.push(("ctrl+c", "quit"));
            }
        }
        let spans: Vec<_> = keys
            .into_iter()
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

/// Slices `lines` to fit in `rows`, keeping `selected_row` visible and showing how many lines
/// lie above or below when clipped.
fn windowed_lines(
    lines: Vec<Line<'static>>,
    selected_row: usize,
    rows: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let total = lines.len();
    if rows == 0 || total <= rows {
        return lines;
    }
    if rows < MIN_INDICATOR_ROWS {
        let skipped = (selected_row + 1).saturating_sub(rows);
        return lines.into_iter().skip(skipped).take(rows).collect();
    }
    let edge_cap = rows - 1;
    let mut out = Vec::with_capacity(rows);
    if selected_row < edge_cap {
        out.extend(lines.into_iter().take(edge_cap));
        let below = total - edge_cap;
        out.push(Line::styled(
            format!("  ↓ {below} more"),
            theme.muted(),
        ));
    } else if selected_row >= total - edge_cap {
        let start = total - edge_cap;
        out.push(Line::styled(
            format!("  ↑ {start} above"),
            theme.muted(),
        ));
        out.extend(lines.into_iter().skip(start));
    } else {
        let content = rows - 2;
        let start = (selected_row + 1).saturating_sub(content);
        let end = start + content;
        out.push(Line::styled(
            format!("  ↑ {start} above"),
            theme.muted(),
        ));
        out.extend(lines.into_iter().skip(start).take(content));
        out.push(Line::styled(
            format!("  ↓ {} more", total - end),
            theme.muted(),
        ));
    }
    out
}

fn truncate(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() > max_chars && max_chars > 1 {
        let mut out: String = text.chars().take(max_chars - 1).collect();
        out.push('\u{2026}');
        out
    } else {
        text.chars().take(max_chars).collect()
    }
}

/// `area` without the margin on both sides of the prompt.
fn indented(area: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(INDENT),
        area.y,
        area.width.saturating_sub(INDENT * 2),
        area.height,
    )
}
