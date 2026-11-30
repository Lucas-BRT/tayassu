//! What the preview puts on screen.

use clap::ValueEnum;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;
use std::time::Duration;
use tayassu_core::ProviderKind;
use tayassu_mascot::{
    Armadillo, Coat, MAIN_COLUMNS, Mascot, Moment, Posture, ROLL_IN_TRAVEL, SPRITE_ROWS, SpriteSize,
};

/// Widest scene, the width of the smallest supported terminal.
pub(crate) const SCENE_COLUMNS: u16 = 80;
/// Most armadillos in the idle row: one main and five companions.
pub(crate) const MAX_ROW: u8 = 6;
/// Rows of the title and the blank line under it.
const HEADER_ROWS: u16 = 2;
/// Rows of one shelf: the sprites and their labels.
const SHELF_ROWS: u16 = SPRITE_ROWS + 1;
/// Blank columns between neighbors.
const GAP: u16 = 1;

/// Providers of the accounts in the row, in connection order.
const ROW_PROVIDERS: [ProviderKind; MAX_ROW as usize] = [
    ProviderKind::Claude,
    ProviderKind::Claude,
    ProviderKind::Codex,
    ProviderKind::Claude,
    ProviderKind::Agy,
    ProviderKind::Copilot,
];

/// A selectable screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Scene {
    /// Every posture, a row of ready armadillos, and the roll-in.
    Gallery,
    /// Companion postures and every shade of every provider.
    Coats,
    /// Only ready armadillos; choose how many with `--count`.
    Idle,
    /// One armadillo that rolls in again and again.
    Roll,
}

/// One armadillo placed on screen.
struct Exhibit {
    armadillo: Armadillo,
    coat: Coat,
    left: u16,
    top: u16,
    /// Columns it may draw into, wider than the sprite for a roll-in.
    width: u16,
    label: String,
}

/// A scene laid out and ready to draw.
pub(crate) struct Stage {
    exhibits: Vec<Exhibit>,
    mascot: Mascot,
    /// How often every roll-in starts over, if it does by itself.
    replay_every: Option<Duration>,
    rows: u16,
}

/// Lays exhibits side by side on one shelf.
struct Shelf<'a> {
    exhibits: &'a mut Vec<Exhibit>,
    top: u16,
    left: u16,
}

impl Shelf<'_> {
    fn add(&mut self, armadillo: Armadillo, coat: Coat, label: impl Into<String>) {
        let spare = match armadillo.posture() {
            Posture::Rolling => armadillo.size().roll_in_columns(),
            _ => 0,
        };
        let width = armadillo.size().columns() + spare;
        self.exhibits.push(Exhibit {
            armadillo,
            coat,
            left: self.left,
            top: self.top,
            width,
            label: label.into(),
        });
        self.left += width + GAP;
    }
}

impl Stage {
    /// Lays out `scene`; `count` is the length of the idle row.
    pub(crate) fn new(scene: Scene, count: u8, mascot: Mascot) -> Self {
        let mut stage = Self {
            exhibits: Vec::new(),
            mascot,
            replay_every: (scene == Scene::Roll).then_some(ROLL_IN_TRAVEL),
            rows: HEADER_ROWS,
        };
        match scene {
            Scene::Gallery => stage.gallery(),
            Scene::Coats => stage.coats(),
            Scene::Idle => stage.ready_row(count),
            Scene::Roll => stage.shelf().add(
                Armadillo::new(SpriteSize::Main, Posture::Rolling),
                Coat::natural(),
                "rolling",
            ),
        }
        stage
    }

