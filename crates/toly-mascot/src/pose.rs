//! Held key poses and how each one is drawn.

use crate::art::{Grid, SPRITE_ROWS, SUB_PER_CELL, SUB_ROWS, SpriteSize};
use crate::pigment::{Pigment, SubPixel};
use std::cmp::Reverse;
use std::ops::Range;

/// Frames in the calm idle loop.
pub const IDLE_FRAMES: u8 = 80;
/// Frames of the trot.
pub const TROT_FRAMES: u8 = 6;
/// Frames of one turn of the rolling ball, 15 degrees apart.
pub const ROLL_FRAMES: u8 = 24;

/// Idle frames during which the shell is breathed in.
const BREATHS: [Range<u8>; 2] = [18..34, 58..74];
/// Idle frames with the eye closed.
const BLINKS: [Range<u8>; 2] = [10..12, 62..64];
/// Idle frames with the ear flicked.
const EAR_FLICK: Range<u8> = 28..30;
/// Idle frames with the head lowered to sniff.
const SNIFF: Range<u8> = 42..50;
/// Leg displacement in sub-pixels along one stride.
const STRIDE: [isize; 4] = [0, 2, 0, -2];
/// Sub-pixels the ear travels towards the nose when flicked.
const EAR_TRAVEL: usize = 2;
/// Ear drawn at its flicked position, on each of its rows.
const EAR_STROKE: &str = "EE";
/// What the upper and lower ear rows leave behind: sky, then lit rim.
const EAR_VACATED: [&str; 2] = ["..", "HH"];
/// Lit plates added at both ends of the shell on a breath.
const BREATH_STROKE: &str = "HH";
/// First sub-pixel row that holds only legs.
const LEG_ROW: usize = 6;

/// Width of the measured terminal cell, used to keep the ball round.
const CELL_WIDTH: f64 = 8.4;
/// Height of the measured terminal cell.
const CELL_HEIGHT: f64 = 20.0;
/// Samples per sub-pixel on each axis when rasterising the ball.
const BALL_SAMPLES: u8 = 4;
/// Rotation between two roll frames, in degrees.
const ROLL_STEP_DEGREES: f64 = 15.0;

impl SpriteSize {
    /// First sub-pixel column of the legs that move while trotting.
    const fn first_leg_column(self) -> usize {
        match self {
            Self::Main => 6,
            Self::Companion => 5,
        }
    }

    /// Sub-pixel columns that move down when the armadillo sniffs.
    const fn head_columns(self) -> usize {
        match self {
            Self::Main => 10,
            Self::Companion => 8,
        }
    }

    /// Sub-pixel row of the upper half of the ear.
    const fn ear_row(self) -> usize {
        match self {
            Self::Main => 2,
            Self::Companion => 3,
        }
    }

    /// Where the two lit plates appear on a breath: left, right and row.
    const fn breath(self) -> (usize, usize, usize) {
        match self {
            Self::Main => (12, 26, 0),
            Self::Companion => (8, 16, 2),
        }
    }

    /// Topmost sub-pixel row of the ball.
    const fn ball_top(self) -> u8 {
        match self {
            Self::Main => 0,
            Self::Companion => 2,
        }
    }

    /// Centre of an unshifted rolling ball, in half columns.
    const fn rolling_centre(self) -> u8 {
        match self {
            Self::Main => 10,
            Self::Companion => 6,
        }
    }

    /// Distance in half columns from the unshifted rolling ball to the resting
    /// one, which sits further towards the middle of the sprite.
    pub(crate) const fn rest_half_columns(self) -> u8 {
        match self {
            Self::Main => 7,
            Self::Companion => 3,
        }
    }
}

/// One drawable key pose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Pose {
    /// Frame of the calm idle loop, below [`IDLE_FRAMES`].
    Idle(u8),
    /// Frame of the trot, below [`TROT_FRAMES`].
    Trot(u8),
    /// Shell down, head peeking out.
    Peek,
    /// Resting ball.
    Ball,
    /// Frame of the rolling ball, below [`ROLL_FRAMES`]. Odd frames sit half a
    /// column to the right of even ones.
    Roll(u8),
}

