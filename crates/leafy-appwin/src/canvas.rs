//! Shapes: what Slides and the vector editor are made of. How they look
//! (drawn by our own small rasteriser, letters too), and their PDF.

use crate::docs::{Doc, Pages};
use crate::kit;
use crate::office::{self, Face};
use crate::pdfout::{FontKey, Pdf, Seg, Ttf};
use leafy_core::Color;
use leafy_render::{png::Image, TextEngine};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

pub type P = (f32, f32);

/// Turning and moving: `[a, b, c, d, e, f]` as in SVG.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct M(pub [f32; 6]);

impl M {
    pub const NONE: M = M([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    pub fn at(&self, (x, y): P) -> P {
        let m = self.0;
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }
    /// First `o`, then this.
    pub fn after(&self, o: M) -> M {
        let (m, k) = (self.0, o.0);
        M([m[0] * k[0] + m[2] * k[1], m[1] * k[0] + m[3] * k[1], m[0] * k[2] + m[2] * k[3], m[1] * k[2] + m[3] * k[3], m[0] * k[4] + m[2] * k[5] + m[4], m[1] * k[4] + m[3] * k[5] + m[5]])
    }
    pub fn scale(x: f32, y: f32) -> M {
        M([x, 0.0, 0.0, y, 0.0, 0.0])
    }
    pub fn shift(x: f32, y: f32) -> M {
        M([1.0, 0.0, 0.0, 1.0, x, y])
    }
    pub fn turn(deg: f32, (x, y): P) -> M {
        let (s, c) = deg.to_radians().sin_cos();
        M([c, s, -s, c, x - c * x + s * y, y - s * x - c * y])
    }
    /// How much bigger things get.
    pub fn size(&self) -> f32 {
        (self.0[0] * self.0[3] - self.0[1] * self.0[2]).abs().sqrt()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// How round its corners are: part of the shorter side, up to a half.
    Rect(f32),
    Ellipse,
    Triangle,
    /// Points, and how deep it is cut.
    Star(u8, f32),
    Arrow,
    /// From the top left to the bottom right corner; `true`: with a head.
    /// Which way: `(flip x, flip y)`.
    Line(bool, bool, bool),
    /// In parts of the box, 0…1.
    Path(Vec<Seg>),
    Picture(Pixels),
}

/// The bytes of a picture's file.
#[derive(Clone, Debug)]
pub struct Pixels(pub Arc<Vec<u8>>);

impl PartialEq for Pixels {
    fn eq(&self, o: &Pixels) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fill {
    pub a: Color,
    /// Goes over into this one.
    pub b: Option<Color>,
    /// Degrees: 0 to the right, 90 down.
    pub angle: f32,
}

impl From<Color> for Fill {
    fn from(a: Color) -> Fill {
        Fill { a, b: None, angle: 90.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub form: Form,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub turn: f32,
    pub fill: Option<Fill>,
    pub line: Option<Color>,
    pub thick: f32,
    /// Words inside.
    pub text: Option<Doc>,
    /// Where they stand: 0 top, 1 middle, 2 bottom.
    pub anchor: u8,
    /// Shapes with the same number move together.
    pub group: u32,
    /// Where its rings overlap is a hole.
    pub even: bool,
}

impl Default for Shape {
    fn default() -> Self {
        Shape { form: Form::Rect(0.0), x: 0.0, y: 0.0, w: 100.0, h: 100.0, turn: 0.0, fill: None, line: None, thick: 1.0, text: None, anchor: 0, group: 0, even: false }
    }
}

/// A slide or a drawing.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Page {
    pub shapes: Vec<Rc<Shape>>,
    pub back: Option<Fill>,
    pub sheet: Option<Sheet>,
}

/// A PDF's page underneath: which, and turned by how much.
#[derive(Clone, Debug)]
pub struct Sheet {
    pub from: Rc<crate::pdfin::Source>,
    pub n: usize,
    pub turn: i32,
}

impl PartialEq for Sheet {
    fn eq(&self, o: &Sheet) -> bool {
        Rc::ptr_eq(&self.from, &o.from) && (self.n, self.turn) == (o.n, o.turn)
    }
}

impl Sheet {
    pub fn size(&self) -> P {
        let s = self.from.sizes[self.n];
        if self.turn % 180 == 0 { s } else { (s.1, s.0) }
    }

    /// From its picture (0…1) to the page as it is seen.
    pub fn matrix(&self) -> M {
        let (w, h) = self.size();
        M(match self.turn.rem_euclid(360) {
            90 => [0.0, h, -w, 0.0, w, 0.0],
            180 => [-w, 0.0, 0.0, -h, w, h],
            270 => [0.0, -h, w, 0.0, 0.0, h],
            _ => [w, 0.0, 0.0, h, 0.0, 0.0],
        })
    }
}

impl Page {
    /// What words without a colour of their own are written in.
    pub fn ink(&self) -> Color {
        if self.back.is_some_and(|f| f.b.map_or(f.a, |b| mix(f.a, b, 0.5)).luminance() < 0.4) { Color::rgb(245, 245, 250) } else { Color::rgb(24, 24, 28) }
    }
}

pub const PAD: f32 = 7.2;

fn ring(points: &[P]) -> Vec<Seg> {
    let mut v: Vec<Seg> = points.iter().enumerate().map(|(i, p)| if i == 0 { Seg::Move(p.0, p.1) } else { Seg::Line(p.0, p.1) }).collect();
    v.push(Seg::Close);
    v
}

/// The same path elsewhere.
pub fn moved(segs: &[Seg], m: M) -> Vec<Seg> {
    segs.iter()
        .map(|s| match *s {
            Seg::Move(x, y) => { let p = m.at((x, y)); Seg::Move(p.0, p.1) }
            Seg::Line(x, y) => { let p = m.at((x, y)); Seg::Line(p.0, p.1) }
            Seg::Curve(a, b, c, d, x, y) => { let (p, q, r) = (m.at((a, b)), m.at((c, d)), m.at((x, y))); Seg::Curve(p.0, p.1, q.0, q.1, r.0, r.1) }
            Seg::Close => Seg::Close,
        })
        .collect()
}

impl Shape {
    pub fn mid(&self) -> P {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
    pub fn matrix(&self) -> M {
        if self.turn == 0.0 { M::NONE } else { M::turn(self.turn, self.mid()) }
    }
    pub fn is_line(&self) -> bool {
        matches!(self.form, Form::Line(..))
    }
    /// The ends of a line.
    pub fn ends(&self) -> (P, P) {
        let (fx, fy) = if let Form::Line(_, x, y) = self.form { (x, y) } else { (false, false) };
        let (l, r, t, b) = (self.x, self.x + self.w, self.y, self.y + self.h);
        ((if fx { r } else { l }, if fy { b } else { t }), (if fx { l } else { r }, if fy { t } else { b }))
    }
    pub fn set_ends(&mut self, a: P, b: P) {
        if let Form::Line(_, x, y) = &mut self.form {
            (*x, *y) = (b.0 < a.0, b.1 < a.1);
        }
        (self.x, self.y, self.w, self.h) = (a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs());
    }

    /// Its edge, not turned.
    pub fn outline(&self) -> Vec<Seg> {
        let (x, y, w, h) = (self.x, self.y, self.w, self.h);
        let at = |u: f32, v: f32| (x + w * u, y + h * v);
        const K: f32 = 0.552_285;
        match &self.form {
            Form::Rect(r) if *r > 0.0 && w > 0.0 && h > 0.0 => {
                let r = r.min(0.5) * w.min(h);
                let k = r * (1.0 - K);
                let (r1, b1) = (x + w, y + h);
                vec![
                    Seg::Move(x + r, y),
                    Seg::Line(r1 - r, y),
                    Seg::Curve(r1 - k, y, r1, y + k, r1, y + r),
                    Seg::Line(r1, b1 - r),
                    Seg::Curve(r1, b1 - k, r1 - k, b1, r1 - r, b1),
                    Seg::Line(x + r, b1),
                    Seg::Curve(x + k, b1, x, b1 - k, x, b1 - r),
                    Seg::Line(x, y + r),
                    Seg::Curve(x, y + k, x + k, y, x + r, y),
                    Seg::Close,
                ]
            }
            Form::Rect(_) | Form::Picture(_) => ring(&[at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)]),
            Form::Ellipse => {
                let c = |a: f32, b: f32, c: f32, d: f32, e: f32, f: f32| { let (p, q, r) = (at(a, b), at(c, d), at(e, f)); Seg::Curve(p.0, p.1, q.0, q.1, r.0, r.1) };
                let k = K * 0.5;
                let m = at(0.5, 0.0);
                vec![Seg::Move(m.0, m.1), c(0.5 + k, 0.0, 1.0, 0.5 - k, 1.0, 0.5), c(1.0, 0.5 + k, 0.5 + k, 1.0, 0.5, 1.0), c(0.5 - k, 1.0, 0.0, 0.5 + k, 0.0, 0.5), c(0.0, 0.5 - k, 0.5 - k, 0.0, 0.5, 0.0), Seg::Close]
            }
            Form::Triangle => ring(&[at(0.5, 0.0), at(1.0, 1.0), at(0.0, 1.0)]),
            Form::Star(n, deep) => {
                let n = (*n).max(3) as usize;
                ring(&(0..n * 2).map(|i| { let (s, c) = (i as f32 * std::f32::consts::PI / n as f32).sin_cos(); let r = if i % 2 == 0 { 0.5 } else { 0.5 * deep }; at(0.5 + s * r, 0.5 - c * r) }).collect::<Vec<_>>())
            }
            Form::Arrow => {
                // The head is as long as the arrow is high, up to a half.
                let k = 1.0 - (h * 0.6 / w.max(0.01)).min(0.5);
                ring(&[at(0.0, 0.25), at(k, 0.25), at(k, 0.0), at(1.0, 0.5), at(k, 1.0), at(k, 0.75), at(0.0, 0.75)])
            }
            Form::Line(head, ..) => {
                let (a, b) = self.ends();
                let mut v = vec![Seg::Move(a.0, a.1), Seg::Line(b.0, b.1)];
                if *head {
                    let long = (b.0 - a.0).hypot(b.1 - a.1).max(0.01);
                    let (ux, uy) = ((b.0 - a.0) / long, (b.1 - a.1) / long);
                    let k = (self.thick * 4.0 + 4.0).min(long * 0.6);
                    let wing = |s: f32| (b.0 - ux * k - uy * k * 0.6 * s, b.1 - uy * k + ux * k * 0.6 * s);
                    let (p, q) = (wing(1.0), wing(-1.0));
                    v.extend([Seg::Move(p.0, p.1), Seg::Line(b.0, b.1), Seg::Line(q.0, q.1)]);
                }
                v
            }
            Form::Path(s) => moved(s, M([w, 0.0, 0.0, h, x, y])),
        }
    }

    /// A path from points of the page.
    pub fn from_path(segs: &[Seg]) -> Shape {
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in flat(segs, M::NONE, 1.0).iter().flat_map(|q| q.0.iter()) {
            (l, t, r, b) = (l.min(p.0), t.min(p.1), r.max(p.0), b.max(p.1));
        }
        if l > r {
            (l, t, r, b) = (0.0, 0.0, 1.0, 1.0);
        }
        let (w, h) = ((r - l).max(0.01), (b - t).max(0.01));
        Shape { form: Form::Path(moved(segs, M([1.0 / w, 0.0, 0.0, 1.0 / h, -l / w, -t / h]))), x: l, y: t, w, h, ..Shape::default() }
    }

    /// The box around it, turned as it is.
    pub fn bounds(&self) -> (f32, f32, f32, f32) {
        let m = self.matrix();
        let c = [(self.x, self.y), (self.x + self.w, self.y), (self.x + self.w, self.y + self.h), (self.x, self.y + self.h)].map(|p| m.at(p));
        let f = |g: fn(f32, f32) -> f32, i: usize| c.iter().map(|p| if i == 0 { p.0 } else { p.1 }).reduce(g).unwrap_or(0.0);
        (f(f32::min, 0), f(f32::min, 1), f(f32::max, 0), f(f32::max, 1))
    }

    /// Does a click at `p` take it? `near`: how far beside still counts.
    pub fn hit(&self, p: P, near: f32) -> bool {
        let q = M::turn(-self.turn, self.mid()).at(p);
        let full = self.fill.is_some() || matches!(self.form, Form::Picture(_)) || self.text.as_ref().is_some_and(|t| t.end() != (0, 0));
        if full && !matches!(self.form, Form::Path(_) | Form::Line(..)) {
            return (self.x - near..self.x + self.w + near).contains(&q.0) && (self.y - near..self.y + self.h + near).contains(&q.1);
        }
        let lines = flat(&self.outline(), M::NONE, 1.0);
        let reach = near + self.thick * 0.5;
        let close = lines.iter().any(|(l, _)| l.windows(2).any(|s| far(q, s[0], s[1]) <= reach));
        close || (self.fill.is_some() && inside(&lines, q))
    }

    /// The words as pages: one endless one as wide as the shape.
    pub fn pages(&self, text: &mut TextEngine) -> Option<(Doc, Pages, f32)> {
        let mut d = self.text.clone()?;
        d.size = (self.w.max(20.0), 1.0e6);
        d.margin = [PAD, PAD * 0.5, PAD, PAD * 0.5];
        let p = Pages::new(&d, text, Pages::default());
        let high = p.lines.last().map_or(0.0, |l| l.y + l.line().h) + PAD * 0.5;
        let dy = match self.anchor { 0 => 0.0, 1 => (self.h - high) * 0.5, _ => self.h - high };
        Some((d, p, dy))
    }
}

fn far(p: P, a: P, b: P) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let k = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy).max(1e-9)).clamp(0.0, 1.0);
    (p.0 - a.0 - k * dx).hypot(p.1 - a.1 - k * dy)
}

fn inside(lines: &[(Vec<P>, bool)], p: P) -> bool {
    let mut n = 0;
    for (l, _) in lines {
        for i in 0..l.len() {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            if (a.1 <= p.1) != (b.1 <= p.1) && p.0 < a.0 + (p.1 - a.1) / (b.1 - a.1) * (b.0 - a.0) {
                n += if b.1 > a.1 { 1 } else { -1 };
            }
        }
    }
    n != 0
}

// ---------------------------------------------------------------- pixels

/// Straight lines instead of curves; `true`: closed. `m` first; `fine`:
/// pixels in one unit after it.
pub fn flat(segs: &[Seg], m: M, fine: f32) -> Vec<(Vec<P>, bool)> {
    let mut out: Vec<(Vec<P>, bool)> = Vec::new();
    for s in segs {
        match *s {
            Seg::Move(x, y) => out.push((vec![m.at((x, y))], false)),
            Seg::Line(x, y) => if let Some(l) = out.last_mut() { l.0.push(m.at((x, y))) },
            Seg::Curve(a, b, c, d, x, y) => {
                let Some(l) = out.last_mut() else { continue };
                let (p0, p1, p2, p3) = (l.0[l.0.len() - 1], m.at((a, b)), m.at((c, d)), m.at((x, y)));
                let long = (p1.0 - p0.0).hypot(p1.1 - p0.1) + (p2.0 - p1.0).hypot(p2.1 - p1.1) + (p3.0 - p2.0).hypot(p3.1 - p2.1);
                let n = ((long * fine).sqrt() * 2.0).ceil().clamp(2.0, 200.0) as usize;
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    let u = 1.0 - t;
                    let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    l.0.push((k[0] * p0.0 + k[1] * p1.0 + k[2] * p2.0 + k[3] * p3.0, k[0] * p0.1 + k[1] * p1.1 + k[2] * p2.1 + k[3] * p3.1));
                }
            }
            Seg::Close => if let Some(l) = out.last_mut() {
                l.1 = true;
                // What follows goes on from the start.
                let first = l.0[0];
                out.push((vec![first], false));
            },
        }
    }
    out.retain(|l| l.0.len() > 1);
    out
}

/// A picture being drawn.
pub struct Paper {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Paper {
    pub fn new(w: usize, h: usize, c: Color) -> Paper {
        Paper { w, h, px: [c.r, c.g, c.b, c.a].repeat(w * h) }
    }

