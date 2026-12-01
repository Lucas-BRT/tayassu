//! What each armadillo shows at a given time, and when that next changes.
//!
//! Time is a [`Duration`] since an epoch the host picks. All armadillos tick on
//! the same beat, so their changes fall on shared instants and the host wakes
//! once for several of them.

use crate::art::SpriteSize;
use crate::cells::SpriteFrame;
use crate::pose::{IDLE_FRAMES, Pose, ROLL_FRAMES, TROT_FRAMES};
use std::time::Duration;

/// One beat of the idle and trot loops.
const BEAT: Duration = Duration::from_millis(100);
/// Time between two steps of the rolling ball.
const ROLL_TICK: Duration = Duration::from_millis(40);
/// How long the roll-in travels.
pub const ROLL_IN_TRAVEL: Duration = Duration::from_millis(1_200);
/// Age at which the ball that rolled in starts to peek.
const BALL_END: Duration = Duration::from_millis(1_350);
/// Age at which the peeking armadillo opens.
const PEEK_END: Duration = Duration::from_millis(1_550);
/// Distance of the roll-in, in half columns.
const ROLL_HALF_COLUMNS: u8 = 44;
/// Idle beats between neighboring slots. It shares no factor with
/// [`IDLE_FRAMES`], so that many slots all differ.
const SLOT_PHASE: u128 = 23;
/// More boundaries than a roll-in followed by a whole idle loop has; a picture
/// unchanged for that long never changes.
const LOOK_AHEAD: usize = 128;

impl SpriteSize {
    /// Columns right of its own position from which a roll-in starts.
    #[must_use]
    pub const fn roll_in_columns(self) -> u16 {
        u16::midpoint(self.rest_half_columns() as u16, ROLL_HALF_COLUMNS as u16)
    }
}

/// What the armadillo says about its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Posture {
    /// Open and calm: ready.
    Open,
    /// Curled up: cooling down.
    Ball,
    /// Peeking out: needs a login.
    Peeking,
    /// Trotting: being probed.
    Trot,
    /// Just connected: rolls in, rests as a ball, peeks, opens, and then idles.
    Rolling,
}

impl Posture {
    /// Every posture.
    pub const ALL: [Self; 5] = [
        Self::Open,
        Self::Ball,
        Self::Peeking,
        Self::Trot,
        Self::Rolling,
    ];

    /// The state in words, for hosts that show no mascot.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Open => "ready",
            Self::Ball => "cooldown",
            Self::Peeking => "needs login",
            Self::Trot => "probing",
            Self::Rolling => "connected",
        }
    }
}

/// What is on screen at one instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// The key pose.
    pub pose: Pose,
    /// Columns to the right of the armadillo's own position.
    pub column: u16,
}

impl Moment {
    /// The ball `columns` into rolling away to the left, turning one notch per
    /// half column. The host moves the drawing; the moment only turns it.
    #[must_use]
    pub fn rolling_left(columns: u16) -> Self {
        let half_columns = u32::from(columns) * 2;
        let notch = half_columns % u32::from(ROLL_FRAMES);
        Self::resting(Pose::Roll(u8::try_from(notch).unwrap_or_default()))
    }

    const fn resting(pose: Pose) -> Self {
        Self { pose, column: 0 }
    }

    /// Whether both moments paint the same cells in the same place.
    fn looks_like(self, other: Self, size: SpriteSize) -> bool {
        self.column == other.column
            && SpriteFrame::of(size, self.pose) == SpriteFrame::of(size, other.pose)
    }
}

/// One armadillo on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Armadillo {
    size: SpriteSize,
    posture: Posture,
    since: Duration,
    slot: usize,
}

impl Armadillo {
    /// An armadillo in slot zero that took `posture` at the epoch.
    #[must_use]
    pub const fn new(size: SpriteSize, posture: Posture) -> Self {
        Self {
            size,
            posture,
            since: Duration::ZERO,
            slot: 0,
        }
    }

    /// Gives the armadillo its place in a group, which offsets its idle loop so
    /// neighbors do not move in unison.
    #[must_use]
    pub const fn in_slot(mut self, slot: usize) -> Self {
        self.slot = slot;
        self
    }

    /// Sets when the current posture started. A roll-in runs from this instant
    /// and waits at its starting point before it.
    #[must_use]
    pub const fn since(mut self, since: Duration) -> Self {
        self.since = since;
        self
    }

