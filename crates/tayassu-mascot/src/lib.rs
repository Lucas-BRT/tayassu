//! The quadrant armadillo (*Tolypeutes tricinctus*): sprites and coats.
//!
//! Every cell is a Unicode quadrant block with at most one foreground and one
//! background color, so no special font is needed.

mod art;
mod cells;
mod color;
mod pigment;
mod pose;
#[cfg(test)]
mod testing;

pub use art::{COMPANION_COLUMNS, MAIN_COLUMNS, SPRITE_ROWS, SpriteSize};
pub use cells::{QUADRANTS, SpriteCell, SpriteFrame};
pub use color::{Coat, ColorMode, Rgb, UnknownColorMode};
pub use pigment::Pigment;
pub use pose::{IDLE_FRAMES, Pose, ROLL_FRAMES, TROT_FRAMES};
