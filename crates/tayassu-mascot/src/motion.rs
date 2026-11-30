//! How much the armadillos move.

use std::ffi::OsString;
use std::fmt;
use std::str::FromStr;

/// Variables `OpenSSH` sets in a remote session.
const SSH_VARS: [&str; 3] = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"];

/// Spelling of [`Motion::Full`].
const FULL_NAME: &str = "full";
/// Spelling of [`Motion::Reduced`].
const REDUCED_NAME: &str = "reduced";
/// Spelling of [`Motion::Off`].
const OFF_NAME: &str = "off";

/// The animation level. `Reduced` and `Off` draw the same still armadillos;
/// they are kept apart so a host can tell an explicit "off" from the level
/// picked for a remote session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Motion {
    /// Calm idle, trot, and rolling.
    #[default]
    Full,
    /// No movement: every posture shows its final pose.
    Reduced,
    /// Animations disabled.
    Off,
}

impl Motion {
    /// The level to use: an explicit choice always wins; without one, motion is
    /// reduced over SSH and full otherwise.
    #[must_use]
    pub fn resolve(chosen: Option<Self>, env: impl Fn(&str) -> Option<OsString>) -> Self {
        chosen.unwrap_or_else(|| {
            let remote = SSH_VARS
                .iter()
                .any(|name| env(name).is_some_and(|value| !value.is_empty()));
            if remote { Self::Reduced } else { Self::Full }
        })
    }

    /// Whether anything moves.
    #[must_use]
    pub const fn animates(self) -> bool {
        matches!(self, Self::Full)
    }
}

impl fmt::Display for Motion {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Full => FULL_NAME,
            Self::Reduced => REDUCED_NAME,
            Self::Off => OFF_NAME,
        })
    }
}

/// A motion level name that is not recognized.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown motion level `{0}`: expected {FULL_NAME}, {REDUCED_NAME} or {OFF_NAME}")]
pub struct UnknownMotion(String);

impl FromStr for Motion {
    type Err = UnknownMotion;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            FULL_NAME => Ok(Self::Full),
            REDUCED_NAME => Ok(Self::Reduced),
            OFF_NAME => Ok(Self::Off),
            other => Err(UnknownMotion(other.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::environment;

    /// Every level.
    const EVERY_LEVEL: [Motion; 3] = [Motion::Full, Motion::Reduced, Motion::Off];

    #[test]
    fn a_local_session_moves_fully() {
        for variables in [
            &[][..],
            // A local SSH agent is not a remote session.
            &[("SSH_AUTH_SOCK", "value")],
            &[("SSH_TTY", "")],
        ] {
            assert_eq!(
                Motion::resolve(None, environment(variables)),
                Motion::Full,
                "{variables:?}"
            );
        }
    }

    #[test]
    fn any_ssh_session_variable_reduces_motion() {
        for name in SSH_VARS {
            let variables = [(name, "value")];
            assert_eq!(
                Motion::resolve(None, environment(&variables)),
                Motion::Reduced,
                "{name}"
            );
        }
    }

    #[test]
    fn an_explicit_choice_wins_over_ssh() {
        for chosen in EVERY_LEVEL {
            let remote = [("SSH_CONNECTION", "value")];
            assert_eq!(Motion::resolve(Some(chosen), environment(&remote)), chosen);
        }
    }

    #[test]
    fn names_round_trip_and_only_full_animates() {
        for motion in EVERY_LEVEL {
            assert_eq!(motion.to_string().parse(), Ok(motion));
            assert_eq!(motion.animates(), motion == Motion::Full);
        }
        assert!("slow".parse::<Motion>().is_err());
    }
}