    /// Changes posture at `now`. Setting the current posture again changes
    /// nothing, so a host may call this on every state refresh.
    pub fn change_posture(&mut self, posture: Posture, now: Duration) {
        if self.posture != posture {
            self.posture = posture;
            self.since = now;
        }
    }

    /// Which drawing is used.
    #[must_use]
    pub const fn size(&self) -> SpriteSize {
        self.size
    }

    /// The current posture.
    #[must_use]
    pub const fn posture(&self) -> Posture {
        self.posture
    }

    /// What a moving armadillo shows at `now`.
    #[must_use]
    pub fn moment(&self, now: Duration) -> Moment {
        match self.posture {
            Posture::Open => self.idle_moment(now),
            Posture::Ball => Moment::resting(Pose::Ball),
            Posture::Peeking => Moment::resting(Pose::Peek),
            Posture::Trot => Moment::resting(Pose::Trot(Self::looped(
                now.as_millis() / BEAT.as_millis(),
                TROT_FRAMES,
            ))),
            Posture::Rolling => {
                let age = now.saturating_sub(self.since);
                if age < ROLL_IN_TRAVEL {
                    self.rolling_moment(age)
                } else if age < BALL_END {
                    Moment::resting(Pose::Ball)
                } else if age < PEEK_END {
                    Moment::resting(Pose::Peek)
                } else {
                    self.idle_moment(now)
                }
            }
        }
    }

    /// What an armadillo that does not move shows: the pose its posture ends in.
    #[must_use]
    pub const fn still_moment(&self) -> Moment {
        Moment::resting(match self.posture {
            Posture::Open | Posture::Trot | Posture::Rolling => Pose::Idle(0),
            Posture::Ball => Pose::Ball,
            Posture::Peeking => Pose::Peek,
        })
    }

    /// Time from `now` until the moving picture next looks different; `None`
    /// when it never will.
    #[must_use]
    pub fn next_change(&self, now: Duration) -> Option<Duration> {
        if matches!(self.posture, Posture::Ball | Posture::Peeking) {
            return None;
        }
        let shown = self.moment(now);
        let mut instant = now;
        for _ in 0..LOOK_AHEAD {
            instant = self.next_boundary(instant);
            if !self.moment(instant).looks_like(shown, self.size) {
                return Some(instant.saturating_sub(now));
            }
        }
        None
    }

    /// The first instant after `now` at which the moment may differ.
    fn next_boundary(&self, now: Duration) -> Duration {
        if self.posture == Posture::Rolling {
            if now < self.since {
                return self.since + ROLL_TICK;
            }
            let age = now.saturating_sub(self.since);
            if age < ROLL_IN_TRAVEL {
                return self.since + Self::multiple_after(age, ROLL_TICK).min(ROLL_IN_TRAVEL);
            }
            if let Some(end) = [BALL_END, PEEK_END].into_iter().find(|&end| age < end) {
                return self.since + end;
            }
        }
        Self::multiple_after(now, BEAT)
    }

    /// The first multiple of `step` after `time`.
    fn multiple_after(time: Duration, step: Duration) -> Duration {
        let passed = time.as_nanos() / step.as_nanos();
        let passed = u32::try_from(passed).unwrap_or(u32::MAX);
        step.saturating_mul(passed.saturating_add(1))
    }

    fn idle_moment(&self, now: Duration) -> Moment {
        let phase = self.slot as u128 * SLOT_PHASE;
        let beat = now.as_millis() / BEAT.as_millis() + phase;
        Moment::resting(Pose::Idle(Self::looped(beat, IDLE_FRAMES)))
    }

    /// Frame number of `beat` in a loop of `frames`.
    fn looped(beat: u128, frames: u8) -> u8 {
        u8::try_from(beat % u128::from(frames)).unwrap_or_default()
    }

