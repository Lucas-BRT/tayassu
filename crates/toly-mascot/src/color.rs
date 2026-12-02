//! Coats, color depth, and the fallback when color is unwanted or limited.

use crate::pigment::Pigment;
use ratatui::style::Color;
use std::ffi::OsString;
use std::fmt;
use std::str::FromStr;
use toly_core::ProviderKind;

/// Variable that disables color when set to any non-empty value
/// (<https://no-color.org>).
const NO_COLOR_VAR: &str = "NO_COLOR";
/// Variable with which terminals advertise 24-bit color.
const COLORTERM_VAR: &str = "COLORTERM";
/// Values of [`COLORTERM_VAR`] that mean 24-bit color.
const TRUECOLOR_VALUES: [&str; 2] = ["truecolor", "24bit"];
/// Terminal type variable.
const TERM_VAR: &str = "TERM";
/// Suffix of terminfo names for direct (24-bit) color.
const DIRECT_COLOR_SUFFIX: &str = "-direct";

/// Percentage of white mixed into a companion color to light its plates.
const PLATE_LIGHTENING: u8 = 38;
/// Percentage of black mixed into a companion color to shade its grooves.
const GROOVE_DARKENING: u8 = 55;
/// The whole of a mix, as a percentage.
const FULL_SHARE: u16 = 100;
/// White, mixed into plates.
const WHITE: Rgb = Rgb::new(0xff, 0xff, 0xff);
/// Black, mixed into grooves.
const BLACK: Rgb = Rgb::new(0, 0, 0);

/// Shell colors of Claude companions, in the order accounts take them.
const CLAUDE_SHADES: [Rgb; 3] = [
    Rgb::new(0xd9, 0x77, 0x57),
    Rgb::new(0xeb, 0xa1, 0x84),
    Rgb::new(0xb4, 0x5a, 0x3d),
];
/// Shell colors of Codex companions.
const CODEX_SHADES: [Rgb; 3] = [
    Rgb::new(0x3f, 0xae, 0x94),
    Rgb::new(0x7c, 0xcf, 0xba),
    Rgb::new(0x2c, 0x85, 0x70),
];
/// Shell colors of Antigravity companions.
const AGY_SHADES: [Rgb; 3] = [
    Rgb::new(0x5a, 0x8b, 0xe8),
    Rgb::new(0x93, 0xb3, 0xf2),
    Rgb::new(0x40, 0x6c, 0xc0),
];
/// Shell colors of Copilot companions.
const COPILOT_SHADES: [Rgb; 2] = [Rgb::new(0xa4, 0x7a, 0xd6), Rgb::new(0xc3, 0xa3, 0xe8)];
/// Shell colors of `OpenCode` companions.
const OPENCODE_SHADES: [Rgb; 2] = [Rgb::new(0xb9, 0xc0, 0xc9), Rgb::new(0x8e, 0x97, 0xa3)];
/// Shell color of custom CLI companions.
const CUSTOM_SHADES: [Rgb; 1] = [Rgb::new(0xd6, 0xb2, 0x3e)];

/// Channel levels of the color cube in the 256-color palette.
const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
/// Levels per side of the cube.
const CUBE_SIDE: u8 = 6;
/// Palette index of the first cube color.
const CUBE_FIRST_INDEX: u8 = 16;
/// Palette index of the first gray of the ramp.
const GRAY_FIRST_INDEX: u8 = 232;
/// Number of grays in the ramp.
const GRAY_COUNT: u8 = 24;
/// Level of the first gray.
const GRAY_FIRST_LEVEL: u8 = 8;
/// Distance between two grays.
const GRAY_LEVEL_STEP: u8 = 10;

/// A 24-bit color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb {
    red: u8,
    green: u8,
    blue: u8,
}

impl Rgb {
    /// A color from its channels.
    #[must_use]
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// Red channel.
    #[must_use]
    pub const fn red(self) -> u8 {
        self.red
    }

    /// Green channel.
    #[must_use]
    pub const fn green(self) -> u8 {
        self.green
    }

    /// Blue channel.
    #[must_use]
    pub const fn blue(self) -> u8 {
        self.blue
    }

    pub(crate) fn distance_squared(self, other: Self) -> u32 {
        let square = |a: u8, b: u8| u32::from(a.abs_diff(b)).pow(2);
        square(self.red, other.red)
            + square(self.green, other.green)
            + square(self.blue, other.blue)
    }