    /// Fills rings; `even`: where they overlap is a hole.
    pub fn fill(&mut self, rings: &[Vec<P>], even: bool, ink: impl Fn(f32, f32) -> Color) {
        let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for p in rings.iter().flatten() {
            if !p.0.is_finite() || !p.1.is_finite() {
                return;
            }
            (l, t, r, b) = (l.min(p.0), t.min(p.1), r.max(p.0), b.max(p.1));
        }
        let (x0, y0) = (l.floor().max(0.0) as usize, t.floor().max(0.0) as usize);
        let (x1, y1) = ((r.ceil().max(0.0) as usize).min(self.w), (b.ceil().max(0.0) as usize).min(self.h));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        // How much each edge covers to its right, summed up along the row.
        let wide = w + 2;
        let mut sum = vec![0f32; wide * h];
        for ring in rings {
            for i in 0..ring.len() {
                let (mut p, mut q) = (ring[i], ring[(i + 1) % ring.len()]);
                if p.1 == q.1 {
                    continue;
                }
                let dir = if p.1 < q.1 { 1.0 } else { std::mem::swap(&mut p, &mut q); -1.0 };
                let slope = (q.0 - p.0) / (q.1 - p.1);
                let (top, end) = (p.1.max(y0 as f32), q.1.min(y1 as f32));
                if top >= end {
                    continue;
                }
                let mut y = top;
                let mut row = top as usize;
                while y < end {
                    let next = ((row + 1) as f32).min(end);
                    let dy = next - y;
                    let line = &mut sum[(row - y0) * wide..(row - y0 + 1) * wide];
                    let xa = (p.0 + (y - p.1) * slope - x0 as f32).clamp(0.0, w as f32);
                    let xb = (p.0 + (next - p.1) * slope - x0 as f32).clamp(0.0, w as f32);
                    let (a, b) = if xa < xb { (xa, xb) } else { (xb, xa) };
                    let d = dir * dy;
                    let (ia, ib) = (a as usize, b.ceil() as usize);
                    if ib <= ia + 1 {
                        let m = (a + b) * 0.5 - ia as f32;
                        line[ia] += d * (1.0 - m);
                        line[ia + 1] += d * m;
                    } else {
                        // Over several pixels.
                        let s = 1.0 / (b - a);
                        let fa = 1.0 - (a - ia as f32);
                        let first = 0.5 * s * fa * fa;
                        let fb = b - ib as f32 + 1.0;
                        let last = 0.5 * s * fb * fb;
                        line[ia] += d * first;
                        if ib == ia + 2 {
                            line[ia + 1] += d * (1.0 - first - last);
                        } else {
                            let second = s * (1.5 - (a - ia as f32));
                            line[ia + 1] += d * (second - first);
                            for v in &mut line[ia + 2..ib - 1] {
                                *v += d * s;
                            }
                            let before = second + (ib - ia - 3) as f32 * s;
                            line[ib - 1] += d * (1.0 - before - last);
                        }
                        line[ib] += d * last;
                    }
                    y = next;
                    row += 1;
                }
            }
        }
        for row in 0..h {
            let mut v = 0.0;
            for x in 0..w {
                v += sum[row * wide + x];
                let mut k = v.abs();
                if even {
                    k %= 2.0;
                    k = if k > 1.0 { 2.0 - k } else { k };
                }
                if k > 0.004 {
                    let i = ((y0 + row) * self.w + x0 + x) * 4;
                    kit::over(&mut self.px[i..i + 4], ink((x0 + x) as f32 + 0.5, (y0 + row) as f32 + 0.5), k.min(1.0));
                }
            }
        }
    }

