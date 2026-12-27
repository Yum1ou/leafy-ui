//! Folders of the tablet's home screen: small as an icon, or enlarged over
//! several cells with apps that start at a tap (Nothing OS), in a few styles
//! (one is the iOS App Library's). This is their look; `home` moves them.

use leafy_core::{i18n::t, theme::Theme, Color};
use leafy_render::{
    scene::Scene,
    text::{TextEngine, TextQuad},
    Rect,
};

use crate::{apps::AppIndex, iconcache::IconCache};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    /// Even rows.
    #[default]
    Grid,
    /// A few large ones and a corner with the rest (the App Library).
    Category,
    /// The first one large.
    First,
    /// Round, the first in the middle.
    Ring,
}

impl Style {
    pub const ALL: [Style; 4] = [Style::Grid, Style::Category, Style::First, Style::Ring];

    pub fn id(self) -> &'static str {
        match self {
            Style::Grid => "grid",
            Style::Category => "category",
            Style::First => "first",
            Style::Ring => "ring",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Style::Grid => t("Grid"),
            Style::Category => t("Category"),
            Style::First => t("First large"),
            Style::Ring => t("Ring"),
        }
    }

    pub fn parse(s: &str) -> Style {
        Style::ALL.into_iter().find(|v| v.id() == s).unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    pub name: String,
    pub style: Style,
    /// Desktop ids.
    pub apps: Vec<String>,
}

/// What a place in a folder's tile holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    App(usize),
    /// Everything from this one on, small.
    More(usize),
}

fn grid(r: Rect, cols: usize, rows: usize, fill: f32) -> impl Fn(usize) -> Rect {
    let (cw, ch) = (r.w / cols as f32, r.h / rows as f32);
    let d = cw.min(ch) * fill;
    move |i| {
        let (c, y) = (i % cols, i / cols);
        Rect::new(r.x + c as f32 * cw + (cw - d) * 0.5, r.y + y as f32 * ch + (ch - d) * 0.5, d, d)
    }
}

pub fn radius(r: Rect, style: Style) -> f32 {
    let side = r.w.min(r.h);
    if style == Style::Ring { side * 0.5 } else { side * 0.24 }
}

/// Where the apps of a tile over `span` cells are drawn.
pub fn slots(style: Style, r: Rect, span: (u8, u8), n: usize) -> Vec<(Rect, Slot)> {
    let small = span == (1, 1);
    let pad = r.w.min(r.h) * if small { 0.15 } else { 0.06 };
    let inner = Rect::new(r.x + pad, r.y + pad, r.w - 2.0 * pad, r.h - 2.0 * pad);
    let places: Vec<Rect> = match style {
        Style::Ring => {
            let around = if small { 6 } else { (4 + 2 * span.0.max(span.1) as usize).min(9) }.min(n.saturating_sub(1).max(1));
            let side = r.w.min(r.h);
            let d = side * if small { 0.22 } else { 0.21 };
            let mid = side * if small { 0.28 } else { 0.32 };
            let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            let (rx, ry) = (r.w * 0.5 - d * 0.5 - side * 0.07, r.h * 0.5 - d * 0.5 - side * 0.07);
            // Even steps along the line, not of the angle: it may be wide.
            let at = |k: usize| {
                let a = k as f32 / 256.0 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                (cx + a.cos() * rx, cy + a.sin() * ry)
            };
            let mut way = vec![0.0f32];
            for k in 1..=256 {
                let (a, b) = (at(k - 1), at(k));
                way.push(way[k - 1] + (a.0 - b.0).hypot(a.1 - b.1));
            }
            let ring = (0..around).map(|i| {
                let (x, y) = at(way.partition_point(|w| *w < way[256] * i as f32 / around as f32));
                Rect::new(x - d * 0.5, y - d * 0.5, d, d)
            });
            std::iter::once(Rect::new(cx - mid * 0.5, cy - mid * 0.5, mid, mid)).chain(ring).collect()
        }
        Style::First => {
            let (cols, rows) = if small { (3, 3) } else { (span.0 as usize + 1, span.1 as usize + 1) };
            let at = grid(inner, cols, rows, 0.84);
            let (a, b) = (at(0), at(cols + 1));
            let big = Rect::new(a.x, a.y, b.right() - a.x, b.bottom() - a.y);
            let side = big.w.min(big.h);
            let big = Rect::new(big.x + (big.w - side) * 0.5, big.y + (big.h - side) * 0.5, side, side);
            std::iter::once(big).chain((0..cols * rows).filter(|i| i % cols > 1 || i / cols > 1).map(at)).collect()
        }
        _ => {
            let (cols, rows) = match (style, small) {
                (Style::Category, true) => (2, 2),
                (_, true) if n <= 4 => (2, 2),
                (_, true) => (3, 3),
                (Style::Category, false) => (span.0.max(2) as usize, span.1.max(2) as usize),
                _ => (span.0 as usize + 1, span.1 as usize + 1),
            };
            (0..cols * rows).map(grid(inner, cols, rows, if small { 0.86 } else { 0.8 })).collect()
        }
    };
    let last = places.len() - 1;
    places.into_iter().enumerate().take(n).map(|(i, r)| (r, if i == last && n > last + 1 { Slot::More(i) } else { Slot::App(i) })).collect()
}