    /// Moves `percent` (at most [`FULL_SHARE`]) of the way towards `other`, rounding
    /// halves up.
    fn mix(self, other: Self, percent: u8) -> Self {
        let share = u16::from(percent).min(FULL_SHARE);
        let channel = |from: u8, to: u8| {
            let sum = u16::from(from) * (FULL_SHARE - share) + u16::from(to) * share;
            // A weighted mean of two channels stays within a channel.
            u8::try_from((sum + FULL_SHARE / 2) / FULL_SHARE).unwrap_or(u8::MAX)
        };
        Self::new(
            channel(self.red, other.red),
            channel(self.green, other.green),
            channel(self.blue, other.blue),
        )
    }

    /// The closest entry of the 256-color palette. The first 16 entries are
    /// never picked because terminal themes redefine them.
    #[must_use]
    pub fn to_ansi256(self) -> u8 {
        let levels = || (0u8..).zip(CUBE_LEVELS);
        let cube = levels().flat_map(move |(r, red)| {
            levels().flat_map(move |(g, green)| {
                levels().map(move |(b, blue)| {
                    let index = CUBE_FIRST_INDEX + (r * CUBE_SIDE + g) * CUBE_SIDE + b;
                    (index, Self::new(red, green, blue))
                })
            })
        });
        let grays = (0..GRAY_COUNT).map(|step| {
            let level = GRAY_FIRST_LEVEL + GRAY_LEVEL_STEP * step;
            (GRAY_FIRST_INDEX + step, Self::new(level, level, level))
        });
        cube.chain(grays)
            .min_by_key(|(_, candidate)| self.distance_squared(*candidate))
            .map_or(CUBE_FIRST_INDEX, |(index, _)| index)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "#{:02x}{:02x}{:02x}",
            self.red, self.green, self.blue
        )
    }
}

/// The colors one armadillo wears. Only the carapace changes between coats;
/// legs, face, claws, eye, nose, and ear stay natural.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Coat {
    shell: Rgb,
    plate: Rgb,
    groove: Rgb,
}

impl Coat {
    /// The natural coat, worn by the main armadillo.
    #[must_use]
    pub const fn natural() -> Self {
        Self {
            shell: Pigment::Shell.natural(),
            plate: Pigment::Plate.natural(),
            groove: Pigment::Groove.natural(),
        }
    }

    /// The coat of a companion: the family of `provider`, in the shade of its
    /// `shade`-th companion account (from zero). Shades repeat once the family
    /// runs out, see [`Coat::shade_count`].
    #[must_use]
    pub fn companion(provider: ProviderKind, shade: usize) -> Self {
        let family = Self::family(provider);
        let shell = family[shade % family.len()];
        Self {
            shell,
            plate: shell.mix(WHITE, PLATE_LIGHTENING),
            groove: shell.mix(BLACK, GROOVE_DARKENING),
        }
    }

    /// How many distinct shades the family of `provider` has.
    #[must_use]
    pub const fn shade_count(provider: ProviderKind) -> usize {
        Self::family(provider).len()
    }

    /// Coats for accounts listed in connection order. The first is the main
    /// armadillo and stays natural; it does not use up a shade of its family.
    #[must_use]
    pub fn for_connected(providers: &[ProviderKind]) -> Vec<Self> {
        providers
            .iter()
            .enumerate()
            .map(|(position, &provider)| {
                if position == 0 {
                    return Self::natural();
                }
                let earlier = providers[1..position]
                    .iter()
                    .filter(|&&other| other == provider)
                    .count();
                Self::companion(provider, earlier)
            })
            .collect()
    }

    const fn family(provider: ProviderKind) -> &'static [Rgb] {
        match provider {
            ProviderKind::Claude => &CLAUDE_SHADES,
            ProviderKind::Codex => &CODEX_SHADES,
            ProviderKind::Agy => &AGY_SHADES,
            ProviderKind::Copilot => &COPILOT_SHADES,
            ProviderKind::Opencode => &OPENCODE_SHADES,
            ProviderKind::Custom => &CUSTOM_SHADES,
        }
    }

    /// The color of `pigment` on this coat.
    #[must_use]
    pub const fn color_of(&self, pigment: Pigment) -> Rgb {
        match pigment {
            Pigment::Shell => self.shell,
            Pigment::Plate => self.plate,
            Pigment::Groove => self.groove,
            other => other.natural(),
        }
    }
}

