//! Turns raw low-level hook positions into physical mouse motion.
//!
//! The hook reports `position before this event + motion`, not clamped to the
//! desktop. `GetCursorPos` inside the hook still returns the position before
//! the event, so the difference is exact, even while events are swallowed or
//! the cursor is pinned against a screen edge.

use super::super::MousePosition;
use std::time::{Duration, Instant};

/// How long an event generated before a cursor jump can still arrive.
const JUMP_GRACE: Duration = Duration::from_millis(100);
/// Below this, a jump is too short to tell apart from real motion.
const MIN_JUMP_PX: u32 = 64;
const MAX_JUMPS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Motion {
    pub(super) dx: i32,
    pub(super) dy: i32,
    /// The event was generated before the latest cursor jump; letting the OS
    /// apply it would throw the cursor back to where it jumped from.
    pub(super) predates_jump: bool,
}

/// Remembers where the cursor was right before we moved it ourselves. Events
/// already in flight at that moment are relative to those positions.
#[derive(Debug, Default)]
pub(super) struct MotionTracker {
    jumps: Vec<(MousePosition, Instant)>,
}

impl MotionTracker {
    pub(super) fn note_jump(&mut self, from: MousePosition, now: Instant) {
        if self.jumps.len() == MAX_JUMPS {
            self.jumps.remove(0);
        }
        self.jumps.push((from, now));
    }

    pub(super) fn motion(
        &mut self,
        reported: MousePosition,
        cursor: MousePosition,
        now: Instant,
    ) -> Motion {
        let current = delta(cursor, reported);
        self.jumps
            .retain(|(_, at)| now.saturating_duration_since(*at) <= JUMP_GRACE);
        let earlier = self
            .jumps
            .iter()
            .map(|(from, _)| delta(*from, reported))
            .min_by_key(|delta| length(*delta))
            .filter(|earlier| {
                let current = length(current);
                current > MIN_JUMP_PX && length(*earlier).saturating_mul(3) < current
            });
        let (dx, dy) = earlier.unwrap_or(current);
        Motion {
            dx,
            dy,
            predates_jump: earlier.is_some(),
        }
    }
}

fn delta(from: MousePosition, to: MousePosition) -> (i32, i32) {
    (to.x.saturating_sub(from.x), to.y.saturating_sub(from.y))
}

fn length((dx, dy): (i32, i32)) -> u32 {
    dx.unsigned_abs().saturating_add(dy.unsigned_abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: i32, y: i32) -> MousePosition {
        MousePosition { x, y }
    }

    #[test]
    fn slow_motion_right_after_a_jump_is_kept() {
        let mut tracker = MotionTracker::default();
        let now = Instant::now();
        tracker.note_jump(at(1919, 400), now);
        let motion = tracker.motion(at(961, 540), at(960, 540), now);
        assert_eq!((motion.dx, motion.dy, motion.predates_jump), (1, 0, false));
    }

    #[test]
    fn event_from_before_a_jump_does_not_leap() {
        let mut tracker = MotionTracker::default();
        let now = Instant::now();
        tracker.note_jump(at(1919, 400), now);
        let motion = tracker.motion(at(1924, 401), at(960, 540), now);
        assert_eq!((motion.dx, motion.dy, motion.predates_jump), (5, 1, true));

        let later = now + JUMP_GRACE * 2;
        let motion = tracker.motion(at(1924, 401), at(960, 540), later);
        assert!(!motion.predates_jump);
    }

    #[test]
    fn short_jumps_never_swallow_motion() {
        let mut tracker = MotionTracker::default();
        let now = Instant::now();
        tracker.note_jump(at(100, 100), now);
        let motion = tracker.motion(at(101, 100), at(110, 100), now);
        assert!(!motion.predates_jump);
        assert_eq!(motion.dx, -9);
    }
}