/// What draws a folder.
pub struct Pen<'a> {
    pub apps: &'a AppIndex,
    pub icons: &'a mut IconCache,
    pub theme: &'a Theme,
    pub text: &'a mut TextEngine,
    pub quads: &'a mut Vec<TextQuad>,
    pub scene: &'a mut Scene,
    pub scale: f32,
}

impl Pen<'_> {
    pub fn app(&mut self, r: Rect, id: &str) {
        if let Some(app) = self.apps.entries.iter().find(|e| e.id == id) {
            crate::shell::paint_app_icon(r, app, self.icons, self.theme, self.text, self.scene);
        }
    }

    pub fn words(&mut self, s: &str, px: f32, r: Rect, color: Color) {
        let s = self.text.fit(s, crate::fonts::MEDIUM, px, r.w);
        let w = self.text.measure(&s, crate::fonts::MEDIUM, px);
        self.quads.clear();
        self.text.layout(&s, crate::fonts::MEDIUM, px, r.x + (r.w - w) * 0.5, r.y + r.h * 0.5 + px * 0.36, color, self.quads);
        self.scene.push_text(self.quads, None);
    }

    /// The tile on the home screen.
    pub fn tile(&mut self, f: &Folder, r: Rect, span: (u8, u8), pressed: Option<Slot>, on: &crate::homewidgets::Ctx) {
        // What widgets stand on.
        crate::homewidgets::card(self.scene, r, radius(r, f.style), on, self.theme);
        for (r, slot) in slots(f.style, r, span, f.apps.len()) {
            let r = if pressed == Some(slot) { Rect::new(r.x + r.w * 0.05, r.y + r.h * 0.05, r.w * 0.9, r.h * 0.9) } else { r };
            match slot {
                Slot::App(i) => self.app(r, &f.apps[i]),
                Slot::More(from) => {
                    let at = grid(r, 2, 2, 0.88);
                    for (k, id) in f.apps[from..].iter().take(4).enumerate() {
                        self.app(at(k), id);
                    }
                }
            }
        }
    }
}

/// The open folder.
#[derive(Clone, Debug)]
pub struct Panel {
    pub rect: Rect,
    pub name: Rect,
    pub apps: Vec<Rect>,
    pub styles: Vec<(Rect, Style)>,
    pub sizes: Vec<(Rect, (u8, u8))>,
}

pub const SIZES: [(u8, u8); 5] = [(1, 1), (2, 1), (2, 2), (3, 2), (3, 3)];

impl Panel {
    /// In the middle of `area`; at its top while the keyboard is up.
    /// `edit`: with its styles and sizes.
    pub fn at(area: Rect, n: usize, scale: f32, top: bool, edit: bool) -> Panel {
        let s = scale;
        let cols = if n > 20 { (n.div_ceil(4)).min(8) } else { 4 };
        let rows = n.div_ceil(cols).max(1);
        let w = (cols as f32 * 116.0 * s + 32.0 * s).max(496.0 * s).min(area.w);
        let (head, foot) = (64.0 * s, if edit { 116.0 } else { 12.0 } * s);
        let ch = (108.0 * s).min((area.h - head - foot) / rows as f32).max(40.0 * s);
        let h = head + rows as f32 * ch + foot;
        let rect = Rect::new(area.x + (area.w - w) * 0.5, if top { area.y } else { area.y + ((area.h - h) * 0.5).max(0.0) }, w, h);
        let pad = 16.0 * s;
        let cw = (w - 2.0 * pad) / cols as f32;
        let row = |y: f32, k: usize| {
            let gap = 6.0 * s;
            let bw = (w - 2.0 * pad - gap * (k as f32 - 1.0)) / k as f32;
            move |i: usize| Rect::new(rect.x + pad + i as f32 * (bw + gap), y, bw, 40.0 * s)
        };
        let (a, b) = (row(rect.bottom() - 104.0 * s, Style::ALL.len()), row(rect.bottom() - 56.0 * s, SIZES.len()));
        Panel {
            rect,
            name: Rect::new(rect.x + pad, rect.y + 12.0 * s, w - 2.0 * pad, 44.0 * s),
            apps: (0..n).map(|i| Rect::new(rect.x + pad + (i % cols) as f32 * cw, rect.y + head + (i / cols) as f32 * ch, cw, ch)).collect(),
            styles: Style::ALL.into_iter().filter(|_| edit).enumerate().map(|(i, v)| (a(i), v)).collect(),
            sizes: SIZES.into_iter().filter(|_| edit).enumerate().map(|(i, v)| (b(i), v)).collect(),
        }
    }

