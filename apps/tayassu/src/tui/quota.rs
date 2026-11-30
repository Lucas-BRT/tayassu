//! Account health and quota text.

use super::state::AccountState;
use super::theme::Theme;
use super::{
    COL_ACCOUNT_WIDTH, COL_CELL_PADDING, COL_LABEL_MIN_WIDTH, COL_PRIORITY_WIDTH,
    COL_PROVIDER_WIDTH, COL_QUOTA_HEADER, COL_QUOTA_MIN_WIDTH, COL_SESSIONS_WIDTH, COL_STATE_WIDTH,
    COLUMN_SPACING, MAX_SUMMARY_BUCKET_LINES, QUOTA_BAR_WIDTH, QUOTA_CRITICAL_PERCENT,
    QUOTA_LOW_PERCENT, TABLE_CHROME_WIDTH,
};
use crate::render::format_countdown;
use chrono::{DateTime, Utc};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::collections::BTreeSet;
use tayassu_core::{AccountConfig, AccountStatus, ModelBucket};

pub(super) fn model_visible(status: &AccountStatus, model: &ModelBucket) -> bool {
    status.is_model_visible(model)
}

pub(super) fn model_scopes(status: &AccountStatus) -> Vec<ModelBucket> {
    status
        .model_buckets
        .iter()
        .filter(|(model, _)| model_visible(status, model))
        .map(|(_, scope)| scope.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

pub(super) fn quota_view_lines(
    provider: Option<tayassu_core::ProviderKind>,
    status: Option<&AccountStatus>,
    now: DateTime<Utc>,
    show_models: bool,
    scope_index: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let Some(status) = status else {
        return vec![Line::from("  No quota data, press r")];
    };
    let mut entries = Vec::new();
    if show_models {
        let scopes = model_scopes(status);
        let selected_scope = scopes.get(scope_index % scopes.len().max(1));
        for (model, scope) in &status.model_buckets {
            if Some(scope) == selected_scope && model_visible(status, model) {
                entries.push(quota_line(
                    model.as_str(),
                    status.lowest_remaining_percent(model, now),
                    status.active_cooldown(model, now).is_some(),
                    None,
                    theme,
                ));
            }
        }
        if entries.is_empty() {
            entries.push(Line::from("  Catalog: OpenCode only"));
        }
    } else {
        for window in status
            .windows
            .iter()
            .filter(|window| window.remaining.is_some() || window.is_unlimited())
        {
            let bucket_label = if provider == Some(tayassu_core::ProviderKind::Agy)
                && window.bucket.as_str() == "claude"
            {
                "claude+gpt"
            } else {
                window.bucket.as_str()
            };
            let name = format!("{bucket_label}/{}", window.window_name);
            if window.is_unlimited() {
                entries.push(Line::from(format!("  unlimited  {name}")));
                continue;
            }
            let expired = window.resets_at.is_some_and(|reset| reset <= now);
            let reset = window.resets_at.map(|time| {
                if expired {
                    "expired".to_owned()
                } else {
                    format!("reset {}", time.format("%m-%d %H:%M UTC"))
                }
            });
            let remaining = if expired { None } else { window.remaining };
            if let Some(reset) = reset {
                let percent = remaining.map_or_else(|| "-".to_owned(), |value| value.to_string());
                entries.push(Line::from(format!("  {percent}  {reset}  {name}")));
            } else {
                entries.push(quota_line(
                    &name,
                    remaining,
                    window.is_exhausted_at(now),
                    None,
                    theme,
                ));
            }
        }
        if let Some(budget) = status.key_budget.as_ref() {
            let stale = status.last_probe_error.is_some();
            entries.push(Line::from(format!("  {}", budget.summary_line(stale))));
        }
        if entries.is_empty() {
            if status.has_confirmed_auth() {
                entries.push(Line::from("  Authenticated, quota unmeasured"));
            } else {
                entries.push(Line::from("  No measured quota, press r"));
            }
        }
    }
    entries
}

pub(super) fn quota_line(
    name: &str,
    remaining: Option<tayassu_core::RemainingPercent>,
    blocked: bool,
    reset: Option<&str>,
    theme: &Theme,
) -> Line<'static> {
    let (bar, mut style, label) = remaining.map_or_else(
        || {
            (
                "░".repeat(QUOTA_BAR_WIDTH),
                theme.muted(),
                "unknown".to_owned(),
            )
        },
        |value| {
            let pct = value.value();
            let filled = usize::from(pct) * QUOTA_BAR_WIDTH
                / usize::from(tayassu_core::MAX_REMAINING_PERCENT);
            let bar = format!(
                "{}{}",
                "█".repeat(filled),
                "░".repeat(QUOTA_BAR_WIDTH - filled)
            );
            let style = if pct < QUOTA_CRITICAL_PERCENT {
                theme.danger()
            } else if pct < QUOTA_LOW_PERCENT {
                theme.warn()
            } else {
                theme.leaf()
            };
            (bar, style, value.to_string())
        },
    );
    if blocked {
        style = theme.danger();
    }
    let suffix = reset.map_or_else(String::new, |text| format!("  {text}"));
    Line::from(vec![
        Span::styled(format!("  {bar} {label} "), style),
        Span::raw(format!("{name}{suffix}")),
    ])
}

pub(super) fn quota_column_width(
    accounts: &[&AccountConfig],
    statuses: &[AccountStatus],
    now: DateTime<Utc>,
    table_width: u16,
) -> u16 {
    let content_width = accounts
        .iter()
        .map(|account| {
            let status = statuses.iter().find(|st| st.account_id == account.id);
            let summaries = summarize_buckets(status, now);
            let compact = compact_bucket_summaries(summaries.clone(), false);
            summaries
                .iter()
                .chain(compact.iter())
                .map(|line| line.chars().count())
                .max()
                .unwrap_or(0)
        })
        .max()
        .unwrap_or(0);
    let desired = u16::try_from(content_width)
        .unwrap_or(u16::MAX)
        .max(u16::try_from(COL_QUOTA_HEADER.len()).unwrap_or(0))
        + COL_CELL_PADDING;
    let fixed = COL_ACCOUNT_WIDTH
        + COL_PROVIDER_WIDTH
        + COL_PRIORITY_WIDTH
        + COL_SESSIONS_WIDTH
        + COL_STATE_WIDTH
        + COL_LABEL_MIN_WIDTH
        + COLUMN_SPACING * 6
        + TABLE_CHROME_WIDTH;
    let available = table_width.saturating_sub(fixed);
    desired
        .max(available)
        .min(available.max(COL_QUOTA_MIN_WIDTH))
}

pub(super) fn summarize_buckets(status: Option<&AccountStatus>, now: DateTime<Utc>) -> Vec<String> {
    let Some(st) = status else {
        return vec!["unknown".to_owned()];
    };
    let mut buckets = BTreeSet::new();
    for win in st
        .windows
        .iter()
        .filter(|window| window.remaining.is_some() || window.is_unlimited())
    {
        buckets.insert(win.bucket.clone());
    }
    for cd in &st.cooldowns {
        if cd.is_active(now) {
            buckets.insert(cd.bucket.clone());
        }
    }
    let mut lines: Vec<String> = buckets
        .iter()
        .map(|bucket| {
            let label = st.quota_label(bucket, now);
            let pct =
                if st.last_probe_error.is_some() && !label.starts_with('~') && label != "reset✓" {
                    format!("{label} stale")
                } else {
                    label
                };
            if let Some(cd) = st.active_cooldown(bucket, now) {
                let rem = cd
                    .remaining(now)
                    .map_or_else(|| "0m".to_owned(), format_countdown);
                format!("{bucket}:{pct}({rem})")
            } else {
                format!("{bucket}:{pct}")
            }
        })
        .collect();
    if let Some(budget) = st.key_budget.as_ref() {
        lines.push(budget.compact_label(st.last_probe_error.is_some()));
    }
    if lines.is_empty() {
        return vec!["unknown".to_owned()];
    }
    lines
}

pub(super) fn compact_bucket_summaries(summaries: Vec<String>, expanded: bool) -> Vec<String> {
    if expanded || summaries.len() <= MAX_SUMMARY_BUCKET_LINES {
        return summaries;
    }
    let hidden = summaries.len() - MAX_SUMMARY_BUCKET_LINES;
    let mut visible: Vec<String> = summaries
        .into_iter()
        .take(MAX_SUMMARY_BUCKET_LINES)
        .collect();
    if let Some(last) = visible.last_mut() {
        use std::fmt::Write as _;
        let _ = write!(last, " (+{hidden} more)");
    }
    visible
}

pub(super) fn account_state(
    account: &AccountConfig,
    status: Option<&AccountStatus>,
    bucket: &ModelBucket,
    now: DateTime<Utc>,
) -> AccountState {
    match tayassu_core::AccountStatus::classify(account, status, bucket, now) {
        tayassu_core::AccountHealth::Disabled => AccountState::Disabled,
        tayassu_core::AccountHealth::AuthRequired => AccountState::AuthRequired,
        tayassu_core::AccountHealth::ProbeError => AccountState::ProbeError,
        tayassu_core::AccountHealth::Cooling(rem) => AccountState::Cooling(rem),
        tayassu_core::AccountHealth::Exhausted => AccountState::Exhausted,
        tayassu_core::AccountHealth::Partial => AccountState::Partial,
        tayassu_core::AccountHealth::Unknown => AccountState::Unknown,
        tayassu_core::AccountHealth::Ready => AccountState::Ready,
    }
}

pub(super) fn account_state_cell(
    account: &AccountConfig,
    status: Option<&AccountStatus>,
    bucket: &ModelBucket,
    now: DateTime<Utc>,
    theme: &Theme,
) -> (String, Style) {
    let health = tayassu_core::AccountStatus::classify(account, status, bucket, now);
    let style = match health {
        tayassu_core::AccountHealth::Disabled | tayassu_core::AccountHealth::Unknown => {
            theme.muted()
        }
        tayassu_core::AccountHealth::AuthRequired | tayassu_core::AccountHealth::Partial => {
            theme.warn()
        }
        tayassu_core::AccountHealth::ProbeError
        | tayassu_core::AccountHealth::Cooling(_)
        | tayassu_core::AccountHealth::Exhausted => theme.danger(),
        tayassu_core::AccountHealth::Ready => theme.leaf(),
    };
    (health.dashboard_badge(), style)
}
