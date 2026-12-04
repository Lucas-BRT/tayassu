//! Drawing the doctor screen inside the 80x24 minimum.

use super::DoctorState;
use crate::doctor::{CheckItem, CheckLevel};
use crate::tui::theme::Theme;
use crate::tui::view::{choice_line, panel, render_footer, render_keys};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

/// Rows of the selected finding in full, with its rule.
const DETAIL_ROWS: u16 = 9;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;
/// Columns of what a finding is about.
const SUBJECT_WIDTH: usize = 16;

/// Every key of the screen.
const KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "select a finding"),
    ("Home End", "first or last finding"),
    ("r", "check again"),
    ("? or esc", "close this help"),
    ("q or esc", "back"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the doctor screen is drawn from.
pub(in crate::tui) struct DoctorFrame<'a> {
    pub(in crate::tui) state: &'a DoctorState,
    pub(in crate::tui) theme: &'a Theme,
}

const fn tag(level: CheckLevel) -> &'static str {
    match level {
        CheckLevel::Error => "error",
        CheckLevel::Warn => "warn",
        CheckLevel::Ok => "ok",
    }
}

/// How many of `findings` there are of each level, in words.
fn summary(findings: &[CheckItem]) -> String {
    let count = |level| findings.iter().filter(|f| f.level == level).count();
    let plural = |number: usize, noun: &str| {
        let s = if number == 1 { "" } else { "s" };
        format!("{number} {noun}{s}")
    };
    format!(
        "{}, {}, {} ok",
        plural(count(CheckLevel::Error), "error"),
        plural(count(CheckLevel::Warn), "warning"),
        count(CheckLevel::Ok)
    )
}

impl DoctorFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let block = panel(" Doctor ".to_owned(), true, self.theme).border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [head, _, list, detail, bottom] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(DETAIL_ROWS),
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
        let findings = self.state.findings.as_deref();
        let title = findings.map_or_else(|| "Checking...".to_owned(), summary);
        frame.render_widget(
            Paragraph::new(Line::styled(title, self.theme.heading())),
            padded(head),
        );
        if let Some(findings) = findings {
            let rows = usize::from(list.height).max(1);
            frame.render_widget(Paragraph::new(self.lines(findings, rows)), padded(list));
            if let Some(finding) = findings.get(self.state.line) {
                self.render_detail(frame, detail, finding);
            }
        }
        let keys: &[(&str, &str)] = &[
            ("j/k", "select"),
            ("r", "check again"),
            ("?", "help"),
            ("esc", "back"),
        ];
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            render_keys(frame, area, KEYS, self.theme);
        }
    }

    fn style_of(&self, level: CheckLevel) -> Style {
        match level {
            CheckLevel::Error => self.theme.danger(),
            CheckLevel::Warn => self.theme.warn(),
            CheckLevel::Ok => self.theme.leaf(),
        }
    }

    /// The findings around the selected one, as many as `rows` hold.
    fn lines(&self, findings: &[CheckItem], rows: usize) -> Vec<Line<'static>> {
        let first = self.state.line.saturating_sub(rows - 1);
        findings
            .iter()
            .enumerate()
            .skip(first)
            .take(rows)
            .map(|(at, finding)| {
                let selected = at == self.state.line;
                let subject = if finding.subject.chars().count() > SUBJECT_WIDTH {
                    let mut clipped: String = finding
                        .subject
                        .chars()
                        .take(SUBJECT_WIDTH.saturating_sub(1))
                        .collect();
                    clipped.push('…');
                    clipped
                } else {
                    finding.subject.clone()
                };
                let text = format!(
                    "{:<6}{:<SUBJECT_WIDTH$} {}",
                    tag(finding.level),
                    subject,
                    finding.message
                );
                let line = choice_line(self.theme, selected, &text);
                if selected {
                    line
                } else {
                    line.style(self.style_of(finding.level))
                }
            })
            .collect()
    }

    /// The selected finding in full, which its line cuts short.
    fn render_detail(&self, frame: &mut Frame<'_>, area: Rect, finding: &CheckItem) {
        let [rule, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
        frame.render_widget(
            Block::default()
                .borders(Borders::TOP)
                .border_style(self.theme.line()),
            rule,
        );
        let mut lines = vec![Line::from(vec![
            Span::styled(
                format!("{} ", tag(finding.level)),
                self.style_of(finding.level),
            ),
            Span::styled(finding.subject.clone(), self.theme.heading()),
        ])];
        lines.push(Line::raw(finding.message.clone()));
        if let Some(advice) = finding.advice {
            lines.push(Line::styled(advice, self.theme.accent()));
        }
        let padded = Rect::new(
            body.x + 2,
            body.y,
            body.width.saturating_sub(3),
            body.height,
        );
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), padded);
    }
}
