//! The name of a fallback chain.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::fmt;
use std::str::FromStr;

/// What starts an option on a command line.
const OPTION_PREFIX: char = '-';

/// Longest name toly gives to a chain it creates.
const MAX_NEW_NAME_LEN: usize = 32;

/// What such a name may have besides letters and digits.
const NEW_NAME_PUNCTUATION: [char; 2] = ['-', '_'];

/// The name of a chain: not empty, without surrounding spaces or control characters,
/// and never read as an option.
///
/// A name written by hand may use any other character. A chain toly creates keeps to the
/// narrower rule of [`Self::for_new_chain`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ChainName(String);

impl ChainName {
    /// The name of a chain about to be created: at most [`MAX_NEW_NAME_LEN`] ASCII
    /// letters, digits, hyphens or underscores.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::InvalidChainName`] if `raw` does not keep to that.
    pub fn for_new_chain(raw: &str) -> Result<Self, CoreError> {
        let name: Self = raw.parse()?;
        let plain =
            |letter: char| letter.is_ascii_alphanumeric() || NEW_NAME_PUNCTUATION.contains(&letter);
        if raw.len() > MAX_NEW_NAME_LEN || !raw.chars().all(plain) {
            return Err(CoreError::InvalidChainName {
                value: raw.to_owned(),
                reason: format!(
                    "a new name has up to {MAX_NEW_NAME_LEN} letters, digits, hyphens or underscores"
                ),
            });
        }
        Ok(name)
    }

    /// The name as written.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ChainName {
    type Error = CoreError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        let reason = if raw.is_empty() {
            "it cannot be empty"
        } else if raw.trim() != raw {
            "it cannot start or end with a space"
        } else if raw.starts_with(OPTION_PREFIX) {
            "it would be read as an option"
        } else if raw.chars().any(char::is_control) {
            "it cannot have control characters"
        } else {
            return Ok(Self(raw));
        };
        Err(CoreError::InvalidChainName {
            value: raw,
            reason: reason.to_owned(),
        })
    }
}

impl FromStr for ChainName {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::try_from(raw.to_owned())
    }
}

impl From<ChainName> for String {
    fn from(name: ChainName) -> Self {
        name.0
    }
}

/// A map keyed by names is searched with plain text, which orders the same way.
impl Borrow<str> for ChainName {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ChainName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_written_by_hand_is_freer_than_one_toly_creates() {
        for bad in ["", " work", "work ", "-work", "wo\nrk", "\u{1b}[2J"] {
            assert!(bad.parse::<ChainName>().is_err(), "{bad:?}");
        }
        for by_hand in ["claude.first", "my chain", "ordem-ção"] {
            assert!(by_hand.parse::<ChainName>().is_ok(), "{by_hand}");
            assert!(ChainName::for_new_chain(by_hand).is_err(), "{by_hand}");
        }
        assert!(ChainName::for_new_chain(&"a".repeat(MAX_NEW_NAME_LEN)).is_ok());
        assert!(ChainName::for_new_chain(&"a".repeat(MAX_NEW_NAME_LEN + 1)).is_err());
    }
}
