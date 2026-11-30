//! Credits and spend control in a Codex `account/rateLimits/read` answer.
//!
//! The quota windows of the same answer are read by the parent module.

use chrono::DateTime;
use serde_json::Value;
use toly_core::{Metric, MetricReading, MetricRole, MetricScope};

/// The plain plan limit, the only reached type that leaves credits able to pay.
const PLAN_LIMIT_REACHED: &str = "rate_limit_reached";
/// Longest amount kept; real ones are far shorter.
const MAX_AMOUNT_LENGTH: usize = 24;

/// Credits, the reserve for when the plan's limits are used up, and the account's own
/// spending cap. Anything not understood is left out, which counts as not usable.
pub(super) fn metrics(answer: &Value) -> Vec<Metric> {
    let limits = match &answer["rateLimitsByLimitId"]["codex"] {
        Value::Null => &answer["rateLimits"],
        codex => codex,
    };
    let cap = spend_cap(limits);
    let cap_reached = cap
        .as_ref()
        .is_some_and(|cap| cap.role == MetricRole::Cap { reached: true });
    [credits(limits, cap_reached), cap]
        .into_iter()
        .flatten()
        .collect()
}

fn credits(limits: &Value, cap_reached: bool) -> Option<Metric> {
    let credits = &limits["credits"];
    let has_credits = credits["hasCredits"].as_bool()?;
    let unlimited = credits["unlimited"].as_bool()?;
    let held = cap_reached
        || limits["spendControlReached"].as_bool() == Some(true)
        || match &limits["rateLimitReachedType"] {
            Value::Null => false,
            reached => reached.as_str() != Some(PLAN_LIMIT_REACHED),
        };
    Some(Metric {
        scope: MetricScope::Account,
        period: None,
        reading: MetricReading::Credits {
            balance: amount(&credits["balance"]),
            unlimited,
        },
        role: MetricRole::Reserve {
            usable: (has_credits || unlimited) && !held,
        },
    })
}

fn spend_cap(limits: &Value) -> Option<Metric> {
    let cap = &limits["individualLimit"];
    let remaining = cap["remainingPercent"].as_i64()?;
    Some(Metric {
        scope: MetricScope::Account,
        // The answer states when it resets, but not the span it counts over.
        period: None,
        reading: MetricReading::Allowance {
            used: amount(&cap["used"])?,
            limit: amount(&cap["limit"])?,
            resets_at: cap["resetsAt"]
                .as_i64()
                .and_then(|seconds| DateTime::from_timestamp(seconds, 0)),
        },
        role: MetricRole::Cap {
            reached: remaining <= 0 || limits["spendControlReached"].as_bool() == Some(true),
        },
    })
}

/// An amount as the provider wrote it. It ends up on the terminal, so only a plain
/// decimal number is kept.
fn amount(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, "0"));
    (text.len() <= MAX_AMOUNT_LENGTH && digits(whole) && digits(fraction)).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn usable(limits: &Value) -> bool {
        let metrics = metrics(&json!({ "rateLimits": limits }));
        metrics[0].role == MetricRole::Reserve { usable: true }
    }

    fn with(name: &str, value: Value) -> Value {
        let mut limits =
            json!({"credits": {"hasCredits": true, "unlimited": false, "balance": "12.5"}});
        limits[name] = value;
        limits
    }

    fn cap(remaining: i64) -> Value {
        json!({"used": "40", "limit": "100", "remainingPercent": remaining, "resetsAt": 2_000_000_000})
    }

    #[test]
    fn credits_are_usable_only_while_nothing_holds_them() {
        assert!(usable(&with("spendControlReached", Value::Null)));
        assert!(usable(&with(
            "rateLimitReachedType",
            json!("rate_limit_reached")
        )));
        assert!(usable(&with("individualLimit", cap(60))));
        assert!(usable(
            &json!({"credits": {"hasCredits": false, "unlimited": true}})
        ));

        assert!(!usable(
            &json!({"credits": {"hasCredits": false, "unlimited": false}})
        ));
        assert!(!usable(&with("spendControlReached", json!(true))));
        assert!(!usable(&with("individualLimit", cap(0))));
        for reached in ["workspace_member_credits_depleted", "something_new"] {
            assert!(
                !usable(&with("rateLimitReachedType", json!(reached))),
                "{reached}"
            );
        }
    }

    #[test]
    fn the_codex_limit_wins_and_the_spending_cap_is_kept() {
        let read = metrics(&json!({
            "rateLimits": {},
            "rateLimitsByLimitId": {"codex": with("individualLimit", cap(60))}
        }));

        assert_eq!(
            read[0].reading,
            MetricReading::Credits {
                balance: Some("12.5".to_owned()),
                unlimited: false
            }
        );
        assert_eq!(
            read[1].reading,
            MetricReading::Allowance {
                used: "40".to_owned(),
                limit: "100".to_owned(),
                resets_at: DateTime::from_timestamp(2_000_000_000, 0),
            }
        );
        assert_eq!(read[1].role, MetricRole::Cap { reached: false });
    }

    #[test]
    fn only_plain_numbers_are_kept_as_amounts() {
        for text in ["0", "12.5", "-3"] {
            assert_eq!(amount(&json!(text)), Some(text.to_owned()));
        }
        for text in [
            "",
            "-",
            "1.",
            ".5",
            "1e9",
            "5 USD",
            "\u{1b}[2J",
            "1234567890123456789012345",
        ] {
            assert_eq!(amount(&json!(text)), None, "{text:?}");
        }
    }

    #[test]
    fn an_answer_without_credits_reports_nothing() {
        assert_eq!(
            metrics(&json!({"rateLimits": {"primary": null}})),
            Vec::new()
        );
    }
}
