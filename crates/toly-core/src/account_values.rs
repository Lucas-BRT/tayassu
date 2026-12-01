//! The values chosen about an account that are not its identity.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

/// The priority of an account that was given none.
pub const DEFAULT_ACCOUNT_PRIORITY: Priority = Priority(50);

/// What an account is called on screen: any text without control characters, which could
/// act on the terminal that shows it. It may be empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountLabel(String);

impl AccountLabel {
    /// The label as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether the account was left without a label.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl TryFrom<String> for AccountLabel {
    type Error = CoreError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        if raw.chars().any(char::is_control) {
            return Err(CoreError::InvalidAccountLabel { value: raw });
        }
        Ok(Self(raw))
    }
}

impl FromStr for AccountLabel {
    type Err = CoreError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        Self::try_from(raw.to_owned())
    }
}

impl From<AccountLabel> for String {
    fn from(label: AccountLabel) -> Self {
        label.0
    }
}

impl fmt::Display for AccountLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

/// How early an account is preferred: the lower, the earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Priority(u8);

impl Priority {
    /// The priority of `value`.
    #[must_use]
    pub const fn new(value: u8) -> Self {
        Self(value)
    }

    /// The number as stored.
    #[must_use]
    pub const fn value(self) -> u8 {
        self.0
    }
}

impl Default for Priority {
    fn default() -> Self {
        DEFAULT_ACCOUNT_PRIORITY
    }
}

impl FromStr for Priority {
    type Err = ParseIntError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        raw.parse().map(Self)
    }
}

impl fmt::Display for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

/// Which shade of its provider's color family an account wears. A family with fewer
/// shades starts over.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Shade(u8);

impl Shade {
    /// The shade numbered `index`.
    #[must_use]
    pub const fn new(index: u8) -> Self {
        Self(index)
    }

    /// The number of the shade.
    #[must_use]
    pub const fn index(self) -> u8 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_cannot_act_on_the_terminal_that_shows_it() {
        for bad in ["a\nb", "\u{1b}[2J", "tab\there"] {
            assert!(bad.parse::<AccountLabel>().is_err(), "{bad:?}");
        }
        for good in ["", "Work plan (ação)"] {
            assert_eq!(good.parse::<AccountLabel>().expect("label").as_str(), good);
        }
    }
}