    /// Lines `thick` wide with round ends.
    pub fn stroke(&mut self, lines: &[(Vec<P>, bool)], thick: f32, c: Color) {
        let r = (thick * 0.5).max(0.35);
        let mut rings = Vec::new();
        let n = ((r * 5.0).sqrt() * 2.0).ceil().clamp(6.0, 48.0) as usize;
        for (l, closed) in lines {
            let count = if *closed { l.len() } else { l.len() - 1 };
            for i in 0..count {
                let (a, b) = (l[i], l[(i + 1) % l.len()]);
                let long = (b.0 - a.0).hypot(b.1 - a.1);
                if long > 1e-4 {
                    let (nx, ny) = (-(b.1 - a.1) / long * r, (b.0 - a.0) / long * r);
                    // Always the same way round, so that they add up.
                    rings.push(vec![(a.0 - nx, a.1 - ny), (b.0 - nx, b.1 - ny), (b.0 + nx, b.1 + ny), (a.0 + nx, a.1 + ny)]);
                }
            }
            if r > 0.6 {
                rings.extend(l.iter().map(|p| (0..n).map(|k| { let (s, c) = (k as f32 * std::f32::consts::TAU / n as f32).sin_cos(); (p.0 + c * r, p.1 + s * r) }).collect::<Vec<P>>()));
            }
        }
        self.fill(&rings, false, |_, _| c);
    }

