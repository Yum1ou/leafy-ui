//! Material 3 "container transform": a panel grows out of the element that
//! opened it (a start-menu tile, a bar chip) and shrinks back into it.
//!
//! Driven by a closed-form spring, so a frame only needs the time since the
//! open or close started: nothing is integrated and a stalled frame never
//! makes the motion jump. The background is painted at the morphing rect;
//! the content is laid out at its final place and then moved, scaled and
//! faded into the morphing rect (`apply_content`).

use leafy_core::spring::{lerp, smoothstep};
use leafy_core::layout::Rect;
use leafy_core::spring::{tokens, Spring};
use leafy_render::Scene;
use std::time::Instant;

/// Opening: M3 Expressive spatial spring, a hair of overshoot.
const OPEN: Spring = Spring::token(tokens::SPATIAL_DEFAULT);
/// Closing: quicker and without overshoot, so it lands in its element.
const CLOSE: Spring = Spring::new(700.0, 1.0);
/// Both springs have settled well within this.
const SETTLE: f32 = 0.6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Morph {
    /// The element it grows out of (screen coordinates).
    pub from: Rect,
    pub at: Instant,
    pub opening: bool,
    /// Progress when it set off (turned round half way).
    pub start: f32,
}

impl Morph {
    pub fn open(from: Rect) -> Self {
        Morph { from, at: Instant::now(), opening: true, start: 0.0 }
    }

    pub fn close(from: Rect) -> Self {
        Morph { from, at: Instant::now(), opening: false, start: 1.0 }
    }

    /// The other way from where `was` is now.
    pub fn turn(was: Option<Morph>, from: Rect, opening: bool) -> Self {
        let now = Instant::now();
        let start = was.map_or(if opening { 0.0 } else { 1.0 }, |m| m.progress(now));
        Morph { from, at: now, opening, start }
    }

    /// 0 = the element, 1 = the open panel (may overshoot 1 a little).
    pub fn progress(&self, now: Instant) -> f32 {
        let t = now.saturating_duration_since(self.at).as_secs_f32();
        if self.opening {
            OPEN.eval(self.start, 0.0, 1.0, t).0
        } else {
            CLOSE.eval(self.start, 0.0, 0.0, t).0.max(0.0)
        }
    }

    pub fn moving(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.at).as_secs_f32() < SETTLE
    }

    /// A close that has finished: the panel is gone.
    pub fn closed(&self, now: Instant) -> bool {
        !self.opening && !self.moving(now)
    }
}

/// The panel's background rect at progress `t`.
pub fn rect(from: Rect, to: Rect, t: f32) -> Rect {
    Rect::new(lerp(from.x, to.x, t), lerp(from.y, to.y, t), lerp(from.w, to.w, t).max(1.0), lerp(from.h, to.h, t).max(1.0))
}

/// Corner radius at progress `t`.
pub fn radius(from: f32, to: f32, t: f32) -> f32 {
    lerp(from, to, t.clamp(0.0, 1.0))
}

/// Content painted since `start` for a panel laid out at `to`: moved and
/// scaled into the morphing rect, and faded in over the second half of the
/// opening (out over the first half of a close).
pub fn apply_content(scene: &mut Scene, start: usize, from: Rect, to: Rect, t: f32) {
    let now = rect(from, to, t);
    let scale = (now.w / to.w.max(1.0)).clamp(0.05, 1.2);
    let (tx, ty) = (to.x + to.w * 0.5, to.y + to.h * 0.5);
    let (nx, ny) = (now.x + now.w * 0.5, now.y + now.h * 0.5);
    scene.transform_from(start, (tx, ty), scale, nx - tx, ny - ty);
    let a = ((t - 0.35) / 0.5).clamp(0.0, 1.0);
    scene.fade_from(start, a * a * (3.0 - 2.0 * a));
}

/// Everything painted since `start` (a popup card: its first glass is the
/// card) grows out of `chip`, the bar element that opened it, like an app
/// zooming out of its icon: scaled about its middle from the chip's size,
/// moved from the chip, faded in over the first half. `t` 1 = at rest.
pub fn emerge(scene: &mut Scene, start: usize, chip: Rect, t: f32) {
    if !grow(scene, start, chip, t) {
        return;
    }
    // Liquid glass: the card stays joined to its chip by a neck that
    // stretches as it slides out and snaps just before it rests (closing:
    // it is drawn back in). The bars are painted over the popups, so the
    // neck pours out from under the bar.
    let bridge = 1.0 - smoothstep(0.5, 0.96, t.min(1.0));
    if bridge > 0.01 && !chip.is_empty() {
        let k = chip.h.clamp(16.0, 48.0) * 1.1 * bridge;
        let r = chip.h.min(chip.w) * 0.5;
        if let Some(leafy_render::Cmd::Glass(g)) = scene.cmds[start..].iter_mut().find(|c| matches!(c, leafy_render::Cmd::Glass(_))) {
            g.goo = Some(leafy_render::Goo { rect: chip, corners: leafy_render::Corners::uniform(r), k });
        }
    }
}

