//! The answer of Claude Code to its `get_usage` control request.
//!
//! The request has no published schema, so only what is understood is read, and a
//! per-model limit in any other form is an error rather than silently left out.

use super::percent_left;
use serde_json::Value;
use toly_core::{MAX_REMAINING_PERCENT, ModelBucket, QuotaWindow};

/// The meters read: key, window label as the usage screen writes it, and model bucket.
/// The labels are what tells routing the length of each window.
const METERS: [(&str, &str, Option<&str>); 4] = [
    ("five_hour", "current session", None),
    ("seven_day", "current week (all models)", None),
    ("seven_day_opus", "current week (opus)", Some("opus")),
    ("seven_day_sonnet", "current week (sonnet)", Some("sonnet")),
];
/// Kinds in the `limits` list that repeat the account meters.
const ACCOUNT_LIMIT_KINDS: [&str; 2] = ["session", "weekly_all"];

/// The windows of a `get_usage` answer. An account without plan limits, such as one
/// paying per request, has none.
pub(super) fn windows(answer: &Value) -> Result<Vec<QuotaWindow>, &'static str> {
    match answer["rate_limits_available"].as_bool() {
        Some(true) => {}
        Some(false) => return Ok(Vec::new()),
        None => return Err("missing Claude rate_limits_available"),
    }
    let limits = &answer["rate_limits"];
    if !limits.is_object() {
        return Err("missing Claude rate limits");
    }
    if has_other_limits(limits) {
        return Err("unrecognized Claude per-model limit");
    }
    let mut windows = Vec::new();
    for (key, label, model) in METERS {
        let meter = &limits[key];
        if meter.is_null() {
            continue;
        }
        // A meter without a reading says nothing about this account.
        if meter["utilization"].is_null() {
            continue;
        }
        let used = meter["utilization"]
            .as_f64()
            .ok_or("invalid Claude utilization")?;
        let resets_at = match &meter["resets_at"] {
            Value::Null => None,
            value => Some(
                value
                    .as_str()
                    .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
                    .ok_or("invalid Claude reset time")?
                    .to_utc(),
            ),
        };
        let bucket = model.map_or_else(
            || Ok(ModelBucket::default_bucket()),
            |name| name.parse().map_err(|_| "invalid Claude model bucket"),
        )?;
        windows.push(QuotaWindow {
            window_name: label.to_owned(),
            bucket,
            remaining: Some(percent_left(f64::from(MAX_REMAINING_PERCENT) - used, used)?),
            resets_at,
        });
    }
    if windows.is_empty() {
        return Err("no Claude meter could be read");
    }
    Ok(windows)
}

/// Statusline keys of the two account meters, in the order of [`METERS`].
const STATUSLINE_METERS: [&str; 2] = ["five_hour", "seven_day"];

/// The account windows in the input Claude Code gives its status line. The input is
/// optional throughout, so anything missing or invalid is left out.
#[must_use]
pub fn parse_claude_statusline(input: &Value) -> Vec<QuotaWindow> {
    let limits = &input["rate_limits"];
    METERS
        .iter()
        .filter(|(key, ..)| STATUSLINE_METERS.contains(key))
        .filter_map(|(key, label, _)| {
            let meter = &limits[*key];
            let used = meter["used_percentage"].as_f64()?;
            let resets_at = chrono::DateTime::from_timestamp(meter["resets_at"].as_i64()?, 0)?;
            let left = percent_left(f64::from(MAX_REMAINING_PERCENT) - used, used).ok()?;
            Some(QuotaWindow {
                window_name: (*label).to_owned(),
                bucket: ModelBucket::default_bucket(),
                remaining: Some(left),
                resets_at: Some(resets_at),
            })
        })
        .collect()
}

