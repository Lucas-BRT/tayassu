//! One account: how it is set up, what it shares, its quota and what can be done.

use super::QUOTA_PAGE_SIZE;
use super::edit::{EditForm, Field};
use super::remove::{Choice, FolderSize, RemoveForm};
use super::view::AccountsFrame;
use crate::tui::accounts::AccountsEffect;
use crate::tui::accounts::AccountsState;
use crate::tui::quota::{model_scopes, quota_view_lines, span};
use crate::tui::telemetry::side_panel_lines;
use crate::tui::view::wrapped_line_count;
use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};
use toly_core::{AccountConfig, ProviderKind};

/// Columns of an edit field line that its value cannot use.
const FIELD_MARGIN: usize = 16;
/// Bytes of one size unit in the next one.
const BYTES_PER_STEP: u64 = 1024;
/// Most active cooldowns listed.
const MAX_COOLDOWNS: usize = 2;
/// Minimum width to split the quota area side-by-side with the optional telemetry panel.
const TELEMETRY_SPLIT_MIN_WIDTH: u16 = 56;

/// A folder size in the largest unit that keeps it at least 1.
fn size_text(size: FolderSize) -> String {
    let least = if size.partial { "at least " } else { "" };
    let (mut whole, mut tenths, mut unit) = (size.bytes, 0, "B");
    for next in ["KiB", "MiB", "GiB", "TiB"] {
        if whole < BYTES_PER_STEP {
            break;
        }
        tenths = whole % BYTES_PER_STEP * 10 / BYTES_PER_STEP;
        whole /= BYTES_PER_STEP;
        unit = next;
    }
    if unit == "B" {
        format!("{least}{whole} B")
    } else {
        format!("{least}{whole}.{tenths} {unit}")
    }
}

/// What the profile of `account` takes from the real home, in words.
pub(super) fn sharing_lines(account: &AccountConfig) -> Vec<String> {
    let mode = if account.sharing.is_legacy() {
        "legacy profile: keeps original home sharing (see /doctor)"
    } else if account.isolates_tools() {
        match account.provider {
            ProviderKind::Claude | ProviderKind::Codex | ProviderKind::Copilot => {
                "isolated tools: provider login and gh are separate; rest shared"
            }
            _ => "isolated tools: separate profile; only skills and settings shared",
        }
    } else {
        "isolated login: provider login is separate; other tools shared"
    };
    let mut lines = vec![format!("sharing  {mode}")];
    lines.extend(provider_limit(account.provider).map(|limit| format!("limit    {limit}")));
    lines
}

/// What stays shared between accounts of `provider` against expectation, if anything.
/// See "What is not separated" in docs/safety.md.
pub(super) const fn provider_limit(provider: ProviderKind) -> Option<&'static str> {
    match provider {
        ProviderKind::Copilot => Some("may inherit host gh login or system keyring"),
        ProviderKind::Agy => Some("uses system keyring unless file-store setting is honoured"),
        ProviderKind::Opencode => Some("system keyring and some API key env vars are not isolated"),
        ProviderKind::Claude | ProviderKind::Codex => None,
    }
}

