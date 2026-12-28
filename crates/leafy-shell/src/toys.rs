//! The widgets that are there for fun, a fidget spinner, a die, a coin and
//! bubbles to pop, and those made of dots: a clock and the year. What they
//! hold lives in `Toys`; nothing runs while they stand still.

use crate::{fonts, homewidgets::Ctx, iconfont};
use leafy_core::{theme::Theme, Color};
use leafy_render::{
    scene::Scene,
    text::{TextEngine, TextQuad},
    Rect,
};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toy {
    Spinner,
    Dice,
    Coin,
    /// The bubble under the finger.
    Pop(u8),
}

/// How long a die rolls and a coin is in the air, in seconds.
const ROLL: f32 = 0.7;
const FLIP: f32 = 0.9;
/// Fast enough for the arms to be a blur (radians a second).
const BLUR: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Toys {
    pub angle: f32,
    /// Radians a second.
    pub speed: f32,
    pub dice: u8,
    roll: f32,
    pub heads: bool,
    flip: f32,
    /// A bit for every bubble that is in.
    pub popped: u64,
    /// The spinner in hand: the angle of the finger then.
    held: Option<f32>,
    seed: u32,
}

impl Default for Toys {
    fn default() -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos());
        Self { angle: 0.0, speed: 0.0, dice: 6, roll: 0.0, heads: true, flip: 0.0, popped: 0, held: None, seed: now | 1 }
    }
}

/// The nearer way round from `a` to `b`.
fn turn(a: f32, b: f32) -> f32 {
    (b - a + PI).rem_euclid(TAU) - PI
}

impl Toys {
    fn random(&mut self) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed >> 8
    }

    pub fn tap(&mut self, toy: Toy, bubbles: usize) {
        match toy {
            // A flick, the way it already turns.
            Toy::Spinner => self.speed = (self.speed + if self.speed < 0.0 { -14.0 } else { 14.0 }).clamp(-90.0, 90.0),
            Toy::Dice => (self.dice, self.roll) = ((self.random() % 6 + 1) as u8, ROLL),
            Toy::Coin => (self.heads, self.flip) = (self.random() % 2 == 0, FLIP),
            Toy::Pop(i) => {
                self.popped ^= 1 << i.min(63);
                let all = (1u64 << bubbles.min(63)) - 1;
                if self.popped & all == all {
                    self.popped = 0;
                }
            }
        }
    }

    /// The finger on the spinner, `(x, y)` from its middle.
    pub fn grab(&mut self, x: f32, y: f32) {
        (self.held, self.speed) = (Some(y.atan2(x)), 0.0);
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// It follows the finger and keeps its pace; `dt` since the last call.
    pub fn drag(&mut self, x: f32, y: f32, dt: f32) {
        let Some(was) = self.held else { return };
        let (now, dt) = (y.atan2(x), dt.clamp(0.002, 0.1));
        let by = turn(was, now);
        self.angle = (self.angle + by).rem_euclid(TAU);
        self.speed += ((by / dt).clamp(-90.0, 90.0) - self.speed) * (dt * 18.0).min(1.0);
        self.held = Some(now);
    }

    /// Let go after `still` seconds without a move.
    pub fn let_go(&mut self, still: f32) {
        self.held = None;
        if still > 0.12 {
            self.speed = 0.0;
        }
    }

    pub fn is_moving(&self) -> bool {
        self.speed != 0.0 && self.held.is_none() || self.roll > 0.0 || self.flip > 0.0
    }

    pub fn tick(&mut self, dt: f32) {
        self.roll = (self.roll - dt).max(0.0);
        self.flip = (self.flip - dt).max(0.0);
        if self.held.is_none() && self.speed != 0.0 {
            self.angle = (self.angle + self.speed * dt).rem_euclid(TAU);
            // A good bearing: half a minute from a strong flick.
            let less = (self.speed.abs() * 0.12 + 0.35) * dt;
            self.speed = if self.speed.abs() <= less { 0.0 } else { self.speed - less * self.speed.signum() };
        }
    }

    /// What `toy` looks like now, as a number.
    pub fn look(&self, toy: Toy) -> u64 {
        match toy {
            Toy::Spinner => (self.angle.to_bits() as u64) << 32 | self.speed.to_bits() as u64,
            Toy::Dice => (self.roll.to_bits() as u64) << 8 | self.dice as u64,
            Toy::Coin => (self.flip.to_bits() as u64) << 1 | self.heads as u64,
            Toy::Pop(_) => self.popped,
        }
    }
}

fn disc(scene: &mut Scene, x: f32, y: f32, r: f32, color: Color) {
    scene.push_solid(Rect::new(x - r, y - r, r * 2.0, r * 2.0), r, color);
}

