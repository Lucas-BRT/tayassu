use std::fmt::Display;
use std::io;
use std::num::{ParseIntError, TryFromIntError};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::string::FromUtf8Error;
use std::sync::mpsc::RecvTimeoutError;
use thiserror::Error;
use toly_core::{AccountId, CoreError, ProviderKind};
use toly_providers::ProviderError;
use toly_providers::process::{PrepareError, ProcessError};

/// Why an account could not be read. A message names its own step only; what caused it is
/// reached through [`std::error::Error::source`].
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

    /// The status command of the provider could not be run to its end.
    #[error("failed to run probe '{}' for account '{account_id}'", executable.display())]
    ProbeNotRun {
        /// Command that was run.
        executable: PathBuf,
        /// Account being read.
        account_id: AccountId,
        /// Why it did not end.
        #[source]
        source: ProcessError,
    },

    /// The status command of the provider ended in failure.
    #[error("probe '{}' exited with {status}", executable.display())]
    ProbeFailed {
        /// Command that was run.
        executable: PathBuf,
        /// How it ended.
        status: ExitStatus,
    },

    /// The CLI or the service of the provider did not give what was asked.
    #[error("{reason}")]
    Unusable {
        /// What is missing or wrong.
        reason: String,
    },

    /// A step on this system failed.
    #[error("{step}")]
    Step {
        /// What was being done.
        step: &'static str,
        /// Underlying OS error.
        #[source]
        source: io::Error,
    },

    /// An answer that should be JSON is not.
    #[error("{what}")]
    InvalidJson {
        /// Which answer.
        what: &'static str,
        /// Why it cannot be read.
        #[source]
        source: serde_json::Error,
    },

    /// The model catalog of `OpenCode` is not text.
    #[error("invalid OpenCode catalog encoding")]
    CatalogEncoding(#[source] FromUtf8Error),

    /// A frame of a quota server does not say its length as a number.
    #[error("invalid Content-Length value")]
    FrameLength(#[source] ParseIntError),

    /// A CLI stopped answering.
    #[error("{waiting}")]
    NoAnswer {
        /// What was waited for.
        waiting: &'static str,
        /// How the wait ended.
        #[source]
        source: RecvTimeoutError,
    },

    /// The profile of the account could not be made ready.
    #[error(transparent)]
    Profile(#[from] PrepareError),

    /// The profile of a linked account could not be made ready.
    #[error(transparent)]
    Isolation(#[from] ProviderError),

    /// A command of the provider could not be run to its end.
    #[error(transparent)]
    Command(#[from] ProcessError),

    /// What the provider reported breaks the rule of a value.
    #[error(transparent)]
    Value(#[from] CoreError),

    /// Reading from or writing to the CLI failed.
    #[error(transparent)]
    Io(#[from] io::Error),

    /// A message could not be written or read as JSON.
    #[error(transparent)]
    Json(#[from] serde_json::Error),

    /// A reported time cannot be read.
    #[error(transparent)]
    Time(#[from] chrono::ParseError),

    /// A reported number does not fit.
    #[error(transparent)]
    Number(#[from] TryFromIntError),
}

impl UsageError {
    /// The user asked to stop while `label` was waited for.
    pub(crate) fn interrupted(label: &str) -> Self {
        Self::Command(ProcessError::Interrupted {
            label: label.to_owned(),
        })
    }

    /// Whether the user asked to stop. Such a failure says nothing about the account,
    /// so no other way of reading it is tried.
    pub(crate) fn is_interrupted(&self) -> bool {
        matches!(
            self,
            Self::Command(ProcessError::Interrupted { .. })
                | Self::ProbeNotRun {
                    source: ProcessError::Interrupted { .. },
                    ..
                }
        )
    }

    pub(crate) fn unusable(reason: impl Into<String>) -> Self {
        Self::Unusable {
            reason: reason.into(),
        }
    }

    /// For the pseudoterminal, whose errors have no type of their own.
    pub(crate) fn terminal(error: impl Display) -> Self {
        Self::unusable(format!("{error:#}"))
    }

    /// Names the step an OS error stopped.
    pub(crate) fn step(step: &'static str) -> impl FnOnce(io::Error) -> Self {
        move |source| Self::Step { step, source }
    }
}