    /// A picture in the box of `m` (0…1).
    pub fn image(&mut self, i: &Image, m: M) {
        let k = m.0;
        let det = k[0] * k[3] - k[1] * k[2];
        if det.abs() < 1e-6 || i.width == 0 || i.height == 0 {
            return;
        }
        let ring = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|p| m.at(p)).to_vec();
        let (w, h) = (i.width as f32, i.height as f32);
        // Made smaller: the mean of what falls into one pixel.
        let step = ((w * h / det.abs()).sqrt() * 0.5).max(0.5);
        let taps = (step.ceil() as i32).clamp(1, 4);
        let px = |x: f32, y: f32| {
            let (x, y) = (x.clamp(0.0, w - 1.0), y.clamp(0.0, h - 1.0));
            let at = |x: usize, y: usize| { let o = (y.min(i.height as usize - 1) * i.width as usize + x.min(i.width as usize - 1)) * 4; [i.rgba[o], i.rgba[o + 1], i.rgba[o + 2], i.rgba[o + 3]].map(f32::from) };
            let (ix, iy, fx, fy) = (x as usize, y as usize, x.fract(), y.fract());
            let (a, b, c, d) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
            std::array::from_fn::<f32, 4, _>(|k| (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy)
        };
        self.fill(&[ring], false, |x, y| {
            let (dx, dy) = (x - k[4], y - k[5]);
            let (u, v) = ((k[3] * dx - k[2] * dy) / det * w - 0.5, (k[0] * dy - k[1] * dx) / det * h - 0.5);
            let mut c = [0f32; 4];
            for ty in 0..taps {
                for tx in 0..taps {
                    let o = |t: i32| (t as f32 + 0.5) / taps as f32 * 2.0 * step - step;
                    let q = if taps == 1 { px(u, v) } else { px(u + o(tx), v + o(ty)) };
                    for (a, b) in c.iter_mut().zip([q[0] * q[3], q[1] * q[3], q[2] * q[3], q[3]]) {
                        *a += b;
                    }
                }
            }
            let a = c[3].max(1e-3);
            Color::rgba((c[0] / a) as u8, (c[1] / a) as u8, (c[2] / a) as u8, (c[3] / (taps * taps) as f32) as u8)
        });
    }