/// A bar with round ends at any angle, from discs; `color` should be opaque.
pub fn bar(scene: &mut Scene, a: (f32, f32), b: (f32, f32), wide: (f32, f32), color: Color) {
    let long = (b.0 - a.0).hypot(b.1 - a.1);
    let n = (long / (wide.0.min(wide.1) * 0.12).max(0.5)).ceil().clamp(1.0, 160.0) as usize;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        disc(scene, a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, (wide.0 + (wide.1 - wide.0) * t) * 0.5, color);
    }
}

/// The part of `r` the spinner is held by: its middle and radius.
pub fn spinner_at(r: Rect) -> (f32, f32, f32) {
    (r.x + r.w * 0.5, r.y + r.h * 0.5, r.w.min(r.h) * 0.44)
}

pub fn spinner(scene: &mut Scene, r: Rect, t: &Toys, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, s: f32) {
    let c = &theme.roles;
    let (cx, cy, rad) = spinner_at(r);
    let lobe = rad * 0.36;
    let far = rad - lobe;
    // Too fast for the eye: the ring the arms leave.
    let blur = ((t.speed.abs() - BLUR * 0.5) / BLUR).clamp(0.0, 1.0);
    if blur > 0.0 {
        disc(scene, cx, cy, rad, c.primary.with_alpha(0.32 * blur));
    }
    let arms = [c.primary, c.primary, c.primary];
    let at = |i: usize| {
        let a = t.angle - FRAC_PI_2 + i as f32 * TAU / 3.0;
        (cx + a.cos() * far, cy + a.sin() * far)
    };
    for (i, color) in arms.into_iter().enumerate() {
        bar(scene, (cx, cy), at(i), (rad * 0.52, rad * 0.34), color);
        let (x, y) = at(i);
        disc(scene, x, y, lobe, color);
    }
    for (i, color) in [c.primary_container, c.secondary_container, c.tertiary_container].into_iter().enumerate() {
        let (x, y) = at(i);
        disc(scene, x, y, lobe * 0.66, color);
        disc(scene, x, y, lobe * 0.3, c.primary);
    }
    disc(scene, cx, cy, rad * 0.3, c.primary_container);
    disc(scene, cx, cy, rad * 0.23, c.on_primary_container);
    // Turns a minute, in the hub.
    let rpm = (t.speed.abs() * 60.0 / TAU).round() as u32;
    if rpm > 0 && rad > 44.0 * s {
        let (px, said) = (rad * 0.17, rpm.to_string());
        let w = text.measure(&said, fonts::BOLD, px);
        quads.clear();
        text.layout(&said, fonts::BOLD, px, cx - w * 0.5, cy + px * 0.36, c.primary_container, quads);
        scene.push_text(quads, None);
    }
}

pub fn dice(scene: &mut Scene, r: Rect, t: &Toys, theme: &Theme) {
    let c = &theme.roles;
    let k = t.roll / ROLL;
    // While it rolls: other faces, slower and slower, and it hops.
    let face = if k > 0.05 { ((t.dice as u32 + ((1.0 - (1.0 - k).powi(2)) * 11.0) as u32 * 5) % 6 + 1) as u8 } else { t.dice };
    let hop = ((1.0 - k) * PI * 3.0).sin().abs() * k * 0.1;
    let d = r.w.min(r.h) * (0.72 + hop * 0.5);
    let b = Rect::new(r.x + (r.w - d) * 0.5, r.y + (r.h - d) * 0.5 - hop * r.h * 0.8, d, d);
    scene.push_shadow_off(b, d * 0.03, d * 0.24, Color::BLACK.with_alpha(0.25), d * 0.08);
    scene.push_solid(b, d * 0.24, c.primary);
    crate::rim(scene, theme, b, leafy_render::Corners::uniform(d * 0.24), 1.0);
    let spots: &[(i8, i8)] = match face {
        1 => &[(0, 0)],
        2 => &[(-1, -1), (1, 1)],
        3 => &[(-1, -1), (0, 0), (1, 1)],
        4 => &[(-1, -1), (1, -1), (-1, 1), (1, 1)],
        5 => &[(-1, -1), (1, -1), (0, 0), (-1, 1), (1, 1)],
        _ => &[(-1, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (1, 1)],
    };
    for (x, y) in spots {
        disc(scene, b.x + d * (0.5 + 0.25 * *x as f32), b.y + d * (0.5 + 0.25 * *y as f32), d * 0.09, c.on_primary);
    }
}

pub fn coin(scene: &mut Scene, r: Rect, t: &Toys, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>) {
    let c = &theme.roles;
    let k = t.flip / FLIP;
    // Three turns and a half circle back, seen from the side.
    let turn = (k * k * 6.0 * PI).cos();
    let heads = if turn < 0.0 { !t.heads } else { t.heads };
    let up = ((1.0 - k) * PI).sin() * if k > 0.0 { 0.12 } else { 0.0 };
    let d = r.w.min(r.h) * 0.74;
    let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5 - up * r.h);
    let h = d * turn.abs().max(0.08);
    let b = Rect::new(cx - d * 0.5, cy - h * 0.5, d, h);
    let (edge, face, ink) = if heads { (c.tertiary, c.tertiary_container, c.on_tertiary_container) } else { (c.secondary, c.secondary_container, c.on_secondary_container) };
    scene.push_shadow_off(b, d * 0.03, h * 0.5, Color::BLACK.with_alpha(0.25), d * 0.08);
    scene.push_solid(b, h * 0.5, edge);
    let g = (d * 0.07).min(h * 0.4);
    let i = Rect::new(b.x + g, b.y + g, d - g * 2.0, h - g * 2.0);
    scene.push_solid(i, i.h * 0.5, face);
    if turn.abs() > 0.7 {
        let px = d * 0.46 * turn.abs();
        if heads {
            iconfont::draw(scene, text, Rect::new(cx - px * 0.5, cy - px * 0.5, px, px), iconfont::glyph::LEAF, leafy_core::config::IconWeight::Fill, ink);
        } else {
            let w = text.measure("1", fonts::BOLD, px);
            quads.clear();
            text.layout("1", fonts::BOLD, px, cx - w * 0.5, cy + px * 0.36, ink, quads);
            scene.push_text(quads, None);
        }
    }
}

