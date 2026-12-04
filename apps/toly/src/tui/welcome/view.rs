//! Drawing the first run inside the 80x24 minimum.

use super::{Step, WelcomeState};
use crate::ops::import::Imported;
use crate::tui::accounts::import::render_list;
use crate::tui::theme::Theme;
use crate::tui::view::{choice_line, panel, render_footer};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use std::time::Duration;
use toly_mascot::{Armadillo, Coat, MAIN_COLUMNS, Mascot, Posture, SPRITE_ROWS, SpriteSize};

/// Rows of the answer to a choice.
const NOTICE_ROWS: u16 = 2;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;
/// How many steps there are.
const STEPS: u8 = 3;

/// Everything one frame of the setup is drawn from.
pub(in crate::tui) struct WelcomeFrame<'a> {
    pub(in crate::tui) state: &'a WelcomeState,
    pub(in crate::tui) theme: &'a Theme,
    pub(in crate::tui) mascot: Mascot,
    pub(in crate::tui) elapsed: Duration,
}

impl WelcomeFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let number = match self.state.step {
            Step::Armadillo { .. } => 1,
            Step::Import(_) => 2,
            Step::Summary(_) | Step::Done => STEPS,
        };
        let title = format!(" Welcome to toly, step {number} of {STEPS} ");
        let block = panel(title, true, self.theme).border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [_, body, notice, bottom] = Layout::vertical([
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
        let keys: &[(&str, &str)] = match &self.state.step {
            Step::Armadillo { text_only } => {
                self.render_armadillo(frame, padded(body), *text_only);
                &[
                    ("j/k", "choose"),
                    ("enter", "next"),
                    ("s", "skip step"),
                    ("esc", "skip setup"),
                ]
            }
            Step::Import(list) => {
                render_list(
                    self.theme,
                    list,
                    frame,
                    padded(body),
                    "Press enter or s to continue; you can add accounts on Home.",
                );
                if list.has_nothing_to_import() {
                    &[
                        ("enter", "next"),
                        ("s", "skip step"),
                        ("esc", "skip setup"),
                    ]
                } else {
                    &[
                        ("space", "mark"),
                        ("enter", "import"),
                        ("s", "skip step"),
                        ("esc", "skip setup"),
                    ]
                }
            }
            Step::Summary(imported) => {
                let lines = self.summary_lines(imported);
                frame.render_widget(
                    Paragraph::new(lines).wrap(Wrap { trim: false }),
                    padded(body),
                );
                &[("enter", "go to home"), ("esc", "home")]
            }
            Step::Done => &[],
        };
        if let Some(text) = &self.state.notice {
            let paragraph = Paragraph::new(Line::styled(text.clone(), self.theme.ink()))
                .wrap(Wrap { trim: true });
            frame.render_widget(paragraph, padded(notice));
        }
        render_footer(frame, bottom, keys, self.theme);
    }

    /// The armadillo as it is drawn everywhere, with the question about it.
    fn render_armadillo(&self, frame: &mut Frame<'_>, area: Rect, text_only: bool) {
        let [sprite, _, question] = Layout::vertical([
            Constraint::Length(SPRITE_ROWS),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .areas(area);
        let column = sprite.x + sprite.width.saturating_sub(MAIN_COLUMNS) / 2;
        let place = Rect::new(column, sprite.y, MAIN_COLUMNS, SPRITE_ROWS).intersection(sprite);
        let coat = Coat::for_connected(&[toly_core::ProviderKind::Claude])[0];
        let armadillo = Armadillo::new(SpriteSize::Main, Posture::Open);
        frame.render_widget(self.mascot.widget(&armadillo, coat, self.elapsed), place);
        let lines = vec![
            Line::styled("Does the armadillo look right?", self.theme.heading()),
            Line::styled(
                "It should be a clear shape, with no gaps or stray characters.",
                self.theme.muted(),
            ),
            Line::raw(""),
            choice_line(self.theme, !text_only, "yes, keep it"),
            choice_line(self.theme, text_only, "no, use text only"),
            Line::raw(""),
            Line::styled("/settings changes it later.", self.theme.muted()),
        ];
        frame.render_widget(Paragraph::new(lines).alignment(Alignment::Left), question);
    }

    fn summary_lines(&self, imported: &[Imported]) -> Vec<Line<'static>> {
        let mut lines = vec![Line::styled("Ready", self.theme.heading()), Line::raw("")];
        if imported.is_empty() {
            lines.push(Line::raw("Nothing was imported."));
        } else {
            lines.extend(imported.iter().map(|account| {
                let state = if account.needs_login {
                    "registered — sign in before running"
                } else {
                    "imported into isolated profile"
                };
                Line::raw(format!("  {}: {state}", account.id))
            }));
        }
        lines.extend([
            Line::raw(""),
            Line::raw("On the home screen:"),
            Line::raw("  a or /add       create a new isolated account"),
            Line::raw("  i or /import    copy logins from installed CLIs"),
            Line::raw("  /accounts       sign in, manage profiles and quotas"),
        ]);
        lines
    }
}
