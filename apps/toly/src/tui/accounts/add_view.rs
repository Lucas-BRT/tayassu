//! Drawing the screen that adds an account.

use super::add::{AddForm, OldLogin, Row};
use super::detail::provider_limit;
use super::view::AccountsFrame;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use toly_core::ProviderKind;

/// Columns of the line that its value cannot use.
const FIELD_MARGIN: usize = 18;

impl AccountsFrame<'_> {
    pub(super) fn render_add(&self, frame: &mut Frame<'_>, area: Rect, form: &AddForm) {
        let width = usize::from(area.width).saturating_sub(FIELD_MARGIN);
        let mut lines = vec![
            Line::styled("Add account", self.theme.heading()),
            Line::raw(""),
        ];
        let selected = form.selected_row();
        for row in form.rows() {
            let here = row == selected;
            let marker = if here { "> " } else { "  " };
            let value = field_value(form, row, here, width);
            let line = Line::raw(format!("{marker}{:<10}{value}", row.name()));
            lines.push(if here {
                line.style(self.theme.selected())
            } else {
                line
            });
        }
        lines.push(Line::raw(""));
        lines.extend(
            hint(form.selected_row())
                .map(|hint| Line::styled(format!("  {hint}"), self.theme.muted())),
        );
        if let Some(limit) = provider_limit(form.provider) {
            lines.push(Line::styled(format!("  limit: {limit}"), self.theme.warn()));
        }
        if form.saved_login() {
            lines.push(Line::styled(
                "  A login saved by an earlier account has this name.",
                self.theme.danger(),
            ));
        }
        let padded = Rect::new(
            area.x + 2,
            area.y,
            area.width.saturating_sub(3),
            area.height,
        );
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), padded);
    }
}

/// What the line shows after its name.
fn field_value(form: &AddForm, row: Row, here: bool, width: usize) -> String {
    let typed = |value: &str, empty: &str| {
        if value.is_empty() && !here {
            return empty.to_owned();
        }
        // The end of a long value, where the typing happens, stays in view.
        let skipped = value.chars().count().saturating_sub(width);
        let shown: String = value.chars().skip(skipped).collect();
        let cursor = if here { "_" } else { "" };
        format!("[{shown}{cursor}]")
    };
    match row {
        Row::Provider => format!("< {} >", form.provider),
        Row::Name => {
            let default = form
                .preview
                .as_ref()
                .map(|preview| preview.default_id.as_str());
            match default {
                Some(default) if form.name.is_empty() => {
                    let cursor = if here { "[_] " } else { "" };
                    format!("{cursor}{default}")
                }
                _ => typed(&form.name, ""),
            }
        }
        Row::LoginPaths => typed(&form.login_paths, "none"),
        Row::Binary => typed(&form.binary, "the provider's own"),
        Row::SavedLogin => match form.old_login {
            OldLogin::Keep => "keep it (choose another name)",
            OldLogin::Delete => "delete it",
        }
        .to_owned(),
        Row::LogIn => if form.log_in { "after adding" } else { "later" }.to_owned(),
        Row::Tools => tools_value(form).to_owned(),
        Row::Advanced => if form.advanced {
            "shown"
        } else {
            "label, priority and more"
        }
        .to_owned(),
        Row::Label => typed(&form.label, "provider and name"),
        Row::Priority => typed(&form.priority, ""),
        Row::Share => typed(&form.share, "nothing more"),
    }
}

fn tools_value(form: &AddForm) -> &'static str {
    match form.provider {
        _ if !form.isolate_tools => "shared (default)",
        ProviderKind::Claude | ProviderKind::Codex | ProviderKind::Copilot => {
            "isolated: only gh is separated"
        }
        _ => "isolated: only skills and settings are shared",
    }
}

/// How to fill in the selected line.
const fn hint(row: Row) -> Option<&'static str> {
    match row {
        Row::Provider | Row::LogIn | Row::Tools => Some("space or arrows change it"),
        Row::Advanced => Some("space shows or hides these"),
        Row::SavedLogin => Some("adding under this name needs the old login deleted"),
        Row::LoginPaths => Some("paths from your home where the login is kept, comma separated"),
        Row::Share => Some("paths from your home to link, comma separated, never a login"),
        Row::Priority => Some("a lower priority is preferred first"),
        Row::Name | Row::Binary | Row::Label => None,
    }
}
