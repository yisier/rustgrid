//! Axis locking for continuous (trackpad / precise) scroll gestures.
//!
//! A two-finger trackpad swipe almost never lands on exactly one axis: a vertical swipe
//! carries a small horizontal component, and the odd frame of a vertical gesture can even
//! report only horizontal movement. The grids handle both axes themselves (columns pan
//! horizontally while rows move vertically), so applying both deltas made a vertical scroll
//! pan the columns sideways.
//!
//! [`ScrollAxisLock`] buffers the start of a precise gesture until the movement clears a small
//! threshold, picks the dominant axis once, and then drops the other axis for the rest of the
//! gesture. Classical line-based mouse wheels are passed through untouched.

use super::*;
use std::time::{Duration, Instant};

/// Which axis one scroll gesture is locked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollAxis {
    Horizontal,
    Vertical,
}

/// The delta allowed through by [`ScrollAxisLock`] for one event.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct AxisLockedDelta {
    pub(super) dx: f32,
    pub(super) dy: f32,
    /// `true` when the event belongs to a claimed gesture and must not bubble even though it
    /// produced no movement (the buffered start of a gesture, or pure cross-axis noise).
    pub(super) claimed: bool,
}

/// Remembers the axis of the current trackpad/wheel gesture so vertical and horizontal
/// scrolling never run at the same time.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ScrollAxisLock {
    axis: Option<ScrollAxis>,
    pending_x: f32,
    pending_y: f32,
    last_event: Option<Instant>,
}

impl ScrollAxisLock {
    /// How much movement the first events of a gesture must accumulate before its dominant
    /// axis is chosen. Keeping the first few pixels buffered lets a noisy first frame (one that
    /// only reports horizontal drift) be outweighed by the real swipe direction.
    const LOCK_THRESHOLD: f32 = 4.0;

    /// Platforms without touch phases report a continuous `Moved` stream; a pause longer than
    /// this ends the previous gesture so the next swipe can lock to another axis.
    const GESTURE_GAP: Duration = Duration::from_millis(150);

    /// Drop any in-progress gesture state.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    /// Filter one scroll event. `line_height` scales line-based wheel deltas to pixels, exactly
    /// as the caller converts them; precise pixel deltas are filtered to a single axis.
    pub(super) fn apply(
        &mut self,
        delta: ScrollDelta,
        line_height: f32,
        touch_phase: TouchPhase,
    ) -> AxisLockedDelta {
        match delta {
            ScrollDelta::Pixels(delta) => self.apply_pixels(
                f32::from(delta.x),
                f32::from(delta.y),
                touch_phase,
                Instant::now(),
            ),
            ScrollDelta::Lines(delta) => {
                self.reset();
                AxisLockedDelta {
                    dx: delta.x * line_height,
                    dy: delta.y * line_height,
                    claimed: false,
                }
            }
        }
    }

