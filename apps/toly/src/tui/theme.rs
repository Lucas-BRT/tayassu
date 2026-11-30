//! The Mata colour themes and how they reach the terminal.

use ratatui::style::{Color, Modifier, Style};
use std::ffi::OsString;
use toly_mascot::{ColorMode, Rgb};
use toly_store::ThemeSetting;

/// Variable in which some terminals report their colours as `foreground;background`.
const COLORFGBG_VAR: &str = "COLORFGBG";

/// `COLORFGBG` background indexes that stand for a light background.
const LIGHT_BACKGROUNDS: [&str; 2] = ["7", "15"];

/// The colours of one theme, by role.
#[derive(Debug, Clone, Copy)]
pub(super) struct Palette {
    pub(super) background: Rgb,
    pub(super) ink: Rgb,
    pub(super) muted: Rgb,
    pub(super) line: Rgb,
    pub(super) accent: Rgb,
    pub(super) leaf: Rgb,
    pub(super) warn: Rgb,
    pub(super) danger: Rgb,
    pub(super) selection: Rgb,
}

impl Palette {
    pub(super) const DARK: Self = Self {
        background: Rgb::new(0x17, 0x1c, 0x16),
        ink: Rgb::new(0xe8, 0xe2, 0xcc),
        muted: Rgb::new(0x9a, 0xa3, 0x88),
        line: Rgb::new(0x3b, 0x45, 0x33),
        accent: Rgb::new(0xe0, 0xac, 0x4a),
        leaf: Rgb::new(0x8f, 0xb5, 0x73),
        warn: Rgb::new(0xef, 0x8f, 0x5f),
        danger: Rgb::new(0xf0, 0x71, 0x6a),
        selection: Rgb::new(0x2a, 0x33, 0x24),
    };

    pub(super) const LIGHT: Self = Self {
        background: Rgb::new(0xf4, 0xf1, 0xe4),
        ink: Rgb::new(0x23, 0x2a, 0x1f),
        muted: Rgb::new(0x55, 0x5e, 0x47),
        line: Rgb::new(0xc4, 0xc2, 0xa8),
        accent: Rgb::new(0x7a, 0x4f, 0x00),
        leaf: Rgb::new(0x35, 0x60, 0x22),
        warn: Rgb::new(0x96, 0x3a, 0x12),
        danger: Rgb::new(0x9c, 0x1f, 0x1f),
        selection: Rgb::new(0xe4, 0xdd, 0xc0),
    };
}

/// A palette painted for one terminal's colour support.
#[derive(Debug, Clone, Copy)]
pub(super) struct Theme {
    palette: Palette,
    mode: ColorMode,
}

impl Default for Theme {
    fn default() -> Self {
        Self::new(Palette::DARK, ColorMode::TrueColor)
    }
}

impl Theme {
    pub(super) const fn new(palette: Palette, mode: ColorMode) -> Self {
        Self { palette, mode }
    }

    /// Picks the palette from `setting` and the colour support from the environment.
    pub(super) fn resolve(setting: ThemeSetting, env: impl Fn(&str) -> Option<OsString>) -> Self {
        let light = match setting {
            ThemeSetting::Light => true,
            ThemeSetting::Dark => false,
            ThemeSetting::Auto => env(COLORFGBG_VAR)
                .and_then(|value| value.into_string().ok())
                .and_then(|value| value.rsplit(';').next().map(str::to_owned))
                .is_some_and(|background| LIGHT_BACKGROUNDS.contains(&background.as_str())),
        };
        let palette = if light { Palette::LIGHT } else { Palette::DARK };
        Self::new(palette, ColorMode::detect(env))
    }

    /// How much colour the terminal gets.
    pub(super) const fn color_mode(&self) -> ColorMode {
        self.mode
    }

    /// A style with `color` as foreground, or a plain one without colour.
    fn foreground(&self, color: Rgb) -> Style {
        self.mode
            .paint(color)
            .map_or_else(Style::default, |color| Style::default().fg(color))
    }