impl AccountsFrame<'_> {
    /// Who the account is, where its profile is and what it shares.
    fn heading_lines(&self, account: &AccountConfig) -> Vec<Line<'static>> {
        let status = self.data.status(account);
        let sessions = status.map_or(0, |s| s.sessions.count());
        let badge = toly_core::AccountStatus::classify(
            account,
            status,
            &toly_core::ModelBucket::default_bucket(),
            self.data.now,
        )
        .dashboard_badge();
        let mut lines = vec![
            Line::styled(
                format!(
                    "{}, {badge}, priority {}, \"{}\", {sessions} sessions",
                    account.provider, account.priority, account.label
                ),
                self.theme.heading(),
            ),
            Line::raw(format!("profile  {}", (self.profile)(account))),
        ];
        lines.extend(sharing_lines(account).into_iter().map(Line::raw));
        lines
    }

    /// Active cooldowns and the last failure.
    fn trouble_lines(&self, account: &AccountConfig) -> Vec<Line<'static>> {
        let status = self.data.status(account);
        let now = self.data.now;
        let cooldowns: Vec<_> = status
            .into_iter()
            .flat_map(|s| &s.cooldowns)
            .filter(|cooldown| cooldown.is_active(now))
            .collect();
        let mut lines: Vec<_> = cooldowns
            .iter()
            .take(MAX_COOLDOWNS)
            .map(|cooldown| {
                let left = cooldown.remaining(now).map_or_else(String::new, span);
                Line::styled(
                    format!(
                        "cooldown {} for {left}: {}",
                        cooldown.bucket, cooldown.reason
                    ),
                    self.theme.warn(),
                )
            })
            .collect();
        if cooldowns.len() > MAX_COOLDOWNS {
            lines.push(Line::styled(
                format!("and {} more cooldowns", cooldowns.len() - MAX_COOLDOWNS),
                self.theme.warn(),
            ));
        }
        if let Some(failure) = status.and_then(|s| s.last_probe_error.as_ref()) {
            lines.push(Line::styled(
                format!("Probe error: {}", failure.message),
                self.theme.danger(),
            ));
        }
        lines
    }

    /// One page of the quota windows or of the model catalog, under its title.
    fn render_quota(
        &self,
        frame: &mut Frame<'_>,
        title: Rect,
        quota: Rect,
        account: &AccountConfig,
    ) {
        let status = self.data.status(account);
        let now = self.data.now;
        let entries = quota_view_lines(
            Some(account.provider),
            status,
            now,
            self.state.show_models,
            self.state.scope_index,
            self.theme,
        );
        let page = QUOTA_PAGE_SIZE.min(usize::from(quota.height)).max(1);
        let last_page = entries.len().saturating_sub(1) / page;
        self.state.last_quota_page.set(last_page);
        let offset = self.state.quota_page.min(last_page) * page;
        let end = (offset + page).min(entries.len());
        let name = if self.state.show_models {
            status
                .and_then(|s| {
                    let scopes = model_scopes(s);
                    scopes
                        .get(self.state.scope_index % scopes.len().max(1))
                        .cloned()
                })
                .map_or_else(|| "MODELS".to_owned(), |scope| format!("MODELS: {scope}"))
        } else {
            "QUOTA".to_owned()
        };
        let checked = status.and_then(|s| s.last_probed_at).map_or_else(
            || "never checked".to_owned(),
            |at| format!("checked {} ago", span(now.signed_duration_since(at))),
        );
        frame.render_widget(
            Paragraph::new(Line::styled(
                format!(
                    "{name}  {}-{end} of {}, {checked}",
                    offset + 1,
                    entries.len()
                ),
                self.theme.accent(),
            )),
            title,
        );
        let shown: Vec<_> = entries.into_iter().skip(offset).take(page).collect();
        frame.render_widget(Paragraph::new(shown), quota);
    }

    fn menu_lines(&self, account: &AccountConfig) -> Vec<Line<'static>> {
        let needs_login = matches!(
            self.data.state_of(account),
            super::AccountState::AuthRequired | super::AccountState::Unknown
        );
        DetailAction::ALL
            .iter()
            .enumerate()
            .map(|(index, action)| {
                let selected = index == self.state.action;
                let marker = if selected { "> " } else { "  " };
                let line = Line::raw(format!(
                    "{marker}{}",
                    action.label(account.enabled, needs_login)
                ));
                if selected {
                    line.style(self.theme.selected())
                } else {
                    line
                }
            })
            .collect()
    }

    /// The open edit, in place of the detail.
    pub(super) fn render_edit(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        account: &AccountConfig,
        form: &EditForm,
    ) {
        let width = usize::from(area.width).saturating_sub(FIELD_MARGIN);
        let field = |name: &str, value: &str, field: Field| {
            let typing = form.field == field;
            // The end of a long value, where the typing happens, stays in view.
            let skipped = value.chars().count().saturating_sub(width);
            let shown: String = value.chars().skip(skipped).collect();
            let cursor = if typing { "_" } else { "" };
            let line = Line::raw(format!("{name:<10}[{shown}{cursor}]"));
            if typing {
                line.style(self.theme.selected())
            } else {
                line
            }
        };
        let mut lines = vec![
            Line::styled(
                format!("{} ({})", account.id, account.provider),
                self.theme.heading(),
            ),
            Line::raw(""),
            field("label", &form.label, Field::Label),
            field("priority", &form.priority, Field::Priority),
            Line::styled("A lower priority is preferred first.", self.theme.muted()),
            Line::raw(""),
        ];
        lines.extend(sharing_lines(account).into_iter().map(Line::raw));
        let padded = Rect::new(
            area.x + 2,
            area.y,
            area.width.saturating_sub(3),
            area.height,
        );
        frame.render_widget(Paragraph::new(lines), padded);
    }

    /// The removal question, in place of the detail.
    pub(super) fn render_removal(
        &self,
        frame: &mut Frame<'_>,
        area: Rect,
        account: &AccountConfig,
        form: &RemoveForm,
    ) {
        let size = form
            .size
            .map_or_else(|| "measuring...".to_owned(), size_text);
        let mut lines = vec![
            Line::styled(
                format!("Remove account: {} ({})", account.id, account.provider),
                self.theme.heading(),
            ),
            Line::raw(""),
            Line::raw(format!("profile  {}", (self.profile)(account))),
            Line::raw(format!("size     {size}")),
            Line::raw(""),
        ];
        if let Some(typed) = &form.typed {
            lines.extend([
                Line::styled(
                    "Deleting the folder cannot be undone. It holds this account's login",
                    self.theme.danger(),
                ),
                Line::styled(
                    "and whatever else was saved only there. Links in it are removed,",
                    self.theme.danger(),
                ),
                Line::styled("not what they point to.", self.theme.danger()),
                Line::raw(""),
                Line::raw(format!("Type {} to delete it:", account.id)),
                Line::raw(format!("[{typed}_]")).style(self.theme.selected()),
            ]);
        } else {
            lines.extend(Choice::ALL.iter().enumerate().map(|(index, choice)| {
                let selected = index == form.choice;
                let marker = if selected { "> " } else { "  " };
                let line = Line::raw(format!("{marker}{}", choice.label()));
                if selected {
                    line.style(self.theme.selected())
                } else {
                    line
                }
            }));
        }
        let padded = Rect::new(
            area.x + 2,
            area.y,
            area.width.saturating_sub(3),
            area.height,
        );
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), padded);
    }

    pub(super) fn render_detail(&self, frame: &mut Frame<'_>, area: Rect, account: &AccountConfig) {
        let head = self.heading_lines(account);
        let tail = self.trouble_lines(account);
        let rows = |count: usize| u16::try_from(count).unwrap_or_default();
        let padded = Rect::new(
            area.x + 2,
            area.y,
            area.width.saturating_sub(3),
            area.height,
        );
        let tail_rows = if tail.is_empty() {
            0
        } else {
            rows(wrapped_line_count(&tail, padded.width))
        };
        let [head_area, _, quota_title, quota, tail_area, _, actions] = Layout::vertical([
            Constraint::Length(rows(head.len())),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Min(0),
            Constraint::Length(tail_rows),
            Constraint::Length(1),
            Constraint::Length(rows(DetailAction::ALL.len())),
        ])
        .areas(padded);
        frame.render_widget(Paragraph::new(head), head_area);
        if self.state.show_telemetry && quota.width >= TELEMETRY_SPLIT_MIN_WIDTH {
            let [left_title, right_title] =
                Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                    .areas(quota_title);
            let [left_quota, right_telemetry] =
                Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                    .areas(quota);
            self.render_quota(frame, left_title, left_quota, account);
            self.render_telemetry_panel(frame, right_title, right_telemetry, account);
        } else {
            self.render_quota(frame, quota_title, quota, account);
        }
        frame.render_widget(Paragraph::new(tail).wrap(Wrap { trim: false }), tail_area);
        frame.render_widget(Paragraph::new(self.menu_lines(account)), actions);
    }

    fn render_telemetry_panel(
        &self,
        frame: &mut Frame<'_>,
        title: Rect,
        body: Rect,
        account: &AccountConfig,
    ) {
        let summary = self.telemetry.and_then(|map| map.get(&account.id));
        frame.render_widget(
            Paragraph::new(Line::styled("TELEMETRY", self.theme.accent())),
            title,
        );
        let lines = side_panel_lines(summary, self.theme);
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), body);
    }
}

