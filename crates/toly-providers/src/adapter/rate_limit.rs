//! Rate-limit signals in the output of a CLI.

/// Substring markers indicating a CLI hit a rate or usage limit.
pub(in crate::adapter) const RATE_LIMIT_MARKERS: &[&str] = &[
    "rate limit",
    "usage limit",
    "quota exceeded",
    "too many requests",
    "resource_exhausted",
    "limit reached",
];

/// Keywords near a rate-limit marker confirming an error context.
const ERROR_KEYWORDS: &[&str] = &[
    "error", "429", "limit", "exceeded", "blocked", "throttl", "quota",
];

/// Byte radius inspected around a rate-limit marker (snapped to UTF-8 char boundaries).
const MARKER_CONTEXT_BYTES: usize = 30;

/// Phrases that introduce the time to wait inside a rate-limit message.
const RETRY_ANCHORS: &[&[&str]] = &[
    &["try", "again", "in"],
    &["retry", "after"],
    &["retry", "in"],
    &["resets", "in"],
    &["reset", "in"],
    &["wait"],
];

/// HTTP status text that only counts as a rate-limit marker when it stands alone.
const HTTP_TOO_MANY_REQUESTS: &str = "429";

/// Seconds per day used when parsing textual retry-after durations.
const SECS_PER_DAY: i64 = 24 * SECS_PER_HOUR;

/// Seconds per minute used when parsing textual retry-after durations.
const SECS_PER_MINUTE: i64 = 60;

/// Seconds per hour used when parsing textual retry-after durations.
const SECS_PER_HOUR: i64 = 3600;

/// Maximum retry-after duration (7 days in seconds) accepted from unstructured CLI stderr.
const MAX_PARSED_COOLDOWN_SECS: i64 = 7 * SECS_PER_DAY;

/// Extracts an approximate cooldown duration in seconds from rate-limit stderr messages
/// such as `"try again in 45 minutes"`, `"resets in 2h 30m"`, or `"retry-after: 120s"`.
pub(in crate::adapter) fn parse_retry_after_secs(lowered: &str) -> Option<i64> {
    let normalized = lowered.replace("retry-after", "retry after");
    let tokens: Vec<&str> = normalized
        .split(|ch: char| !ch.is_ascii_alphanumeric() && !matches!(ch, '-' | '+' | '.'))
        .map(|token| token.trim_end_matches('.'))
        .filter(|token| !token.is_empty())
        .collect();

    let mut candidate_anchors: Vec<(usize, &[&str])> = Vec::new();
    for &anchor in RETRY_ANCHORS {
        for (pos, window) in tokens.windows(anchor.len()).enumerate() {
            if window == anchor {
                candidate_anchors.push((pos + anchor.len(), anchor));
            }
        }
    }
    candidate_anchors.sort_by_key(|&(start, _)| start);

    for (start, anchor) in candidate_anchors {
        if let Some(secs) = parse_duration_from_tokens(&tokens, start, anchor) {
            return Some(secs);
        }
    }
    None
}

fn parse_duration_from_tokens(tokens: &[&str], start: usize, anchor: &[&str]) -> Option<i64> {
    let mut total_secs: i64 = 0;
    let mut idx = start;
    while idx < tokens.len() {
        let token = tokens[idx];
        if let Some(secs) = parse_compact_duration_token(token) {
            total_secs = total_secs.saturating_add(secs);
            idx += 1;
        } else if let Ok(value) = token.parse::<i64>()
            && value > 0
        {
            let multiplier = tokens.get(idx + 1).copied().and_then(unit_multiplier_secs);
            match multiplier {
                Some(multiplier) => {
                    total_secs = total_secs.saturating_add(value.saturating_mul(multiplier));
                    idx += 2;
                }
                None if idx == start
                    && anchor == ["retry", "after"]
                    && tokens.get(idx + 1).is_none() =>
                {
                    total_secs = value;
                    break;
                }
                None => break,
            }
        } else if total_secs > 0 && token == "and" {
            idx += 1;
        } else {
            break;
        }
    }

    (total_secs > 0 && total_secs <= MAX_PARSED_COOLDOWN_SECS).then_some(total_secs)
}

/// Returns `true` when `text` mentions HTTP status 429 as a standalone number.
pub(in crate::adapter) fn mentions_status_429(text: &str) -> bool {
    text.match_indices(HTTP_TOO_MANY_REQUESTS)
        .any(|(pos, found)| {
            let before = text[..pos].chars().next_back();
            let after = text[pos + found.len()..].chars().next();
            !before.is_some_and(|ch| ch.is_ascii_alphanumeric())
                && !after.is_some_and(|ch| ch.is_ascii_alphanumeric())
        })
}

/// Returns `true` when any occurrence of `marker` in `lowered` appears near an error keyword,
/// snapping slice bounds to valid UTF-8 character boundaries.
pub(in crate::adapter) fn is_marker_adjacent_to_error_keyword(lowered: &str, marker: &str) -> bool {
    lowered.match_indices(marker).any(|(marker_pos, _)| {
        let mut start = marker_pos.saturating_sub(MARKER_CONTEXT_BYTES);
        while start > 0 && !lowered.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = std::cmp::min(
            lowered.len(),
            marker_pos + marker.len() + MARKER_CONTEXT_BYTES,
        );
        while end < lowered.len() && !lowered.is_char_boundary(end) {
            end += 1;
        }
        let window = &lowered[start..end];
        ERROR_KEYWORDS.iter().any(|kw| window.contains(*kw))
    })
}

fn parse_compact_duration_token(token: &str) -> Option<i64> {
    let mut remaining = token.strip_prefix('+').unwrap_or(token);
    let mut total: i64 = 0;
    while !remaining.is_empty() {
        let unit_start = remaining.find(|ch: char| !ch.is_ascii_digit())?;
        let (digits, suffix) = remaining.split_at(unit_start);
        let value: i64 = digits.parse().ok()?;
        let multiplier = match suffix.as_bytes().first()? {
            b'h' => SECS_PER_HOUR,
            b'm' => SECS_PER_MINUTE,
            b's' => 1,
            b'd' => SECS_PER_DAY,
            _ => return None,
        };
        total = total.saturating_add(value.saturating_mul(multiplier));
        remaining = &suffix[1..];
    }
    (total > 0).then_some(total)
}

fn unit_multiplier_secs(unit: &str) -> Option<i64> {
    match unit {
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(SECS_PER_HOUR),
        "m" | "min" | "mins" | "minute" | "minutes" => Some(SECS_PER_MINUTE),
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1),
        "d" | "day" | "days" => Some(SECS_PER_DAY),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