    fn apply_pixels(
        &mut self,
        dx: f32,
        dy: f32,
        touch_phase: TouchPhase,
        now: Instant,
    ) -> AxisLockedDelta {
        if matches!(touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            // A final event can still carry movement: deliver it on the already locked axis, then
            // end the gesture so the next swipe may choose its own axis.
            let delta = match self.axis {
                Some(ScrollAxis::Horizontal) => AxisLockedDelta {
                    dx,
                    dy: 0.0,
                    claimed: dy != 0.0,
                },
                Some(ScrollAxis::Vertical) => AxisLockedDelta {
                    dx: 0.0,
                    dy,
                    claimed: dx != 0.0,
                },
                None => AxisLockedDelta::default(),
            };
            self.reset();
            return delta;
        }
        let starts_new_gesture = touch_phase == TouchPhase::Started
            || self.last_event.is_none_or(|last_event| {
                now.saturating_duration_since(last_event) >= Self::GESTURE_GAP
            });
        if starts_new_gesture {
            self.reset();
        }
        if dx == 0.0 && dy == 0.0 {
            if touch_phase == TouchPhase::Started {
                self.reset();
            } else {
                self.last_event = Some(now);
            }
            return AxisLockedDelta::default();
        }
        self.last_event = Some(now);

        if let Some(axis) = self.axis {
            return match axis {
                ScrollAxis::Horizontal => AxisLockedDelta {
                    dx,
                    dy: 0.0,
                    claimed: dy != 0.0,
                },
                ScrollAxis::Vertical => AxisLockedDelta {
                    dx: 0.0,
                    dy,
                    claimed: dx != 0.0,
                },
            };
        }

        self.pending_x += dx;
        self.pending_y += dy;
        let pending_x = self.pending_x.abs();
        let pending_y = self.pending_y.abs();
        if pending_x.max(pending_y) < Self::LOCK_THRESHOLD {
            // Still deciding the gesture's axis: swallow these pixels so the cross-axis part
            // never leaks through, and deliver the accumulated movement with the locking event
            // below once the direction is clear.
            return AxisLockedDelta {
                dx: 0.0,
                dy: 0.0,
                claimed: true,
            };
        }
        let axis = if pending_x > pending_y {
            ScrollAxis::Horizontal
        } else {
            ScrollAxis::Vertical
        };
        self.axis = Some(axis);
        let locked_dx = self.pending_x;
        let locked_dy = self.pending_y;
        self.pending_x = 0.0;
        self.pending_y = 0.0;
        match axis {
            ScrollAxis::Horizontal => AxisLockedDelta {
                dx: locked_dx,
                dy: 0.0,
                claimed: locked_dy != 0.0,
            },
            ScrollAxis::Vertical => AxisLockedDelta {
                dx: 0.0,
                dy: locked_dy,
                claimed: locked_dx != 0.0,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::point;

    fn apply_at(
        lock: &mut ScrollAxisLock,
        dx: f32,
        dy: f32,
        phase: TouchPhase,
        now: Instant,
    ) -> AxisLockedDelta {
        lock.apply_pixels(dx, dy, phase, now)
    }

    #[test]
    fn vertical_gesture_drops_horizontal_drift() {
        let now = Instant::now();
        let mut lock = ScrollAxisLock::default();

        // A noisy first frame is buffered rather than locking the horizontal axis.
        let first = apply_at(&mut lock, 2.0, 0.0, TouchPhase::Started, now);
        assert_eq!((first.dx, first.dy), (0.0, 0.0));
        assert!(first.claimed);

        // The vertical movement locks the axis and flushes the buffered vertical delta only.
        let second = apply_at(
            &mut lock,
            1.0,
            6.0,
            TouchPhase::Moved,
            now + Duration::from_millis(8),
        );
        assert_eq!((second.dx, second.dy), (0.0, 6.0));
        assert!(second.claimed);

        // A later horizontal spike (or a pure horizontal noise frame) is ignored.
        let spike = apply_at(
            &mut lock,
            12.0,
            -3.0,
            TouchPhase::Moved,
            now + Duration::from_millis(16),
        );
        assert_eq!((spike.dx, spike.dy), (0.0, -3.0));
        assert!(spike.claimed);

        let noise = apply_at(
            &mut lock,
            8.0,
            0.0,
            TouchPhase::Moved,
            now + Duration::from_millis(24),
        );
        assert_eq!((noise.dx, noise.dy), (0.0, 0.0));
        assert!(noise.claimed);

        // Lifting the fingers ends the gesture; the next swipe may use the other axis.
        let ended = apply_at(
            &mut lock,
            0.0,
            0.0,
            TouchPhase::Ended,
            now + Duration::from_millis(32),
        );
        assert_eq!(ended, AxisLockedDelta::default());
        let horizontal = apply_at(
            &mut lock,
            9.0,
            1.0,
            TouchPhase::Started,
            now + Duration::from_millis(40),
        );
        assert_eq!((horizontal.dx, horizontal.dy), (9.0, 0.0));
    }

    #[test]
    fn horizontal_gesture_drops_vertical_drift() {
        let now = Instant::now();
        let mut lock = ScrollAxisLock::default();
        let locked = apply_at(&mut lock, 8.0, 1.5, TouchPhase::Started, now);
        assert_eq!((locked.dx, locked.dy), (8.0, 0.0));
        let next = apply_at(
            &mut lock,
            3.0,
            4.0,
            TouchPhase::Moved,
            now + Duration::from_millis(8),
        );
        assert_eq!((next.dx, next.dy), (3.0, 0.0));
    }

    #[test]
    fn tiny_gesture_below_threshold_moves_nothing() {
        let now = Instant::now();
        let mut lock = ScrollAxisLock::default();
        let small = apply_at(&mut lock, 1.0, 1.5, TouchPhase::Started, now);
        assert_eq!((small.dx, small.dy), (0.0, 0.0));
        assert!(small.claimed);
        let ended = apply_at(
            &mut lock,
            0.0,
            0.0,
            TouchPhase::Ended,
            now + Duration::from_millis(8),
        );
        assert!(!ended.claimed);
    }

    #[test]
    fn moved_only_stream_starts_a_new_gesture_after_a_pause() {
        let now = Instant::now();
        let mut lock = ScrollAxisLock::default();
        let vertical = apply_at(&mut lock, 0.0, 6.0, TouchPhase::Moved, now);
        assert_eq!((vertical.dx, vertical.dy), (0.0, 6.0));
        let still_vertical = apply_at(
            &mut lock,
            5.0,
            2.0,
            TouchPhase::Moved,
            now + Duration::from_millis(8),
        );
        assert_eq!((still_vertical.dx, still_vertical.dy), (0.0, 2.0));

        let horizontal = apply_at(
            &mut lock,
            7.0,
            0.0,
            TouchPhase::Moved,
            now + Duration::from_millis(8) + ScrollAxisLock::GESTURE_GAP,
        );
        assert_eq!((horizontal.dx, horizontal.dy), (7.0, 0.0));
    }

    #[test]
    fn line_based_wheel_events_pass_through_unlocked() {
        let mut lock = ScrollAxisLock::default();
        let lines = lock.apply(
            ScrollDelta::Lines(point(0.5, -1.0)),
            20.0,
            TouchPhase::Moved,
        );
        assert_eq!((lines.dx, lines.dy), (10.0, -20.0));
        assert!(!lines.claimed);

        let pixels_after = apply_at(&mut lock, 0.0, 5.0, TouchPhase::Moved, Instant::now());
        assert_eq!((pixels_after.dx, pixels_after.dy), (0.0, 5.0));
    }
}