    pub fn done(self) -> Image {
        Image { width: self.w as u32, height: self.h as u32, rgba: self.px }
    }
}

type Letter = Rc<(Vec<Seg>, f32)>;

/// Letters as curves, and pictures out of their files.
#[derive(Default)]
pub struct Store {
    fonts: RefCell<HashMap<FontKey, Rc<Ttf>>>,
    letters: RefCell<HashMap<(FontKey, char), Letter>>,
    pics: RefCell<HashMap<*const Vec<u8>, (Pixels, Option<Arc<Image>>)>>,
}

/// Where the caret is, and what is selected, in the shape being written in.
pub struct Mark {
    pub from: (usize, usize),
    pub to: (usize, usize),
    pub caret: (usize, usize),
    pub color: Color,
}

impl Store {
    fn font(&self, key: FontKey) -> Rc<Ttf> {
        self.fonts
            .borrow_mut()
            .entry(key)
            .or_insert_with(|| {
                let own: &[u8] = if key.1 { include_bytes!("../../../assets/fonts/GoogleSans-Bold.ttf") } else { include_bytes!("../../../assets/fonts/GoogleSans-Regular.ttf") };
                let file = office::font_path(key.0, key.1, key.2).and_then(|p| std::fs::read(p).ok()).and_then(Ttf::new);
                Rc::new(file.or_else(|| Ttf::new(own.to_vec())).unwrap_or_else(|| unreachable!("our own font")))
            })
            .clone()
    }