    fn shelf(&mut self) -> Shelf<'_> {
        let top = self.rows;
        self.rows += SHELF_ROWS;
        Shelf {
            exhibits: &mut self.exhibits,
            top,
            left: 0,
        }
    }

    fn gallery(&mut self) {
        let mut postures = self.shelf();
        for posture in [
            Posture::Open,
            Posture::Ball,
            Posture::Peeking,
            Posture::Trot,
        ] {
            let armadillo = Armadillo::new(SpriteSize::Main, posture);
            postures.add(armadillo, Coat::natural(), posture.label());
        }
        self.ready_row(MAX_ROW);
        let mut roll_ins = self.shelf();
        roll_ins.add(
            Armadillo::new(SpriteSize::Main, Posture::Rolling),
            Coat::natural(),
            "just connected: roll, ball, peek, open",
        );
        roll_ins.add(
            Armadillo::new(SpriteSize::Companion, Posture::Rolling),
            Coat::companion(ProviderKind::Codex, 0),
            "companion",
        );
    }

    fn ready_row(&mut self, count: u8) {
        let providers = &ROW_PROVIDERS[..usize::from(count.min(MAX_ROW))];
        let coats = Coat::for_connected(providers);
        let mut row = self.shelf();
        for (slot, (coat, provider)) in coats.into_iter().zip(providers).enumerate() {
            let size = if slot == 0 {
                SpriteSize::Main
            } else {
                SpriteSize::Companion
            };
            let label = if slot == 0 {
                "main".to_owned()
            } else {
                provider.to_string()
            };
            row.add(
                Armadillo::new(size, Posture::Open).in_slot(slot),
                coat,
                label,
            );
        }
    }

    fn coats(&mut self) {
        let mut postures = self.shelf();
        for posture in Posture::ALL {
            let armadillo = Armadillo::new(SpriteSize::Companion, posture);
            postures.add(
                armadillo,
                Coat::companion(ProviderKind::Claude, 0),
                posture.label(),
            );
        }
        let most_shades = ProviderKind::ALL
            .into_iter()
            .map(Coat::shade_count)
            .max()
            .unwrap_or_default();
        for shade in 0..most_shades {
            let mut row = self.shelf();
            for (slot, provider) in ProviderKind::ALL.into_iter().enumerate() {
                if shade < Coat::shade_count(provider) {
                    row.add(
                        Armadillo::new(SpriteSize::Companion, Posture::Open).in_slot(slot),
                        Coat::companion(provider, shade),
                        format!("{provider} {}", shade + 1),
                    );
                } else {
                    row.left += SpriteSize::Companion.columns() + GAP;
                }
            }
        }
    }

    /// Rows the scene needs, title included.
    pub(crate) const fn rows(&self) -> u16 {
        self.rows
    }

    /// Starts every roll-in over at `now`.
    pub(crate) fn replay(&mut self, now: Duration) {
        for exhibit in &mut self.exhibits {
            if exhibit.armadillo.posture() == Posture::Rolling {
                exhibit.armadillo = exhibit.armadillo.since(now);
            }
        }
    }

    /// When the scene next starts over by itself, counted from the epoch.
    pub(crate) fn next_replay(&self, started: Duration) -> Option<Duration> {
        self.replay_every
            .filter(|_| self.mascot.motion.animates())
            .map(|every| started + every)
    }

    /// What every armadillo shows at `now`; the screen needs drawing only when
    /// this changes.
    pub(crate) fn moments(&self, now: Duration) -> Vec<Moment> {
        self.exhibits
            .iter()
            .map(|exhibit| self.mascot.moment(&exhibit.armadillo, now))
            .collect()
    }

    /// How long until any armadillo looks different.
    pub(crate) fn next_change(&self, now: Duration) -> Option<Duration> {
        self.mascot
            .next_change(self.exhibits.iter().map(|exhibit| &exhibit.armadillo), now)
    }

    /// Draws the title and the scene as they are at `now`.
    pub(crate) fn render(&self, title: &str, now: Duration, buffer: &mut Buffer) {
        let screen = buffer.area;
        let mut text = |left: u16, top: u16, width: u16, line: &str, style: Style| {
            let area = Rect::new(left, top, width, 1).intersection(screen);
            if !area.is_empty() {
                buffer.set_stringn(area.x, area.y, line, usize::from(area.width), style);
            }
        };
        text(0, 0, screen.width, title, Style::new());
        for exhibit in &self.exhibits {
            // Labels sit under the resting sprite, not under the roll-in track.
            let width = exhibit.width.max(MAIN_COLUMNS);
            text(
                exhibit.left,
                exhibit.top + SPRITE_ROWS,
                width.min(exhibit.label_room()),
                &exhibit.label,
                Style::new(),
            );
        }
        for exhibit in &self.exhibits {
            let area = Rect::new(exhibit.left, exhibit.top, exhibit.width, SPRITE_ROWS);
            self.mascot
                .widget(&exhibit.armadillo, exhibit.coat, now)
                .render(area, buffer);
        }
    }
}

