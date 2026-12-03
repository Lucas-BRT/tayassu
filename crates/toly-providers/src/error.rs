use std::path::PathBuf;
use thiserror::Error;
use toly_core::RelativeLink;

/// Errors returned by provider isolation.
#[derive(Debug, Error)]
pub enum ProviderError {
    /// Copied credentials differ from their source.
    #[error("copied file differs from source: {path}; source was preserved")]
    CopyVerification { path: PathBuf },

    /// A shared link would give a new profile access to a login in the real home.
    #[error(
        "shared home link '{path}' would expose a login from the real home; remove it from `shared_home_links`"
    )]
    SharedLinkExposesLogin {
        /// Rejected link.
        path: RelativeLink,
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

    /// A headless stage produced an unparseable, wrong-schema, or oversized reply.
    #[error("invalid headless stage reply: {0}")]
    InvalidStageReply(String),

    /// A requested task permission or limit cannot be enforced by this provider.
    #[error("unsupported task option: {0}")]
    UnsupportedTaskOption(String),
}
