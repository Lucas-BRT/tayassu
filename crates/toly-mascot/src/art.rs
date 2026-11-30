//! Hand-drawn sub-pixel grids of the approved prototype.
//!
//! A cell is [`SUB_PER_CELL`] x [`SUB_PER_CELL`] sub-pixels. Each letter of the
//! art names a [`Pigment`]; `.` is transparent.

use crate::pigment::{Pigment, SubPixel};

/// Sub-pixels per terminal cell, on each axis.
pub(crate) const SUB_PER_CELL: usize = 2;
/// Height of every armadillo in terminal cells.
pub const SPRITE_ROWS: u16 = 4;
/// Height of every sprite in sub-pixels.
pub(crate) const SUB_ROWS: usize = SPRITE_ROWS as usize * SUB_PER_CELL;
/// Width of the main armadillo in terminal cells.
pub const MAIN_COLUMNS: u16 = 17;
/// Width of a companion armadillo in terminal cells.
pub const COMPANION_COLUMNS: u16 = 11;

/// Which of the two drawings of the armadillo is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SpriteSize {
    /// The main armadillo, [`MAIN_COLUMNS`] cells wide.
    Main,
    /// A companion, [`COMPANION_COLUMNS`] cells wide.
    Companion,
}

impl SpriteSize {
    /// Both sizes.
    pub const ALL: [Self; 2] = [Self::Main, Self::Companion];

    /// Width in terminal cells.
    #[must_use]
    pub const fn columns(self) -> u16 {
        match self {
            Self::Main => MAIN_COLUMNS,
            Self::Companion => COMPANION_COLUMNS,
        }
    }

    /// Width in sub-pixels.
    pub(crate) const fn sub_columns(self) -> usize {
        self.columns() as usize * SUB_PER_CELL
    }

    pub(crate) const fn open_art(self) -> &'static Art {
        match self {
            Self::Main => &MAIN_OPEN,
            Self::Companion => &COMPANION_OPEN,
        }
    }

    pub(crate) const fn peek_art(self) -> &'static Art {
        match self {
            Self::Main => &MAIN_PEEK,
            Self::Companion => &COMPANION_PEEK,
        }
    }
}

/// Source text of one drawing, one string per sub-pixel row.
pub(crate) type Art = [&'static str; SUB_ROWS];

// The fourth groove of the open main drawing (three movable bands need four
// lines) is drawn in place here; the prototype patched it in after the art.
const MAIN_OPEN: Art = [
    "..............HHHHHHHHHHHH........",
    "..........HHHHAAGAAGAAGAHHHH......",
    "......EE..HHAGAAGAAGAAGAAAAAAA....",
    "......EEHHHHAGAAGAAGAAGAAAAAAAAA..",
    "....HHHHFFHHAGAAGAAGAAGAAAAAAAAA..",
    "..HHOOFFFFKKAAAAAAAAAAAAAAAAAAAAKK",
    "PPFFFF....KKKK..........KKKK....KK",
    "........CCCC............KKKKKK....",
];

const COMPANION_OPEN: Art = [
    "......................",
    "......................",
    "..........HHHHHH......",
    "....EE..HHAAGAGAHH....",
    "....EEHHHHAAGAGAAAAA..",
    "..HHOOFFAAAAAAAAAAAAKK",
    "PPFFFF..KKKK....KKKK..",
    "......CCCC......KKKK..",
];

const MAIN_PEEK: Art = [
    "..................................",
    "............HHHHHHHHHH............",
    "........EEHHAAGAAGAAGAAAHH........",
    "......HHEEAAAAGAAGAAGAAAAAAA......",
    "....HHHHAAAAAAGAAGAAGAAAAAAA......",
    "..HHOOFFAAAAAAGAAGAAGAAAAAAA......",
    "PPFFFFFFAAAAAAGAAGAAGAAAAA........",
    "....CCCC....AAAAAAAAAA............",
];

const COMPANION_PEEK: Art = [
    "......................",
    "......................",
    "........HHHHHHHH......",
    "......EEAAGAGAAAAA....",
    "....HHEEAAGAGAAAAAAA..",
    "..HHOOFFAAGAGAAAAAAA..",
    "PPFFFFFFAAGAGAAAAA....",
    "....CC....AAAAAA......",
];

/// A mutable sub-pixel drawing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Grid {
    width: usize,
    pixels: Vec<SubPixel>,
}

impl Grid {
    /// An empty grid of the given width in sub-pixels.
    pub(crate) fn transparent(width: usize) -> Self {
        Self {
            width,
            pixels: vec![None; width * SUB_ROWS],
        }
    }

    pub(crate) fn width(&self) -> usize {
        self.width
    }

    pub(crate) fn get(&self, x: usize, y: usize) -> SubPixel {
        self.pixels[y * self.width + x]
    }

    pub(crate) fn set(&mut self, x: usize, y: usize, pixel: SubPixel) {
        self.pixels[y * self.width + x] = pixel;
    }

    /// Writes `stroke`, in art letters, starting at `(x, y)`.
    pub(crate) fn put(&mut self, x: usize, y: usize, stroke: &str) {
        for (offset, letter) in stroke.chars().enumerate() {
            self.set(x + offset, y, Pigment::from_letter(letter));
        }
    }

    /// The sub-pixels of one terminal cell, row major.
    pub(crate) fn block(&self, column: usize, row: usize) -> [SubPixel; SUB_PER_CELL * 2] {
        let (x, y) = (column * SUB_PER_CELL, row * SUB_PER_CELL);
        [
            self.get(x, y),
            self.get(x + 1, y),
            self.get(x, y + 1),
            self.get(x + 1, y + 1),
        ]
    }

    /// Where a lit rim would share a cell with a groove and the shell, the rim
    /// takes the shell color, so the cell keeps two colors.
    fn tidy(&mut self) {
        for row in 0..usize::from(SPRITE_ROWS) {
            for column in 0..self.width / SUB_PER_CELL {
                let block = self.block(column, row);
                let crowded = [Pigment::Plate, Pigment::Groove, Pigment::Shell]
                    .into_iter()
                    .all(|pigment| block.contains(&Some(pigment)));
                if !crowded {
                    continue;
                }
                for (index, pixel) in block.into_iter().enumerate() {
                    if pixel == Some(Pigment::Plate) {
                        self.set(
                            column * SUB_PER_CELL + index % SUB_PER_CELL,
                            row * SUB_PER_CELL + index / SUB_PER_CELL,
                            Some(Pigment::Shell),
                        );
                    }
                }
            }
        }
    }
}

impl From<&Art> for Grid {
    /// Reads a drawing and tidies its rim.
    fn from(art: &Art) -> Self {
        let mut grid = Self::transparent(art[0].len());
        for (y, line) in art.iter().enumerate() {
            grid.put(0, y, line);
        }
        grid.tidy();
        grid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Most colors (transparency included) a terminal cell can show.
    const COLORS_PER_CELL: usize = 2;

    #[test]
    fn drawings_match_their_size_and_need_two_colors_per_cell() {
        for size in SpriteSize::ALL {
            for art in [size.open_art(), size.peek_art()] {
                assert!(art.iter().all(|line| line.len() == size.sub_columns()));
                let grid = Grid::from(art);
                for row in 0..usize::from(SPRITE_ROWS) {
                    for column in 0..usize::from(size.columns()) {
                        let colors: HashSet<_> = grid.block(column, row).into_iter().collect();
                        assert!(colors.len() <= COLORS_PER_CELL, "{column},{row}");
                    }
                }
            }
        }
    }
}