/// `emerge` without the neck: out of something that is no glass (the
/// pointer). `false` when nothing had to move.
pub fn grow(scene: &mut Scene, start: usize, chip: Rect, t: f32) -> bool {
    if (t - 1.0).abs() < 1e-3 || start >= scene.cmds.len() {
        return false;
    }
    let Some(card) = scene.cmds[start..].iter().find_map(|c| matches!(c, leafy_render::Cmd::Glass(_)).then(|| c.rect())) else {
        return false;
    };
    if card.w < 1.0 || card.h < 1.0 {
        return false;
    }
    // Overshoot only a hair in size; a big card swelling past its rest
    // reads as a wobble, not a spring.
    let size_t = if t > 1.0 { 1.0 + (t - 1.0) * 0.3 } else { t };
    let now = rect(chip, card, size_t);
    let s = ((now.w / card.w) * (now.h / card.h)).sqrt().clamp(0.02, 1.05);
    let (cx, cy) = (card.x + card.w * 0.5, card.y + card.h * 0.5);
    let (nx, ny) = (now.x + now.w * 0.5, now.y + now.h * 0.5);
    scene.transform_from(start, (cx, cy), s, nx - cx, ny - cy);
    let a = (t / 0.45).clamp(0.0, 1.0);
    scene.fade_from(start, a * a * (3.0 - 2.0 * a));
    true
}

/// Spring progress for `emerge`: `from` where it was when it turned, `t`
/// seconds since; opening overshoots a hair, closing lands.
pub fn spring_progress(opening: bool, from: f32, t: f32) -> f32 {
    if opening {
        OPEN.eval(from, 0.0, 1.0, t).0
    } else {
        CLOSE.eval(from, 0.0, 0.0, t).0.max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_card_pulled_out_of_its_chip_is_joined_to_it_until_it_rests() {
        let chip = Rect::new(900.0, 4.0, 120.0, 30.0);
        let card = Rect::new(700.0, 60.0, 400.0, 300.0);
        let goo_at = |t: f32| {
            let mut scene = Scene::new();
            scene.clear(1600.0, 900.0);
            scene.push_glass(card, 28.0, leafy_core::glass::Glass::default());
            emerge(&mut scene, 0, chip, t);
            match &scene.cmds[0] {
                leafy_render::Cmd::Glass(g) => g.goo.map(|o| o.k).unwrap_or(0.0),
                _ => unreachable!(),
            }
        };
        assert!(goo_at(0.4) > 20.0, "a thick neck while it moves");
        assert!(goo_at(0.8) > 0.0 && goo_at(0.8) < goo_at(0.4), "thinning");
        assert_eq!(goo_at(1.0), 0.0, "none at rest");
        // The neck reaches the chip: the glass covers the gap between them.
        let mut scene = Scene::new();
        scene.clear(1600.0, 900.0);
        scene.push_glass(card, 28.0, leafy_core::glass::Glass::default());
        emerge(&mut scene, 0, chip, 0.6);
        let b = scene.cmds[0].rect();
        assert!(b.y <= chip.bottom() && b.contains(chip.x + chip.w * 0.5, chip.y + chip.h * 0.5));
    }

    #[test]
    fn opens_from_the_element_with_a_little_overshoot_and_closes_into_it() {
        let from = Rect::new(100.0, 100.0, 80.0, 60.0);
        let at = Instant::now();
        let open = Morph { from, at, opening: true, start: 0.0 };
        assert!(open.progress(at).abs() < 1e-3);
        let peak = (1..60).map(|i| open.progress(at + Duration::from_millis(i * 10))).fold(0.0f32, f32::max);
        assert!(peak > 1.0 && peak < 1.08, "a hair of overshoot: {peak}");
        assert!((open.progress(at + Duration::from_millis(900)) - 1.0).abs() < 0.01);
        let close = Morph { from, at, opening: false, start: 1.0 };
        let mut last = 1.01;
        for i in 0..60 {
            let p = close.progress(at + Duration::from_millis(i * 10));
            assert!(p <= last + 1e-4 && p >= 0.0, "a close only shrinks: {p}");
            last = p;
        }
        assert!(close.closed(at + Duration::from_millis(700)));
        let to = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert_eq!(rect(from, to, 0.0), from);
        assert_eq!(rect(from, to, 1.0), to);
    }
}