/// A line of the detail's menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::tui) enum DetailAction {
    Run,
    Login,
    Toggle,
    Edit,
    Remove,
}

impl DetailAction {
    pub(in crate::tui::accounts) const ALL: [Self; 5] = [
        Self::Run,
        Self::Login,
        Self::Toggle,
        Self::Edit,
        Self::Remove,
    ];

    const fn label(self, enabled: bool, needs_login: bool) -> &'static str {
        match self {
            Self::Run => "Run on this account (no failover)",
            Self::Login if needs_login => "Log in (leaves toly to authenticate)",
            Self::Login => "Re-authenticate (leaves toly)",
            Self::Toggle if enabled => "Disable (skip in routing)",
            Self::Toggle => "Enable (include in routing)",
            Self::Edit => "Edit label and priority",
            Self::Remove => "Remove account...",
        }
    }

    pub(super) const fn enter_label(self, enabled: bool, needs_login: bool) -> &'static str {
        match self {
            Self::Run => "run",
            Self::Login if needs_login => "log in",
            Self::Login => "re-auth",
            Self::Toggle if enabled => "disable",
            Self::Toggle => "enable",
            Self::Edit => "edit",
            Self::Remove => "remove",
        }
    }
}

impl AccountsState {
    pub(in crate::tui::accounts) fn toggle(account: &AccountConfig) -> AccountsEffect {
        AccountsEffect::SetEnabled(account.id.clone(), !account.enabled)
    }

