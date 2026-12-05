//! Core domain model, quota/cooldown state, and account routing for `toly`.

pub mod account;
mod account_values;
mod chain_name;
pub mod compaction_breakeven;
pub mod context;
pub mod error;
mod model_name;
pub mod quota;
mod relative_link;
pub mod router;
pub mod session;
pub mod task;
pub mod telemetry;
pub mod telemetry_calibration;
pub mod telemetry_overhead;
pub mod telemetry_provenance;
pub mod usage;

pub use account::{
    AccountConfig, AccountId, DEFAULT_MODEL_BUCKET, MAX_ACCOUNT_ID_LEN, MAX_MODEL_BUCKET_LEN,
    ModelBucket, ProviderKind, ShareBetweenAccounts, ShareCategory, Sharing,
};
pub use account_values::{AccountLabel, DEFAULT_ACCOUNT_PRIORITY, Priority, Shade};
pub use chain_name::ChainName;
pub use context::{
    DEFAULT_MAX_INLINE_LOG_LINES, PromptZones, SanitizedOutput, sanitize_check_output,
};
pub use error::CoreError;
pub use model_name::ModelName;
pub use quota::{
    AGY_PROBE_COOLDOWN_REASON_PREFIX, AccountHealth, AccountStatus, CooldownEntry,
    DEFAULT_FALLBACK_COOLDOWN_SECS, FRESH_WINDOW_MINUTES, KeyBudget, MAX_REMAINING_PERCENT,
    MIN_REMAINING_PERCENT, ProbeFailure, ProbeFailureKind, QuotaWindow, RESET_LABEL,
    RemainingPercent, Sessions, StatusLookup, WindowPeriod, WindowState, format_countdown,
};
pub use relative_link::RelativeLink;
pub use router::{AccountRouter, FallbackTarget, SelectionPolicy, Unavailability};
pub use session::{MAX_SESSION_ID_LEN, ResumeMode, SessionId};
pub use task::{
    ApprovalGrant, ApprovalRequest, CheckOutcome, CheckRun, FileChange, Handoff,
    MAX_HANDOFF_ITEM_LEN, MAX_HANDOFF_LIST_ITEMS, MAX_STAGE_TEXT_LEN, MAX_TASK_ID_LEN,
    NO_PROGRESS_REPEAT_LIMIT, PauseReason, STAGE_RESULT_SCHEMA_VERSION, StageResult, StageStatus,
    TaskId, TaskRecord, TaskState, TaskTransitionError, VerifiedFact, WorktreeSnapshot,
};
pub use telemetry::{
    ADVICE_COLD_MIN_SAVINGS_EQ, ADVICE_MARGIN_MULTIPLIER, ADVICE_MAX_BREAK_EVEN_HORIZON_RATIO,
    ADVICE_MAX_BREAK_EVEN_TURNS, ADVICE_MIN_PAYBACK_HORIZON_TURNS, ADVICE_MIN_REMOVABLE_PCT,
    ADVICE_MIN_REMOVABLE_TOKENS, ADVICE_MIN_SAVINGS_RATIO, ADVICE_MIN_TURNS,
    ADVICE_MIN_WARM_CACHE_HIT_PCT, ADVICE_WARM_MIN_SAVINGS_EQ, AccountTelemetrySummary,
    AutocompactMode, BrtConfig, BrtCurvePoint, BrtInput, BrtPreviewSummary, BrtSimulation,
    BrtSimulationTurn, CompactionAdvice, CompactionAdviceSuppression, CompactionDecision,
    ContextOccupancy, CostBasis, DEFAULT_BRT_PAYBACK_TURNS, DeferReason, ModelProfileOverride,
    ModelTelemetryProfile, SessionTelemetrySummary, SessionTurnPoint, TokenUsage, TurnRecord,
    TurnTiming, default_model_profile, evaluate_compaction, model_profile_key,
};
pub use telemetry_calibration::{
    AutocompactPreset, CalibrationConfidence, CalibrationRecommendation,
    CounterfactualReplayResult, EmpiricalModelMetrics, KeepNativeReason, MIN_ADAPTIVE_SAVINGS_PCT,
    MIN_QUOTA_SAMPLES_FOR_WEIGHT_FIT, ModelCalibrationReport, calibrate_model,
};
pub use telemetry_overhead::{
    BYTES_PER_ESTIMATED_TOKEN, DEFAULT_MCP_SERVER_SCHEMA_TOKENS, DEFAULT_MCP_TOOL_SCHEMA_TOKENS,
    DynamicContextAttribution, HEAVY_OVERHEAD_THRESHOLD_TOKENS, McpServerOverhead,
    SkillCatalogOverhead, StaticContextOverhead, ToolCategory, ToolUsageAttribution,
    estimate_tokens_from_bytes, extract_skill_name_from_path,
};
pub use telemetry_provenance::{
    CONTEXT_BAND_100K, CONTEXT_BAND_200K, CONTEXT_BAND_272K, CONTEXT_BAND_500K,
    CURRENT_PARSER_REVISION, CacheMissKind, ContextBandTokens, PlanKind, QuotaBurnSample,
    TelemetryProvenance,
};
pub use usage::{
    Metric, MetricPeriod, MetricReading, MetricRole, MetricScope, Money, PaidUsageOffer,
};

#[cfg(test)]
mod testing;