    /// The ball eases out towards its place, turning one notch per half column.
    /// Its last step faces one notch before the resting ball, so it completes
    /// the turn there without a jump.
    fn rolling_moment(&self, age: Duration) -> Moment {
        let ticks = age.as_nanos() / ROLL_TICK.as_nanos();
        let ticked = ROLL_TICK.saturating_mul(u32::try_from(ticks).unwrap_or(u32::MAX));
        // The whole roll times the square of the share of time still ahead, rounded.
        let whole = ROLL_IN_TRAVEL.as_nanos().pow(2);
        let ahead = ROLL_IN_TRAVEL.saturating_sub(ticked).as_nanos().pow(2);
        let distance = (2 * u128::from(ROLL_HALF_COLUMNS) * ahead + whole) / (2 * whole);
        // No more than the whole time is ahead, so the distance is within the roll.
        let distance = u8::try_from(distance).unwrap_or(ROLL_HALF_COLUMNS);
        Moment {
            pose: Pose::Roll(ROLL_FRAMES - 1 - distance % ROLL_FRAMES),
            column: u16::from(u8::midpoint(self.size.rest_half_columns(), distance)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Armadillos in the large group.
    const GROUP: usize = 12;
    /// Step used to prove nothing changes between two announced instants.
    const PROBE_STEP: Duration = Duration::from_millis(1);

    /// The last instant of the travelling part of a roll-in.
    const LANDING: Duration = Duration::from_millis(1_199);

    /// An instant at which nothing special happens.
    const ANY_TIME: Duration = Duration::from_millis(1_234);
    /// When the first blink of the idle loop starts.
    const FIRST_BLINK: Duration = Duration::from_millis(1_000);
    /// How long the first blink lasts.
    const BLINK: Duration = Duration::from_millis(200);
    /// Shortly before the first blink.
    const BEFORE_BLINK: Duration = Duration::from_millis(970);
    /// After the last held pose of the first idle loop.
    const LATE_IN_LOOP: Duration = Duration::from_millis(7_400);
    /// When the first blink of the second idle loop starts.
    const SECOND_LOOP_BLINK: Duration = Duration::from_millis(9_000);
    /// One idle loop.
    const ONE_LOOP: Duration = Duration::from_millis(8_000);
    /// Long enough to see a roll-in settle into the idle loop.
    const SETTLED: Duration = Duration::from_millis(3_000);
    /// Beats followed while trotting.
    const TROT_BEATS: u32 = 6;
    /// A delayed start of a roll-in.
    const LATER_START: Duration = Duration::from_millis(500);

    fn armadillo(posture: Posture) -> Armadillo {
        Armadillo::new(SpriteSize::Main, posture)
    }

    /// Follows the schedule up to `end`, checking that nothing changes before
    /// each announced instant and that something does at it.
    fn follow(subject: Armadillo, end: Duration) -> Vec<Duration> {
        let mut now = Duration::ZERO;
        let mut changes = Vec::new();
        while let Some(wait) = subject.next_change(now) {
            let at = now + wait;
            if at > end {
                break;
            }
            let shown = subject.moment(now);
            let mut quiet = now;
            while quiet < at {
                assert!(
                    subject.moment(quiet).looks_like(shown, subject.size),
                    "changed at {quiet:?}, before {at:?}"
                );
                quiet += PROBE_STEP;
            }
            assert!(!subject.moment(at).looks_like(shown, subject.size));
            changes.push(at);
            now = at;
        }
        changes
    }

    #[test]
    fn resting_postures_never_change() {
        for posture in [Posture::Ball, Posture::Peeking] {
            assert_eq!(armadillo(posture).next_change(ANY_TIME), None);
        }
    }

    #[test]
    fn calm_idle_sleeps_through_held_poses() {
        let open = armadillo(Posture::Open);
        // The first pose is held until the blink.
        assert_eq!(open.next_change(Duration::ZERO), Some(FIRST_BLINK));
        assert_eq!(
            open.next_change(BEFORE_BLINK),
            Some(FIRST_BLINK.saturating_sub(BEFORE_BLINK))
        );
        assert_eq!(open.next_change(FIRST_BLINK), Some(BLINK));
        // After the last pose the loop waits for the next blink.
        assert_eq!(
            open.next_change(LATE_IN_LOOP),
            Some(SECOND_LOOP_BLINK.saturating_sub(LATE_IN_LOOP))
        );
    }

    #[test]
    fn idle_schedule_is_exact_and_mostly_still_on_both_sizes() {
        /// Most redraws accepted in one loop of 80 beats.
        const MOST_CHANGES: usize = 12;
        for size in SpriteSize::ALL {
            let changes = follow(Armadillo::new(size, Posture::Open), ONE_LOOP);
            assert!(
                !changes.is_empty() && changes.len() <= MOST_CHANGES,
                "{changes:?}"
            );
        }
    }

    #[test]
    fn trot_changes_every_beat() {
        let changes = follow(armadillo(Posture::Trot), BEAT * TROT_BEATS);
        let beats: Vec<_> = (1..=TROT_BEATS).map(|beat| BEAT * beat).collect();
        assert_eq!(changes, beats);
    }

    #[test]
    fn roll_in_schedule_is_exact_and_ends_in_the_idle_loop() {
        for size in SpriteSize::ALL {
            let rolling = Armadillo::new(size, Posture::Rolling);
            let changes = follow(rolling, SETTLED);
            assert_eq!(changes[0], ROLL_TICK);
            for end in [ROLL_IN_TRAVEL, BALL_END, PEEK_END] {
                assert!(changes.contains(&end), "{end:?} missing in {changes:?}");
            }
            assert_eq!(rolling.moment(ROLL_IN_TRAVEL).pose, Pose::Ball);
            assert_eq!(rolling.moment(BALL_END).pose, Pose::Peek);
            let open = Armadillo::new(size, Posture::Open);
            assert_eq!(rolling.moment(PEEK_END), open.moment(PEEK_END));
        }
    }

    #[test]
    fn roll_in_travels_left_and_turns_with_the_distance() {
        for size in SpriteSize::ALL {
            let rolling = Armadillo::new(size, Posture::Rolling);
            let mut previous = None;
            let mut now = Duration::ZERO;
            while now < ROLL_IN_TRAVEL {
                let moment = rolling.moment(now);
                let Pose::Roll(frame) = moment.pose else {
                    panic!("not rolling at {now:?}");
                };
                // Odd frames carry a half column, so this is the position.
                let position = moment.column * 2 + u16::from(frame % 2);
                // Distance and rotation add up to a constant, modulo one turn.
                let phase = (position + u16::from(frame)) % u16::from(ROLL_FRAMES);
                let (last_position, first_phase) = previous.unwrap_or((position, phase));
                assert!(position <= last_position);
                assert_eq!(phase, first_phase);
                previous = Some((position, phase));
                now += ROLL_TICK;
            }
            assert_eq!(rolling.moment(LANDING).pose, Pose::Roll(ROLL_FRAMES - 1));
            let start = rolling.moment(Duration::ZERO).column;
            assert_eq!(start, size.roll_in_columns());
        }
    }

    #[test]
    fn the_ball_lands_where_it_rests() {
        /// Largest accepted jump of the ball's center, in columns.
        const TOLERANCE: f64 = 0.5;
        for size in SpriteSize::ALL {
            let landing = Armadillo::new(size, Posture::Rolling).moment(LANDING);
            let center = |moment: Moment| {
                let columns: Vec<u16> = SpriteFrame::of(size, moment.pose)
                    .rows()
                    .flat_map(|row| {
                        (moment.column..)
                            .zip(row)
                            .filter(|(_, cell)| !cell.is_transparent())
                    })
                    .map(|(x, _)| x)
                    .collect();
                let first = columns.iter().min().expect("a ball");
                let last = columns.iter().max().expect("a ball");
                f64::from(first + last) / 2.0
            };
            let jump = center(landing) - center(Moment::resting(Pose::Ball));
            assert!(jump.abs() <= TOLERANCE, "{size:?} jumps {jump}");
        }
    }

    #[test]
    fn a_future_roll_in_waits_at_its_start() {
        let later = armadillo(Posture::Rolling).since(LATER_START);
        assert_eq!(later.moment(Duration::ZERO), later.moment(LATER_START));
        assert_eq!(
            later.next_change(Duration::ZERO),
            Some(LATER_START + ROLL_TICK)
        );
    }

    #[test]
    fn repeating_a_posture_does_not_restart_it() {
        let mut subject = armadillo(Posture::Open);
        subject.change_posture(Posture::Rolling, LATER_START);
        subject.change_posture(Posture::Rolling, ANY_TIME);
        assert_eq!(subject, armadillo(Posture::Rolling).since(LATER_START));
    }

    #[test]
    fn ready_armadillos_in_different_slots_are_out_of_step() {
        let frames: HashSet<_> = (0..GROUP)
            .map(|slot| {
                armadillo(Posture::Open)
                    .in_slot(slot)
                    .moment(Duration::ZERO)
                    .pose
            })
            .collect();
        assert_eq!(frames.len(), GROUP);
    }

    #[test]
    fn still_moments_show_final_poses() {
        for (posture, pose) in [
            (Posture::Open, Pose::Idle(0)),
            (Posture::Ball, Pose::Ball),
            (Posture::Peeking, Pose::Peek),
            (Posture::Trot, Pose::Idle(0)),
            (Posture::Rolling, Pose::Idle(0)),
        ] {
            assert_eq!(armadillo(posture).still_moment(), Moment::resting(pose));
        }
    }
}
