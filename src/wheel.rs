//! Radial wheel: geometry and the state shared between the input hook (which
//! accumulates mouse movement and page switches) and the overlay (which draws).

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};

/// Default number of slots; the wheel can have MIN_SLOTS..=MAX_SLOTS.
pub const SLOTS: usize = 8;
pub const MIN_SLOTS: usize = 6;
pub const MAX_SLOTS: usize = 14;

/// Slot under an aim vector, or `None` inside the dead zone.
///
/// Screen coordinates (y grows downwards). Slot 0 is straight up and slots go
/// clockwise: 0 up, 1 up-right, 2 right, 3 down-right, 4 down, 5 down-left,
/// 6 left, 7 up-left.
pub fn slot_for(dx: f32, dy: f32, dead_zone: f32) -> Option<usize> {
    slot_for_n(dx, dy, dead_zone, SLOTS)
}

/// [`slot_for`] on a wheel of `n` slots.
pub fn slot_for_n(dx: f32, dy: f32, dead_zone: f32, n: usize) -> Option<usize> {
    let n = n.max(1);
    if (dx * dx + dy * dy).sqrt() < dead_zone {
        return None;
    }
    // Angle clockwise from "up", in [0, 2π).
    let a = dx.atan2(-dy).rem_euclid(std::f32::consts::TAU);
    let sector = std::f32::consts::TAU / n as f32;
    Some(((a + sector / 2.0) / sector) as usize % n)
}

/// Centre angle of a slot, in radians clockwise from "up".
pub fn slot_angle(slot: usize) -> f32 {
    slot_angle_n(slot, SLOTS)
}

/// [`slot_angle`] on a wheel of `n` slots.
pub fn slot_angle_n(slot: usize, n: usize) -> f32 {
    slot as f32 * std::f32::consts::TAU / n.max(1) as f32
}

/// Colours of a wheel theme (RGBA). The accent colour is the user's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub bg: [u8; 4],
    /// Slot background (drawn when slots are separated by a gap).
    pub slot: [u8; 4],
    pub inner: [u8; 4],
    pub line: [u8; 4],
    pub text: [u8; 3],
    /// Opacity of the highlighted slot and of the accent rings.
    pub highlight_alpha: u8,
    pub ring_alpha: u8,
}

/// Theme ids, in the order the settings offer them.
pub const THEMES: [&str; 6] = ["midnight", "glass", "neon", "light", "retro", "candy"];

pub fn theme(name: &str) -> Theme {
    match name {
        "glass" => Theme { bg: [30, 36, 48, 150], slot: [255, 255, 255, 18], inner: [20, 24, 32, 190], line: [255, 255, 255, 50], text: [255, 255, 255], highlight_alpha: 170, ring_alpha: 110 },
        "neon" => Theme { bg: [4, 4, 8, 240], slot: [16, 16, 26, 255], inner: [0, 0, 0, 255], line: [255, 255, 255, 20], text: [235, 240, 255], highlight_alpha: 120, ring_alpha: 255 },
        "light" => Theme { bg: [244, 245, 248, 245], slot: [255, 255, 255, 255], inner: [232, 235, 241, 255], line: [0, 0, 0, 30], text: [28, 30, 36], highlight_alpha: 200, ring_alpha: 170 },
        "retro" => Theme { bg: [36, 24, 14, 240], slot: [52, 36, 20, 255], inner: [24, 16, 8, 250], line: [255, 190, 90, 45], text: [255, 196, 110], highlight_alpha: 190, ring_alpha: 160 },
        "candy" => Theme { bg: [60, 22, 74, 235], slot: [84, 34, 100, 255], inner: [40, 14, 52, 250], line: [255, 160, 220, 60], text: [255, 235, 250], highlight_alpha: 210, ring_alpha: 170 },
        _ => Theme { bg: [16, 18, 24, 235], slot: [28, 31, 40, 255], inner: [28, 31, 40, 250], line: [255, 255, 255, 34], text: [255, 255, 255], highlight_alpha: 215, ring_alpha: 140 },
    }
}

/// Keep the aim vector inside `max` so changing direction stays quick.
pub fn clamp_aim(dx: f32, dy: f32, max: f32) -> (f32, f32) {
    let len = (dx * dx + dy * dy).sqrt();
    if len > max && len > 0.0 { (dx / len * max, dy / len * max) } else { (dx, dy) }
}

/// Live wheel state, written by the input hook thread, read by the overlay.
pub struct WheelShared {
    open: AtomicBool,
    aim_x: AtomicI32,
    aim_y: AtomicI32,
    page: AtomicUsize,
    pages: AtomicUsize,
    max_aim: AtomicI32,
}

impl Default for WheelShared {
    fn default() -> Self {
        Self::new()
    }
}

impl WheelShared {
    pub const fn new() -> Self {
        Self {
            open: AtomicBool::new(false),
            aim_x: AtomicI32::new(0),
            aim_y: AtomicI32::new(0),
            page: AtomicUsize::new(0),
            pages: AtomicUsize::new(1),
            max_aim: AtomicI32::new(150),
        }
    }

