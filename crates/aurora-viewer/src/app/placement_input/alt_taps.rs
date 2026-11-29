//! Recognise a pair of short, undisturbed Alt releases while passing all
//! modifier events through to the normal camera and keyboard handlers.

use std::time::{Duration, Instant};

const TAP_HOLD: Duration = Duration::from_millis(250);
const TAP_GAP: Duration = Duration::from_millis(350);

#[derive(Clone, Copy)]
pub(super) struct Tap<T> {
    target: T,
    point: (f32, f32),
    right: bool,
}

#[derive(Default)]
pub(super) enum AltTaps<T> {
    #[default]
    Idle,
    Down {
        since: Instant,
        tap: Tap<T>,
        second: bool,
    },
    Between {
        since: Instant,
        tap: Tap<T>,
    },
}

impl<T: Copy> AltTaps<T> {
    pub(super) fn active(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    pub(super) fn moved(&mut self, point: (f32, f32), pixels_per_point: f32) {
        let start = match self {
            Self::Down { tap, .. } | Self::Between { tap, .. } => tap.point,
            Self::Idle => return,
        };
        if (point.0 - start.0).hypot(point.1 - start.1) > 4. * pixels_per_point {
            *self = Self::Idle;
        }
    }

    pub(super) fn press(&mut self, right: bool, point: (f32, f32), now: Instant, target: impl FnOnce() -> Option<T>) {
        let previous = std::mem::take(self);
        if let Self::Between { since, tap } = previous
            && right == tap.right
            && now.saturating_duration_since(since) <= TAP_GAP
        {
            *self = Self::Down {
                since: now,
                tap,
                second: true,
            };
        } else if !matches!(previous, Self::Down { .. })
            && let Some(target) = target()
        {
            *self = Self::Down {
                since: now,
                tap: Tap { target, point, right },
                second: false,
            };
        }
    }

    pub(super) fn release(&mut self, right: bool, now: Instant) -> Option<T> {
        let Self::Down { since, tap, second } = std::mem::take(self) else {
            return None;
        };
        if right != tap.right || now.saturating_duration_since(since) > TAP_HOLD {
            return None;
        }
        if second {
            Some(tap.target)
        } else {
            *self = Self::Between { since: now, tap };
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_double_alt_uses_first_verified_anchor_even_after_camera_hover_clears_it() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut taps = AltTaps::default();
        taps.press(false, (6., 8.), at(0), || Some(41));
        assert_eq!(taps.release(false, at(63)), None);
        taps.moved((8., 8.), 1.);
        taps.press(false, (8., 8.), at(150), || None);
        assert_eq!(taps.release(false, at(210)), Some(41));
        assert!(!taps.active());
        assert_eq!(taps.release(false, at(211)), None);
        // A third tap starts a new pair.
        taps.press(false, (8., 8.), at(230), || Some(42));
        assert_eq!(taps.release(false, at(260)), None);
        taps.press(false, (8., 8.), at(400), || Some(43));
        assert_eq!(taps.release(false, at(450)), Some(42));
    }

    #[test]
    fn placement_double_alt_rejects_hold_travel_mixed_sides_and_expired_pairs() {
        let t = Instant::now();
        for case in 0..6 {
            let mut taps = AltTaps::default();
            let right = true;
            let p = (80., 90.);
            let at = |ms| t + Duration::from_millis(ms);
            taps.press(right, p, at(0), || Some(7));
            if case == 0 {
                // Mouse action, foreign key, AltGr or focus loss.
                taps = AltTaps::Idle;
            }
            let end = if case == 1 { 251 } else { 30 };
            assert_eq!(taps.release(right, at(end)), None);
            if case == 2 {
                taps.moved((80., 99.), 2.);
            }
            let next = if case == 3 { end + 351 } else { end + 100 };
            let side = case != 4;
            taps.press(side, p, at(next), || Some(8));
            let finish = next + if case == 5 { 251 } else { 30 };
            assert_eq!(taps.release(side, at(finish)), None, "case {case}");
        }
    }
}