impl Pose {
    /// Every pose, grouped as idle, trot, peek, ball and roll.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..IDLE_FRAMES)
            .map(Self::Idle)
            .chain((0..TROT_FRAMES).map(Self::Trot))
            .chain([Self::Peek, Self::Ball])
            .chain((0..ROLL_FRAMES).map(Self::Roll))
    }

    /// Position of this pose in [`Pose::all`]; frame numbers wrap around.
    pub(crate) fn index(self) -> usize {
        let trot = usize::from(IDLE_FRAMES);
        let peek = trot + usize::from(TROT_FRAMES);
        let ball = peek + 1;
        match self {
            Self::Idle(frame) => usize::from(frame % IDLE_FRAMES),
            Self::Trot(frame) => trot + usize::from(frame % TROT_FRAMES),
            Self::Peek => peek,
            Self::Ball => ball,
            Self::Roll(frame) => ball + 1 + usize::from(frame % ROLL_FRAMES),
        }
    }

    pub(crate) fn draw(self, size: SpriteSize) -> Grid {
        match self {
            Self::Idle(frame) => Grid::idle(size, frame),
            Self::Trot(frame) => Grid::trot(size, frame),
            Self::Peek => Grid::from(size.peek_art()),
            Self::Ball => Ball::resting(size).draw(),
            Self::Roll(frame) => Ball::rolling(size, frame).draw(),
        }
    }
}

impl Grid {
    /// Calm loop of held key poses: breathe, blink, flick an ear, sniff.
    fn idle(size: SpriteSize, frame: u8) -> Self {
        let mut grid = Self::from(size.open_art());
        let during = |spans: &[Range<u8>]| spans.iter().any(|span| span.contains(&frame));
        if during(&BREATHS) {
            // Breathing widens only the top of the shell.
            let (left, right, row) = size.breath();
            grid.put(left, row, BREATH_STROKE);
            grid.put(right, row, BREATH_STROKE);
        }
        if during(&BLINKS) {
            grid.close_eye();
        }
        if EAR_FLICK.contains(&frame) {
            grid.flick_ear(size);
        }
        if SNIFF.contains(&frame) {
            grid = grid.sniffing(size.head_columns());
        }
        grid
    }

    fn close_eye(&mut self) {
        for y in 0..SUB_ROWS {
            for x in 0..self.width() {
                if self.get(x, y) == Some(Pigment::Eye) {
                    self.set(x, y, Some(Pigment::Plate));
                }
            }
        }
    }

    /// Moves the ear one cell towards the nose.
    fn flick_ear(&mut self, size: SpriteSize) {
        let upper = size.ear_row();
        for (row, vacated) in (upper..).zip(EAR_VACATED) {
            let ear = (0..self.width()).find(|&x| self.get(x, row) == Some(Pigment::Ear));
            if let Some(x) = ear {
                self.put(x, row, vacated);
                self.put(x - EAR_TRAVEL, row, EAR_STROKE);
            }
        }
    }

    /// Drops the head columns by one sub-pixel row; the shell stays put.
    fn sniffing(&self, head_columns: usize) -> Self {
        let mut lowered = self.clone();
        for x in 0..head_columns {
            for y in 1..SUB_ROWS {
                let above: SubPixel = self.get(x, y - 1);
                // The bottom row keeps what it had when nothing moves into it.
                let kept = (y == SUB_ROWS - 1).then(|| self.get(x, y)).flatten();
                lowered.set(x, y, above.or(kept));
            }
        }
        lowered
    }

    /// The open drawing with the leg rows slid along the stride.
    fn trot(size: SpriteSize, frame: u8) -> Self {
        let open = Self::from(size.open_art());
        let shift = STRIDE[usize::from(frame) % STRIDE.len()];
        let mut grid = open.clone();
        if shift != 0 {
            for y in LEG_ROW..SUB_ROWS {
                for x in size.first_leg_column()..open.width() {
                    let source = x
                        .checked_add_signed(-shift)
                        .filter(|&source| source < open.width());
                    grid.set(x, y, source.and_then(|source| open.get(source, y)));
                }
            }
        }
        grid
    }
}

/// The armadillo curled up, rasterised so that it is round on screen.
struct Ball {
    size: SpriteSize,
    /// Horizontal centre in half columns.
    centre: u8,
    /// Rotation in radians.
    angle: f64,
}

impl Ball {
    fn resting(size: SpriteSize) -> Self {
        Self {
            size,
            centre: size.rolling_centre() + size.rest_half_columns(),
            angle: 0.0,
        }
    }