    pub fn open(&self, page: usize, pages: usize, max_aim: i32) {
        self.aim_x.store(0, Ordering::Relaxed);
        self.aim_y.store(0, Ordering::Relaxed);
        self.pages.store(pages.max(1), Ordering::Relaxed);
        self.page.store(page.min(pages.max(1) - 1), Ordering::Relaxed);
        self.max_aim.store(max_aim.max(10), Ordering::Relaxed);
        self.open.store(true, Ordering::Release);
    }

    pub fn close(&self) {
        self.open.store(false, Ordering::Release);
    }

    pub fn is_open(&self) -> bool {
        self.open.load(Ordering::Acquire)
    }

    /// Mouse moved by (dx, dy) while open.
    pub fn add_aim(&self, dx: i32, dy: i32) {
        let x = self.aim_x.load(Ordering::Relaxed) + dx;
        let y = self.aim_y.load(Ordering::Relaxed) + dy;
        let (cx, cy) = clamp_aim(x as f32, y as f32, self.max_aim.load(Ordering::Relaxed) as f32);
        self.aim_x.store(cx.round() as i32, Ordering::Relaxed);
        self.aim_y.store(cy.round() as i32, Ordering::Relaxed);
    }

    pub fn aim(&self) -> (f32, f32) {
        (self.aim_x.load(Ordering::Relaxed) as f32, self.aim_y.load(Ordering::Relaxed) as f32)
    }

    /// Next (+1) or previous (-1) page, wrapping around.
    pub fn turn_page(&self, step: i32) {
        let n = self.pages.load(Ordering::Relaxed).max(1) as i32;
        let p = self.page.load(Ordering::Relaxed) as i32;
        self.page.store((p + step).rem_euclid(n) as usize, Ordering::Relaxed);
    }

    pub fn page(&self) -> usize {
        self.page.load(Ordering::Relaxed)
    }
}

/// The wheel used by the hooks and the overlay (one per process).
pub static WHEEL: WheelShared = WheelShared::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_map_to_slots_clockwise_from_top() {
        let dz = 40.0;
        assert_eq!(slot_for(0.0, -100.0, dz), Some(0)); // up
        assert_eq!(slot_for(70.0, -70.0, dz), Some(1)); // up-right
        assert_eq!(slot_for(100.0, 0.0, dz), Some(2)); // right
        assert_eq!(slot_for(70.0, 70.0, dz), Some(3));
        assert_eq!(slot_for(0.0, 100.0, dz), Some(4)); // down
        assert_eq!(slot_for(-70.0, 70.0, dz), Some(5));
        assert_eq!(slot_for(-100.0, 0.0, dz), Some(6)); // left
        assert_eq!(slot_for(-70.0, -70.0, dz), Some(7));
        // Sector edges: 22.5° either side of "up" still belongs to slot 0.
        assert_eq!(slot_for(30.0, -100.0, dz), Some(0));
        assert_eq!(slot_for(-30.0, -100.0, dz), Some(0));
    }

    #[test]
    fn dead_zone_selects_nothing() {
        assert_eq!(slot_for(0.0, 0.0, 40.0), None);
        assert_eq!(slot_for(20.0, -30.0, 40.0), None);
        assert_eq!(slot_for(0.0, -41.0, 40.0), Some(0));
    }

    #[test]
    fn aim_is_clamped_so_reversing_is_quick() {
        let w = WheelShared::new();
        w.open(0, 3, 150);
        w.add_aim(1000, 0);
        assert_eq!(w.aim(), (150.0, 0.0));
        w.add_aim(-200, 0); // one short flick left is enough to cross over
        assert_eq!(slot_for(w.aim().0, w.aim().1, 40.0), Some(6));
    }

    #[test]
    fn pages_wrap_both_ways() {
        let w = WheelShared::new();
        w.open(0, 3, 150);
        w.turn_page(-1);
        assert_eq!(w.page(), 2);
        w.turn_page(1);
        w.turn_page(1);
        assert_eq!(w.page(), 1);
        w.open(7, 3, 150);
        assert_eq!(w.page(), 2, "out-of-range start page is clamped");
    }

    #[test]
    fn other_slot_counts() {
        // 6 slots: 60 degrees each, slot 1 is up-right, slot 3 straight down.
        assert_eq!(slot_for_n(0.0, -100.0, 10.0, 6), Some(0));
        assert_eq!(slot_for_n(80.0, -50.0, 10.0, 6), Some(1));
        assert_eq!(slot_for_n(0.0, 100.0, 10.0, 6), Some(3));
        // 14 slots: right is slot 3.5 -> rounds to the nearest centre (3 or 4), never out of range.
        for k in 0..360 {
            let a = (k as f32).to_radians();
            assert!(slot_for_n(a.sin() * 100.0, -a.cos() * 100.0, 10.0, 14).unwrap() < 14);
        }
        assert!((slot_angle_n(7, 14) - std::f32::consts::PI).abs() < 1e-6);
    }

    #[test]
    fn slot_angles_are_clockwise_from_up() {
        assert_eq!(slot_angle(0), 0.0);
        assert!((slot_angle(2) - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
    }
}
