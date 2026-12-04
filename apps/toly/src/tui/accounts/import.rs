//! The checklist that imports the logins of the CLIs installed on this computer.

use super::view::AccountsFrame;
use crate::ops::import::{ImportCandidate, ImportSource};
use crate::tui::accounts::AccountsEffect;
use crate::tui::accounts::AccountsState;
use crate::tui::theme::Theme;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use toly_core::ProviderKind;

/// What a key did to the checklist.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::tui) enum Picked {
    Open,
    /// The checklist stays open; the text says why nothing was imported.
    Refused(&'static str),
    Cancelled,
    Import(Vec<ProviderKind>),
}

/// A line of the checklist.
#[derive(Debug, Clone)]
struct Item {
    candidate: ImportCandidate,
    marked: bool,
}

/// The open checklist. There is one line for each installed CLI.
#[derive(Debug, Clone, Default)]
pub(in crate::tui) struct ImportList {
    /// Absent until the computer has been looked at.
    items: Option<Vec<Item>>,
    cursor: usize,
}

impl ImportList {
    /// Shows what was found, marking what brings a login and replaces none.
    pub(in crate::tui) fn found(&mut self, candidates: Vec<ImportCandidate>) {
        self.cursor = 0;
        self.items = Some(
            candidates
                .into_iter()
                .map(|candidate| Item {
                    marked: !candidate.replaces_login
                        && matches!(
                            candidate.source,
                            ImportSource::Files(_) | ImportSource::Export
                        ),
                    candidate,
                })
                .collect(),
        );
    }

    /// Whether the computer was looked at and holds nothing that can be marked.
    pub(in crate::tui) fn has_nothing_to_import(&self) -> bool {
        self.items.as_ref().is_some_and(|items| {
            items
                .iter()
                .all(|item| !item.candidate.source.can_be_imported())
        })
    }

    pub(in crate::tui) fn handle_key(&mut self, code: KeyCode) -> Picked {
        if matches!(code, KeyCode::Esc | KeyCode::Char('q')) {
            return Picked::Cancelled;
        }
        let Some(items) = self.items.as_mut().filter(|items| !items.is_empty()) else {
            return Picked::Open;
        };
        let count = items.len();
        match code {
            KeyCode::Down | KeyCode::Char('j') => self.cursor = (self.cursor + 1) % count,
            KeyCode::Up | KeyCode::Char('k') => self.cursor = (self.cursor + count - 1) % count,
            KeyCode::Char(' ') => {
                let item = &mut items[self.cursor];
                if item.candidate.source.can_be_imported() {
                    item.marked = !item.marked;
                }
            }
            KeyCode::Enter => {
                let marked: Vec<_> = items
                    .iter()
                    .filter(|item| item.marked)
                    .map(|item| item.candidate.provider)
                    .collect();
                // The command reads an empty choice as every provider.
                if marked.is_empty() {
                    return Picked::Refused("Mark at least one with space.");
                }
                return Picked::Import(marked);
            }
            _ => {}
        }
        Picked::Open
    }
}

/// What importing the line would do, in words.
fn outcome(candidate: &ImportCandidate) -> String {
    if candidate.replaces_login {
        return "replaces saved toly login (unmarked for safety)".to_owned();
    }
    match candidate.source {
        ImportSource::Files(1) => "found 1 auth file — copies into toly profile".to_owned(),
        ImportSource::Files(count) => {
            format!("found {count} auth files — copies into toly profile")
        }
        ImportSource::Export => "CLI exports credentials — copies into toly profile".to_owned(),
        ImportSource::Nothing => "no local login — registers profile, log in later".to_owned(),
        ImportSource::Registered => "already imported in toly".to_owned(),
        ImportSource::NameTaken(owner) => format!("profile name already used by {owner}"),
    }
}

impl AccountsFrame<'_> {
    pub(super) fn render_import(&self, frame: &mut Frame<'_>, area: Rect, list: &ImportList) {
        let padded = Rect::new(
            area.x + 2,
            area.y,
            area.width.saturating_sub(3),
            area.height,
        );
        render_list(
            self.theme,
            list,
            frame,
            padded,
            "Press esc, then a to add an account manually.",
        );
    }
}

/// Draws the checklist; `otherwise` says what to do when no CLI is installed.
pub(in crate::tui) fn render_list(
    theme: &Theme,
    list: &ImportList,
    frame: &mut Frame<'_>,
    area: Rect,
    otherwise: &'static str,
) {
    let mut lines = vec![
        Line::styled("Import accounts from installed CLIs", theme.heading()),
        Line::styled(
            "Copies credentials into isolated toly profiles. Original CLI logins stay untouched.",
            theme.muted(),
        ),
        Line::raw(""),
    ];
    match &list.items {
        None => lines.push(Line::raw("Looking for installed CLIs...")),
        Some(items) if items.is_empty() => lines.extend([
            Line::raw("No installed agent CLI was found."),
            Line::raw(otherwise),
        ]),
        Some(items) => {
            lines.extend(items.iter().enumerate().map(|(index, item)| {
                let here = index == list.cursor;
                let candidate = &item.candidate;
                let mark = match (candidate.source.can_be_imported(), item.marked) {
                    (false, _) => "   ",
                    (true, true) => "[x]",
                    (true, false) => "[ ]",
                };
                let line = Line::raw(format!(
                    "{} {mark} {:<10}{}",
                    if here { ">" } else { " " },
                    candidate.provider.to_string(),
                    outcome(candidate)
                ));
                if here {
                    line.style(theme.selected())
                } else if candidate.replaces_login {
                    line.style(theme.danger())
                } else if candidate.source.can_be_imported() {
                    line
                } else {
                    line.style(theme.muted())
                }
            }));
            lines.push(Line::raw(""));
            if let Some(item) = items.get(list.cursor) {
                lines.push(Line::raw(format!(
                    "  profile  {}  (separate from your host CLI login)",
                    item.candidate.id
                )));
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), area);
}

impl AccountsState {
    /// Opens the checklist of logins to import.
    pub(in crate::tui) fn start_import(&mut self) -> AccountsEffect {
        self.detail = None;
        self.notice = None;
        self.import = Some(ImportList::default());
        AccountsEffect::ReadImport
    }

    /// A key given to the open checklist, which every key is while it is open.
    pub(in crate::tui::accounts) fn handle_import_key(&mut self, code: KeyCode) -> AccountsEffect {
        let Some(list) = &mut self.import else {
            return AccountsEffect::None;
        };
        match list.handle_key(code) {
            Picked::Open => {
                self.notice = None;
                AccountsEffect::None
            }
            Picked::Refused(why) => {
                self.notice = Some(why.to_owned());
                AccountsEffect::None
            }
            Picked::Cancelled => {
                self.import = None;
                self.notice = None;
                AccountsEffect::None
            }
            Picked::Import(providers) => {
                self.import = None;
                AccountsEffect::Import(providers)
            }
        }
    }

    /// Shows what was found in the open checklist.
    pub(in crate::tui) fn set_import_candidates(&mut self, candidates: Vec<ImportCandidate>) {
        if let Some(list) = &mut self.import {
            list.found(candidates);
        }
    }
}