    /// The picture turns anticlockwise as `frame` grows.
    fn rolling(size: SpriteSize, frame: u8) -> Self {
        let frame = frame % ROLL_FRAMES;
        Self {
            size,
            centre: size.rolling_centre() + frame % 2,
            angle: (ROLL_STEP_DEGREES * f64::from(frame)).to_radians(),
        }
    }

    /// Each sub-pixel takes the part that covers most of its samples.
    fn draw(&self) -> Grid {
        let per_cell = f64::from(u8::try_from(SUB_PER_CELL).unwrap_or(u8::MAX));
        let sub_width = CELL_WIDTH / per_cell;
        let sub_height = CELL_HEIGHT / per_cell;
        let sub_rows = SPRITE_ROWS * u16::try_from(SUB_PER_CELL).unwrap_or(u16::MAX);
        let height = f64::from(sub_rows) * sub_height;
        // A ball that leaves `ball_top` sub-pixel rows free and rests on the floor.
        let radius = (height - f64::from(self.size.ball_top()) * sub_height) / 2.0;
        let centre_x = f64::from(self.centre) * sub_width;
        let centre_y = height - radius;
        let offset = |sample: u8| (f64::from(sample) + 0.5) / f64::from(BALL_SAMPLES);

        let mut grid = Grid::transparent(self.size.sub_columns());
        for (y, row) in (0..sub_rows).enumerate() {
            for (x, column) in (0..u16::MAX).enumerate().take(grid.width()) {
                let mut votes = Tally::default();
                for i in 0..BALL_SAMPLES {
                    for j in 0..BALL_SAMPLES {
                        let dx = (f64::from(column) + offset(i)) * sub_width - centre_x;
                        let dy = (f64::from(row) + offset(j)) * sub_height - centre_y;
                        votes.add(self.sample(dx, dy, radius), 1);
                    }
                }
                grid.set(x, y, votes.ranked().first().copied().flatten());
            }
        }
        grid
    }

    /// The part visible at `(dx, dy)` from the centre.
    fn sample(&self, dx: f64, dy: f64, radius: f64) -> SubPixel {
        if dx * dx + dy * dy > radius * radius {
            return None;
        }
        let (sin, cos) = self.angle.sin_cos();
        let u = (dx * cos - dy * sin) / radius;
        let v = (dx * sin + dy * cos) / radius;
        Some(CurledPart::pigment_at(u, v))
    }
}

/// Markings of the curled ball in unit-circle coordinates.
struct CurledPart;

impl CurledPart {
    /// Lit patch: centre and squared radius.
    const LIT: (f64, f64, f64) = (-0.55, -0.15, 0.13);
    /// Ear patch: centre and squared radius.
    const EAR: (f64, f64, f64) = (-0.45, 0.45, 0.05);
    /// Half height covered by the grooves.
    const GROOVE_REACH: f64 = 0.72;
    /// Horizontal positions of the two grooves.
    const GROOVES: [f64; 2] = [0.02, 0.42];
    /// Half width of a groove.
    const GROOVE_HALF_WIDTH: f64 = 0.09;

    fn pigment_at(u: f64, v: f64) -> Pigment {
        let inside = |(x, y, limit): (f64, f64, f64)| (u - x).powi(2) + (v - y).powi(2) < limit;
        let grooved = v.abs() < Self::GROOVE_REACH
            && Self::GROOVES
                .iter()
                .any(|groove| (u - groove).abs() < Self::GROOVE_HALF_WIDTH);
        if inside(Self::LIT) {
            Pigment::Plate
        } else if inside(Self::EAR) {
            Pigment::Ear
        } else if grooved {
            Pigment::Groove
        } else {
            Pigment::Shell
        }
    }
}

/// Weighted count that ranks ties in the order they were first seen.
#[derive(Default)]
pub(crate) struct Tally(Vec<(SubPixel, u32)>);

impl Tally {
    pub(crate) fn add(&mut self, pixel: SubPixel, weight: u32) {
        match self.0.iter_mut().find(|(seen, _)| *seen == pixel) {
            Some((_, score)) => *score += weight,
            None => self.0.push((pixel, weight)),
        }
    }

    /// Heaviest first.
    pub(crate) fn ranked(mut self) -> Vec<SubPixel> {
        self.0.sort_by_key(|&(_, score)| Reverse(score));
        self.0.into_iter().map(|(pixel, _)| pixel).collect()
    }
}
