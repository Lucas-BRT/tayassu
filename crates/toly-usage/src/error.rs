use thiserror::Error;
use toly_core::{AccountId, ProviderKind};

/// Why an account could not be read.
#[derive(Debug, Error)]
pub enum UsageError {
    /// Provider does not yet implement automatic usage probing.
    #[error("automatic usage probe is not implemented yet for provider '{provider}'")]
    ProbeNotImplemented {
        /// Provider lacking probe support.
        provider: ProviderKind,
    },

    /// Isolated profile has not been authenticated yet.
    #[error("account '{account_id}' ({provider}) is not logged in; run `toly login {account_id}`")]
    AuthenticationRequired {
        /// Provider requiring authentication.
        provider: ProviderKind,
        /// Unauthenticated account identifier.
        account_id: AccountId,
    },

    /// Local configuration cannot establish which account the CLI authenticated.
    #[error("unable to verify Copilot authentication for account '{account_id}'")]
    AuthenticationUnverified {
        /// Profile whose authentication could not be verified.
        account_id: AccountId,
    },

    /// Provider usage output could not be parsed.
    #[error("failed to parse usage output for provider '{provider}': {reason}")]
    ParseUsage {
        /// Provider whose output failed parsing.
        provider: ProviderKind,
        /// Parsing failure detail.
        reason: String,
    },
}
