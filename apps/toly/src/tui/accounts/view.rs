//! Drawing the accounts screens inside the 80x24 minimum.

use super::{AccountsData, AccountsState};
use crate::tui::theme::Theme;
use crate::tui::view::{panel, render_keys};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use std::collections::HashSet;
use toly_core::AccountId;

/// Rows of the answer to a choice or the progress of a probe.
const NOTICE_ROWS: u16 = 2;
/// Rows of the rule above the footer and the footer.
const BOTTOM_ROWS: u16 = 2;

/// Every key of the list.
const LIST_KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "select an account"),
    ("Home End", "first or last account"),
    ("enter", "details"),
    ("l", "log in, leaving toly"),
    ("space", "enable or disable"),
    ("r", "probe every account"),
    ("s", "change the sort order"),
    ("f", "filter by state"),
    ("p", "filter by provider"),
    ("a", "add an account"),
    ("i", "import installed CLIs"),
    ("? or esc", "close this help"),
    ("q or esc", "back to the home"),
    ("ctrl+c", "quit"),
];

/// Every key of the detail.
const DETAIL_KEYS: &[(&str, &str)] = &[
    ("j k, arrows", "choose an action"),
    ("enter", "do the chosen action"),
    ("e", "edit label and priority"),
    ("l", "log in, leaving toly"),
    ("r", "probe every account"),
    ("m", "switch between quota windows and models"),
    ("g", "next model scope"),
    ("PgUp PgDn", "page the quota or model lines"),
    ("? or esc", "close this help"),
    ("q or esc", "back to the list"),
    ("ctrl+c", "quit"),
];

/// Everything one frame of the accounts screens is drawn from.
pub(in crate::tui) struct AccountsFrame<'a> {
    pub(in crate::tui) state: &'a AccountsState,
    pub(in crate::tui) data: AccountsData<'a>,
    pub(in crate::tui) theme: &'a Theme,
    /// While a probe runs, the accounts it has already measured.
    pub(in crate::tui) probed: Option<&'a HashSet<AccountId>>,
    /// Where the profile of the account in detail is.
    pub(in crate::tui) profile: &'a dyn Fn(&toly_core::AccountConfig) -> String,
    /// Progress or result of a probe.
    pub(in crate::tui) status: Option<&'a str>,
}

impl AccountsFrame<'_> {
    pub(in crate::tui) fn render(&self, frame: &mut Frame<'_>, area: Rect) {
        let detail = self
            .state
            .detail
            .as_ref()
            .and_then(|id| self.data.accounts.iter().find(|a| &a.id == id));
        let title = match detail {
            _ if self.state.add.is_some() => " Accounts > add ".to_owned(),
            _ if self.state.import.is_some() => " Accounts > import ".to_owned(),
            _ if self.state.progress => " Accounts > probe ".to_owned(),
            Some(account) => format!(" Accounts > {} ", account.id),
            None => " Accounts ".to_owned(),
        };
        let count = format!(" {} accounts ", self.data.accounts.len());
        let block = panel(title, true, self.theme)
            .title(Line::raw(count).alignment(Alignment::Right))
            .border_style(self.theme.line());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [body, notice, bottom] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(NOTICE_ROWS),
            Constraint::Length(BOTTOM_ROWS),
        ])
        .areas(inner);

        let keys: &[(&str, &str)] = if self.state.progress {
            self.render_progress(frame, body);
            &[("esc", "back, the probe continues")]
        } else if let Some(list) = &self.state.import {
            self.render_import(frame, body, list);
            &[("space", "mark"), ("enter", "import"), ("esc", "cancel")]
        } else if let Some(form) = &self.state.add {
            self.render_add(frame, body, form);
            &[("tab", "next line"), ("enter", "add"), ("esc", "cancel")]
        } else if let Some((account, form)) = detail.zip(self.state.edit.as_ref()) {
            self.render_edit(frame, body, account, form);
            &[("tab", "next field"), ("enter", "save"), ("esc", "cancel")]
        } else if let Some((account, form)) = detail.zip(self.state.removal.as_ref()) {
            self.render_removal(frame, body, account, form);
            if form.typed.is_some() {
                &[("enter", "delete"), ("esc", "back")]
            } else {
                &[("j/k", "choose"), ("enter", "select"), ("esc", "cancel")]
            }
        } else if let Some(account) = detail {
            self.render_detail(frame, body, account);
            &[
                ("j/k", "choose"),
                ("enter", "select"),
                ("r", "probe"),
                ("m", "models"),
                ("g", "scope"),
                ("?", "help"),
                ("esc", "back"),
            ]
        } else {
            self.render_list(frame, body);
            &[
                ("enter", "details"),
                ("l", "login"),
                ("r", "probe"),
                ("space", "on/off"),
                ("s/f/p", "view"),
                ("?", "help"),
                ("esc", "home"),
            ]
        };

        self.render_notice(frame, notice);
        render_footer(frame, bottom, keys, self.theme);
        if self.state.help {
            let help = if detail.is_some() {
                DETAIL_KEYS
            } else {
                LIST_KEYS
            };
            render_keys(frame, area, help, self.theme);
        }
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
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, keys: &[(&str, &str)], theme: &Theme) {
    let [rule, footer] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    frame.render_widget(
        Block::default()
            .borders(Borders::TOP)
            .border_style(theme.line()),
        rule,
    );
    let spans: Vec<_> = keys
        .iter()
        .flat_map(|(key, action)| {
            [
                Span::styled(format!(" {key} "), theme.heading()),
                Span::raw(format!("{action} ")),
            ]
        })
        .collect();
    frame.render_widget(Paragraph::new(Line::from(spans)), footer);
}