    fn letter(&self, key: FontKey, c: char) -> Letter {
        if let Some(l) = self.letters.borrow().get(&(key, c)) {
            return l.clone();
        }
        let f = self.font(key);
        let g = f.glyph(c);
        let l = Rc::new((f.shape(g), f.width(g)));
        self.letters.borrow_mut().insert((key, c), l.clone());
        l
    }

    /// Words as one path: their start on the line, size in units.
    pub fn words(&self, s: &str, key: FontKey, size: f32, at: P) -> Vec<Seg> {
        let mut x = at.0;
        let mut out = Vec::new();
        for c in s.chars() {
            let l = self.letter(key, c);
            out.extend(moved(&l.0, M([size, 0.0, 0.0, -size, x, at.1])));
            x += l.1 * size;
        }
        out
    }

    pub fn pic(&self, p: &Pixels) -> Option<Arc<Image>> {
        self.pics.borrow_mut().entry(Arc::as_ptr(&p.0)).or_insert_with(|| (p.clone(), crate::write::decode(&p.0).map(Arc::new))).1.clone()
    }

    /// Draws `s` where `m` says (units to pixels).
    pub fn draw(&self, paper: &mut Paper, s: &Shape, m: M, text: &mut TextEngine, ink: Color, mark: Option<&Mark>) {
        let m = m.after(s.matrix());
        let k = m.size();
        if let Form::Picture(p) = &s.form {
            if let Some(i) = self.pic(p) {
                paper.image(&i, m.after(M([s.w, 0.0, 0.0, s.h, s.x, s.y])));
            }
        }
        let lines = flat(&s.outline(), m, 1.0);
        if let Some(f) = s.fill.filter(|_| !s.is_line() && !matches!(s.form, Form::Picture(_))) {
            let rings: Vec<Vec<P>> = lines.iter().map(|l| l.0.clone()).collect();
            match f.b {
                None => paper.fill(&rings, s.even, |_, _| f.a),
                Some(b) => {
                    let (from, to) = shade(s, f.angle);
                    let (from, to) = (m.at(from), m.at(to));
                    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                    let long = (dx * dx + dy * dy).max(1e-6);
                    paper.fill(&rings, s.even, |x, y| mix(f.a, b, (((x - from.0) * dx + (y - from.1) * dy) / long).clamp(0.0, 1.0)));
                }
            }
        }
        if let Some(c) = s.line {
            paper.stroke(&lines, s.thick * k, c);
        }
        let Some((d, pages, dy)) = s.pages(text) else { return };
        let m = m.after(M::shift(s.x, s.y + dy));
        let slab = |paper: &mut Paper, x: f32, y: f32, w: f32, h: f32, c: Color| paper.fill(&[[(x, y), (x + w, y), (x + w, y + h), (x, y + h)].map(|p| m.at(p)).to_vec()], false, |_, _| c);
        for (i, l) in pages.lines.iter().enumerate() {
            let p = &d.paras[l.para];
            let (x0, _) = pages.start(&d, i);
            let r = l.line().range.clone();
            if let Some(q) = mark {
                if q.from != q.to && (l.para, r.end) >= q.from && (l.para, r.start) <= q.to {
                    let a = if q.from.0 == l.para { q.from.1.max(r.start) } else { r.start };
                    let b = if q.to.0 == l.para { q.to.1.min(r.end) } else { r.end };
                    let (xa, xb) = (pages.x_of(&d, text, i, a), pages.x_of(&d, text, i, b));
                    slab(paper, x0 + xa, l.y, (xb - xa).max(2.0), l.line().h, q.color.with_alpha(0.35));
                }
            }
            if l.n == 0 && !pages.marks[l.para].is_empty() {
                let look = p.look(0);
                let segs = self.words(&pages.marks[l.para], (look.face, false, false), look.size, (l.x - p.step() * 0.8, l.y + l.line().base));
                paper.fill(&flat(&segs, m, 1.0).into_iter().map(|l| l.0).collect::<Vec<_>>(), false, |_, _| look.ink.unwrap_or(ink));
            }
            for q in &l.line().pieces {
                let look = q.look;
                let (xa, xb) = (pages.x_of(&d, text, i, q.range.start), pages.x_of(&d, text, i, q.range.end));
                let c = look.ink.unwrap_or(ink);
                let base = l.y + l.line().base;
                if let Some(c) = look.mark {
                    slab(paper, x0 + xa, l.y, xb - xa, l.line().h, c);
                }
                let mut from = q.range.start;
                for part in p.text[q.range.clone()].split_inclusive(['\t', ' ']) {
                    let words = part.trim_end_matches(['\t', ' ']);
                    if !words.is_empty() {
                        let at = pages.x_of(&d, text, i, from);
                        let segs = self.words(words, (look.face, look.bold, look.italic), look.size, (x0 + at, base));
                        paper.fill(&flat(&segs, m, 1.0).into_iter().map(|l| l.0).collect::<Vec<_>>(), false, |_, _| c);
                    }
                    from += part.len();
                }
                for (on, dy) in [(look.under, 0.12), (look.strike, -0.28)] {
                    if on {
                        slab(paper, x0 + xa, base + look.size * dy, xb - xa, look.size * 0.06, c);
                    }
                }
            }
        }
        if let Some(q) = mark {
            let i = pages.line_of(q.caret);
            let l = &pages.lines[i];
            let x = pages.start(&d, i).0 + pages.x_of(&d, text, i, q.caret.1);
            let w = 2.0 / k;
            slab(paper, x - w * 0.5, l.y, w, l.line().h, q.color);
        }
    }

