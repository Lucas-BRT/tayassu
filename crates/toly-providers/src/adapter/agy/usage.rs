//! How the quota of an `agy` account is read.

use crate::adapter::agy::{AGY_PROBE_TIMEOUT_SECS, AgyAdapter};
use crate::adapter::{ProbeCommand, ProbeOutput};
use crate::error::ProviderError;
use crate::provider::QuotaSource;
use chrono::{DateTime, Local, NaiveDateTime, Utc};
use toly_core::{
    AGY_PROBE_COOLDOWN_REASON_PREFIX, AccountConfig, CooldownEntry, ModelBucket, ProviderKind,
    QuotaWindow, RemainingPercent,
};

/// Substring marker emitted by `agy` when a profile has no stored OAuth credentials.
pub(in crate::adapter) const AGY_AUTH_REQUIRED_MARKER: &str = "authentication required";

/// Minimum number of whitespace-separated columns in an `agy /usage` quota row.
const AGY_MIN_ROW_COLUMNS: usize = 3;

/// AGY marker for a quota window that does not apply to the current account.
const AGY_DISABLED_WINDOW: &str = "disabled";

/// Expected length of a short timezone offset like `-03` or `+05`.
const SHORT_TZ_OFFSET_LEN: usize = 3;

/// Expected length of a colon-separated timezone offset like `-03:00`.
const COLON_TZ_OFFSET_LEN: usize = 6;

/// Expected length of a compact timezone offset like `-0300`.
const COMPACT_TZ_OFFSET_LEN: usize = 5;

impl AgyAdapter {
    fn normalize_bucket(group: &str) -> Result<ModelBucket, ProviderError> {
        let lowered = group.trim().to_ascii_lowercase();
        let slug = if lowered.contains("gemini") {
            "gemini".to_owned()
        } else if lowered.contains("claude") {
            "claude".to_owned()
        } else {
            slugify(group)
        };

        slug.parse().map_err(|err| ProviderError::ParseUsage {
            provider: ProviderKind::Agy,
            reason: format!("invalid model group '{group}': {err}"),
        })
    }

    fn normalize_window_name(raw_label: &str) -> String {
        let lowered = raw_label.trim().to_ascii_lowercase();
        if lowered.contains("five hour")
            || lowered.contains("5 hour")
            || lowered.contains("5h")
            || lowered.starts_with("fhour ")
        {
            "5h".to_owned()
        } else if lowered.contains("weekly") || lowered.contains("week") {
            "weekly".to_owned()
        } else {
            lowered.replace(' ', "-")
        }
    }

    fn is_quota_row(columns: &[&str]) -> bool {
        let window_col = columns[1].to_ascii_lowercase();
        let value_col = columns[2].trim();
        value_col.contains('%')
            || value_col.eq_ignore_ascii_case(AGY_DISABLED_WINDOW)
            || window_col.contains("limit")
            || window_col.contains("remaining")
            || window_col.contains("hour")
            || window_col.contains("week")
    }

    fn parse_reset_timestamp(raw: &str) -> Result<DateTime<Utc>, ProviderError> {
        let trimmed = raw.trim();
        let normalized = normalize_offset_suffix(trimmed);

        if let Ok(dt) = DateTime::parse_from_str(&normalized, "%Y-%m-%d %H:%M %z") {
            return Ok(dt.with_timezone(&Utc));
        }
        if let Ok(dt) = DateTime::parse_from_rfc3339(&normalized) {
            return Ok(dt.with_timezone(&Utc));
        }
        if let Ok(naive) = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%d %H:%M") {
            let utc_dt = naive
                .and_local_timezone(Local)
                .earliest()
                .map_or_else(|| naive.and_utc(), |local| local.with_timezone(&Utc));
            return Ok(utc_dt);
        }

        Err(ProviderError::ParseUsage {
            provider: ProviderKind::Agy,
            reason: format!("unrecognized reset timestamp '{trimmed}'"),
        })
    }
}

impl QuotaSource for AgyAdapter {
    fn probe_command(&self) -> Option<ProbeCommand> {
        Some(ProbeCommand {
            args: vec![
                "--print-timeout".to_owned(),
                format!("{AGY_PROBE_TIMEOUT_SECS}s"),
                "--print=/usage".to_owned(),
                "--output-format".to_owned(),
                "json".to_owned(),
            ],
        })
    }

