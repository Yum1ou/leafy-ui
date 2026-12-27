//! Android 17's app bubbles on a tablet: any app as a small window over the
//! others. Put away it is an icon in the bubble bar, in a lower corner; a tap
//! opens it, a tap outside puts it back. The bar over the window carries the
//! app to the other side, or onto the × at the bottom, which ends it.

use leafy_core::layout::Rect;
use leafy_core::spring::{Spring, SpringState};
use leafy_core::state::WindowId;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Corners, Scene, TextEngine};

pub const MOST: usize = 5;
const ICON_DP: f32 = 40.0;
const PAD_DP: f32 = 6.0;
const GRIP_H_DP: f32 = 36.0;
const DROP_DP: f32 = 64.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Icon(WindowId),
    Grip,
    /// Out of the bubble, onto the whole screen.
    Full,
    Close,
    /// Beside the open bubble.
    Away,
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    from: (f32, f32),
    off: (f32, f32),
}

#[derive(Clone, Debug, Default)]
pub struct Bubbles {
    /// The newest first.
    pub list: Vec<WindowId>,
    pub open: Option<WindowId>,
    left: bool,
    drag: Option<Drag>,
    /// The bar's icons: 0 stacked, 1 in a row.
    row: SpringState,
}

impl Bubbles {
    pub fn has(&self, id: WindowId) -> bool {
        self.list.contains(&id)
    }

    /// Add (or bring forward) and open; the one that no longer fits comes back.
    pub fn add(&mut self, id: WindowId) -> Option<WindowId> {
        self.list.retain(|x| *x != id);
        self.list.insert(0, id);
        self.open = Some(id);
        (self.list.len() > MOST).then(|| self.list.pop()).flatten()
    }

    pub fn remove(&mut self, id: WindowId) {
        self.list.retain(|x| *x != id);
        if self.open == Some(id) {
            self.open = None;
            self.drag = None;
        }
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.is_some()
    }

    fn icon_at(&self, i: usize, work: Rect, s: f32) -> Rect {
        let d = ICON_DP * s;
        let step = d * 0.35 + (d * 0.65 + PAD_DP * s) * self.row.position;
        let edge = (12.0 + PAD_DP) * s + i as f32 * step;
        let x = if self.left { work.x + edge } else { work.right() - edge - d };
        Rect::new(x, work.bottom() - (8.0 + PAD_DP) * s - d, d, d)
    }

    pub fn bar(&self, work: Rect, s: f32) -> Rect {
        let (a, b) = (self.icon_at(0, work, s), self.icon_at(self.list.len().saturating_sub(1), work, s));
        let p = PAD_DP * s;
        let x = a.x.min(b.x);
        Rect::new(x - p, a.y - p, a.right().max(b.right()) - x + p * 2.0, a.h + p * 2.0)
    }

    /// The open bubble's window.
    pub fn area(&self, work: Rect, s: f32) -> Rect {
        let w = (work.w * 0.4).clamp(360.0 * s, 560.0 * s).min(work.w - 24.0 * s);
        let bottom = work.bottom() - (8.0 + ICON_DP + PAD_DP * 2.0 + 10.0) * s;
        let top = (work.y + (GRIP_H_DP + 16.0) * s).max(bottom - 900.0 * s);
        let x = if self.left { work.x + 12.0 * s } else { work.right() - 12.0 * s - w };
        let (dx, dy) = self.drag.map_or((0.0, 0.0), |d| d.off);
        Rect::new((x + dx).round(), (top + dy).round(), w, (bottom - top).max(1.0))
    }

    /// The bar over the window, its "whole screen" and × buttons.
    fn grip(&self, work: Rect, s: f32) -> (Rect, Rect, Rect) {
        let a = self.area(work, s);
        let (w, h) = (176.0 * s, GRIP_H_DP * s);
        let g = Rect::new(a.x + (a.w - w) * 0.5, a.y - 6.0 * s - h, w, h);
        (g, Rect::new(g.x, g.y, h, h), Rect::new(g.right() - h, g.y, h, h))
    }

    fn drop_at(work: Rect, s: f32) -> Rect {
        let d = DROP_DP * s;
        Rect::new(work.x + (work.w - d) * 0.5, work.bottom() - 24.0 * s - d, d, d)
    }

    /// The finger holds the open bubble over the ×.
    fn dropping(&self, x: f32, y: f32, work: Rect, s: f32) -> bool {
        let r = Self::drop_at(work, s);
        (x - r.x - r.w * 0.5).hypot(y - r.y - r.h * 0.5) < r.w
    }

    pub fn hit(&self, x: f32, y: f32, work: Rect, s: f32) -> Option<Hit> {
        if self.list.is_empty() {
            return None;
        }
        if self.bar(work, s).contains(x, y) {
            // Stacked, the whole bar is the newest one.
            let i = if self.row.position < 0.5 { 0 } else { (0..self.list.len()).min_by(|a, b| {
                let far = |i: usize| { let r = self.icon_at(i, work, s); (r.x + r.w * 0.5 - x).abs() };
                far(*a).total_cmp(&far(*b))
            })? };
            return Some(Hit::Icon(self.list[i]));
        }
        self.open?;
        let (grip, full, close) = self.grip(work, s);
        if full.contains(x, y) {
            Some(Hit::Full)
        } else if close.contains(x, y) {
            Some(Hit::Close)
        } else if grip.contains(x, y) {
            Some(Hit::Grip)
        } else if self.area(work, s).contains(x, y) {
            None
        } else {
            Some(Hit::Away)
        }
    }

    pub fn grab(&mut self, x: f32, y: f32) {
        self.drag = Some(Drag { from: (x, y), off: (0.0, 0.0) });
    }

