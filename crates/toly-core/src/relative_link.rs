//! A path that cannot leave the directory it is joined to.

use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Component, Path};
use std::str::FromStr;

/// A relative path with at least one normal segment and no `..`, leading `.` or root.
///
/// It names an entry of a home directory that a profile shares or keeps as its own, so
/// joining it to a directory never reaches outside it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RelativeLink(String);

impl RelativeLink {
    /// A path written in the program itself, such as one a provider declares.
    ///
    /// # Panics
    ///
    /// Panics if `raw` is not a valid link, which is a mistake in the program. Tests
    /// build every declared path.
    #[must_use]
    pub fn declared(raw: &'static str) -> Self {
        match raw.parse() {
            Ok(link) => link,
            Err(error) => panic!("invalid declared link: {error}"),
        }
    }

    /// The path as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path, to be joined to a directory.
    #[must_use]
    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }

    /// Why `trimmed` is not a link, if it is not.
    fn flaw(trimmed: &str) -> Option<&'static str> {
        if trimmed.is_empty() {
            return Some("path cannot be empty");
        }
        let path = Path::new(trimmed);
        if path.is_absolute() {
            return Some("absolute paths are not allowed");
        }
        let mut saw_normal = false;
        for component in path.components() {
            match component {
                Component::Normal(_) => saw_normal = true,
                Component::ParentDir => {
                    return Some("parent directory traversal ('..') is not allowed");
                }
                Component::CurDir | Component::RootDir | Component::Prefix(_) => {
                    return Some("non-normal path components are not allowed");
                }
            }
        }
        (!saw_normal).then_some("path must contain at least one normal segment")
    }
}

impl FromStr for RelativeLink {
    type Err = CoreError;

    /// Surrounding whitespace is not part of the path.
    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let trimmed = raw.trim();
        match Self::flaw(trimmed) {
            Some(reason) => Err(CoreError::InvalidRelativeLink {
                value: raw.to_owned(),
                reason,
            }),
            None => Ok(Self(trimmed.to_owned())),
        }
    }
}

impl TryFrom<String> for RelativeLink {
    type Error = CoreError;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        raw.parse()
    }
}

impl From<RelativeLink> for String {
    fn from(link: RelativeLink) -> Self {
        link.0
    }
}

impl AsRef<Path> for RelativeLink {
    fn as_ref(&self) -> &Path {
        self.as_path()
    }
}

impl fmt::Display for RelativeLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_paths_that_stay_inside_a_directory_are_links() {
        for bad in ["", "   ", "/etc/passwd", "../secret", "a/../../b", "./dot"] {
            assert!(
                matches!(
                    bad.parse::<RelativeLink>(),
                    Err(CoreError::InvalidRelativeLink { .. })
                ),
                "expected '{bad}' to be rejected"
            );
        }
        let link: RelativeLink = "  .config/gh  ".parse().expect("link");
        assert_eq!(link.as_str(), ".config/gh");
    }
}
