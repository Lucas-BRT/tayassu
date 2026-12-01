use std::path::PathBuf;
use thiserror::Error;

/// Errors returned by provider isolation.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Copied credentials differ from their source.
    #[error("copied file differs from source: {path}; source was preserved")]
    CopyVerification { path: PathBuf },

    /// Configured relative path in `shared_home_links` attempts path traversal or uses an absolute path.
    #[error("unsafe shared home link '{path}': {reason}")]
    UnsafeSharedLink {
        /// Rejected path string.
        path: String,
        /// Validation failure reason.
        reason: &'static str,
    },
    /// A shared link would give a new profile access to a login in the real home.
    #[error(
        "shared home link '{path}' would expose a login from the real home; remove it from `shared_home_links`"
    )]
    SharedLinkExposesLogin {
        /// Rejected path string.
        path: String,
    },
    /// Filesystem operation failed while preparing an isolated profile.
    #[error("profile filesystem error at {path}: {source}")]
    Io {
        /// Path involved in the failed operation.
        path: PathBuf,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },
}