    /// `t`: how far it is open; `from`: the tile it grows out of.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, pen: &mut Pen, f: &Folder, span: (u8, u8), draft: Option<&str>, held: Option<usize>, labels: bool, t: f32, from: Rect) {
        let s = pen.scale;
        let roles = pen.theme.roles.clone();
        let start = pen.scene.cmds.len();
        pen.scene.push_glass(self.rect, 32.0 * s, pen.theme.panel_glass(roles.container, 0.96));
        if let Some(d) = draft {
            pen.scene.push_solid(self.name, self.name.h * 0.3, roles.container_highest);
            pen.words(&format!("{d}|"), 18.0 * s, self.name, roles.on_surface);
        } else {
            pen.words(&f.name, 18.0 * s, self.name, roles.on_surface);
        }
        for (i, (cell, id)) in self.apps.iter().zip(&f.apps).enumerate() {
            let label = if labels { 24.0 * s } else { 0.0 };
            let d = (60.0 * s).min(cell.h - label - 8.0 * s).min(cell.w - 8.0 * s) * if held == Some(i) { 0.9 } else { 1.0 };
            let r = Rect::new(cell.x + (cell.w - d) * 0.5, cell.y + (cell.h - label - d) * 0.5, d, d);
            pen.app(r, id);
            if labels {
                let name = pen.apps.entries.iter().find(|e| e.id == *id).map_or("", |e| e.name.as_str());
                pen.words(name, 13.0 * s, Rect::new(cell.x + 4.0 * s, cell.bottom() - label - 2.0 * s, cell.w - 8.0 * s, label), roles.on_surface);
            }
        }
        let chips = self.styles.iter().map(|(r, v)| (*r, v.label().to_string(), *v == f.style));
        let chips: Vec<_> = chips.chain(self.sizes.iter().map(|(r, v)| (*r, format!("{}×{}", v.0, v.1), *v == span))).collect();
        for (r, name, on) in chips {
            let (bg, fg) = if on { (roles.primary, roles.on_primary) } else { (roles.container_highest, roles.on_surface) };
            crate::pane(pen.scene, pen.theme, r, leafy_render::scene::Corners::uniform(r.h * if on { 0.3 } else { 0.5 }), bg);
            pen.words(&name, 13.5 * s, Rect::new(r.x + 5.0 * s, r.y, r.w - 10.0 * s, r.h), fg);
        }
        if t < 0.999 {
            pen.scene.fade_from(start, t.max(0.01));
            pen.scene.transform_from(start, (from.x + from.w * 0.5, from.y + from.h * 0.5), 0.6 + 0.4 * t, 0.0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_keeps_its_icons_inside_and_apart() {
        for style in Style::ALL {
            for span in SIZES {
                for n in 1..30 {
                    let r = Rect::new(10.0, 20.0, 112.0 * span.0 as f32 - 50.0, 116.0 * span.1 as f32 - 50.0);
                    let all = slots(style, r, span, n);
                    let shown = all.iter().filter(|s| matches!(s.1, Slot::App(_))).count();
                    assert!(shown == n || matches!(all.last(), Some((_, Slot::More(k))) if *k == shown), "{style:?} {span:?} {n}: nothing is lost");
                    for (i, (a, _)) in all.iter().enumerate() {
                        assert!(a.w > 4.0 && a.x >= r.x && a.y >= r.y && a.right() <= r.right() && a.bottom() <= r.bottom(), "{style:?} {span:?} {n}: {a:?}");
                        for (b, _) in &all[i + 1..] {
                            // (Icons are round.)
                            let gap = (a.x + a.w * 0.5 - b.x - b.w * 0.5).hypot(a.y + a.h * 0.5 - b.y - b.h * 0.5) - (a.w + b.w) * 0.5;
                            assert!(gap > -1.0, "{style:?} {span:?} {n}: {a:?} {b:?}");
                        }
                    }
                }
            }
        }
    }
}
