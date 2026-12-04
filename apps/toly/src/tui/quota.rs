//! Account health and quota text.

use super::accounts::AccountState;
use super::theme::Theme;
use super::{QUOTA_BAR_WIDTH, QUOTA_CRITICAL_PERCENT, QUOTA_LOW_PERCENT};
use crate::render::format_countdown;
use chrono::{DateTime, TimeDelta, Utc};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use std::collections::BTreeSet;
use toly_core::{
    AccountConfig, AccountStatus, ModelBucket, ProviderKind, QuotaWindow, RESET_LABEL,
};

/// From this age or distance on, time is told in days.
const DAYS_FROM_HOURS: i64 = 48;
/// Most windows named in one line.
const MAX_NAMED_WINDOWS: usize = 2;
/// Compact bar width for multi-bucket Home detail lines.
const DETAIL_BAR_WIDTH: usize = 5;
/// Width of the window name before its bar.
const NAME_WIDTH: usize = 18;

/// A duration in its largest useful unit: `12m`, `3h05m` or `4d`.
pub(super) fn span(duration: TimeDelta) -> String {
    let duration = duration.max(TimeDelta::zero());
    if duration.num_hours() >= DAYS_FROM_HOURS {
        format!("{}d", duration.num_days())
    } else {
        format_countdown(duration)
    }
}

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
    provider: Option<toly_core::ProviderKind>,
    status: Option<&AccountStatus>,
    now: DateTime<Utc>,
    show_models: bool,
    scope_index: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let Some(status) = status else {
        return vec![Line::from("No quota data, press r")];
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
                    theme,
                ));
            }
        }
        if entries.is_empty() {
            let msg = if provider == Some(ProviderKind::Opencode) {
                "No models in catalog"
            } else {
                "Model catalog: OpenCode only"
            };
            entries.push(Line::from(msg));
        }
    } else {
        for window in status
            .windows
            .iter()
            .filter(|window| window.remaining.is_some() || window.is_unlimited())
        {
            entries.push(window_line(provider, window, now, theme));
        }
        if let Some(budget) = status.key_budget.as_ref() {
            let stale = status.last_probe_error.is_some();
            entries.push(Line::from(budget.summary_line(stale)));
        }
        let stale = status.last_probe_error.is_some();
        for metric in &status.metrics {
            entries.push(Line::from(metric.summary_line(stale)));
        }
        if entries.is_empty() {
            if status.has_confirmed_auth() {
                entries.push(Line::from("Authenticated, quota unmeasured"));
            } else {
                entries.push(Line::from("No measured quota, press r"));
            }
        }
    }
    entries
}

pub(super) fn quota_line(
    name: &str,
    remaining: Option<toly_core::RemainingPercent>,
    blocked: bool,
    theme: &Theme,
) -> Line<'static> {
    let (bar, mut style, label) = bar_of(remaining, theme);
    if blocked {
        style = theme.danger();
    }
    Line::from(vec![
        Span::styled(format!("{bar} {label:<12}"), style),
        Span::raw(name.to_owned()),
    ])
}

/// What is left in `bucket` and in the account as a whole, window by window; `None` when
/// nothing was measured.
pub(super) fn windows_left(
    status: &AccountStatus,
    bucket: &ModelBucket,
    now: DateTime<Utc>,
) -> Option<String> {
    let default_bucket = ModelBucket::default_bucket();
    let named: Vec<String> = status
        .windows
        .iter()
        .filter(|window| &window.bucket == bucket || window.bucket == default_bucket)
        .filter(|window| window.resets_at.is_none_or(|reset| reset > now))
        .filter_map(|window| {
            let remaining = window.remaining?;
            let name = match window.period() {
                Some(period) => period.label(),
                None => &window.window_name,
            };
            Some(format!("{name} {remaining} left"))
        })
        .take(MAX_NAMED_WINDOWS)
        .collect();
    (!named.is_empty()).then(|| named.join(", "))
}

