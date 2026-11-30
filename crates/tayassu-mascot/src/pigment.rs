//! The parts of the armadillo and the color each one takes naturally.

use crate::color::Rgb;

/// A painted part of the armadillo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pigment {
    /// Carapace.
    Shell,
    /// Lit plates and rim.
    Plate,
    /// Grooves between the bands.
    Groove,
    /// Legs and tail.
    Leg,
    /// Face skin.
    Face,
    /// Claws.
    Claw,
    /// Eye.
    Eye,
    /// Nose.
    Nose,
    /// Ear.
    Ear,
}

/// One sub-pixel; `None` is transparent.
pub(crate) type SubPixel = Option<Pigment>;

impl Pigment {
    /// Every pigment.
    pub const ALL: [Self; 9] = [
        Self::Shell,
        Self::Plate,
        Self::Groove,
        Self::Leg,
        Self::Face,
        Self::Claw,
        Self::Eye,
        Self::Nose,
        Self::Ear,
    ];

    /// Letter used for this pigment in the art.
    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Shell => 'A',
            Self::Plate => 'H',
            Self::Groove => 'G',
            Self::Leg => 'K',
            Self::Face => 'F',
            Self::Claw => 'C',
            Self::Eye => 'O',
            Self::Nose => 'P',
            Self::Ear => 'E',
        }
    }

    /// The pigment drawn with `letter`; anything else is transparent.
    pub(crate) fn from_letter(letter: char) -> SubPixel {
        Self::ALL
            .into_iter()
            .find(|pigment| pigment.letter() == letter)
    }

    /// Color of this pigment on the natural coat.
    #[must_use]
    pub const fn natural(self) -> Rgb {
        match self {
            Self::Shell => Rgb::new(0xa8, 0x82, 0x5c),
            Self::Plate => Rgb::new(0xd9, 0xb9, 0x8e),
            Self::Groove => Rgb::new(0x4a, 0x32, 0x22),
            Self::Leg => Rgb::new(0x6e, 0x54, 0x46),
            Self::Face => Rgb::new(0x96, 0x77, 0x5f),
            Self::Claw => Rgb::new(0xea, 0xd9, 0xbd),
            Self::Eye => Rgb::new(0x14, 0x0c, 0x08),
            Self::Nose => Rgb::new(0xc0, 0x8a, 0x7c),
            Self::Ear => Rgb::new(0x8a, 0x66, 0x50),
        }
    }

    /// Whether the silhouette drawn without color leaves this part as a hole,
    /// which keeps the eye and the bands readable.
    pub(crate) const fn is_carved_without_color(self) -> bool {
        matches!(self, Self::Groove | Self::Eye)
    }
}
