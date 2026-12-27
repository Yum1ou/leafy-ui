//! Tablet split screen, as in Android 17: two apps with a divider between
//! them. The divider snaps to 50:50, 70:30 and 90:10; a tap on its handle
//! shows an arrow on each side that moves it one stop, a double tap swaps
//! the apps, and dragged to the very edge it leaves one app alone. At 90:10
//! the small app keeps its size and slides under the edge, dimmed; a tap on
//! it turns the shares round.

use leafy_core::layout::Rect;
use leafy_core::spring::{Spring, SpringState};
use leafy_core::state::WindowId;
use leafy_core::theme::Theme;
use leafy_apps::icon;
use leafy_core::Color;
use leafy_render::{Corners, Scene, TextEngine};
use std::time::{Duration, Instant};

const GAP_DP: f32 = 12.0;
/// The finger's target around the divider.
const TOUCH_DP: f32 = 32.0;
const ARROW_DP: f32 = 44.0;
const STOPS: [f32; 5] = [0.1, 0.3, 0.5, 0.7, 0.9];
/// An app is never squeezed under this share: past it it slides off.
const LEAST: f32 = 0.3;
const ARROWS_FOR: Duration = Duration::from_millis(3500);
const DOUBLE_TAP: Duration = Duration::from_millis(320);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Divider,
    /// Move the divider towards the first (`false`) or second app.
    Arrow(bool),
    /// The dimmed app at 90:10.
    Small,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    at: (f32, f32),
    from: f32,
    moved: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Split {
    /// Left (top) and right (bottom) app.
    pub pair: Option<[WindowId; 2]>,
    /// The first app's share, and where it is drawn on the way there.
    ratio: f32,
    shown: SpringState,
    press: Option<Press>,
    arrows_at: Option<Instant>,
    arrows: SpringState,
    tapped: Option<Instant>,
    /// This app waits for the next one opened from all apps.
    pub adding: Option<WindowId>,
    pub last_focus: Option<WindowId>,
}

/// The two apps' places and the divider's on `work`.
pub fn places(work: Rect, ratio: f32, scale: f32) -> (Rect, Rect, Rect) {
    let gap = GAP_DP * scale;
    let wide = work.w >= work.h;
    let len = (if wide { work.w } else { work.h } - gap).max(2.0);
    let a = (len * ratio).round();
    let b = len - a;
    let (aw, bw) = (a.max((len * LEAST).round()), b.max((len * LEAST).round()));
    if wide {
        (
            Rect::new(work.x + a - aw, work.y, aw, work.h),
            Rect::new(work.x + a, work.y, gap, work.h),
            Rect::new(work.right() - b, work.y, bw, work.h),
        )
    } else {
        (
            Rect::new(work.x, work.y + a - aw, work.w, aw),
            Rect::new(work.x, work.y + a, work.w, gap),
            Rect::new(work.x, work.bottom() - b, work.w, bw),
        )
    }
}

fn cut(r: Rect, by: Rect) -> Rect {
    let (x, y) = (r.x.max(by.x), r.y.max(by.y));
    Rect::new(x, y, (r.right().min(by.right()) - x).max(0.0), (r.bottom().min(by.bottom()) - y).max(0.0))
}

impl Split {
    pub fn start(&mut self, pair: [WindowId; 2]) {
        *self = Split { pair: Some(pair), ratio: 0.5, last_focus: self.last_focus, ..Default::default() };
        self.shown.reset_to(0.5);
    }

    pub fn has(&self, id: WindowId) -> bool {
        self.pair.is_some_and(|p| p.contains(&id))
    }

    pub fn partner(&self, id: WindowId) -> Option<WindowId> {
        self.pair.filter(|p| p.contains(&id)).map(|p| if p[0] == id { p[1] } else { p[0] })
    }

