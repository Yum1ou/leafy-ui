//! The modules of a bar moving: a new one pops out beside its neighbour,
//! one that needs another length stretches, one that goes shrinks away, and
//! the rest glide over to make or fill the room. Everything shares one
//! spring, so the small gaps between modules stay what they are on the way.

use crate::decor::settle;
use leafy_core::layout::{Placed, Rect};

/// `LEAFY_SLOWMO=8`: bars and windows move eight times slower, to look at an
/// animation frame by frame.
pub fn slow_motion() -> f32 {
    static BY: std::sync::OnceLock<f32> = std::sync::OnceLock::new();
    *BY.get_or_init(|| std::env::var("LEAFY_SLOWMO").ok().and_then(|v| v.parse::<f32>().ok()).unwrap_or(1.0).clamp(1.0, 100.0))
}

/// Where a module is drawn, and how much of it is there.
#[derive(Clone, Debug)]
pub struct Shown {
    pub placed: Placed,
    /// 0 = not there yet (or gone), 1 = there; overshoots a little.
    pub show: f32,
    /// Its length when it has settled: what a title is cut to.
    pub full: f32,
    /// It is coming or going: drawn whole and scaled to the room it has.
    pub fresh: bool,
}

#[derive(Clone, Debug)]
struct Mod {
    placed: Placed,
    at: [f32; 4],
    vel: [f32; 4],
    show: f32,
    show_v: f32,
    going: bool,
    fresh: bool,
    full: f32,
}

/// One bar's modules.
#[derive(Clone, Debug, Default)]
pub struct BarFx {
    mods: Vec<Mod>,
    moving: bool,
}

fn four(r: Rect) -> [f32; 4] {
    [r.x, r.y, r.w, r.h]
}

fn length(r: Rect, vertical: bool) -> f32 {
    if vertical { r.h } else { r.w }
}

/// A module of no length at the end of `r` (or its start), `gap` past it.
fn beside(r: Rect, vertical: bool, after: bool, gap: f32) -> Rect {
    match (vertical, after) {
        (false, true) => Rect::new(r.right() + gap, r.y, 0.0, r.h),
        (false, false) => Rect::new(r.x - gap, r.y, 0.0, r.h),
        (true, true) => Rect::new(r.x, r.bottom() + gap, r.w, 0.0),
        (true, false) => Rect::new(r.x, r.y - gap, r.w, 0.0),
    }
}

impl BarFx {
    pub fn is_moving(&self) -> bool {
        self.moving
    }

    /// The modules to draw while something moves; `None` at rest (they are
    /// where the layout has them).
    pub fn shown(&self) -> Option<Vec<Shown>> {
        self.moving.then(|| {
            self.mods
                .iter()
                .map(|m| {
                    let mut placed = m.placed.clone();
                    placed.rect = Rect::new(m.at[0], m.at[1], m.at[2].max(0.0), m.at[3].max(0.0));
                    Shown { placed, show: m.show, full: m.full, fresh: m.fresh || m.going }
                })
                .collect()
        })
    }

    /// A module of `kind` is on its way out.
    pub fn losing(&self, kind: &str) -> bool {
        self.moving && self.mods.iter().any(|m| m.going && m.placed.kind == kind)
    }

