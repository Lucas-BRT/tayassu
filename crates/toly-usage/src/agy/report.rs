//! Quota in the JSON `agy` pipes to its status line.

use crate::snapshot::percent_left;
use chrono::{DateTime, Utc};
use serde_json::Value;
use toly_core::{MAX_REMAINING_PERCENT, ModelBucket, QuotaWindow};

/// Quota ids of the status line input with the bucket and window name the `/usage`
/// probe gives the same limit. Other ids are ignored.
const STATUSLINE_METERS: &[(&str, &str, &str)] = &[
    ("gemini-5h", "gemini", "5h"),
    ("gemini-weekly", "gemini", "weekly"),
    ("3p-5h", "claude", "5h"),
    ("3p-weekly", "claude", "weekly"),
];

/// Reads the `quota` map of the `agy` status line input. A disabled limit reports itself
/// as full, so it is left out, as is anything missing or invalid. Nothing else of the
/// input is read: it also carries the account's email.
#[must_use]
pub fn parse_agy_statusline(input: &Value) -> Vec<QuotaWindow> {
    STATUSLINE_METERS
        .iter()
        .filter_map(|(id, bucket, name)| {
            let meter = &input["quota"][*id];
            if meter["disabled"].as_bool() == Some(true) {
                return None;
            }
            let left = meter["remaining_fraction"].as_f64()? * f64::from(MAX_REMAINING_PERCENT);
            let resets_at = DateTime::parse_from_rfc3339(meter["reset_time"].as_str()?)
                .ok()?
                .with_timezone(&Utc);
            // `agy` uses the Unix epoch for a window that has not started.
            if resets_at <= DateTime::<Utc>::UNIX_EPOCH {
                return None;
            }
            Some(QuotaWindow {
                window_name: (*name).to_owned(),
                bucket: bucket.parse::<ModelBucket>().ok()?,
                remaining: Some(percent_left(left, left).ok()?),
                resets_at: Some(resets_at),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use toly_core::RemainingPercent;

    #[test]
    fn known_limits_become_the_windows_the_probe_records() {
        let reset = "2027-01-02T07:50:32Z";
        let input = json!({"email": "someone@example.com", "quota": {
            "gemini-weekly": {"remaining_fraction": 0.9378, "reset_time": reset},
            "3p-5h": {"remaining_fraction": 0.0, "reset_time": reset},
            "gemini-5h": {"remaining_fraction": 1.0, "reset_time": reset, "disabled": true},
            "3p-weekly": {"remaining_amount": 12, "reset_time": reset},
            "new-limit": {"remaining_fraction": 0.5, "reset_time": reset}
        }});

        let read: Vec<_> = parse_agy_statusline(&input)
            .into_iter()
            .map(|w| {
                let left = w.remaining.map(RemainingPercent::value);
                (w.bucket.as_str().to_owned(), w.window_name, left)
            })
            .collect();

        assert_eq!(
            read,
            [
                ("gemini".to_owned(), "weekly".to_owned(), Some(94)),
                ("claude".to_owned(), "5h".to_owned(), Some(0)),
            ]
        );
    }

    #[test]
    fn anything_missing_or_invalid_is_left_out() {
        for input in [
            json!({}),
            json!({"quota": {"gemini-5h": {"remaining_fraction": 0.5}}}),
            json!({"quota": {"gemini-5h": {"remaining_fraction": 1.5, "reset_time": "2027-01-02T07:50:32Z"}}}),
            json!({"quota": {"gemini-5h": {"remaining_fraction": 1.0, "reset_time": "1970-01-01T00:00:00Z"}}}),
        ] {
            assert_eq!(parse_agy_statusline(&input), Vec::new(), "{input}");
        }
    }
}