impl Exhibit {
    /// Columns the label may take before it reaches the neighbor.
    fn label_room(&self) -> u16 {
        match self.armadillo.posture() {
            Posture::Rolling => self.width.max(self.armadillo.size().columns()),
            _ => self.width,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tayassu_mascot::{ColorMode, Motion};

    /// Height of the smallest supported terminal.
    const SCREEN_ROWS: u16 = 24;
    /// A terminal far too small for any scene.
    const TINY: Rect = Rect::new(0, 0, 10, 3);
    /// Long enough to cross a roll-in and a whole idle loop.
    const LATER: Duration = Duration::from_secs(9);
    const EVERY_SCENE: [Scene; 4] = [Scene::Gallery, Scene::Coats, Scene::Idle, Scene::Roll];

    fn mascot(motion: Motion) -> Mascot {
        Mascot::new(motion, ColorMode::Monochrome)
    }

    #[test]
    fn every_scene_fits_the_smallest_terminal() {
        for scene in EVERY_SCENE {
            let stage = Stage::new(scene, MAX_ROW, mascot(Motion::Full));
            // The last row of the screen is left to the key help.
            assert!(stage.rows() < SCREEN_ROWS, "{scene:?}: {}", stage.rows());
            for exhibit in &stage.exhibits {
                let right = exhibit.left + exhibit.armadillo.size().columns();
                assert!(right <= SCENE_COLUMNS, "{scene:?}: {right}");
            }
        }
    }

    #[test]
    fn gallery_shows_every_posture_and_a_row_out_of_step() {
        let stage = Stage::new(Scene::Gallery, 1, mascot(Motion::Full));
        for posture in Posture::ALL {
            assert!(
                stage
                    .exhibits
                    .iter()
                    .any(|exhibit| exhibit.armadillo.posture() == posture),
                "{posture:?}"
            );
        }
    }

    #[test]
    fn the_idle_row_has_the_requested_length() {
        for count in 1..=MAX_ROW {
            let stage = Stage::new(Scene::Idle, count, mascot(Motion::Full));
            assert_eq!(stage.exhibits.len(), usize::from(count));
        }
    }

    #[test]
    fn only_the_moving_roll_scene_replays_by_itself() {
        let rolling = Stage::new(Scene::Roll, 1, mascot(Motion::Full));
        assert_eq!(rolling.next_replay(LATER), Some(LATER + ROLL_IN_TRAVEL));
        for stage in [
            Stage::new(Scene::Gallery, 1, mascot(Motion::Full)),
            Stage::new(Scene::Roll, 1, mascot(Motion::Reduced)),
        ] {
            assert_eq!(stage.next_replay(LATER), None);
        }
    }

    #[test]
    fn still_levels_never_ask_to_be_drawn_again() {
        for motion in [Motion::Reduced, Motion::Off] {
            let stage = Stage::new(Scene::Gallery, MAX_ROW, mascot(motion));
            assert_eq!(stage.next_change(Duration::ZERO), None);
            assert_eq!(stage.moments(Duration::ZERO), stage.moments(LATER));
        }
    }

    #[test]
    fn drawing_survives_a_tiny_terminal() {
        let stage = Stage::new(Scene::Gallery, MAX_ROW, mascot(Motion::Full));
        let mut buffer = Buffer::empty(TINY);
        stage.render("preview", LATER, &mut buffer);
    }
}