    pub fn motion(&mut self, x: f32, y: f32) {
        if let Some(d) = self.drag.as_mut() {
            d.off = (x - d.from.0, y - d.from.1);
        }
    }

    /// Let go: `Some(id)` over the ×.
    pub fn release(&mut self, x: f32, y: f32, work: Rect, s: f32) -> Option<WindowId> {
        self.drag.take()?;
        if self.dropping(x, y, work, s) {
            return self.open;
        }
        self.left = x < work.x + work.w * 0.5;
        None
    }

    pub fn tick(&mut self, dt: f32, animate: bool) -> bool {
        let to = if self.open.is_some() { 1.0 } else { 0.0 };
        self.row.set_target(to);
        if animate {
            self.row.update(Spring::new(700.0, 0.85), dt);
        } else {
            self.row.reset_to(to);
        }
        self.row.is_moving() || self.drag.is_some()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, scene: &mut Scene, text: &mut TextEngine, theme: &Theme, work: Rect, s: f32, pointer: Option<(f32, f32)>, icon: &mut dyn FnMut(&mut Scene, &mut TextEngine, Rect, WindowId, &str)) {
        if self.list.is_empty() {
            return;
        }
        let r = &theme.roles;
        let bar = self.bar(work, s);
        let round = bar.h * 0.5;
        scene.push_shadow_off(bar, 3.0 * s, round, Color::BLACK.with_alpha(0.28), 14.0 * s);
        scene.push_glass(bar, round, theme.panel_glass(r.container_high, 0.96));
        for (i, id) in self.list.iter().enumerate().rev() {
            let at = self.icon_at(i, work, s);
            // The open one stands on the accent.
            if self.open == Some(*id) {
                let p = 3.0 * s;
                scene.push_solid(Rect::new(at.x - p, at.y - p, at.w + p * 2.0, at.h + p * 2.0), (at.w + p * 2.0) * 0.3, r.primary);
            }
            icon(scene, text, at, *id, "");
        }
        if self.open.is_none() {
            return;
        }
        if self.drag.is_some() {
            let d = Self::drop_at(work, s);
            let on = pointer.is_some_and(|(x, y)| self.dropping(x, y, work, s));
            let g = if on { 8.0 * s } else { 0.0 };
            let d = Rect::new(d.x - g, d.y - g, d.w + g * 2.0, d.h + g * 2.0);
            let (fill, ink) = if on { (r.error, r.on_error) } else { (r.container_highest, r.on_surface) };
            crate::pane(scene, theme, d, Corners::uniform(d.w * if on { 0.3 } else { 0.5 }), fill);
            let i = d.w * 0.4;
            cross(scene, text, Rect::new(d.x + (d.w - i) * 0.5, d.y + (d.h - i) * 0.5, i, i), ink);
        }
        let (grip, full, close) = self.grip(work, s);
        scene.push_shadow_off(grip, 3.0 * s, grip.h * 0.5, Color::BLACK.with_alpha(0.28), 12.0 * s);
        crate::pane(scene, theme, grip, Corners::uniform(grip.h * 0.5), r.container_high);
        let (w, h) = (44.0 * s, 4.0 * s);
        scene.push_solid(Rect::new(grip.x + (grip.w - w) * 0.5, grip.y + (grip.h - h) * 0.5, w, h), h * 0.5, if self.drag.is_some() { r.primary } else { r.on_surface_variant });
        let i = 18.0 * s;
        let mid = |b: Rect| Rect::new(b.x + (b.w - i) * 0.5, b.y + (b.h - i) * 0.5, i, i);
        crate::iconfont::draw_mat(scene, text, mid(full), crate::iconfont::mat::OPEN_IN_NEW, true, r.on_surface);
        cross(scene, text, mid(close), r.on_surface);
    }
}

fn cross(scene: &mut Scene, text: &mut TextEngine, at: Rect, ink: Color) {
    crate::iconfont::draw(scene, text, at, crate::iconfont::glyph::X, leafy_core::config::IconWeight::Bold, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bubbles_open_move_across_and_end_on_the_cross() {
        let work = Rect::new(0.0, 24.0, 1600.0, 844.0);
        let mut b = Bubbles::default();
        for id in 1..=5 {
            assert_eq!(b.add(id), None);
        }
        assert_eq!(b.add(6), Some(1), "five at most: the oldest leaves");
        b.tick(0.016, false);
        let a = b.area(work, 1.0);
        assert!(a.right() < work.right() && a.bottom() < b.bar(work, 1.0).y, "{a:?}");
        assert_eq!(b.hit(a.x + 20.0, a.y + 100.0, work, 1.0), None, "the app's own");
        assert_eq!(b.hit(100.0, 300.0, work, 1.0), Some(Hit::Away));
        let i = b.icon_at(2, work, 1.0);
        assert_eq!(b.hit(i.x + 5.0, i.y + 5.0, work, 1.0), Some(Hit::Icon(4)));
        let g = b.grip(work, 1.0).0;
        let (x, y) = (g.x + g.w * 0.5, g.y + 10.0);
        assert_eq!(b.hit(x, y, work, 1.0), Some(Hit::Grip));
        b.grab(x, y);
        b.motion(300.0, y + 40.0);
        assert!(b.area(work, 1.0).x < a.x - 500.0, "under the finger");
        assert_eq!(b.release(300.0, y + 40.0, work, 1.0), None);
        assert!(b.area(work, 1.0).x < 20.0, "on the left now");
        let d = Bubbles::drop_at(work, 1.0);
        b.grab(300.0, y);
        assert_eq!(b.release(d.x + 30.0, d.y + 30.0, work, 1.0), Some(6));
    }
}
