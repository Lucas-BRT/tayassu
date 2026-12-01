//! The quadrant armadillo (*Tolypeutes tricinctus*): sprites, coats, postures,
//! and an animation schedule that says when the picture next changes.
//!
//! Every cell is a Unicode quadrant block with at most one foreground and one
//! background color, so no special font is needed.
//!
//! The host owns the clock and the event loop. Time is a [`std::time::Duration`]
//! since an epoch the host picks and shares among all armadillos:
//!
//! 1. Describe each account with an [`Armadillo`] and its [`Coat`].
//! 2. Draw them with [`Mascot::widget`].
//! 3. Sleep until input arrives or [`Mascot::next_change`] elapses; `None`
//!    means that nothing will move by itself.
//!
//! # Motion
//!
//! [`Motion::Full`] plays a calm idle loop on a 100 ms beat in which most beats
//! hold the same picture, the trot changes on every beat, and only the 1.2 s
//! roll-in moves every 40 ms.
//! [`Motion::Reduced`] and [`Motion::Off`] show each posture's final pose and
//! never ask to be woken. [`Motion::resolve`] picks `Reduced` over SSH unless
//! the user chose a level. It reads the session environment, so a multiplexer
//! session started locally and attached over SSH may still count as local.
//!
//! # Color
//!
//! [`ColorMode::detect`] honors a non-empty `NO_COLOR`, uses 24-bit color when
//! `COLORTERM` or `TERM` advertises it, and the 256-color palette otherwise
//! (often the case over SSH, which does not forward `COLORTERM` by default).
//!
//! - 256 colors: each color takes its nearest cube or gray entry. On every
//!   coat, shell, plates and grooves stay distinct, no two-color cell collapses
//!   into one color, and the shades of one provider stay distinct. Close tones
//!   in different cells may still look alike.
//! - No color: every opaque quadrant is drawn in the terminal's foreground and
//!   eyes and grooves are left as holes. Postures remain recognizable by shape;
//!   providers cannot be told apart, so a host must name them in text. A change
//!   that only swaps pigments may wake the host without altering the screen.
//!
//! [`Appearance::TextOnly`] replaces the mascot with the state in words.

mod animation;
mod art;
mod cells;
mod color;
mod motion;
mod pigment;
mod pose;
#[cfg(test)]
mod testing;
mod widget;

pub use animation::{Armadillo, Moment, Posture, ROLL_IN_TRAVEL};
pub use art::{COMPANION_COLUMNS, MAIN_COLUMNS, SPRITE_ROWS, SpriteSize};
pub use cells::{QUADRANTS, SpriteCell, SpriteFrame};
pub use color::{Coat, ColorMode, Rgb, UnknownColorMode};
pub use motion::{Motion, UnknownMotion};
pub use pigment::Pigment;
pub use pose::{IDLE_FRAMES, Pose, ROLL_FRAMES, TROT_FRAMES};
pub use widget::{Appearance, ArmadilloWidget, Mascot};
