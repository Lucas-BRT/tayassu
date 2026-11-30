//! Turning sub-pixel drawings into quadrant block cells.

use crate::art::{Grid, SPRITE_ROWS, SUB_PER_CELL, SpriteSize};
use crate::pigment::{Pigment, SubPixel};
use crate::pose::{Pose, Tally};
use std::sync::LazyLock;

/// Quadrant block glyphs indexed by their foreground bits: bit 0 is the top
/// left quadrant, then row major.
pub const QUADRANTS: [char; 16] = [
    ' ', '▘', '▝', '▀', '▖', '▌', '▞', '▛', '▗', '▚', '▐', '▜', '▄', '▙', '▟', '█',
];

/// Weights, in tenths, that keep small features when a cell has to drop a
/// color.
const EYE_WEIGHT: u32 = 90;
/// Weight of a groove sub-pixel.
const GROOVE_WEIGHT: u32 = 16;
/// Weight of a nose sub-pixel.
const NOSE_WEIGHT: u32 = 15;
/// Weight of an ear sub-pixel.
const EAR_WEIGHT: u32 = 13;
/// Weight of every other sub-pixel, transparent ones included.
const PLAIN_WEIGHT: u32 = 10;
/// Colors, transparency included, that one cell can show.
const COLORS_PER_CELL: usize = 2;

/// One terminal cell: at most one foreground and one background pigment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SpriteCell {
    bits: u8,
    foreground: Option<Pigment>,
    background: Option<Pigment>,
}

impl SpriteCell {
    /// Which quadrants take the foreground, as an index into [`QUADRANTS`].
    #[must_use]
    pub const fn bits(self) -> u8 {
        self.bits
    }

    /// Foreground pigment; `None` only on a fully transparent cell.
    #[must_use]
    pub const fn foreground(self) -> Option<Pigment> {
        self.foreground
    }

    /// Pigment of the other quadrants; `None` leaves the terminal background.
    #[must_use]
    pub const fn background(self) -> Option<Pigment> {
        self.background
    }

    /// The quadrant block that draws the cell in color.
    #[must_use]
    pub fn glyph(self) -> char {
        QUADRANTS[usize::from(self.bits)]
    }

    /// Whether nothing of the armadillo covers this cell.
    #[must_use]
    pub const fn is_transparent(self) -> bool {
        self.foreground.is_none()
    }

    /// The quadrant block that draws the cell in a single color: every opaque
    /// quadrant is filled except grooves and eyes.
    #[must_use]
    pub fn silhouette(self) -> char {
        let every_quadrant = QUADRANTS.len() - 1;
        let solid = |pigment: Option<Pigment>| {
            pigment.is_some_and(|pigment| !pigment.is_carved_without_color())
        };
        let mut mask = 0;
        if solid(self.foreground) {
            mask |= usize::from(self.bits);
        }
        if solid(self.background) {
            mask |= every_quadrant & !usize::from(self.bits);
        }
        QUADRANTS[mask]
    }

    /// Keeps the two heaviest colors and repaints the other sub-pixels with
    /// the closest one that was kept.
    fn quantize(block: [SubPixel; SUB_PER_CELL * 2]) -> Self {
        let mut tally = Tally::default();
        for pixel in block {
            let weight = match pixel {
                Some(Pigment::Eye) => EYE_WEIGHT,
                Some(Pigment::Groove) => GROOVE_WEIGHT,
                Some(Pigment::Nose) => NOSE_WEIGHT,
                Some(Pigment::Ear) => EAR_WEIGHT,
                _ => PLAIN_WEIGHT,
            };
            tally.add(pixel, weight);
        }
        let mut kept = tally.ranked();
        kept.truncate(COLORS_PER_CELL);

        let block =
            block.map(|pixel| match pixel {
                _ if kept.contains(&pixel) => pixel,
                None => kept[0],
                Some(dropped) => kept.iter().flatten().copied().min_by_key(|candidate| {
                    dropped.natural().distance_squared(candidate.natural())
                }),
            });

        let mut inks = kept
            .iter()
            .flatten()
            .copied()
            .filter(|ink| block.contains(&Some(*ink)));
        let Some(foreground) = inks.next() else {
            return Self::default();
        };
        let bits = block
            .iter()
            .enumerate()
            .filter(|(_, pixel)| **pixel == Some(foreground))
            .fold(0, |bits, (index, _)| bits | 1 << index);
        Self {
            bits,
            foreground: Some(foreground),
            background: inks.next(),
        }
    }
}

/// The cells of one pose at one size.
#[derive(Debug, PartialEq, Eq)]
pub struct SpriteFrame {
    columns: u16,
    cells: Vec<SpriteCell>,
}

