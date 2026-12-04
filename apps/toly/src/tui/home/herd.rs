//! The armadillos on the home: the main one stays, the others turn in pages.

use super::model::Member;
use crate::tui::theme::Theme;
use crate::tui::view::draws_armadillos;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::Widget;
use std::time::Duration;
use toly_mascot::{
    Armadillo, COMPANION_COLUMNS, MAIN_COLUMNS, Mascot, Posture, SPRITE_ROWS, SpriteSize,
};

/// Companions on one page, beside the main armadillo.
pub(super) const PAGE_COMPANIONS: usize = 5;
/// Time a page takes to scroll into place.
const SCROLL: Duration = Duration::from_millis(320);
/// Time between two frames of a scroll.
const SCROLL_FRAME: Duration = Duration::from_millis(16);
/// A ready herd takes a few steps on arrival, then settles into its idle poses.
const ARRIVAL: Duration = Duration::from_millis(800);
/// Blank columns between neighbors.
const GAP: u16 = 1;
/// Columns one companion takes with the gap after it.
const SLOT_COLUMNS: u16 = COMPANION_COLUMNS + GAP;
/// Rows of the names and alerts under the sprites.
const CAPTION_ROWS: u16 = 2;
/// The bar under the selected armadillo.
const MARKER: &str = "\u{2580}";
/// Rows of the sprites, their captions and the selection bar.
pub(super) const HERD_ROWS: u16 = SPRITE_ROWS + CAPTION_ROWS + 1;

/// The page `member` is on; `None` for the main armadillo, which is on every page.
pub(super) const fn page_of(member: usize) -> Option<usize> {
    match member.checked_sub(1) {
        Some(companion) => Some(companion / PAGE_COMPANIONS),
        None => None,
    }
}

/// How many pages `members` armadillos need.
pub(super) const fn pages(members: usize) -> usize {
    let companions = members.saturating_sub(1);
    if companions == 0 {
        1
    } else {
        companions.div_ceil(PAGE_COMPANIONS)
    }
}

/// Where the companions are scrolled to.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Scroll {
    page: usize,
    /// Column the current movement started from, and when.
    from: u32,
    started: Option<Duration>,
}

impl Scroll {
    pub(super) const fn page(self) -> usize {
        self.page
    }

    fn target(page: usize) -> u32 {
        u32::try_from(page.saturating_mul(PAGE_COMPANIONS))
            .unwrap_or(u32::MAX)
            .saturating_mul(u32::from(SLOT_COLUMNS))
    }

    /// Turns to `page`. A turn during a scroll continues from where it had got to.
    pub(super) fn turn_to(&mut self, page: usize, now: Duration, animate: bool) {
        if page == self.page {
            return;
        }
        self.from = self.offset(now);
        self.page = page;
        self.started = animate.then_some(now);
    }

    /// The column of the strip shown first at `now`, easing out towards the page.
    pub(super) fn offset(self, now: Duration) -> u32 {
        let target = Self::target(self.page);
        let Some(age) = self.running(now) else {
            return target;
        };
        // What is still to cover shrinks with the cube of the time left. The column is
        // computed times `whole` and then rounded, halves up.
        let whole = SCROLL.as_nanos().pow(3);
        let left = SCROLL.saturating_sub(age).as_nanos().pow(3);
        let still = u128::from(self.from.abs_diff(target)) * left;
        let end = u128::from(target) * whole;
        let scaled = if self.from < target {
            end - still
        } else {
            end + still
        };
        // The result lies between two column numbers.
        u32::try_from((2 * scaled + whole) / (2 * whole)).unwrap_or(target)
    }

    fn running(self, now: Duration) -> Option<Duration> {
        self.started
            .map(|started| now.saturating_sub(started))
            .filter(|&age| age < SCROLL)
    }

    /// How long until the next frame of a running scroll.
    pub(super) fn next_frame(self, now: Duration) -> Option<Duration> {
        self.running(now).map(|_| SCROLL_FRAME)
    }
}

/// The armadillos of the accounts, placed for one frame.
pub(super) struct Herd<'a> {
    pub(super) members: &'a [Member],
    pub(super) selected: usize,
    pub(super) scroll: Scroll,
    pub(super) mascot: Mascot,
    pub(super) now: Duration,
}