    /// Where app `id` of the pair goes.
    pub fn area(&self, id: WindowId, work: Rect, scale: f32) -> Option<Rect> {
        let pair = self.pair?;
        let (a, _, b) = places(work, self.shown.position, scale);
        match id {
            _ if id == pair[0] => Some(a),
            _ if id == pair[1] => Some(b),
            _ => None,
        }
    }

    fn arrow_rects(&self, work: Rect, scale: f32) -> [Rect; 2] {
        let (_, bar, _) = places(work, self.shown.position, scale);
        let d = ARROW_DP * scale;
        let off = (GAP_DP * 0.5 + 10.0) * scale + d * 0.5;
        let (cx, cy) = (bar.x + bar.w * 0.5, bar.y + bar.h * 0.5);
        [-1.0f32, 1.0].map(|s| {
            let (x, y) = if work.w >= work.h { (cx + s * off, cy) } else { (cx, cy + s * off) };
            Rect::new(x - d * 0.5, y - d * 0.5, d, d)
        })
    }

    fn next_stop(&self, on: bool) -> Option<f32> {
        if on {
            STOPS.into_iter().find(|s| *s > self.ratio + 0.01)
        } else {
            STOPS.into_iter().rev().find(|s| *s < self.ratio - 0.01)
        }
    }

    pub fn hit(&self, x: f32, y: f32, work: Rect, scale: f32) -> Option<Hit> {
        self.pair?;
        if self.arrows_at.is_some() {
            for (i, r) in self.arrow_rects(work, scale).into_iter().enumerate() {
                if r.contains(x, y) && self.next_stop(i == 1).is_some() {
                    return Some(Hit::Arrow(i == 1));
                }
            }
        }
        let (a, bar, b) = places(work, self.shown.position, scale);
        let grow = (TOUCH_DP * scale - GAP_DP * scale) * 0.5;
        let touch = if work.w >= work.h {
            Rect::new(bar.x - grow, bar.y, bar.w + grow * 2.0, bar.h)
        } else {
            Rect::new(bar.x, bar.y - grow, bar.w, bar.h + grow * 2.0)
        };
        if touch.contains(x, y) {
            return Some(Hit::Divider);
        }
        let small = if self.ratio < 0.2 {
            a
        } else if self.ratio > 0.8 {
            b
        } else {
            return None;
        };
        cut(small, work).contains(x, y).then_some(Hit::Small)
    }

