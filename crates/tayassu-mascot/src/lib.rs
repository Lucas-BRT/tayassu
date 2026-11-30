//! The quadrant armadillo (*Tolypeutes tricinctus*): sprites, coats, postures,
//! and an animation schedule that says when the picture next changes.
//!
//! Every cell is a Unicode quadrant block with at most one foreground and one
//! background color, so no special font is needed.

mod animation;
mod art;
mod cells;
mod color;
mod motion;
mod pigment;
mod pose;
#[cfg(test)]
mod testing;

pub use animation::{Armadillo, Moment, Posture, ROLL_IN_TRAVEL};
pub use art::{COMPANION_COLUMNS, MAIN_COLUMNS, SPRITE_ROWS, SpriteSize};
pub use cells::{QUADRANTS, SpriteCell, SpriteFrame};
pub use color::{Coat, ColorMode, Rgb, UnknownColorMode};
pub use motion::{Motion, UnknownMotion};
pub use pigment::Pigment;
pub use pose::{IDLE_FRAMES, Pose, ROLL_FRAMES, TROT_FRAMES};