/// All active quota windows across all model buckets, showing bars and bucket names when
/// an account tracks multiple model families (e.g. `agy`: `gemini` and `claude`).
pub(super) fn all_buckets_left(status: &AccountStatus, now: DateTime<Utc>) -> Option<String> {
    let default_bucket = ModelBucket::default_bucket();
    let active: Vec<&QuotaWindow> = status
        .windows
        .iter()
        .filter(|window| window.remaining.is_some())
        .filter(|window| window.resets_at.is_none_or(|reset| reset > now))
        .collect();
    if active.is_empty() {
        return None;
    }
    let has_named_bucket = active.iter().any(|window| window.bucket != default_bucket);
    if !has_named_bucket {
        return windows_left(status, &default_bucket, now);
    }
    let parts: Vec<String> = active
        .into_iter()
        .filter_map(|window| {
            let remaining = window.remaining?;
            let bar = quota_bar(remaining.value(), DETAIL_BAR_WIDTH);
            let period = match window.period() {
                Some(period) => period.label(),
                None => &window.window_name,
            };
            if window.bucket == default_bucket {
                Some(format!("{period} {bar} {remaining} left"))
            } else {
                Some(format!("{} {period} {bar} {remaining} left", window.bucket))
            }
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join(" | "))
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
                if st.last_probe_error.is_some() && !label.starts_with('~') && label != RESET_LABEL
                {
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
    let stale = st.last_probe_error.is_some();
    if let Some(budget) = st.key_budget.as_ref() {
        lines.push(budget.compact_label(stale));
    }
    for metric in &st.metrics {
        lines.push(metric.compact_label(stale));
    }
    if lines.is_empty() {
        return vec!["unknown".to_owned()];
    }
    lines
}

pub(super) fn account_state(
    account: &AccountConfig,
    status: Option<&AccountStatus>,
    bucket: &ModelBucket,
    now: DateTime<Utc>,
) -> AccountState {
    match toly_core::AccountStatus::classify(account, status, bucket, now) {
        toly_core::AccountHealth::Disabled => AccountState::Disabled,
        toly_core::AccountHealth::AuthRequired => AccountState::AuthRequired,
        toly_core::AccountHealth::ProbeError => AccountState::ProbeError,
        toly_core::AccountHealth::Cooling(rem) => AccountState::Cooling(rem),
        toly_core::AccountHealth::Exhausted => AccountState::Exhausted,
        toly_core::AccountHealth::Partial => AccountState::Partial,
        toly_core::AccountHealth::Unknown => AccountState::Unknown,
        toly_core::AccountHealth::Ready => AccountState::Ready,
    }
}

/// The colour of a state, which only reinforces the word that names it.
pub(super) fn state_style(state: AccountState, theme: &Theme) -> Style {
    match state {
        AccountState::Disabled | AccountState::Unknown => theme.muted(),
        AccountState::AuthRequired | AccountState::Partial => theme.warn(),
        AccountState::ProbeError | AccountState::Cooling(_) | AccountState::Exhausted => {
            theme.danger()
        }
        AccountState::Ready => theme.leaf(),
    }
}

/// A window's length and the bucket it limits, when that is not the whole account.
fn window_name(provider: Option<toly_core::ProviderKind>, window: &QuotaWindow) -> String {
    let bucket =
        if provider == Some(toly_core::ProviderKind::Agy) && window.bucket.as_str() == "claude" {
            "claude+gpt"
        } else {
            window.bucket.as_str()
        };
    let length = window.period().map_or_else(
        || window.window_name.clone(),
        |period| period.label().to_owned(),
    );
    if window.bucket == ModelBucket::default_bucket() {
        length
    } else {
        format!("{length} {bucket}")
    }
}

fn window_line(
    provider: Option<toly_core::ProviderKind>,
    window: &QuotaWindow,
    now: DateTime<Utc>,
    theme: &Theme,
) -> Line<'static> {
    let name = window_name(provider, window);
    if window.is_unlimited() {
        return Line::from(format!("{name:<NAME_WIDTH$} unlimited"));
    }
    let expired = window.has_reset_at(now);
    let remaining = window.remaining.filter(|_| !expired);
    let reset = match window.resets_at {
        _ if expired => "expired".to_owned(),
        Some(at) => format!("resets in {}", span(at.signed_duration_since(now))),
        None => String::new(),
    };
    let (bar, mut style, label) = bar_of(remaining, theme);
    if window.is_exhausted_at(now) {
        style = theme.danger();
    }
    Line::from(vec![
        Span::raw(format!("{name:<NAME_WIDTH$} ")),
        Span::styled(format!("{bar} {label:<12}"), style),
        Span::raw(reset),
    ])
}

fn quota_bar(pct: u8, width: usize) -> String {
    let filled = usize::from(pct) * width / usize::from(toly_core::MAX_REMAINING_PERCENT);
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

/// The bar, colour and words for what is left.
fn bar_of(
    remaining: Option<toly_core::RemainingPercent>,
    theme: &Theme,
) -> (String, Style, String) {
    remaining.map_or_else(
        || {
            (
                "░".repeat(QUOTA_BAR_WIDTH),
                theme.muted(),
                "unknown".to_owned(),
            )
        },
        |value| {
            let pct = value.value();
            let bar = quota_bar(pct, QUOTA_BAR_WIDTH);
            let style = if pct < QUOTA_CRITICAL_PERCENT {
                theme.danger()
            } else if pct < QUOTA_LOW_PERCENT {
                theme.warn()
            } else {
                theme.leaf()
            };
            (bar, style, format!("{value} left"))
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use toly_core::RemainingPercent;

    #[test]
    fn all_buckets_left_shows_all_families_even_when_one_is_zero() {
        let now = Utc::now();
        let future = now + TimeDelta::hours(2);
        let mut status = AccountStatus::empty("lucas-agy".parse().expect("id"));
        status.windows.push(QuotaWindow {
            bucket: "gemini".parse().expect("bucket"),
            window_name: "weekly".to_owned(),
            remaining: RemainingPercent::rounded_up(0.0),
            resets_at: Some(future),
        });
        status.windows.push(QuotaWindow {
            bucket: "claude".parse().expect("bucket"),
            window_name: "5h".to_owned(),
            remaining: RemainingPercent::rounded_up(30.0),
            resets_at: Some(future),
        });
        status.windows.push(QuotaWindow {
            bucket: "claude".parse().expect("bucket"),
            window_name: "weekly".to_owned(),
            remaining: RemainingPercent::rounded_up(65.0),
            resets_at: Some(future),
        });

        let summary = all_buckets_left(&status, now).expect("summary");
        assert_eq!(
            summary,
            "gemini week ░░░░░ 0% left | claude 5h █░░░░ 30% left | claude week ███░░ 65% left"
        );
    }
}