/// Spelling of [`ColorMode::TrueColor`].
const TRUECOLOR_NAME: &str = "truecolor";
/// Spelling of [`ColorMode::Ansi256`].
const ANSI256_NAME: &str = "256";
/// Spelling of [`ColorMode::Monochrome`].
const MONOCHROME_NAME: &str = "none";

/// How much color the terminal gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    /// 24-bit color.
    TrueColor,
    /// The nearest entries of the 256-color palette.
    Ansi256,
    /// No color at all: a silhouette in the terminal foreground with eyes and
    /// grooves left as holes. Coats cannot be told apart.
    Monochrome,
}

impl ColorMode {
    /// Chooses from the environment: `NO_COLOR` wins, then an advertised
    /// 24-bit terminal, otherwise 256 colors.
    #[must_use]
    pub fn detect(env: impl Fn(&str) -> Option<OsString>) -> Self {
        let value = |name: &str| env(name).and_then(|value| value.into_string().ok());
        if env(NO_COLOR_VAR).is_some_and(|value| !value.is_empty()) {
            Self::Monochrome
        } else if value(COLORTERM_VAR)
            .is_some_and(|depth| TRUECOLOR_VALUES.contains(&depth.as_str()))
            || value(TERM_VAR).is_some_and(|term| term.ends_with(DIRECT_COLOR_SUFFIX))
        {
            Self::TrueColor
        } else {
            Self::Ansi256
        }
    }

    /// The terminal color for `rgb`; `None` when nothing may be colored.
    #[must_use]
    pub fn paint(self, rgb: Rgb) -> Option<Color> {
        match self {
            Self::TrueColor => Some(Color::Rgb(rgb.red, rgb.green, rgb.blue)),
            Self::Ansi256 => Some(Color::Indexed(rgb.to_ansi256())),
            Self::Monochrome => None,
        }
    }
}

/// A color mode name that is not recognized.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown color mode `{0}`: expected {TRUECOLOR_NAME}, {ANSI256_NAME} or {MONOCHROME_NAME}")]
pub struct UnknownColorMode(String);