/// The bubbles in `r`, row by row.
pub fn bubbles(r: Rect, s: f32) -> Vec<Rect> {
    let pad = 12.0 * s;
    let (w, h) = ((r.w - pad * 2.0).max(1.0), (r.h - pad * 2.0).max(1.0));
    let fit = |v: f32, most: f32| (v / (44.0 * s)).floor().clamp(1.0, most);
    let (cols, rows) = (fit(w, 10.0), fit(h, 6.0));
    let cell = (w / cols).min(h / rows);
    let d = cell * 0.82;
    let (x0, y0) = (r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5);
    (0..(cols * rows) as usize)
        .map(|i| {
            let (c, l) = ((i % cols as usize) as f32, (i / cols as usize) as f32);
            Rect::new(x0 + (c + 0.5) * w / cols - d * 0.5, y0 + (l + 0.5) * h / rows - d * 0.5, d, d)
        })
        .collect()
}

pub fn pop(scene: &mut Scene, r: Rect, t: &Toys, theme: &Theme, s: f32) {
    let c = &theme.roles;
    for (i, b) in bubbles(r, s).into_iter().enumerate() {
        let (x, y, rad) = (b.x + b.w * 0.5, b.y + b.h * 0.5, b.w * 0.5);
        if t.popped >> i & 1 == 1 {
            disc(scene, x, y, rad, c.container_lowest);
            disc(scene, x, y + rad * 0.06, rad * 0.84, c.primary.with_alpha(0.22));
        } else {
            disc(scene, x, y + rad * 0.08, rad, Color::BLACK.with_alpha(0.22));
            disc(scene, x, y, rad, c.primary);
            disc(scene, x, y - rad * 0.06, rad * 0.8, c.primary_container.with_alpha(0.35));
            disc(scene, x - rad * 0.32, y - rad * 0.36, rad * 0.16, Color::WHITE.with_alpha(0.55));
        }
    }
}

// ---- made of dots ----------------------------------------------------------

/// Digits five dots wide and seven tall, a byte a row.
const DIGITS: [[u8; 7]; 10] = [
    [14, 17, 17, 17, 17, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 6, 8, 16, 31],
    [14, 17, 1, 6, 1, 17, 14],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 30, 1, 1, 17, 14],
    [6, 8, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 2, 12],
];

