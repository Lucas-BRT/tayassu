use crate::*;
use chrono::Utc;
use toly_core::{AccountConfig, ModelBucket, ProviderKind};

#[test]
fn passive_rate_limit_detection_records_cooldown() {
    let account = AccountConfig::new(
        "agy-pro".parse().expect("id"),
        ProviderKind::Agy,
        "Pro".parse().expect("label"),
    );
    let now = Utc::now();
    let entry = AgyAdapter
        .detect_rate_limit(
            &account,
            &ModelBucket::default_bucket(),
            "Error: HTTP 429 rate limit exceeded",
            now,
        )
        .expect("rate limit should be detected");

    assert!(entry.is_active(now));
    assert_eq!(
        entry.resets_at.signed_duration_since(now).num_seconds(),
        toly_core::DEFAULT_FALLBACK_COOLDOWN_SECS
    );

    let parsed_duration = ClaudeAdapter
        .detect_rate_limit(
            &account,
            &ModelBucket::default_bucket(),
            "Usage limit reached. Please try again in 2h 30m.",
            now,
        )
        .expect("duration hint should be parsed");
    assert_eq!(
        parsed_duration
            .resets_at
            .signed_duration_since(now)
            .num_minutes(),
        150
    );
}

/// The `agy` answer of the report: the quota of its third-party models is used up, with
/// the reset some six days ahead.
#[test]
fn agy_third_party_quota_keeps_the_reported_reset_on_the_claude_bucket() {
    const HOURS: i64 = 136;
    const MINUTES: i64 = 12;
    let account = AccountConfig::new(
        "agy-pro".parse().expect("id"),
        ProviderKind::Agy,
        "Pro".parse().expect("label"),
    );
    let now = Utc::now();
    let output = format!("Error: 429 Third-party quota reached. Resets in {HOURS}h{MINUTES}m.");
    let detect = |bucket: &ModelBucket| {
        AgyAdapter
            .detect_rate_limit(&account, bucket, &output, now)
            .expect("rate limit")
    };

    let on_default = detect(&ModelBucket::default_bucket());

    assert_eq!(on_default.bucket.as_str(), "claude");
    assert_eq!(
        on_default
            .resets_at
            .signed_duration_since(now)
            .num_minutes(),
        HOURS * 60 + MINUTES
    );
    // A run that named its bucket keeps it.
    let gemini: ModelBucket = "gemini".parse().expect("bucket");
    assert_eq!(detect(&gemini).bucket, gemini);
}

#[test]
fn rate_limit_detection_ignores_embedded_429_and_prefers_retry_hint() {
    const FIVE_HOURS_PLUS_RETRY_MINUTES: i64 = 20;
    const RETRY_AFTER_SECS: i64 = 120;
    let account = AccountConfig::new(
        "c".parse().expect("id"),
        ProviderKind::Claude,
        "C".parse().expect("label"),
    );
    let now = Utc::now();
    let bucket = ModelBucket::default_bucket();
    let detect = |text: &str| ClaudeAdapter.detect_rate_limit(&account, &bucket, text, now);

    assert!(detect("listening on port 4291 id=a429b").is_none());
    assert!(detect("status: 429").is_some());

    let hint = detect("5 hour limit reached. Try again in 20 minutes").expect("hint");
    assert_eq!(
        hint.resets_at.signed_duration_since(now).num_minutes(),
        FIVE_HOURS_PLUS_RETRY_MINUTES
    );
    let bare = detect("429 Too Many Requests, retry-after: 120").expect("bare");
    assert_eq!(
        bare.resets_at.signed_duration_since(now).num_seconds(),
        RETRY_AFTER_SECS
    );
    let unrelated = detect("operation took 1s\nHTTP status: 429").expect("status");
    assert_eq!(
        unrelated.resets_at.signed_duration_since(now).num_seconds(),
        toly_core::DEFAULT_FALLBACK_COOLDOWN_SECS,
    );
    for invalid in [
        "retry-after: -120",
        "retry-after: 1.5",
        "try again in 2 weeks",
    ] {
        let detected = detect(&format!("429 Too Many Requests, {invalid}")).expect("status");
        assert_eq!(
            detected.resets_at.signed_duration_since(now).num_seconds(),
            toly_core::DEFAULT_FALLBACK_COOLDOWN_SECS,
            "{invalid}",
        );
    }
    let days = detect("usage limit reached, resets in 2 days").expect("days");
    assert_eq!(days.resets_at.signed_duration_since(now).num_hours(), 48);
}

#[test]
fn rate_limit_detector_handles_multibyte_utf8_and_later_retry_anchors() {
    let account = AccountConfig::new(
        "c".parse().expect("id"),
        ProviderKind::Claude,
        "C".parse().expect("label"),
    );
    let now = Utc::now();
    let bucket = ModelBucket::default_bucket();
    let text = "─── ❯ Atenção: operação falhou ─── Error: rate limit — please wait for output, try again in 5m";
    let entry = ClaudeAdapter
        .detect_rate_limit(&account, &bucket, text, now)
        .expect("must not panic on multibyte UTF-8 and must detect limit");
    assert_eq!(entry.resets_at.signed_duration_since(now).num_minutes(), 5);
}
