//! Window layout, position restore and drag tracking. Pure functions only.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// Room above the pet for the bubble, in logical pixels.
pub const BUBBLE_SPACE: f64 = 40.0;
/// The window is at least this wide so the bubble text fits.
pub const MIN_WIDTH: f64 = 220.0;
/// Gap to the screen corner for the default position, in logical pixels.
pub const EDGE_MARGIN: f64 = 16.0;
/// A drag ends when the window has not moved for this long.
pub const DRAG_END_AFTER: Duration = Duration::from_millis(350);
/// Moves right after we placed the window ourselves are not drags.
const PROGRAMMATIC_GRACE: Duration = Duration::from_millis(500);

pub fn pet_height(size: u32) -> f64 {
    size as f64 * 208.0 / 192.0
}

/// Logical window size for a pet width.
pub fn window_size(size: u32) -> (f64, f64) {
    ((size as f64).max(MIN_WIDTH), BUBBLE_SPACE + pet_height(size))
}

/// Offset from the window's top-left corner to the pet centre, logical pixels.
/// The pet sits at the bottom of the window, centred.
pub fn center_offset(size: u32) -> (f64, f64) {
    let (w, h) = window_size(size);
    (w / 2.0, h - pet_height(size) / 2.0)
}

/// A rectangle. Hit rects are logical and window-relative, monitor rects physical.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
}

pub fn hit(rects: &[Rect], x: f64, y: f64) -> bool {
    rects.iter().any(|r| r.contains(x, y))
}

/// The pet centre for the bottom-right corner of a work area (physical pixels).
/// The window, not just the pet, keeps the margin to the right edge, so a wide
/// bubble is not cut off.
pub fn default_center(work: Rect, size: u32, scale: f64) -> (f64, f64) {
    (
        work.x + work.w - (EDGE_MARGIN + window_size(size).0 / 2.0) * scale,
        work.y + work.h - (EDGE_MARGIN + pet_height(size) / 2.0) * scale,
    )
}

/// The saved centre when it is on a connected display, else the default corner.
pub fn restore_center(
    saved: Option<(f64, f64)>,
    monitors: &[Rect],
    primary_work: Rect,
    size: u32,
    scale: f64,
) -> (f64, f64) {
    match saved {
        Some((x, y)) if monitors.iter().any(|m| m.contains(x, y)) => (x, y),
        _ => default_center(primary_work, size, scale),
    }
}

/// Tells drags apart from our own moves and finds where a drag ends.
#[derive(Debug, Default)]
pub struct MoveTracker {
    last_x: Option<i32>,
    last_move: Option<Instant>,
    ignore_until: Option<Instant>,
    right: bool,
}

impl MoveTracker {
    /// Call when the app moves or resizes the window itself.
    pub fn programmatic(&mut self, now: Instant) {
        self.ignore_until = Some(now + PROGRAMMATIC_GRACE);
        self.last_x = None;
    }

    /// A `Moved` event. Returns the drag direction, or `None` for our own moves.
    pub fn on_moved(&mut self, x: i32, now: Instant) -> Option<&'static str> {
        if self.ignore_until.is_some_and(|t| now < t) {
            self.last_x = Some(x);
            return None;
        }
        if let Some(last) = self.last_x {
            if x != last {
                self.right = x > last;
            }
        }
        self.last_x = Some(x);
        self.last_move = Some(now);
        Some(if self.right { "right" } else { "left" })
    }

    pub fn dragging(&self, now: Instant) -> bool {
        self.last_move.is_some_and(|t| now.duration_since(t) < DRAG_END_AFTER)
    }

    /// True once, when a drag has just ended.
    pub fn take_ended(&mut self, now: Instant) -> bool {
        match self.last_move {
            Some(t) if now.duration_since(t) >= DRAG_END_AFTER => {
                self.last_move = None;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(window_size(120), (220.0, 170.0));
        assert_eq!(window_size(240), (240.0, 300.0));
        assert_eq!(center_offset(120), (110.0, 105.0));
        assert_eq!(pet_height(96), 104.0);
    }

    #[test]
    fn restore_clamps_to_displays() {
        let main = Rect { x: 0.0, y: 0.0, w: 2880.0, h: 1800.0 };
        let work = Rect { x: 0.0, y: 50.0, w: 2880.0, h: 1700.0 };
        let side = Rect { x: -1920.0, y: 0.0, w: 1920.0, h: 1080.0 };
        let monitors = [main, side];
        assert_eq!(restore_center(Some((-100.0, 500.0)), &monitors, work, 120, 2.0), (-100.0, 500.0));
        let corner = default_center(work, 120, 2.0);
        assert_eq!(corner, (2880.0 - 252.0, 1750.0 - 162.0));
        assert_eq!(default_center(work, 240, 1.0).0, 2880.0 - 136.0);
        assert_eq!(restore_center(Some((5000.0, 500.0)), &monitors, work, 120, 2.0), corner);
        assert_eq!(restore_center(None, &monitors, work, 120, 2.0), corner);
    }

    #[test]
    fn hit_rects() {
        let rects = [Rect { x: 10.0, y: 10.0, w: 20.0, h: 20.0 }];
        assert!(hit(&rects, 10.0, 29.9));
        assert!(!hit(&rects, 30.0, 15.0));
        assert!(!hit(&[], 0.0, 0.0));
    }

    #[test]
    fn drag_tracking() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut m = MoveTracker::default();
        m.programmatic(t0);
        assert_eq!(m.on_moved(100, ms(10)), None);
        assert!(!m.take_ended(ms(2000)));
        assert_eq!(m.on_moved(90, ms(600)), Some("left"));
        assert_eq!(m.on_moved(95, ms(620)), Some("right"));
        assert_eq!(m.on_moved(95, ms(640)), Some("right"), "vertical moves keep the direction");
        assert!(m.dragging(ms(700)));
        assert!(!m.take_ended(ms(700)));
        assert!(m.take_ended(ms(1000)));
        assert!(!m.take_ended(ms(1100)), "only once");
        assert!(!m.dragging(ms(1100)));
    }
}
