//! Widgets on the desktop (`homewidgets`, and elements of addons), each where
//! it was put and as big as it was pulled. Kept in `config_dir()/desk-widgets`.

use crate::homewidgets::Kind;
use leafy_render::Rect;

/// In desktop pixels at density 1, from the corner of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug)]
struct Grab {
    i: usize,
    x: f32,
    y: f32,
    from: Placed,
    size: bool,
    moved: bool,
}

#[derive(Default)]
pub struct DeskWidgets {
    pub items: Vec<Placed>,
    pub hover: Option<usize>,
    /// The one the menu is about, and where the menu was opened.
    pub menu: Option<usize>,
    pub at: (f32, f32),
    grab: Option<Grab>,
    screen: Rect,
    scale: f32,
}

const STEP: f32 = 8.0;
const GRIP: f32 = 26.0;

pub fn path() -> std::path::PathBuf {
    leafy_core::paths::config_dir().join("desk-widgets")
}

fn size(kind: Kind) -> ((f32, f32), (f32, f32)) {
    let px = |(w, h): (u8, u8)| (w as f32 * 88.0, h as f32 * 84.0);
    (px(kind.size()), px(kind.min_size()))
}

pub fn parse(s: &str) -> Vec<Placed> {
    s.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let kind = Kind::from_id(f.next()?)?;
            let mut n = || f.next()?.parse::<f32>().ok().filter(|v| v.is_finite());
            Some(Placed { kind, x: n()?, y: n()?, w: n()?, h: n()? })
        })
        .take(40)
        .collect()
}

pub fn serialize(items: &[Placed]) -> String {
    items.iter().map(|p| format!("{} {} {} {} {}\n", p.kind.id(), p.x, p.y, p.w, p.h)).collect()
}

impl DeskWidgets {
    pub fn load() -> Self {
        Self { items: if cfg!(test) { Vec::new() } else { std::fs::read_to_string(path()).map(|s| parse(&s)).unwrap_or_default() }, ..Self::default() }
    }

    fn save(&self) {
        if !cfg!(test) {
            let _ = leafy_core::fsio::save(&path(), serialize(&self.items).as_bytes());
        }
    }

    pub fn set_screen(&mut self, screen: Rect, scale: f32) {
        (self.screen, self.scale) = (screen, scale);
    }

    /// Always all on the screen, also after a smaller one is plugged in.
    pub fn rect(&self, i: usize) -> Rect {
        let (p, s) = (self.items[i], self.scale);
        let (w, h) = ((p.w * s).min(self.screen.w), (p.h * s).min(self.screen.h));
        let x = (self.screen.x + p.x * s).clamp(self.screen.x, self.screen.right() - w);
        let y = (self.screen.y + p.y * s).clamp(self.screen.y, self.screen.bottom() - h);
        Rect::new(x, y, w, h)
    }

    pub fn at_point(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.items.len()).rev().find(|i| self.rect(*i).contains(x, y))
    }

    pub fn is_pressed(&self) -> bool {
        self.grab.is_some()
    }

    pub fn add(&mut self, kind: Kind, x: f32, y: f32) {
        let (w, h) = size(kind).0;
        let s = self.scale.max(0.1);
        self.items.push(Placed { kind, x: snap((x - self.screen.x) / s - w * 0.5).max(0.0), y: snap((y - self.screen.y) / s - h * 0.5).max(0.0), w, h });
        self.save();
    }

    pub fn remove(&mut self, i: usize) {
        if i < self.items.len() {
            self.items.remove(i);
            (self.hover, self.grab) = (None, None);
            self.save();
        }
    }

    /// `true`: the press is a widget's.
    pub fn press(&mut self, x: f32, y: f32) -> bool {
        let Some(i) = self.at_point(x, y) else { return false };
        let r = self.rect(i);
        // As drawn, which may be nearer than what was kept.
        let s = self.scale;
        let from = Placed { x: (r.x - self.screen.x) / s, y: (r.y - self.screen.y) / s, ..self.items[i] };
        let size = x > r.right() - GRIP * s && y > r.bottom() - GRIP * s;
        self.grab = Some(Grab { i, x, y, from, size, moved: false });
        true
    }

    /// `true` when the picture changed.
    pub fn motion(&mut self, x: f32, y: f32, over: bool) -> bool {
        let s = self.scale;
        if let Some(g) = &mut self.grab {
            let (dx, dy) = ((x - g.x) / s, (y - g.y) / s);
            g.moved |= dx.hypot(dy) > 6.0;
            let g = *g;
            let Some(p) = self.items.get_mut(g.i).filter(|_| g.moved) else { return false };
            let was = *p;
            if g.size {
                let min = size(p.kind).1;
                let room = (self.screen.w / s - g.from.x, self.screen.h / s - g.from.y);
                p.w = snap(g.from.w + dx).max(min.0).min(room.0.max(min.0));
                p.h = snap(g.from.h + dy).max(min.1).min(room.1.max(min.1));
            } else {
                p.x = snap(g.from.x + dx).clamp(0.0, (self.screen.w / s - p.w).max(0.0));
                p.y = snap(g.from.y + dy).clamp(0.0, (self.screen.h / s - p.h).max(0.0));
            }
            return *p != was;
        }
        let hover = self.at_point(x, y).filter(|_| !over);
        std::mem::replace(&mut self.hover, hover) != hover
    }

    /// The widget that was tapped, not moved.
    pub fn release(&mut self) -> Option<usize> {
        let g = self.grab.take()?;
        if g.moved {
            self.save();
            return None;
        }
        (g.i < self.items.len()).then_some(g.i)
    }
}

fn snap(v: f32) -> f32 {
    (v / STEP).round() * STEP
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_widget_goes_where_it_is_put() {
        let mut d = DeskWidgets::default();
        d.set_screen(Rect::new(0.0, 0.0, 1600.0, 1000.0), 1.0);
        d.add(Kind::Clock, 400.0, 300.0);
        let r = d.rect(0);
        assert!(r.contains(400.0, 300.0));
        // A tap is a tap; a drag moves it and stops at the edge.
        assert!(d.press(400.0, 300.0));
        assert_eq!(d.release(), Some(0));
        d.press(400.0, 300.0);
        assert!(d.motion(5000.0, 340.0, false));
        assert_eq!(d.release(), None);
        assert_eq!(d.rect(0).right(), 1600.0);
        // The corner makes it smaller, never too small.
        let r = d.rect(0);
        d.press(r.right() - 3.0, r.bottom() - 3.0);
        d.motion(0.0, 0.0, false);
        d.release();
        assert_eq!((d.items[0].w, d.items[0].h), size(Kind::Clock).1);
        assert_eq!(parse(&serialize(&d.items)), d.items);
        // On a small screen it is still all there.
        d.set_screen(Rect::new(0.0, 0.0, 500.0, 400.0), 1.0);
        assert!(d.rect(0).right() <= 500.0);
        assert!(!d.press(1.0, 399.0));
        d.remove(0);
        assert!(d.items.is_empty());
    }
}
