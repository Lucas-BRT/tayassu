use crate::account::{AccountId, ModelBucket, ProviderKind};
use thiserror::Error;

/// Domain errors returned by `toly-core`.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CoreError {
    /// Account identifier failed validation.
    #[error("invalid account id '{value}': {reason}")]
    InvalidAccountId {
        /// Raw rejected input.
        value: String,
        /// Human-readable validation reason.
        reason: String,
    },

    /// Provider name is not recognized.
    #[error("unknown provider '{value}'; expected one of: agy, claude, codex, copilot, opencode")]
    UnknownProvider {
        /// Raw rejected input.
        value: String,
    },

    /// Model bucket name failed validation.
    #[error("invalid model bucket '{value}': {reason}")]
    InvalidModelBucket {
        /// Raw rejected input.
        value: String,
        /// Human-readable validation reason.
        reason: String,
    },

    /// A path that has to stay inside a home directory does not.
    #[error("unsafe shared home link '{value}': {reason}")]
    InvalidRelativeLink {
        /// Raw rejected input.
        value: String,
        /// Validation failure reason.
        reason: &'static str,
    },

    /// A model name that cannot be passed to a CLI.
    #[error("invalid model name '{value}': {reason}")]
    InvalidModelName {
        /// Raw rejected input.
        value: String,
        /// Validation failure reason.
        reason: &'static str,
    },

    /// A name that cannot be given to a chain.
    #[error("invalid chain name '{value}': {reason}")]
    InvalidChainName {
        /// Raw rejected input.
        value: String,
        /// Validation failure reason.
        reason: String,
    },

    /// Task identifier failed validation.
    #[error("invalid task id '{value}': {reason}")]
    InvalidTaskId {
        /// Raw rejected input.
        value: String,
        /// Validation failure reason.
        reason: &'static str,
    },

    /// Session identifier failed validation.
    #[error("invalid session id '{value}': {reason}")]
    InvalidSessionId {
        /// Raw rejected input.
        value: String,
        /// Human-readable validation reason.
        reason: String,
    },

    /// A label with characters that would act on the terminal.
    #[error("invalid account label '{}': it cannot have control characters", value.escape_debug())]
    InvalidAccountLabel {
        /// Raw rejected input.
        value: String,
    },

    /// Remaining quota percentage is outside the valid `0..=100` range.
    #[error("invalid remaining percentage {value}: must be between {min} and {max}")]
    InvalidRemainingPercent {
        /// Raw rejected value.
        value: u8,
        /// Minimum allowed percentage.
        min: u8,
        /// Maximum allowed percentage.
        max: u8,
    },

    /// Selection policy name is not recognized.
    #[error(
        "unknown selection policy '{value}'; expected one of: priority, most-quota, soonest-reset"
    )]
    UnknownSelectionPolicy {
        /// Raw rejected input.
        value: String,
    },

    /// No enabled account for the requested provider and model bucket is outside cooldown.
    #[error("no available {provider} account for model bucket '{bucket}'")]
    NoAvailableAccount {
        /// Target provider.
        provider: ProviderKind,
        /// Target model bucket.
        bucket: ModelBucket,
    },

    /// Account was not found in the active registry.
    #[error("account '{id}' not found")]
    AccountNotFound {
        /// Missing account identifier.
        id: AccountId,
    },

    /// Explicit account belongs to a different provider than the one requested.
    #[error("account '{id}' belongs to {actual}, not {expected}")]
    ProviderMismatch {
        /// Selected account identifier.
        id: AccountId,
        /// Provider configured on the account.
        actual: ProviderKind,
        /// Provider requested by the caller.
        expected: ProviderKind,
    },

    /// Fallback target string failed parsing (`<provider>` or `<provider>:<bucket>`).
    #[error("invalid fallback target '{value}': {reason}")]
    InvalidFallbackTarget {
        /// Raw rejected input.
        value: String,
        /// Validation reason.
        reason: String,
    },

    /// No account in any target of a fallback chain is available.
    #[error("no available account across fallback chain")]
    NoAvailableAccountInChain,
}