pub fn dot_clock(scene: &mut Scene, r: Rect, ctx: &Ctx, theme: &Theme) {
    let c = &theme.roles;
    let tall = r.h > r.w * 0.8;
    // Two rows of two digits when it is not wide.
    let lines: Vec<String> = if tall { vec![ctx.hour.clone(), ctx.minute.clone()] } else { vec![format!("{}:{}", ctx.hour, ctx.minute)] };
    let (cols, rows) = if tall { (11, 15) } else { (27, 7) };
    let step = (r.w * 0.86 / cols as f32).min(r.h * 0.8 / rows as f32);
    let (x0, y0) = (r.x + (r.w - step * cols as f32) * 0.5, r.y + (r.h - step * rows as f32) * 0.5);
    for (l, line) in lines.iter().enumerate() {
        let mut col = 0;
        for (n, ch) in line.chars().enumerate() {
            let (wide, dots): (usize, [u8; 7]) = match ch.to_digit(10) {
                Some(d) => (5, DIGITS[d as usize]),
                None => (3, [0, 0, 2, 0, 2, 0, 0]),
            };
            for (y, bits) in dots.into_iter().enumerate() {
                for x in 0..wide {
                    let on = bits >> (wide - 1 - x) & 1 == 1;
                    let color = match (on, l == 1 || n > 2) {
                        (false, _) => c.on_surface.with_alpha(0.08),
                        (true, false) => c.primary,
                        (true, true) => c.tertiary,
                    };
                    if on || ch != ':' {
                        disc(scene, x0 + ((col + x) as f32 + 0.5) * step, y0 + ((l * 8 + y) as f32 + 0.5) * step, step * 0.4, color);
                    }
                }
            }
            col += wide + 1;
        }
    }
}

/// The days of the year: gone, today, to come.
pub fn year(scene: &mut Scene, r: Rect, day: u32, days: u32, name: i32, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, s: f32) {
    let c = &theme.roles;
    let pad = (r.w.min(r.h) * 0.1).max(10.0 * s);
    let px = (r.h * 0.13).clamp(10.0 * s, 18.0 * s);
    let area = Rect::new(r.x + pad, r.y + pad, r.w - pad * 2.0, r.h - pad * 2.0 - px * 1.5);
    let cols = (1..=days).find(|n| area.w / *n as f32 * days.div_ceil(*n) as f32 <= area.h).unwrap_or(days);
    let step = area.w / cols as f32;
    for i in 0..days {
        let (x, y) = (area.x + ((i % cols) as f32 + 0.5) * step, area.y + ((i / cols) as f32 + 0.5) * step);
        let (color, d) = match (i + 1).cmp(&day) {
            std::cmp::Ordering::Less => (c.primary, 0.36),
            std::cmp::Ordering::Equal => (c.tertiary, 0.5),
            std::cmp::Ordering::Greater => (c.on_surface.with_alpha(0.16), 0.32),
        };
        disc(scene, x, y, step * d, color);
    }
    let base = r.bottom() - pad + px * 0.1;
    let mut put = |said: &str, font: u8, right: bool, color: Color| {
        let x = if right { r.right() - pad - text.measure(said, font, px) } else { r.x + pad };
        quads.clear();
        text.layout(said, font, px, x, base, color, quads);
        scene.push_text(quads, Some(r));
    };
    put(&name.to_string(), fonts::BOLD, false, c.on_surface);
    put(&format!("{}%", day * 100 / days.max(1)), fonts::MEDIUM, true, c.on_surface_variant);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spinner_runs_down_and_the_rest_comes_to_a_stop() {
        let mut t = Toys::default();
        assert!(!t.is_moving());
        t.tap(Toy::Spinner, 0);
        t.tap(Toy::Dice, 0);
        t.tap(Toy::Coin, 0);
        assert!(t.is_moving() && (1..=6).contains(&t.dice));
        for _ in 0..60 * 60 {
            t.tick(1.0 / 60.0);
        }
        assert!(!t.is_moving());
        // A flick: it goes on the way the finger went.
        t.grab(1.0, 0.0);
        for i in 1..12 {
            let a = -0.2 * i as f32;
            t.drag(a.cos(), a.sin(), 1.0 / 60.0);
        }
        t.let_go(0.01);
        assert!(t.speed < -5.0, "{}", t.speed);
        t.grab(1.0, 0.0);
        t.let_go(1.0);
        assert!(!t.is_moving());
    }

    #[test]
    fn popping_the_last_bubble_brings_them_all_back() {
        let r = Rect::new(0.0, 0.0, 176.0, 168.0);
        let all = bubbles(r, 1.0);
        assert!(all.len() >= 4 && all.len() <= 60);
        assert!(all.iter().all(|b| b.x >= 0.0 && b.right() <= r.w && b.y >= 0.0 && b.bottom() <= r.h));
        let mut t = Toys::default();
        for i in 0..all.len() - 1 {
            t.tap(Toy::Pop(i as u8), all.len());
        }
        assert_eq!(t.popped.count_ones() as usize, all.len() - 1);
        t.tap(Toy::Pop(all.len() as u8 - 1), all.len());
        assert_eq!(t.popped, 0);
    }
}