    /// The style of the whole screen.
    pub(super) fn base(&self) -> Style {
        self.mode
            .paint(self.palette.background)
            .map_or_else(Style::default, |color| {
                self.foreground(self.palette.ink).bg(color)
            })
    }

    pub(super) fn ink(&self) -> Style {
        self.foreground(self.palette.ink)
    }

    pub(super) fn muted(&self) -> Style {
        self.foreground(self.palette.muted)
    }

    pub(super) fn line(&self) -> Style {
        self.foreground(self.palette.line)
    }

    pub(super) fn accent(&self) -> Style {
        self.foreground(self.palette.accent)
    }

    pub(super) fn leaf(&self) -> Style {
        self.foreground(self.palette.leaf)
    }

    pub(super) fn warn(&self) -> Style {
        self.foreground(self.palette.warn)
    }

    pub(super) fn danger(&self) -> Style {
        self.foreground(self.palette.danger)
    }

    /// Titles and key names.
    pub(super) fn heading(&self) -> Style {
        self.accent().add_modifier(Modifier::BOLD)
    }

    /// The selected row. Without colour it is shown in reverse video.
    pub(super) fn selected(&self) -> Style {
        self.mode
            .paint(self.palette.selection)
            .map_or_else(
                || Style::default().add_modifier(Modifier::REVERSED),
                |color: Color| Style::default().bg(color),
            )
            .add_modifier(Modifier::BOLD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG AA contrast for normal text.
    const MIN_TEXT_CONTRAST: f64 = 4.5;

    /// WCAG relative luminance.
    fn luminance(color: Rgb) -> f64 {
        let channel = |value: u8| {
            let value = f64::from(value) / f64::from(u8::MAX);
            if value <= 0.040_45 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        // `Rgb` prints as `#rrggbb`.
        let hex = color.to_string();
        let part = |start: usize| u8::from_str_radix(&hex[start..start + 2], 16).expect("hex");
        0.2126 * channel(part(1)) + 0.7152 * channel(part(3)) + 0.0722 * channel(part(5))
    }

    fn contrast(left: Rgb, right: Rgb) -> f64 {
        let (a, b) = (luminance(left), luminance(right));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_text_colour_is_readable_on_the_background_and_on_the_selection() {
        for (name, palette) in [("dark", Palette::DARK), ("light", Palette::LIGHT)] {
            for (role, color) in [
                ("ink", palette.ink),
                ("muted", palette.muted),
                ("accent", palette.accent),
                ("leaf", palette.leaf),
                ("warn", palette.warn),
                ("danger", palette.danger),
            ] {
                for background in [palette.background, palette.selection] {
                    let ratio = contrast(color, background);
                    assert!(
                        ratio >= MIN_TEXT_CONTRAST,
                        "{name} {role}: {ratio:.2} on {background}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_theme_follows_the_setting_and_the_terminal() {
        let env = |pairs: &'static [(&str, &str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| OsString::from(value))
            }
        };
        let background = |setting, pairs| Theme::resolve(setting, env(pairs)).palette.background;
        let (dark, light) = (Palette::DARK.background, Palette::LIGHT.background);
        assert_eq!(background(ThemeSetting::Auto, &[]), dark);
        assert_eq!(
            background(ThemeSetting::Auto, &[("COLORFGBG", "0;15")]),
            light
        );
        assert_eq!(
            background(ThemeSetting::Dark, &[("COLORFGBG", "0;15")]),
            dark
        );
        assert_eq!(background(ThemeSetting::Light, &[]), light);

        let plain = Theme::resolve(ThemeSetting::Auto, env(&[("NO_COLOR", "1")]));
        assert_eq!(plain.color_mode(), ColorMode::Monochrome);
        assert_eq!(plain.base(), Style::default());
        assert_eq!(plain.danger(), Style::default());
        assert!(plain.selected().add_modifier.contains(Modifier::REVERSED));
        let indexed = Theme::resolve(ThemeSetting::Dark, env(&[("TERM", "xterm-256color")]));
        assert!(matches!(indexed.accent().fg, Some(Color::Indexed(_))));
    }
}