    /// One step toward `target`, the layout's modules. `gap` between them.
    pub fn tick(&mut self, target: &[Placed], vertical: bool, gap: f32, dt: f32, animate: bool) -> bool {
        let there = |p: &&Placed| length(p.rect, vertical) >= 1.0;
        let across = |r: Rect| if vertical { (r.x, r.w) } else { (r.y, r.h) };
        // The first time, or a bar that moved to another place or got
        // thicker: nothing to animate from.
        let jumped = target.iter().filter(there).any(|p| {
            self.mods.iter().any(|m| m.placed.id == p.id && {
                let (a, b) = (across(p.rect), across(m.placed.rect));
                (a.0 - b.0).abs() > 0.5 || (a.1 - b.1).abs() > 0.5
            })
        });
        if !animate || self.mods.is_empty() || jumped {
            self.mods = target
                .iter()
                .filter(there)
                .map(|p| Mod { placed: p.clone(), at: four(p.rect), vel: [0.0; 4], show: 1.0, show_v: 0.0, going: false, fresh: false, full: length(p.rect, vertical) })
                .collect();
            self.moving = false;
            return false;
        }
        // At rest and nothing new: the usual frame costs a comparison.
        let mut live = target.iter().filter(there);
        if !self.moving && self.mods.iter().all(|m| live.next().is_some_and(|p| p.id == m.placed.id && p.rect == m.placed.rect)) && live.next().is_none() {
            return false;
        }
        let old = std::mem::take(&mut self.mods);
        let mut mods: Vec<Mod> = Vec::with_capacity(old.len() + 1);
        let near = |a: Rect, b: Rect| if vertical { (b.y - a.bottom()).abs() } else { (b.x - a.right()).abs() } < gap * 3.0 + 1.0;
        let live: Vec<&Placed> = target.iter().filter(there).collect();
        for (i, p) in live.iter().enumerate() {
            if let Some(m) = old.iter().find(|m| m.placed.id == p.id) {
                mods.push(Mod { placed: (*p).clone(), going: false, full: length(p.rect, vertical), ..m.clone() });
                continue;
            }
            // Out of the side of a neighbour that was there already, where
            // that one is now; alone, out of its own middle.
            let now = |q: &Placed| old.iter().find(|m| m.placed.id == q.id).map(|m| Rect::new(m.at[0], m.at[1], m.at[2], m.at[3]));
            let before = i.checked_sub(1).map(|j| live[j]).filter(|q| near(q.rect, p.rect)).and_then(now);
            let after = live.get(i + 1).filter(|q| near(p.rect, q.rect)).and_then(|q| now(q));
            let from = match (before, after) {
                (Some(r), _) => beside(r, vertical, true, gap),
                (None, Some(r)) => beside(r, vertical, false, gap),
                _ if vertical => Rect::new(p.rect.x, p.rect.y + p.rect.h * 0.5, p.rect.w, 0.0),
                _ => Rect::new(p.rect.x + p.rect.w * 0.5, p.rect.y, 0.0, p.rect.h),
            };
            mods.push(Mod { placed: (*p).clone(), at: four(from), vel: [0.0; 4], show: 0.0, show_v: 0.0, going: false, fresh: true, full: length(p.rect, vertical) });
        }
        // Those that left shrink into the neighbour they stood beside.
        for (i, m) in old.iter().enumerate() {
            if live.iter().any(|p| p.id == m.placed.id) {
                continue;
            }
            let mut m = m.clone();
            m.going = true;
            let to = |id: &str| live.iter().find(|p| p.id == id).map(|p| p.rect);
            let before = i.checked_sub(1).map(|j| &old[j]).filter(|q| near(q.placed.rect, m.placed.rect));
            let after = old.get(i + 1).filter(|q| near(m.placed.rect, q.placed.rect));
            let own = m.placed.rect;
            let end = match (before.and_then(|q| to(&q.placed.id)), after.and_then(|q| to(&q.placed.id))) {
                (Some(r), _) => beside(r, vertical, true, gap),
                (None, Some(r)) => beside(r, vertical, false, gap),
                // (Its goal once it is on its way: the neighbour is gone.)
                _ if length(own, vertical) < 1.0 => own,
                _ if vertical => Rect::new(own.x, own.y + own.h * 0.5, own.w, 0.0),
                _ => Rect::new(own.x + own.w * 0.5, own.y, 0.0, own.h),
            };
            m.placed.rect = end;
            let at = mods.iter().position(|n| before.is_some_and(|q| q.placed.id == n.placed.id)).map_or_else(|| mods.iter().position(|n| after.is_some_and(|q| q.placed.id == n.placed.id)).unwrap_or(i.min(mods.len())), |j| j + 1);
            mods.insert(at, m);
        }
        self.moving = false;
        for m in &mut mods {
            self.moving |= settle(&mut m.at, &mut m.vel, four(m.placed.rect), 420.0, 0.78, dt);
            // It pops a little later and livelier than the room opens.
            let goal = if m.going { 0.0 } else { 1.0 };
            let (k, z) = if m.going { (900.0f32, 1.0) } else { (480.0, 0.58) };
            let mut left = dt;
            while left > 0.0 {
                let h = left.min(0.004);
                left -= h;
                m.show_v += (k * (goal - m.show) - 2.0 * z * k.sqrt() * m.show_v) * h;
                m.show += m.show_v * h;
            }
            if (m.show - goal).abs() < 0.004 && m.show_v.abs() < 0.05 {
                m.show = goal;
                m.show_v = 0.0;
            } else {
                self.moving = true;
            }
        }
        mods.retain(|m| !(m.going && (m.show < 0.02 || length(Rect::new(0.0, 0.0, m.at[2], m.at[3]), vertical) < 1.0)));
        self.moving |= mods.iter().any(|m| m.going);
        if !self.moving {
            mods.iter_mut().for_each(|m| m.fresh = false);
        }
        self.mods = mods;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leafy_core::layout::Align;

    fn at(id: &str, x: f32, w: f32) -> Placed {
        Placed { kind: id.into(), id: id.into(), rect: Rect::new(x, 8.0, w, 40.0), align: Align::Center, index: 0 }
    }

    fn rest(fx: &mut BarFx, t: &[Placed]) {
        for _ in 0..200 {
            fx.tick(t, false, 3.0, 0.016, true);
        }
    }

    #[test]
    fn modules_pop_out_stretch_and_go_without_opening_the_gaps() {
        let mut fx = BarFx::default();
        let alone = [at("clock", 100.0, 60.0)];
        assert!(!fx.tick(&alone, false, 3.0, 0.016, true), "no animation at the start");
        let two = [at("clock", 60.0, 60.0), at("music", 123.0, 80.0)];
        assert!(fx.tick(&two, false, 3.0, 0.016, true));
        let mut last = 0.0;
        for _ in 0..12 {
            let s = fx.shown().unwrap();
            let gap = s[1].placed.rect.x - s[0].placed.rect.right();
            assert!((gap - 3.0).abs() < 0.2, "{gap}");
            assert!(s[1].placed.rect.w >= last && s[1].full == 80.0);
            last = s[1].placed.rect.w;
            fx.tick(&two, false, 3.0, 0.008, true);
        }
        rest(&mut fx, &two);
        assert!(fx.shown().is_none() && !fx.is_moving());
        // A longer title stretches it.
        let long = [at("clock", 40.0, 60.0), at("music", 103.0, 120.0)];
        fx.tick(&long, false, 3.0, 0.016, true);
        let w = fx.shown().unwrap()[1].placed.rect.w;
        assert!(w > 80.0 && w < 120.0);
        rest(&mut fx, &long);
        // Gone: it shrinks beside the clock, then is no more.
        fx.tick(&alone, false, 3.0, 0.016, true);
        assert!(fx.losing("music"));
        let s = fx.shown().unwrap();
        assert!(s.len() == 2 && s[1].show < 1.0);
        rest(&mut fx, &alone);
        assert!(fx.shown().is_none() && fx.mods.len() == 1);
        // Without animations everything is in place at once.
        assert!(!fx.tick(&two, false, 3.0, 0.016, false) && fx.shown().is_none());
    }
}
