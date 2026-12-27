//! Spring-driven hover / press feedback for bar segments.
//!
//! Before this module a pill snapped to its pressed shape on button-down and
//! snapped back on release. Now two springs per segment carry the feedback:
//! hover (critically damped, no overshoot) and press (the Glitter `Seg`
//! spring: it squashes the pill to 0.955 × 0.92 and rebounds with a single
//! small overshoot, so even a very short click shows a visible bounce).

use leafy_core::spring::{tokens, Spring, SpringState};
use std::collections::HashMap;

/// Press squash of a pill at full press (width, height).
pub const SQUASH_X: f32 = 0.955;
pub const SQUASH_Y: f32 = 0.92;
/// Accent tint over a hovered / pressed pill.
pub const HOVER_TINT: f32 = 0.07;
pub const PRESS_TINT: f32 = 0.18;

const HOVER_SPRING: Spring = Spring::token(tokens::HOVER);
const PRESS_SPRING: Spring = Spring::token(tokens::GLITTER_SEG_PRESS);

/// Animated feedback state of one segment.
#[derive(Clone, Copy, Debug)]
pub struct SegFx {
    pub hover: SpringState,
    pub press: SpringState,
}

impl Default for SegFx {
    fn default() -> Self {
        Self {
            hover: SpringState::at(0.0),
            press: SpringState::at(0.0),
        }
    }
}

impl SegFx {
    /// Pill scale (x, y). The press spring overshoots on release, which makes
    /// the pill pop a hair larger than rest before it settles.
    pub fn scale(&self) -> (f32, f32) {
        let p = self.press.position;
        (1.0 - (1.0 - SQUASH_X) * p, 1.0 - (1.0 - SQUASH_Y) * p)
    }

    /// Accent tint alpha: hover fades in, press adds on top of it.
    pub fn tint(&self) -> f32 {
        let hover = self.hover.position.clamp(0.0, 1.0);
        let press = self.press.position.clamp(0.0, 1.2);
        (HOVER_TINT * hover + (PRESS_TINT - HOVER_TINT) * press).max(0.0)
    }
}

/// Feedback state of every segment that is, or just was, hovered or pressed.
/// Idle segments are dropped, so the map stays tiny.
#[derive(Default, Debug)]
pub struct SegFxMap {
    map: HashMap<String, SegFx>,
}

impl SegFxMap {
    pub fn get(&self, id: &str) -> SegFx {
        self.map.get(id).copied().unwrap_or_default()
    }

    /// True while any spring is still in flight (the shell keeps frames
    /// coming until the last bounce has settled).
    pub fn is_moving(&self) -> bool {
        self.map.values().any(|fx| fx.hover.is_moving() || fx.press.is_moving())
    }

    /// Advance the springs by `dt`. `animate = false` snaps straight to the
    /// targets (animations disabled in the config). Returns `true` while
    /// something moves.
    pub fn tick(&mut self, hover: Option<&str>, pressed: Option<&str>, dt: f32, animate: bool) -> bool {
        for id in [hover, pressed].into_iter().flatten() {
            if !self.map.contains_key(id) {
                self.map.insert(id.to_string(), SegFx::default());
            }
        }
        let mut moving = false;
        self.map.retain(|id, fx| {
            let h = if hover == Some(id.as_str()) { 1.0 } else { 0.0 };
            let p = if pressed == Some(id.as_str()) { 1.0 } else { 0.0 };
            if animate {
                fx.hover.set_target(h);
                fx.press.set_target(p);
                fx.hover.update(HOVER_SPRING, dt);
                fx.press.update(PRESS_SPRING, dt);
            } else {
                fx.hover.reset_to(h);
                fx.press.reset_to(p);
            }
            let in_flight = fx.hover.is_moving() || fx.press.is_moving();
            moving |= in_flight;
            in_flight || h > 0.0 || p > 0.0
        });
        moving
    }
}

/// Spring scale of dock tiles, Glitter `Dock.qml` with `dockAnim: "spring"`:
/// hovering grows a tile, pressing squashes it, and the under-damped Qt
/// `SpringAnimation { spring: 5; damping: 0.26 }` makes both settle with a
/// small bounce. Each tile scales from the dock's screen edge.
#[derive(Default, Debug)]
pub struct TileFxMap {
    map: HashMap<String, SpringState>,
}

const TILE_SPRING: Spring = Spring::token(tokens::GLITTER_SCALE);

impl TileFxMap {
    pub fn scale(&self, id: &str) -> f32 {
        self.map.get(id).map_or(1.0, |s| s.position)
    }

    pub fn is_moving(&self) -> bool {
        self.map.values().any(|s| s.is_moving())
    }

    /// Advance every tile toward `target(id, hovered, pressed)`. Returns
    /// `true` while something moves.
    pub fn tick(
        &mut self,
        hover: Option<&str>,
        pressed: Option<&str>,
        target: impl Fn(&str, bool, bool) -> f32,
        dt: f32,
        animate: bool,
    ) -> bool {
        for id in [hover, pressed].into_iter().flatten() {
            if !self.map.contains_key(id) {
                self.map.insert(id.to_string(), SpringState::at(1.0));
            }
        }
        let mut moving = false;
        self.map.retain(|id, s| {
            let goal = target(id, hover == Some(id.as_str()), pressed == Some(id.as_str()));
            if animate {
                s.set_target(goal);
                s.update(TILE_SPRING, dt);
            } else {
                s.reset_to(goal);
            }
            let in_flight = s.is_moving();
            moving |= in_flight;
            in_flight || (goal - 1.0).abs() > 1e-6
        });
        moving
    }
}