impl FromStr for ColorMode {
    type Err = UnknownColorMode;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            TRUECOLOR_NAME => Ok(Self::TrueColor),
            ANSI256_NAME => Ok(Self::Ansi256),
            MONOCHROME_NAME => Ok(Self::Monochrome),
            other => Err(UnknownColorMode(other.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::SpriteSize;
    use crate::cells::SpriteFrame;
    use crate::pose::Pose;
    use crate::testing::environment;
    use std::collections::HashSet;

    /// Accounts of one provider, enough to walk past the end of every family.
    const MANY_ACCOUNTS: usize = 7;
    /// Parts of the carapace that must stay apart.
    const CARAPACE: [Pigment; 3] = [Pigment::Shell, Pigment::Plate, Pigment::Groove];
    /// Pure red.
    const RED: Rgb = Rgb::new(255, 0, 0);
    /// Palette index of pure red.
    const RED_INDEX: u8 = 196;

    fn every_coat() -> Vec<Coat> {
        let mut coats = vec![Coat::natural()];
        for provider in ProviderKind::ALL {
            coats.extend(
                (0..Coat::shade_count(provider)).map(|shade| Coat::companion(provider, shade)),
            );
        }
        coats
    }

    #[test]
    fn companion_coat_tints_only_the_carapace_like_the_prototype() {
        let coat = Coat::companion(ProviderKind::Codex, 0);
        assert_eq!(
            CARAPACE.map(|pigment| coat.color_of(pigment).to_string()),
            ["#3fae94", "#88cdbd", "#1c4e43"]
        );
        for pigment in [Pigment::Leg, Pigment::Face, Pigment::Eye, Pigment::Ear] {
            assert_eq!(coat.color_of(pigment), pigment.natural());
        }
    }

    #[test]
    fn further_accounts_of_a_provider_take_further_shades_then_repeat() {
        for provider in ProviderKind::ALL {
            let coats = Coat::for_connected(&[provider; MANY_ACCOUNTS]);
            assert_eq!(coats[0], Coat::natural());
            let shades = Coat::shade_count(provider);
            let distinct: HashSet<_> = coats[1..=shades].iter().collect();
            assert_eq!(distinct.len(), shades);
            assert_eq!(coats[1], coats[1 + shades]);
        }
    }

    #[test]
    fn shades_are_counted_per_provider_and_skip_the_main_account() {
        let coats = Coat::for_connected(&[
            ProviderKind::Claude,
            ProviderKind::Codex,
            ProviderKind::Claude,
            ProviderKind::Codex,
        ]);
        assert_eq!(coats[1], Coat::companion(ProviderKind::Codex, 0));
        assert_eq!(coats[2], Coat::companion(ProviderKind::Claude, 0));
        assert_eq!(coats[3], Coat::companion(ProviderKind::Codex, 1));
        assert_eq!(Coat::for_connected(&[]), Vec::new());
    }

    #[test]
    fn palette_conversion_picks_the_nearest_cube_or_gray_entry() {
        for (rgb, index) in [
            (BLACK, 16),
            (WHITE, 231),
            (RED, RED_INDEX),
            (Rgb::new(95, 135, 175), 67),
            (Rgb::new(128, 128, 128), 244),
        ] {
            assert_eq!(rgb.to_ansi256(), index, "{rgb}");
        }
    }

    #[test]
    fn carapace_stays_legible_in_256_colors() {
        for coat in every_coat() {
            let indexes: HashSet<_> = CARAPACE
                .into_iter()
                .map(|pigment| coat.color_of(pigment).to_ansi256())
                .collect();
            assert_eq!(indexes.len(), CARAPACE.len(), "{coat:?}");
        }
    }

    #[test]
    fn no_two_color_cell_collapses_in_256_colors() {
        let cells = || {
            SpriteSize::ALL.into_iter().flat_map(|size| {
                Pose::all().flat_map(move |pose| SpriteFrame::of(size, pose).rows().flatten())
            })
        };
        for coat in every_coat() {
            for cell in cells() {
                let (Some(ink), Some(ground)) = (cell.foreground(), cell.background()) else {
                    continue;
                };
                assert_ne!(
                    coat.color_of(ink).to_ansi256(),
                    coat.color_of(ground).to_ansi256(),
                    "{coat:?} {cell:?}"
                );
            }
        }
    }

    #[test]
    fn shades_of_a_family_stay_distinct_in_256_colors() {
        for provider in ProviderKind::ALL {
            let shells: HashSet<_> = (0..Coat::shade_count(provider))
                .map(|shade| {
                    Coat::companion(provider, shade)
                        .color_of(Pigment::Shell)
                        .to_ansi256()
                })
                .collect();
            assert_eq!(shells.len(), Coat::shade_count(provider), "{provider}");
        }
    }

    #[test]
    fn color_mode_follows_the_environment() {
        let cases: [(&[(&str, &str)], ColorMode); 7] = [
            (&[], ColorMode::Ansi256),
            (&[(TERM_VAR, "xterm-256color")], ColorMode::Ansi256),
            (&[(TERM_VAR, "xterm-direct")], ColorMode::TrueColor),
            (&[(COLORTERM_VAR, "truecolor")], ColorMode::TrueColor),
            (&[(COLORTERM_VAR, "24bit")], ColorMode::TrueColor),
            (
                &[(NO_COLOR_VAR, "1"), (COLORTERM_VAR, "truecolor")],
                ColorMode::Monochrome,
            ),
            (
                &[(NO_COLOR_VAR, ""), (COLORTERM_VAR, "truecolor")],
                ColorMode::TrueColor,
            ),
        ];
        for (variables, expected) in cases {
            assert_eq!(
                ColorMode::detect(environment(variables)),
                expected,
                "{variables:?}"
            );
        }
    }

    #[test]
    fn color_mode_paints_by_depth_and_parses_its_names() {
        assert_eq!(ColorMode::TrueColor.paint(RED), Some(Color::Rgb(255, 0, 0)));
        assert_eq!(
            ColorMode::Ansi256.paint(RED),
            Some(Color::Indexed(RED_INDEX))
        );
        assert_eq!(ColorMode::Monochrome.paint(RED), None);
        for (name, mode) in [
            (TRUECOLOR_NAME, ColorMode::TrueColor),
            (ANSI256_NAME, ColorMode::Ansi256),
            (MONOCHROME_NAME, ColorMode::Monochrome),
        ] {
            assert_eq!(name.parse(), Ok(mode));
        }
        assert!("16".parse::<ColorMode>().is_err());
    }
}
