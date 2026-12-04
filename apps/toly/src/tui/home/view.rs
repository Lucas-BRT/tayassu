//! Drawing the home inside the 80x24 minimum.

use super::HomeState;
use super::herd::{self, HERD_ROWS, Herd};
use super::model::{Entry, HomeModel};
use crate::tui::theme::Theme;
use crate::tui::view::{render_keys, stage};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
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

/// Every key of the home.
const HELP_KEYS: &[(&str, &str)] = &[
    ("up down, j k", "choose"),
    ("enter", "do the selected line"),
    ("o", "run options"),
    ("left right, h l", "select an account"),
    ("/", "commands"),
    ("any text", "search accounts and actions"),
    ("tab", "focus the prompt, complete a command"),
    ("esc", "clear; back to the recommendation"),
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
        let balloon_text = self
            .model
            .herd
            .get(self.state.member(self.model))
            .and_then(|member| member.balloon.as_deref())
            .or(self.model.alert.as_deref());
        if let Some(text) = balloon_text {
            let balloon = Line::styled(format!("( {text} )"), self.theme.accent());
            frame.render_widget(Paragraph::new(balloon).centered(), alert);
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

    /// The selected account, between arrows that say which way more pages are.
    fn render_detail(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(member) = self.model.herd.get(self.state.member(self.model)) else {
            return;
        };
        let page = self.state.scroll.page();
        let before = if page > 0 { "< " } else { "  " };
        let after = if page + 1 < herd::pages(self.model.herd.len()) {
            " >"
        } else {
            "  "
        };
        let line = Line::from(vec![
            Span::styled(before, self.theme.heading()),
            Span::styled(member.detail.clone(), self.theme.ink()),
            Span::styled(after, self.theme.heading()),
        ]);
        frame.render_widget(Paragraph::new(line).centered(), area);
    }

    fn render_prompt(&self, frame: &mut Frame<'_>, area: Rect) {
        let boxed = indented(area);
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(if self.state.typing {
                self.theme.accent()
            } else {
                self.theme.line()
            });
        let text = if self.state.typing {
            Line::raw(format!("> {}_", self.state.query))
        } else {
            Line::styled("> type to search, / for commands", self.theme.muted())
        };
        frame.render_widget(Paragraph::new(text).block(block), boxed);
    }

    /// Draws `entries`, with section names when `sections`, keeping the selection in view.
    fn render_lines(&self, frame: &mut Frame<'_>, area: Rect, entries: &[&Entry], sections: bool) {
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
            let line = Line::from(vec![
                Span::raw(format!("{marker}{label:<LABEL_WIDTH$} ")),
                Span::styled(entry.detail.clone(), self.theme.muted()),
            ]);
            lines.push(if selected {
                line.style(self.theme.selected())
            } else {
                line
            });
        }
        let rows = usize::from(area.height);
        let skipped = (selected_row + 1).saturating_sub(rows);
        let shown: Vec<_> = lines.into_iter().skip(skipped).collect();
        // Search results use the whole width; suggestions line up with the prompt.
        let area = if self.state.typing {
            Rect::new(
                area.x + 1,
                area.y,
                area.width.saturating_sub(1),
                area.height,
            )
        } else {
            indented(area)
        };
        frame.render_widget(Paragraph::new(shown), area);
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
        let mut keys = vec![("up/down", "choose")];
        if self.state.typing {
            keys.push(("enter", "open"));
            if self.state.query.starts_with('/') {
                keys.push(("tab", "complete"));
            }
            keys.push(("esc", "close"));
        } else {
            // The prompt names the commands, and the help how to quit.
            let several = self.model.herd.len() > 1;
            if several {
                keys.push(("left/right", "account"));
            }
            keys.extend([("enter", "run"), ("o", "options")]);
            if !several {
                keys.push(("/", "commands"));
            }
            keys.push(("?", "help"));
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

/// `area` without the margin on both sides of the prompt.
fn indented(area: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(INDENT),
        area.y,
        area.width.saturating_sub(INDENT * 2),
        area.height,
    )
}
