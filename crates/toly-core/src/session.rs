use crate::error::CoreError;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// Maximum byte length allowed for a [`SessionId`].
pub const MAX_SESSION_ID_LEN: usize = 128;

/// Validated identifier of a provider conversation or session.
///
/// Restricted to printable non-whitespace ASCII that never starts with `-` so
/// it can be passed safely as a CLI argument or subcommand token.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(String);

impl SessionId {
    /// Parses and validates a raw session identifier.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::InvalidSessionId`] when `raw` is empty, exceeds
    /// [`MAX_SESSION_ID_LEN`] bytes, starts with `-`, or contains whitespace or
    /// non-printable/non-ASCII characters.
    pub fn parse(raw: &str) -> Result<Self, CoreError> {
        if raw.is_empty() {
            return Err(CoreError::InvalidSessionId {
                value: raw.to_owned(),
                reason: "session id cannot be empty".to_owned(),
            });
        }
        if raw.len() > MAX_SESSION_ID_LEN {
            return Err(CoreError::InvalidSessionId {
                value: raw.to_owned(),
                reason: format!("session id exceeds {MAX_SESSION_ID_LEN} bytes"),
            });
        }
        if raw.starts_with('-') {
            return Err(CoreError::InvalidSessionId {
                value: raw.to_owned(),
                reason: "session id cannot start with '-'".to_owned(),
            });
        }
        if !raw.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(CoreError::InvalidSessionId {
                value: raw.to_owned(),
                reason: "session id must contain only printable ASCII without whitespace"
                    .to_owned(),
            });
        }
        Ok(Self(raw.to_owned()))
    }

    /// Returns the underlying validated identifier slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for SessionId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for SessionId {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::parse(raw)
    }
}

impl TryFrom<String> for SessionId {
    type Error = CoreError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl Serialize for SessionId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SessionId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// How a session should be resumed when launching a provider CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ResumeMode {
    /// Continues the most recent session for the working directory.
    Last,
    /// Resumes a specific session by its identifier.
    Id(SessionId),
    /// Opens an interactive session selector.
    Picker,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_session_ids() {
        let uuid = "0194b4d2-8c12-7e3a-9f10-123456789abc";
        let parsed: SessionId = uuid.parse().expect("valid uuid");
        assert_eq!(parsed.as_str(), uuid);
        assert_eq!(parsed.to_string(), uuid);

        let prefixed: SessionId = "ses_abc123_XYZ".parse().expect("valid prefixed id");
        assert_eq!(prefixed.as_ref(), "ses_abc123_XYZ");
    }

    #[test]
    fn rejects_invalid_session_ids() {
        assert!(SessionId::parse("").is_err());
        assert!(SessionId::parse("-flag").is_err());
        assert!(SessionId::parse("--resume").is_err());
        assert!(SessionId::parse("has space").is_err());
        assert!(SessionId::parse("has\nnewline").is_err());
        assert!(SessionId::parse("não-ascii").is_err());
        let too_long = "a".repeat(MAX_SESSION_ID_LEN + 1);
        assert!(SessionId::parse(&too_long).is_err());
    }

    #[test]
    fn serde_roundtrips_and_validates_session_id() {
        let id: SessionId = "ses_123".parse().expect("valid");
        let json = serde_json::to_string(&id).expect("serialize");
        let back: SessionId = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, id);

        let rejected: Result<SessionId, _> = serde_json::from_str("\"-bad\"");
        assert!(rejected.is_err());
    }
}