    pub(in crate::tui::accounts) fn activate(&mut self, account: &AccountConfig) -> AccountsEffect {
        match DetailAction::ALL.get(self.action) {
            Some(DetailAction::Run) if account.enabled => AccountsEffect::Run(account.id.clone()),
            Some(DetailAction::Run) => {
                self.notice = Some("Enable the account before running on it.".to_owned());
                AccountsEffect::None
            }
            Some(DetailAction::Login) => AccountsEffect::Login(account.id.clone()),
            Some(DetailAction::Toggle) => Self::toggle(account),
            Some(DetailAction::Edit) => {
                self.start_edit(account);
                AccountsEffect::None
            }
            Some(DetailAction::Remove) => {
                self.notice = None;
                self.removal = Some(RemoveForm::new(account.id.clone()));
                AccountsEffect::MeasureProfile(account.id.clone())
            }
            None => AccountsEffect::None,
        }
    }

    /// The keys that only page and switch what the detail lists.
    pub(in crate::tui::accounts) fn handle_detail_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::PageDown => {
                self.quota_page = (self.quota_page + 1).min(self.last_quota_page.get());
            }
            KeyCode::PageUp => self.quota_page = self.quota_page.saturating_sub(1),
            KeyCode::Char('m') => {
                self.show_models = !self.show_models;
                self.quota_page = 0;
            }
            KeyCode::Char('g') => {
                self.scope_index = self.scope_index.wrapping_add(1);
                self.quota_page = 0;
            }
            _ => {}
        }
    }
}