/// Glitter dock tile: hover 1.14, press 0.86. Start button: 1.15 / 0.82.
pub fn dock_tile_target(id: &str, hovered: bool, pressed: bool) -> f32 {
    let (hover, press) = if id == "launcher" {
        (1.15, 0.82)
    } else if id.starts_with("ctl:") {
        // Glitter `Light`: the bar's window buttons.
        (1.18, 0.8)
    } else {
        (1.14, 0.86)
    };
    if pressed {
        press
    } else if hovered {
        hover
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_tiles_grow_on_hover_squash_on_press_and_bounce() {
        let mut map = TileFxMap::default();
        for _ in 0..4 {
            map.tick(Some("app:1"), None, dock_tile_target, 1.0 / 120.0, true);
        }
        let early = map.scale("app:1");
        assert!(early > 1.0 && early < 1.14, "springs in, no jump: {early}");
        let mut peak = 0.0f32;
        for _ in 0..240 {
            map.tick(Some("app:1"), None, dock_tile_target, 1.0 / 120.0, true);
            peak = peak.max(map.scale("app:1"));
        }
        assert!(peak > 1.14, "under-damped: overshoots once ({peak})");
        assert!((map.scale("app:1") - 1.14).abs() < 0.003);
        for _ in 0..240 {
            map.tick(Some("app:1"), Some("app:1"), dock_tile_target, 1.0 / 120.0, true);
        }
        assert!((map.scale("app:1") - 0.86).abs() < 0.003);
        for _ in 0..400 {
            map.tick(None, None, dock_tile_target, 1.0 / 120.0, true);
        }
        assert!(!map.is_moving() && map.scale("app:1") == 1.0, "idle tiles are dropped");
    }


    fn run(map: &mut SegFxMap, hover: Option<&str>, pressed: Option<&str>, frames: usize) {
        for _ in 0..frames {
            map.tick(hover, pressed, 1.0 / 120.0, true);
        }
    }

    #[test]
    fn hover_fades_in_instead_of_snapping() {
        let mut map = SegFxMap::default();
        map.tick(Some("clock"), None, 1.0 / 120.0, true);
        let first = map.get("clock").tint();
        assert!(first > 0.0 && first < HOVER_TINT * 0.5, "first frame must only start the fade: {first}");
        run(&mut map, Some("clock"), None, 60);
        assert!((map.get("clock").tint() - HOVER_TINT).abs() < 0.003);
    }

    #[test]
    fn press_squashes_gradually_and_rebounds_past_rest() {
        let mut map = SegFxMap::default();
        run(&mut map, Some("clock"), Some("clock"), 6); // 50 ms of button-down
        let (sx, sy) = map.get("clock").scale();
        assert!(sx < 1.0 && sx > SQUASH_X, "mid-squash, not snapped: {sx}");
        assert!(sy < 1.0 && sy > SQUASH_Y);
        // Release: the under-damped press spring overshoots rest once.
        let mut max_scale = 0.0f32;
        for _ in 0..120 {
            map.tick(Some("clock"), None, 1.0 / 120.0, true);
            max_scale = max_scale.max(map.get("clock").scale().1);
        }
        assert!(max_scale > 1.0, "release must rebound past 1.0, got {max_scale}");
        let (sx, sy) = map.get("clock").scale();
        assert!((sx - 1.0).abs() < 0.002 && (sy - 1.0).abs() < 0.002, "settles at rest");
    }

    #[test]
    fn idle_segments_are_forgotten_and_motion_stops() {
        let mut map = SegFxMap::default();
        run(&mut map, Some("a"), Some("a"), 10);
        assert!(map.is_moving());
        run(&mut map, None, None, 400);
        assert!(!map.is_moving());
        assert!(map.map.is_empty(), "settled idle segments must be dropped");
    }

    #[test]
    fn disabled_animations_snap_immediately() {
        let mut map = SegFxMap::default();
        map.tick(Some("a"), Some("a"), 1.0 / 60.0, false);
        let fx = map.get("a");
        assert_eq!(fx.press.position, 1.0);
        assert!((fx.tint() - PRESS_TINT).abs() < 1e-4);
        assert!(!map.is_moving());
    }

    #[test]
    fn frame_rate_does_not_change_the_result() {
        let mut slow = SegFxMap::default();
        let mut fast = SegFxMap::default();
        for _ in 0..15 {
            slow.tick(Some("a"), Some("a"), 1.0 / 30.0, true);
        }
        for _ in 0..60 {
            fast.tick(Some("a"), Some("a"), 1.0 / 120.0, true);
        }
        let (a, b) = (slow.get("a").press.position, fast.get("a").press.position);
        assert!((a - b).abs() < 0.02, "30 Hz {a} vs 120 Hz {b}");
    }
}