impl Herd<'_> {
    /// Slot zero is the main armadillo; the rest idle out of step with it.
    fn armadillo(&self, slot: usize, member: &Member) -> Armadillo {
        let size = if slot == 0 {
            SpriteSize::Main
        } else {
            SpriteSize::Companion
        };
        // Time counts from when the interface opened, so a roll-in plays on arrival.
        let arriving = self.now < ARRIVAL
            && self.mascot.motion.animates()
            && member.posture == Posture::Open
            && member.alert().is_none();
        let posture = if arriving {
            Posture::Trot
        } else {
            member.posture
        };
        Armadillo::new(size, posture).in_slot(slot)
    }

    fn on_page(&self) -> impl Iterator<Item = (usize, &Member)> {
        let first = 1 + self.scroll.page() * PAGE_COMPANIONS;
        let members = self.members.iter().enumerate();
        members
            .clone()
            .take(1)
            .chain(members.skip(first).take(PAGE_COMPANIONS))
    }

    /// How long until the picture changes by itself.
    pub(super) fn next_change(&self) -> Option<Duration> {
        let shown: Vec<Armadillo> = self
            .on_page()
            .map(|(slot, member)| self.armadillo(slot, member))
            .collect();
        [
            self.scroll.next_frame(self.now),
            self.mascot.next_change(&shown, self.now),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// Columns from the left edge of the main armadillo to the right edge of the page.
    fn width(&self) -> u16 {
        let companions = self.members.len().saturating_sub(1).min(PAGE_COMPANIONS);
        MAIN_COLUMNS + u16::try_from(companions).unwrap_or_default() * SLOT_COLUMNS
    }

    /// Draws the sprites with the name and state of each account under them.
    pub(super) fn render(&self, area: Rect, theme: &Theme, buffer: &mut Buffer) {
        let Some(main) = self.members.first() else {
            return;
        };
        if area.height < HERD_ROWS {
            return;
        }
        let left = area.x + area.width.saturating_sub(self.width()) / 2;
        let main_area = Rect::new(left, area.y, MAIN_COLUMNS, SPRITE_ROWS);
        let drawn = draws_armadillos(self.mascot);
        if drawn {
            self.mascot
                .widget(&self.armadillo(0, main), main.coat, self.now)
                .render(main_area, buffer);
        }
        Self::caption(
            buffer,
            Rect::new(
                left,
                area.y + SPRITE_ROWS,
                MAIN_COLUMNS,
                HERD_ROWS - SPRITE_ROWS,
            ),
            main,
            self.selected == 0,
            theme,
        );

        let companions = &self.members[1..];
        let window = Rect::new(
            left + MAIN_COLUMNS + GAP,
            area.y,
            self.width().saturating_sub(MAIN_COLUMNS + GAP),
            HERD_ROWS,
        )
        .intersection(area);
        if companions.is_empty() || window.is_empty() {
            return;
        }
        // Include both partly visible slots while moving between pages.
        let offset = self.scroll.offset(self.now);
        let first = usize::try_from(offset / u32::from(SLOT_COLUMNS)).unwrap_or(usize::MAX);
        let inset = u16::try_from(offset % u32::from(SLOT_COLUMNS)).unwrap_or_default();
        let slots = (inset + window.width).div_ceil(SLOT_COLUMNS);
        let mut strip = Buffer::empty(Rect::new(0, 0, slots * SLOT_COLUMNS, HERD_ROWS));
        strip.set_style(strip.area, theme.base());
        for (local, member) in (0..slots).zip(companions.iter().skip(first)) {
            let index = first + usize::from(local);
            let column = local * SLOT_COLUMNS;
            let sprite = Rect::new(column, 0, COMPANION_COLUMNS, SPRITE_ROWS);
            if drawn {
                self.mascot
                    .widget(&self.armadillo(index + 1, member), member.coat, self.now)
                    .render(sprite, &mut strip);
            }
            Self::caption(
                &mut strip,
                Rect::new(
                    column,
                    SPRITE_ROWS,
                    COMPANION_COLUMNS,
                    HERD_ROWS - SPRITE_ROWS,
                ),
                member,
                self.selected == index + 1,
                theme,
            );
        }
        for row in 0..window.height {
            for column in 0..window.width {
                if let Some(cell) = strip.cell((inset + column, row)) {
                    buffer[(window.x + column, window.y + row)] = cell.clone();
                }
            }
        }
    }

    /// The account name, what needs attention and, when selected, the bar under them.
    fn caption(buffer: &mut Buffer, area: Rect, member: &Member, selected: bool, theme: &Theme) {
        let width = usize::from(area.width);
        let name_style = if selected {
            theme.selected()
        } else {
            theme.muted()
        };
        let alert_text = member.alert().unwrap_or_default();
        let alert_style = state_style(member.state, theme);
        let lines: [(&str, Style, bool); 2] = [
            (member.id.as_str(), name_style, selected),
            (alert_text, alert_style, false),
        ];
        for (row, (text, style, fill_slot)) in (area.y..area.bottom()).zip(lines) {
            let shown = if text.chars().count() > width && width > 1 {
                let mut truncated: String = text.chars().take(width - 1).collect();
                truncated.push('\u{2026}');
                truncated
            } else {
                text.chars().take(width).collect()
            };
            if fill_slot {
                let pad_left = width.saturating_sub(shown.chars().count()) / 2;
                let pad_right = width.saturating_sub(shown.chars().count() + pad_left);
                let full = format!("{}{shown}{}", " ".repeat(pad_left), " ".repeat(pad_right));
                buffer.set_stringn(area.x, row, full, width, style);
            } else {
                let pad = u16::try_from(width.saturating_sub(shown.chars().count()) / 2)
                    .unwrap_or_default();
                buffer.set_stringn(area.x + pad, row, shown, width, style);
            }
        }
        if selected && area.height > CAPTION_ROWS {
            let bar = MARKER.repeat(width);
            buffer.set_stringn(area.x, area.y + CAPTION_ROWS, bar, width, theme.accent());
        }
    }
}

/// Colour of a mascot state caption matching its urgency.
pub(super) fn state_style(state: &str, theme: &Theme) -> Style {
    match state {
        "probe error" | "no quota" => theme.danger(),
        "needs login" | "cooldown" => theme.warn(),
        "ready" | "rolling in" => theme.leaf(),
        "checking" => theme.accent(),
        _ => theme.muted(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn any_visible_member_reaches_its_own_page(member in 1usize..100_000, elapsed in 0u64..320) {
            let page = page_of(member).unwrap();
            let mut scroll = Scroll::default();
            scroll.turn_to(page, Duration::ZERO, true);
            let offset = scroll.offset(Duration::from_millis(elapsed));
            let settled = scroll.offset(SCROLL);
            prop_assert!(offset <= settled);
            let first = usize::try_from(settled / u32::from(SLOT_COLUMNS)).unwrap() + 1;
            prop_assert!((first..first + PAGE_COMPANIONS).contains(&member));
        }
    }
}