    pub fn pdf(&self, out: &mut Pdf, s: &Shape, text: &mut TextEngine, ink: Color) {
        if s.turn != 0.0 {
            out.turned(s.mid(), s.turn);
        }
        if let Form::Picture(p) = &s.form {
            if let Some(i) = out.picture(&p.0) {
                out.place(i, s.x, s.y, s.w, s.h, 255);
            }
        }
        let segs = s.outline();
        out.even = s.even;
        if let Some(f) = s.fill.filter(|_| !s.is_line() && !matches!(s.form, Form::Picture(_))) {
            match f.b {
                None => out.path(&segs, Some(f.a), None),
                Some(b) => {
                    let (from, to) = shade(s, f.angle);
                    out.shade(&segs, from, to, f.a, b);
                }
            }
        }
        if let Some(c) = s.line {
            out.path(&segs, None, Some((c, s.thick)));
        }
        if let Some((d, pages, dy)) = s.pages(text) {
            pages.put(&d, text, out, 0, (s.x, s.y + dy), ink);
        }
        if s.turn != 0.0 {
            out.end();
        }
    }
}

/// Where a shape's gradient starts and ends.
pub fn shade(s: &Shape, angle: f32) -> (P, P) {
    let (sin, cos) = angle.to_radians().sin_cos();
    let half = (s.w * cos.abs() + s.h * sin.abs()) * 0.5;
    let m = s.mid();
    ((m.0 - cos * half, m.1 - sin * half), (m.0 + cos * half, m.1 + sin * half))
}

/// Between two colours, how solid they are too.
pub fn mix(a: Color, b: Color, k: f32) -> Color {
    let f = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k).round() as u8;
    Color::rgba(f(a.r, b.r), f(a.g, b.g), f(a.b, b.b), f(a.a, b.a))
}

/// A text box.
pub fn words(s: &str, size: f32, bold: bool, align: u8, ink: Option<Color>) -> Doc {
    let look = crate::docs::Look { face: Face::Sans, size, bold, ink, ..Default::default() };
    let paras = s.split('\n').map(|l| Rc::new(crate::docs::Para { align, ..crate::docs::Para::new(l, look) })).collect();
    Doc { paras, loose: false, ..Doc::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot(p: &Paper, x: usize, y: usize) -> [u8; 4] {
        let i = (y * p.w + x) * 4;
        [p.px[i], p.px[i + 1], p.px[i + 2], p.px[i + 3]]
    }

    #[test]
    fn filling_covers_exactly_what_it_should() {
        let mut p = Paper::new(20, 20, Color::TRANSPARENT);
        p.fill(&[vec![(2.5, 2.0), (12.0, 2.0), (12.0, 10.0), (2.5, 10.0)]], false, |_, _| Color::BLACK);
        assert_eq!((dot(&p, 2, 5)[3], dot(&p, 3, 5)[3], dot(&p, 11, 9)[3], dot(&p, 12, 5)[3], dot(&p, 5, 10)[3]), (128, 255, 255, 0, 0));
        // A circle's area.
        let mut p = Paper::new(100, 100, Color::TRANSPARENT);
        let s = Shape { form: Form::Ellipse, x: 10.0, y: 10.0, w: 80.0, h: 80.0, ..Shape::default() };
        p.fill(&flat(&s.outline(), M::NONE, 1.0).into_iter().map(|l| l.0).collect::<Vec<_>>(), false, |_, _| Color::BLACK);
        let sum: f32 = p.px.chunks_exact(4).map(|c| c[3] as f32 / 255.0).sum();
        assert!((sum - 5026.5).abs() < 12.0, "{sum}");
        // A hole.
        let ring = |a: f32, b: f32| vec![(a, a), (b, a), (b, b), (a, b)];
        let mut p = Paper::new(20, 20, Color::TRANSPARENT);
        p.fill(&[ring(0.0, 20.0), ring(5.0, 15.0)], true, |_, _| Color::BLACK);
        assert_eq!((dot(&p, 2, 2)[3], dot(&p, 10, 10)[3]), (255, 0));
        // Beyond every edge.
        p.fill(&[ring(-50.0, 90.0)], false, |_, _| Color::WHITE);
        assert_eq!(dot(&p, 19, 19), [255; 4]);
    }

    #[test]
    fn shapes_are_hit_where_they_are() {
        let mut s = Shape { x: 0.0, y: 40.0, w: 100.0, h: 20.0, fill: Some(Color::BLACK.into()), ..Shape::default() };
        assert!(s.hit((10.0, 50.0), 0.0) && !s.hit((50.0, 10.0), 0.0));
        s.turn = 90.0;
        assert!(!s.hit((10.0, 50.0), 0.0) && s.hit((50.0, 10.0), 0.0));
        let b = s.bounds();
        assert!((b.0 - 40.0).abs() < 0.01 && b.1.abs() < 0.01);
        let mut l = Shape { form: Form::Line(true, false, false), ..Shape::default() };
        l.set_ends((50.0, 0.0), (0.0, 50.0));
        assert_eq!(l.ends(), ((50.0, 0.0), (0.0, 50.0)));
        assert!(l.hit((25.0, 25.0), 2.0) && !l.hit((5.0, 5.0), 2.0));
        let p = Shape::from_path(&[Seg::Move(10.0, 10.0), Seg::Line(30.0, 10.0), Seg::Line(30.0, 50.0), Seg::Close]);
        assert_eq!((p.x, p.y, p.w, p.h), (10.0, 10.0, 20.0, 40.0));
    }

    #[test]
    fn words_are_drawn_as_wide_as_they_are_measured() {
        let mut t = TextEngine::new(256);
        leafy_shell::fonts::load_defaults(&mut t);
        let store = Store::default();
        let s = Shape { w: 300.0, h: 60.0, text: Some(words("Żółw i łódź", 30.0, false, 0, None)), ..Shape::default() };
        let mut p = Paper::new(300, 60, Color::WHITE);
        store.draw(&mut p, &s, M::NONE, &mut t, Color::BLACK, None);
        let last = (0..300).rev().find(|x| (0..60).any(|y| dot(&p, *x, y)[0] < 128)).unwrap() as f32;
        let f = office::font(&mut t, Face::Sans, false, false);
        let wide = PAD + t.measure("Żółw i łódź", f, 30.0);
        assert!((last - wide).abs() < 4.0, "{last} {wide}");
    }
}