/// Whether the answer names a limit that [`METERS`] does not cover.
fn has_other_limits(limits: &Value) -> bool {
    let scoped = limits["model_scoped"]
        .as_array()
        .is_some_and(|list| !list.is_empty());
    let listed = limits["limits"].as_array().is_some_and(|list| {
        list.iter().any(|limit| {
            !limit["scope"].is_null()
                || limit["kind"]
                    .as_str()
                    .is_none_or(|kind| !ACCOUNT_LIMIT_KINDS.contains(&kind))
        })
    });
    scoped || listed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use toly_core::{RemainingPercent, WindowPeriod};

    /// The shape answered by Claude Code 2.1.332, with made-up readings.
    fn answer() -> Value {
        json!({
            "subscription_type": "pro",
            "rate_limits_available": true,
            "rate_limits": {
                "five_hour": {"utilization": 20, "resets_at": "2027-01-02T07:59:00.220851+00:00"},
                "seven_day": {"utilization": 99.5, "resets_at": null},
                "seven_day_opus": null,
                "some_new_key": null,
                "model_scoped": [],
                "limits": [
                    {"kind": "session", "percent": 20, "scope": null},
                    {"kind": "weekly_all", "percent": 99, "scope": null}
                ]
            }
        })
    }

    #[test]
    fn the_account_meters_become_windows_routing_can_name() {
        let windows = windows(&answer()).expect("windows");

        let read: Vec<_> = windows
            .iter()
            .map(|w| (w.period(), w.remaining.map(RemainingPercent::value)))
            .collect();
        // A sliver left is not exhausted.
        assert_eq!(
            read,
            [
                (Some(WindowPeriod::FiveHours), Some(80)),
                (Some(WindowPeriod::Week), Some(1))
            ]
        );
        assert!(windows[0].resets_at.is_some() && windows[1].resets_at.is_none());
    }

    #[test]
    fn the_status_line_input_gives_the_same_two_windows_by_name() {
        let input = json!({"rate_limits": {
            "five_hour": {"used_percentage": 23.5, "resets_at": 1_798_876_800},
            "seven_day": {"used_percentage": 41, "resets_at": 1_799_481_600},
            "spend_limit": {"used_percentage": 3, "resets_at": 1_799_481_600}
        }});

        let read = parse_claude_statusline(&input);

        let names: Vec<_> = read.iter().map(|w| w.window_name.as_str()).collect();
        let asked: Vec<_> = windows(&answer()).expect("windows");
        assert_eq!(names, [&asked[0].window_name, &asked[1].window_name]);
        assert_eq!(read[1].remaining.map(RemainingPercent::value), Some(59));
        for absent in [
            json!({}),
            json!({"rate_limits": {"five_hour": {"used_percentage": 5}}}),
        ] {
            assert_eq!(parse_claude_statusline(&absent), Vec::new());
        }
    }

    #[test]
    fn a_model_meter_has_its_own_bucket() {
        let mut answer = answer();
        answer["rate_limits"]["seven_day_opus"] = json!({"utilization": 100, "resets_at": null});

        let windows = windows(&answer).expect("windows");

        assert_eq!(windows[2].bucket.as_str(), "opus");
        assert_eq!(windows[2].remaining.map(RemainingPercent::value), Some(0));
    }

    #[test]
    fn a_limit_in_an_unknown_form_is_an_error_instead_of_being_dropped() {
        for (key, value) in [
            ("model_scoped", json!([{"model": "x"}])),
            ("limits", json!([{"kind": "weekly_scoped", "scope": null}])),
            (
                "limits",
                json!([{"kind": "weekly_all", "scope": {"model": "x"}}]),
            ),
        ] {
            let mut answer = answer();
            answer["rate_limits"][key] = value;
            assert!(windows(&answer).is_err(), "{key}");
        }
    }

    #[test]
    fn an_account_without_plan_limits_has_no_windows_and_an_empty_plan_is_an_error() {
        assert_eq!(
            windows(&json!({"rate_limits_available": false, "rate_limits": null})),
            Ok(Vec::new())
        );
        assert!(windows(&json!({"rate_limits_available": true, "rate_limits": null})).is_err());
        assert!(windows(&json!({"rate_limits_available": true, "rate_limits": {}})).is_err());
        assert!(windows(&json!({})).is_err());
    }
}