    pub fn press(&mut self, hit: Hit, x: f32, y: f32, now: Instant) {
        match hit {
            Hit::Divider => self.press = Some(Press { at: (x, y), from: self.shown.position, moved: false }),
            Hit::Arrow(on) => {
                if let Some(r) = self.next_stop(on) {
                    self.ratio = r;
                }
                self.arrows_at = Some(now);
            }
            Hit::Small => {
                self.ratio = 1.0 - self.ratio;
                self.arrows_at = None;
            }
        }
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub fn motion(&mut self, x: f32, y: f32, work: Rect, scale: f32) {
        let Some(p) = self.press.as_mut() else { return };
        let (d, len) = if work.w >= work.h { (x - p.at.0, work.w) } else { (y - p.at.1, work.h) };
        if !p.moved && d.abs() < 6.0 * scale {
            return;
        }
        p.moved = true;
        self.arrows_at = None;
        self.ratio = (p.from + d / len.max(1.0)).clamp(0.02, 0.98);
        self.shown.reset_to(self.ratio);
    }

    /// Let go: `Some(id)` when the divider went over the edge and this app
    /// stays alone.
    pub fn release(&mut self, now: Instant) -> Option<WindowId> {
        let p = self.press.take()?;
        let pair = self.pair?;
        if !p.moved {
            if self.tapped.take().is_some_and(|t| now.duration_since(t) < DOUBLE_TAP) {
                self.pair = Some([pair[1], pair[0]]);
                self.ratio = 1.0 - self.ratio;
                self.shown.reset_to(self.ratio);
                self.arrows_at = None;
            } else {
                self.tapped = Some(now);
                self.arrows_at = if self.arrows_at.is_some() { None } else { Some(now) };
            }
            return None;
        }
        if self.ratio < 0.05 || self.ratio > 0.95 {
            return Some(pair[(self.ratio < 0.5) as usize]);
        }
        let to = STOPS.into_iter().min_by(|a, b| (a - self.ratio).abs().total_cmp(&(b - self.ratio).abs()));
        self.ratio = to.unwrap_or(0.5);
        None
    }

    pub fn is_moving(&self) -> bool {
        self.pair.is_some() && (self.press.is_some() || self.shown.is_moving() || self.arrows.is_moving())
    }

    /// `true` while anything moves.
    pub fn tick(&mut self, now: Instant, dt: f32, animate: bool) -> bool {
        if self.pair.is_none() {
            return false;
        }
        if self.arrows_at.is_some_and(|t| now.saturating_duration_since(t) > ARROWS_FOR) {
            self.arrows_at = None;
        }
        self.shown.set_target(self.ratio);
        let up = if self.arrows_at.is_some() { 1.0 } else { 0.0 };
        self.arrows.set_target(up);
        if animate {
            self.shown.update(Spring::new(900.0, 1.0), dt);
            self.arrows.update(Spring::new(800.0, 0.8), dt);
        } else {
            self.shown.reset_to(self.ratio);
            self.arrows.reset_to(up);
        }
        self.is_moving()
    }

    pub fn paint(&self, scene: &mut Scene, text: &mut TextEngine, theme: &Theme, work: Rect, scale: f32) {
        if self.pair.is_none() {
            return;
        }
        let s = scale;
        let r = &theme.roles;
        let wide = work.w >= work.h;
        let (a, bar, b) = places(work, self.shown.position, s);
        let (a, b) = (cut(a, work), cut(b, work));
        let ground = r.surface_dim;
        // The apps' corners along the divider.
        let c = (16.0 * s).min(a.w.min(a.h) * 0.5).min(b.w.min(b.h) * 0.5);
        let square = Corners::uniform(0.0);
        let (ca, cb) = if wide {
            (Corners { tr: c, br: c, ..square }, Corners { tl: c, bl: c, ..square })
        } else {
            (Corners { bl: c, br: c, ..square }, Corners { tl: c, tr: c, ..square })
        };
        for (pane, corners) in [(a, ca), (b, cb)] {
            scene.push_ring_corners(pane, square, pane, corners, ground);
        }
        // The small app is dim, and brightens as it grows.
        let p = self.shown.position;
        for (pane, corners, share) in [(a, ca, p), (b, cb, 1.0 - p)] {
            let dim = ((LEAST - share) / (LEAST - STOPS[0])).clamp(0.0, 1.0) * 0.45;
            if dim > 0.01 {
                scene.push_solid_corners(pane, corners, Color::BLACK.with_alpha(dim));
            }
        }
        scene.push_solid(bar, 0.0, ground);
        // The handle: longer and thicker under the finger.
        let held = self.press.is_some();
        let (long, thick) = if held { (64.0 * s, 6.0 * s) } else { (48.0 * s, 4.0 * s) };
        let (w, h) = if wide { (thick, long) } else { (long, thick) };
        let (cx, cy) = (bar.x + bar.w * 0.5, bar.y + bar.h * 0.5);
        scene.push_solid(Rect::new(cx - w * 0.5, cy - h * 0.5, w, h), thick * 0.5, if held { r.primary } else { r.on_surface_variant });
        let t = self.arrows.position.clamp(0.0, 1.2);
        if t < 0.01 {
            return;
        }
        for (i, at) in self.arrow_rects(work, s).into_iter().enumerate() {
            if self.next_stop(i == 1).is_none() {
                continue;
            }
            // Out of the divider, growing.
            let k = t.min(1.05);
            let (mx, my) = (cx + (at.x + at.w * 0.5 - cx) * t.min(1.0), cy + (at.y + at.h * 0.5 - cy) * t.min(1.0));
            let d = at.w * k;
            let start = scene.cmds.len();
            let disc = Rect::new(mx - d * 0.5, my - d * 0.5, d, d);
            scene.push_shadow_off(disc, 2.0 * s, d * 0.5, Color::BLACK.with_alpha(0.3), 10.0 * s);
            crate::pane(scene, theme, disc, Corners::uniform(d * 0.5), r.primary_container);
            let g = d * 0.55;
            let face = Rect::new(mx - g * 0.5, my - g * 0.5, g, g);
            let ch = match (wide, i) {
                (true, 0) => icon::CARET_LEFT,
                (true, _) => icon::CARET_RIGHT,
                (false, 0) => icon::CARET_UP,
                (false, _) => crate::iconfont::glyph::CARET_DOWN,
            };
            crate::iconfont::draw(scene, text, face, ch, leafy_core::config::IconWeight::Bold, r.on_primary_container);
            scene.fade_from(start, t.min(1.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = Rect { x: 0.0, y: 24.0, w: 1600.0, h: 852.0 };

    fn settle(s: &mut Split, now: Instant) {
        for i in 0..120 {
            s.tick(now + Duration::from_millis(i * 8), 0.008, true);
        }
    }

    #[test]
    fn the_divider_snaps_and_ends_the_split_at_the_edge() {
        let mut s = Split::default();
        s.start([1, 2]);
        let (a, bar, b) = places(WORK, 0.5, 1.0);
        assert!((a.right() - bar.x).abs() < 1.0 && (bar.right() - b.x).abs() < 1.0 && (b.right() - WORK.right()).abs() < 1.0);
        let now = Instant::now();
        let drag = |s: &mut Split, to: f32| {
            let x = places(WORK, s.ratio, 1.0).1.x + 6.0;
            assert_eq!(s.hit(x, 400.0, WORK, 1.0), Some(Hit::Divider));
            s.press(Hit::Divider, x, 400.0, now);
            s.motion(to, 400.0, WORK, 1.0);
            let out = s.release(now);
            settle(s, now);
            out
        };
        assert_eq!(drag(&mut s, 1050.0), None);
        assert!((s.shown.position - 0.7).abs() < 0.01, "{}", s.shown.position);
        assert_eq!(drag(&mut s, 200.0), None);
        // The small one keeps its size and waits off the edge; a tap turns it round.
        let small = s.area(1, WORK, 1.0).unwrap();
        assert!(small.x < 0.0 && small.w > 400.0, "{small:?}");
        assert_eq!(s.hit(40.0, 400.0, WORK, 1.0), Some(Hit::Small));
        s.press(Hit::Small, 40.0, 400.0, now);
        settle(&mut s, now);
        assert!((s.shown.position - 0.9).abs() < 0.01);
        assert_eq!(drag(&mut s, 5.0), Some(2), "over the left edge the right app stays");
    }

    #[test]
    fn a_tap_shows_the_arrows_and_two_swap_the_apps() {
        let mut s = Split::default();
        s.start([1, 2]);
        let now = Instant::now();
        s.press(Hit::Divider, 800.0, 400.0, now);
        s.release(now);
        let [left, _] = s.arrow_rects(WORK, 1.0);
        assert_eq!(s.hit(left.x + 5.0, left.y + 20.0, WORK, 1.0), Some(Hit::Arrow(false)));
        s.press(Hit::Arrow(false), 0.0, 0.0, now);
        assert_eq!(s.ratio, 0.3);
        s.press(Hit::Divider, 480.0, 400.0, now);
        s.release(now + Duration::from_millis(100));
        assert_eq!(s.pair, Some([2, 1]));
        assert!((s.ratio - 0.7).abs() < 1e-4, "each app keeps its share");
    }
}