    fn parse_usage_output(
        &self,
        account: &AccountConfig,
        raw_output: &str,
        now: DateTime<Utc>,
    ) -> Result<ProbeOutput, ProviderError> {
        if raw_output
            .to_ascii_lowercase()
            .contains(AGY_AUTH_REQUIRED_MARKER)
        {
            return Err(ProviderError::AuthenticationRequired {
                provider: ProviderKind::Agy,
                account_id: account.id.clone(),
            });
        }

        let answer = json_answer(raw_output);
        let limits = match &answer {
            Some(answer) => match agy_limits_from_json(answer)? {
                Some(limits) => limits,
                None => Self::limits_from_text(answer["response"].as_str().unwrap_or_default())?,
            },
            None => Self::limits_from_text(raw_output)?,
        };
        if limits.is_empty() {
            return Err(agy_parse_error("no quota rows found in /usage output"));
        }

        let mut output = ProbeOutput::default();
        for limit in limits {
            let Some(remaining) = limit.remaining else {
                continue;
            };
            // Agy uses the Unix epoch when the quota window has not started.
            let resets_at = limit
                .resets_at
                .filter(|reset| *reset > DateTime::<Utc>::UNIX_EPOCH);

            if remaining.is_exhausted()
                && let Some(reset_instant) = resets_at
                && reset_instant > now
            {
                output.cooldowns.push(CooldownEntry {
                    bucket: limit.bucket.clone(),
                    resets_at: reset_instant,
                    reason: format!("{AGY_PROBE_COOLDOWN_REASON_PREFIX}{}", limit.window_name),
                });
            }

            output.windows.push(QuotaWindow {
                window_name: limit.window_name,
                bucket: limit.bucket,
                remaining: Some(remaining),
                resets_at,
            });
        }

        Ok(output)
    }
}

impl AgyAdapter {
    /// The quota rows of the tab-separated or column-aligned `/usage` text.
    fn limits_from_text(text: &str) -> Result<Vec<AgyLimit>, ProviderError> {
        let mut limits = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("quota:") {
                continue;
            }

            let columns = split_table_columns(trimmed);
            if columns.len() < AGY_MIN_ROW_COLUMNS || !Self::is_quota_row(&columns) {
                continue;
            }

            let bucket = Self::normalize_bucket(columns[0])?;
            let window_name = Self::normalize_window_name(columns[1]);

            if columns[2].eq_ignore_ascii_case(AGY_DISABLED_WINDOW) {
                limits.push(AgyLimit {
                    bucket,
                    window_name,
                    remaining: None,
                    resets_at: None,
                });
                continue;
            }

            let pct_raw = columns[2].strip_suffix('%').unwrap_or(columns[2]);
            let pct_value: u8 = pct_raw.parse().map_err(|err| {
                agy_parse_error(format!(
                    "invalid percentage '{}' in line '{trimmed}': {err}",
                    columns[2]
                ))
            })?;
            let remaining = RemainingPercent::try_from(pct_value).map_err(|err| {
                agy_parse_error(format!(
                    "out-of-range percentage in line '{trimmed}': {err}"
                ))
            })?;

            let resets_at = columns
                .get(3)
                .map(|raw_ts| Self::parse_reset_timestamp(raw_ts))
                .transpose()?;

            limits.push(AgyLimit {
                bucket,
                window_name,
                remaining: Some(remaining),
                resets_at,
            });
        }
        Ok(limits)
    }
}

/// One limit of the `/usage` answer.
struct AgyLimit {
    bucket: ModelBucket,
    window_name: String,
    /// `None` for a limit that does not apply to the account.
    remaining: Option<RemainingPercent>,
    resets_at: Option<DateTime<Utc>>,
}

fn agy_parse_error(reason: impl Into<String>) -> ProviderError {
    ProviderError::ParseUsage {
        provider: ProviderKind::Agy,
        reason: reason.into(),
    }
}

/// The JSON object the output starts with; whatever follows it, such as the error
/// stream, is ignored.
fn json_answer(output: &str) -> Option<serde_json::Value> {
    serde_json::Deserializer::from_str(output.trim_start())
        .into_iter::<serde_json::Value>()
        .next()?
        .ok()
        .filter(serde_json::Value::is_object)
}

