//! Drawing armadillos with ratatui under the user's mascot settings.

use crate::animation::{Armadillo, Moment};
use crate::cells::SpriteFrame;
use crate::color::{Coat, ColorMode};
use crate::motion::Motion;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;
use std::time::Duration;

/// Whether the mascot is drawn at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    /// The armadillo.
    #[default]
    Armadillo,
    /// No mascot: only the state in words.
    TextOnly,
}

/// The user's mascot settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mascot {
    /// Animation level.
    pub motion: Motion,
    /// Color depth.
    pub color: ColorMode,
    /// Armadillo or text.
    pub appearance: Appearance,
}

impl Mascot {
    /// Settings that draw the armadillo.
    #[must_use]
    pub const fn new(motion: Motion, color: ColorMode) -> Self {
        Self {
            motion,
            color,
            appearance: Appearance::Armadillo,
        }
    }

    const fn animates(self) -> bool {
        self.motion.animates() && matches!(self.appearance, Appearance::Armadillo)
    }

    /// What `armadillo` shows at `now` under these settings.
    #[must_use]
    pub fn moment(self, armadillo: &Armadillo, now: Duration) -> Moment {
        if self.animates() {
            armadillo.moment(now)
        } else {
            armadillo.still_moment()
        }
    }

    /// How long the host may sleep, from `now`, before any of `armadillos`
    /// needs to be drawn again. `None` means until something else happens.
    #[must_use]
    pub fn next_change<'a>(
        self,
        armadillos: impl IntoIterator<Item = &'a Armadillo>,
        now: Duration,
    ) -> Option<Duration> {
        if !self.animates() {
            return None;
        }
        armadillos
            .into_iter()
            .filter_map(|armadillo| armadillo.next_change(now))
            .min()
    }

    /// A widget that draws `armadillo` as it is at `now`.
    #[must_use]
    pub fn widget(self, armadillo: &Armadillo, coat: Coat, now: Duration) -> ArmadilloWidget {
        ArmadilloWidget {
            mascot: self,
            armadillo: *armadillo,
            coat,
            moment: self.moment(armadillo, now),
        }
    }
}

/// One armadillo at one instant.
///
/// The area's top left corner is the armadillo's own position. A roll-in is
/// drawn further right and clipped by the area, so give it
/// [`crate::SpriteSize::roll_in_columns`] spare columns to be seen from its
/// start.
/// Transparent cells and quadrants keep the background the area already has.
#[derive(Debug, Clone, Copy)]
pub struct ArmadilloWidget {
    mascot: Mascot,
    armadillo: Armadillo,
    coat: Coat,
    moment: Moment,
}

impl ArmadilloWidget {
    /// Draws `moment` instead of the armadillo's own, unless nothing may move.
    #[must_use]
    pub fn showing(mut self, moment: Moment) -> Self {
        if self.mascot.animates() {
            self.moment = moment;
        }
        self
    }
}

impl Widget for ArmadilloWidget {
    fn render(self, area: Rect, buffer: &mut Buffer) {
        let area = area.intersection(buffer.area);
        if area.is_empty() {
            return;
        }
        if self.mascot.appearance == Appearance::TextOnly {
            buffer.set_stringn(
                area.x,
                area.y,
                self.armadillo.posture().label(),
                usize::from(area.width),
                Style::default(),
            );
            return;
        }
        let frame = SpriteFrame::of(self.armadillo.size(), self.moment.pose);
        let left = area.x.saturating_add(self.moment.column);
        let paint = |pigment| self.mascot.color.paint(self.coat.color_of(pigment));
        for (y, row) in (area.top()..area.bottom()).zip(frame.rows()) {
            for (x, cell) in (left..area.right()).zip(row) {
                let Some(foreground) = cell.foreground() else {
                    continue;
                };
                let target = &mut buffer[(x, y)];
                let Some(ink) = paint(foreground) else {
                    target.set_char(cell.silhouette());
                    continue;
                };
                target.set_char(cell.glyph()).set_fg(ink);
                if let Some(background) = cell.background().and_then(paint) {
                    target.set_bg(background);
                }
            }
        }
    }
}
