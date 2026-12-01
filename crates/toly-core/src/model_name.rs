//! The name a CLI gives to a model.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// What starts an option on a command line.
const OPTION_PREFIX: char = '-';

/// A model name that can be passed as the value of an option: not empty, and never read
/// as an option itself.
///
/// Unlike a [`crate::ModelBucket`] it is kept letter for letter, since a CLI may tell
/// names apart by their case.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ModelName(String);

impl ModelName {
    /// The name as the CLI takes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ModelName {
    type Error = CoreError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        let reason = if raw.trim().is_empty() {
            "it cannot be empty"
        } else if raw.starts_with(OPTION_PREFIX) {
            "it would be read as an option"
        } else {
            return Ok(Self(raw));
        };
        Err(CoreError::InvalidModelName { value: raw, reason })
    }
}

impl FromStr for ModelName {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::try_from(raw.to_owned())
    }
}

impl From<ModelName> for String {
    fn from(name: ModelName) -> Self {
        name.0
    }
}

impl fmt::Display for ModelName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_kept_as_written_and_never_reads_as_an_option() {
        for bad in ["", "  ", "-m", "--yolo"] {
            assert!(
                matches!(
                    bad.parse::<ModelName>(),
                    Err(CoreError::InvalidModelName { .. })
                ),
                "expected '{bad}' to be rejected"
            );
        }
        let name: ModelName = "Opus-4:Free".parse().expect("name");
        assert_eq!(name.as_str(), "Opus-4:Free");
    }
}