/// The typed limits of a JSON answer; `None` when it has no groups of them, which
/// leaves its text. A limit that cannot be read fails the whole answer, because leaving
/// it out could hide an exhausted one.
fn agy_limits_from_json(
    answer: &serde_json::Value,
) -> Result<Option<Vec<AgyLimit>>, ProviderError> {
    let Some(groups) = answer["command"]["data"]["groups"].as_array() else {
        return Ok(None);
    };
    let mut limits = Vec::new();
    for group in groups {
        let name = group["name"]
            .as_str()
            .ok_or_else(|| agy_parse_error("quota group without a name"))?;
        let bucket = AgyAdapter::normalize_bucket(name)?;
        let entries = group["buckets"]
            .as_array()
            .ok_or_else(|| agy_parse_error("quota group without limits"))?;
        for entry in entries {
            let window_name = entry["name"]
                .as_str()
                .map(AgyAdapter::normalize_window_name)
                .ok_or_else(|| agy_parse_error("quota limit without a name"))?;
            // A disabled limit reports itself as full, so this is checked first.
            let (remaining, resets_at) = if entry["disabled"].as_bool() == Some(true) {
                (None, None)
            } else {
                let resets_at = entry["reset_time"]
                    .as_str()
                    .filter(|time| !time.is_empty())
                    .map(AgyAdapter::parse_reset_timestamp)
                    .transpose()?;
                (
                    Some(percent_of_fraction(&entry["remaining_fraction"])?),
                    resets_at,
                )
            };
            limits.push(AgyLimit {
                bucket: bucket.clone(),
                window_name,
                remaining,
                resets_at,
            });
        }
    }
    Ok(Some(limits))
}

/// A remaining fraction as a percentage, rounded up so that a small remainder does not
/// read as exhausted.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the validated percentage fits in u8"
)]
fn percent_of_fraction(value: &serde_json::Value) -> Result<RemainingPercent, ProviderError> {
    let fraction = value
        .as_f64()
        .filter(|fraction| (0.0..=1.0).contains(fraction))
        .ok_or_else(|| agy_parse_error("invalid remaining fraction"))?;
    let percent = (fraction * f64::from(toly_core::MAX_REMAINING_PERCENT)).ceil() as u8;
    RemainingPercent::try_from(percent).map_err(|_| agy_parse_error("invalid remaining fraction"))
}

pub(in crate::adapter) fn slugify(raw: &str) -> String {
    let mut result = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            result.push(ch);
            prev_dash = false;
        } else if !prev_dash && !result.is_empty() {
            result.push('-');
            prev_dash = true;
        }
    }
    result.trim_end_matches('-').to_owned()
}

/// Splits a whitespace-aligned table row on runs of two or more ASCII spaces.
pub(in crate::adapter) fn split_table_columns(line: &str) -> Vec<&str> {
    if line.contains('\t') {
        return line
            .split('\t')
            .map(str::trim)
            .filter(|segment| !segment.is_empty())
            .collect();
    }

    let mut columns = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0;
    let mut idx = 0;

    while idx < bytes.len() {
        if bytes[idx] == b' ' && idx + 1 < bytes.len() && bytes[idx + 1] == b' ' {
            let segment = line[start..idx].trim();
            if !segment.is_empty() {
                columns.push(segment);
            }
            while idx < bytes.len() && bytes[idx] == b' ' {
                idx += 1;
            }
            start = idx;
        } else {
            idx += 1;
        }
    }

    let tail = line[start..].trim();
    if !tail.is_empty() {
        columns.push(tail);
    }
    columns
}

/// Expands short timezone offsets (`-03`, `+05`) into `+HHMM` / `-HHMM` for `chrono`.
fn normalize_offset_suffix(raw: &str) -> String {
    let Some((prefix, tz)) = raw.rsplit_once(' ') else {
        return raw.to_owned();
    };
    let tz_bytes = tz.as_bytes();
    if tz_bytes.len() == SHORT_TZ_OFFSET_LEN
        && matches!(tz_bytes[0], b'+' | b'-')
        && tz_bytes[1].is_ascii_digit()
        && tz_bytes[2].is_ascii_digit()
    {
        return format!("{prefix} {tz}00");
    }
    if tz_bytes.len() == COLON_TZ_OFFSET_LEN
        && matches!(tz_bytes[0], b'+' | b'-')
        && tz_bytes[3] == b':'
    {
        let compact: String = tz.chars().filter(|&ch| ch != ':').collect();
        if compact.len() == COMPACT_TZ_OFFSET_LEN {
            return format!("{prefix} {compact}");
        }
    }
    raw.to_owned()
}