/// Every frame, drawn once: [`SpriteSize::ALL`] by [`Pose::all`].
static ATLAS: LazyLock<[Vec<SpriteFrame>; SpriteSize::ALL.len()]> = LazyLock::new(|| {
    SpriteSize::ALL.map(|size| {
        Pose::all()
            .map(|pose| SpriteFrame::from_grid(&pose.draw(size), size))
            .collect()
    })
});

impl SpriteFrame {
    /// The drawing of `pose` at `size`.
    #[must_use]
    pub fn of(size: SpriteSize, pose: Pose) -> &'static Self {
        let sheet = match size {
            SpriteSize::Main => 0,
            SpriteSize::Companion => 1,
        };
        &ATLAS[sheet][pose.index()]
    }

    /// Cells from the top row to the bottom one.
    pub fn rows(&self) -> impl Iterator<Item = &[SpriteCell]> {
        self.cells.chunks(usize::from(self.columns))
    }

    fn from_grid(grid: &Grid, size: SpriteSize) -> Self {
        let columns = size.columns();
        let cells = (0..usize::from(SPRITE_ROWS))
            .flat_map(|row| {
                (0..usize::from(columns))
                    .map(move |column| SpriteCell::quantize(grid.block(column, row)))
            })
            .collect();
        Self { columns, cells }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write as _;

    /// FNV-1a 64 of every cell the approved prototype generates (`quad.py`,
    /// `tatu.json`): main then companion, poses in [`Pose::all`] order, cells
    /// row major, each written as `bits,foreground,background;` with `.` for
    /// no pigment.
    const PROTOTYPE_FINGERPRINT: u64 = 0xcbb3_e539_6e1d_4aa8;
    /// FNV-1a 64 offset basis.
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    /// FNV-1a 64 prime.
    const FNV_PRIME: u64 = 0x0100_0000_01b3;

    fn every_frame() -> impl Iterator<Item = (SpriteSize, Pose)> {
        SpriteSize::ALL
            .into_iter()
            .flat_map(|size| Pose::all().map(move |pose| (size, pose)))
    }

    #[test]
    fn every_frame_matches_the_approved_prototype() {
        let mut text = String::new();
        for (size, pose) in every_frame() {
            for cell in SpriteFrame::of(size, pose).rows().flatten() {
                let letter = |pigment: Option<Pigment>| pigment.map_or('.', Pigment::letter);
                write!(
                    text,
                    "{},{},{};",
                    cell.bits(),
                    letter(cell.foreground()),
                    letter(cell.background())
                )
                .expect("writing to a string");
            }
        }
        let fingerprint = text.bytes().fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        });
        assert_eq!(
            fingerprint, PROTOTYPE_FINGERPRINT,
            "{fingerprint:#018x}\n{text}"
        );
    }

    #[test]
    fn every_cell_of_every_frame_has_at_most_two_colors() {
        for (size, pose) in every_frame() {
            let frame = SpriteFrame::of(size, pose);
            assert_eq!(frame.rows().count(), usize::from(SPRITE_ROWS));
            for cell in frame.rows().flatten() {
                let context = format!("{size:?} {pose:?} {cell:?}");
                assert!(usize::from(cell.bits()) < QUADRANTS.len(), "{context}");
                let Some(foreground) = cell.foreground() else {
                    assert_eq!((cell.bits(), cell.background()), (0, None), "{context}");
                    continue;
                };
                assert_ne!(cell.bits(), 0, "{context}");
                if let Some(background) = cell.background() {
                    assert_ne!(foreground, background, "{context}");
                    // A second pigment needs quadrants left to paint.
                    assert_ne!(usize::from(cell.bits()), QUADRANTS.len() - 1, "{context}");
                }
            }
        }
    }

    #[test]
    fn silhouette_fills_opaque_quadrants_and_carves_eyes_and_grooves() {
        let banded = SpriteCell::quantize([
            Some(Pigment::Groove),
            Some(Pigment::Shell),
            Some(Pigment::Groove),
            Some(Pigment::Shell),
        ]);
        assert_eq!(banded.silhouette(), '▐');
        let outline = SpriteCell::quantize([
            None,
            Some(Pigment::Shell),
            Some(Pigment::Shell),
            Some(Pigment::Shell),
        ]);
        assert_eq!(outline.silhouette(), '▟');
        let eye = SpriteCell::quantize([
            Some(Pigment::Eye),
            Some(Pigment::Eye),
            Some(Pigment::Face),
            Some(Pigment::Face),
        ]);
        assert_eq!(eye.silhouette(), '▄');
    }
}
