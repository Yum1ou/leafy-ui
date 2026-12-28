//! Software fallback painter and PNG writer.
//!
//! This is not the production path: GLES renders LeafyUI. It exists so the
//! real scene — layout, fonts, colours, glass tint, shadows — can be inspected
//! and screenshot without a GPU or a display (`leafyui --preview`). It also
//! gives the test suite pixel-level assertions.
//!
//! Glass here approximates refraction by tinting; the geometry and typography
//! are identical to the GL path because both consume the same `Scene`.

use crate::atlas::Atlas;
use crate::scene::{Cmd, Scene, Vertex};
use crate::Color;
use leafy_core::layout::Rect;

pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Straight RGBA, row-major.
    pub pixels: Vec<u8>,
    /// Corner exponent used by solid shapes this frame (from the scene).
    pub squircle: f32,
    /// Only pixels inside this box (x0, y0, x1, y1) are painted: a redraw of
    /// just what changed since the last frame.
    pub clip: Option<[i32; 4]>,
}

/// The smooth corner that looks as round as a circle of radius `r`: its own
/// radius and exponent. A superellipse (|x|ⁿ + |y|ⁿ = Rⁿ) of the same radius
/// hugs the corner and looks about half as round, so it starts further out
/// (R > r) and cuts the corner exactly as deep. With `room` (half the short
/// side) too small for that the exponent gives way: a pill stays a circle.
pub fn smooth_corner(r: f32, room: f32, n: f32) -> (f32, f32) {
    const CUT: f32 = 1.0 - std::f32::consts::FRAC_1_SQRT_2;
    let room = room.max(0.001);
    let r = r.clamp(0.0, room);
    if n <= 2.001 || r <= 0.0 || r >= room - 0.001 {
        return (r, 2.0);
    }
    let n = (-1.0 / (1.0 - (CUT * r / room).max(0.001)).log2()).clamp(2.0, n.min(6.0));
    ((r * CUT / (1.0 - (-1.0 / n).exp2())).min(room), n)
}

/// `f(first row, rows)` over `pixels` (rows of `stride` bytes), a big one by
/// a few threads at once.
pub fn each_rows(pixels: &mut [u8], stride: usize, f: impl Fn(usize, &mut [u8]) + Sync) {
    let rows = pixels.len() / stride.max(1);
    let bands = if pixels.len() > 1_600_000 { std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) } else { 1 };
    if bands < 2 {
        return f(0, pixels);
    }
    let each = rows.div_ceil(bands).max(1);
    std::thread::scope(|threads| {
        for (i, part) in pixels.chunks_mut(each * stride).enumerate() {
            let f = &f;
            threads.spawn(move || f(i * each, part));
        }
    });
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            squircle: 2.0,
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
            clip: None,
        }
    }

    pub fn fill(&mut self, color: Color) {
        let c = [color.r, color.g, color.b, color.a];
        for px in self.pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&c);
        }
    }

    /// Move the picture inside `region` down by `by` pixels (up: below zero);
    /// what comes into view keeps its old pixels until painted.
    pub fn shift(&mut self, region: [i32; 4], by: i32) {
        let (w, h) = (self.width as i32, self.height as i32);
        let [x0, y0, x1, y1] = [region[0].clamp(0, w), region[1].clamp(0, h), region[2].clamp(0, w), region[3].clamp(0, h)];
        if x1 <= x0 || by == 0 || by.abs() >= y1 - y0 {
            return;
        }
        let line = w as usize * 4;
        let mut row = |to: i32| {
            let from = (to - by) as usize * line;
            self.pixels.copy_within(from + x0 as usize * 4..from + x1 as usize * 4, to as usize * line + x0 as usize * 4);
        };
        if by > 0 {
            (y0 + by..y1).rev().for_each(&mut row);
        } else {
            (y0..y1 + by).for_each(&mut row);
        }
    }

    /// Vertical gradient, used for preview wallpapers only.
    pub fn gradient(&mut self, top: Color, bottom: Color) {
        for y in 0..self.height {
            let t = if self.height <= 1 {
                0.0
            } else {
                y as f32 / (self.height - 1) as f32
            };
            let row = top.mix(bottom, t);
            let offset = (y * self.width * 4) as usize;
            for x in 0..self.width as usize {
                let i = offset + x * 4;
                self.pixels[i] = row.r;
                self.pixels[i + 1] = row.g;
                self.pixels[i + 2] = row.b;
                self.pixels[i + 3] = 255;
            }
        }
    }

    /// Pixel bounds of `x0..x1 × y0..y1` inside the canvas and the clip.
    #[inline]
    fn bounds(&self, x0: i32, y0: i32, x1: i32, y1: i32) -> (i32, i32, i32, i32) {
        let (mut a, mut b, mut c, mut d) = (x0.max(0), y0.max(0), x1.min(self.width as i32), y1.min(self.height as i32));
        if let Some([cx0, cy0, cx1, cy1]) = self.clip {
            a = a.max(cx0);
            b = b.max(cy0);
            c = c.min(cx1);
            d = d.min(cy1);
        }
        (a, b, c, d)
    }

    /// All of it transparent.
    pub fn clear(&mut self) {
        each_rows(&mut self.pixels, self.width as usize * 4, |_, rows| rows.fill(0));
    }

    /// Clear `rect` (pixels) to transparent.
    pub fn clear_box(&mut self, b: [i32; 4]) {
        let (x0, y0, x1, y1) = (b[0].max(0), b[1].max(0), b[2].min(self.width as i32), b[3].min(self.height as i32));
        for y in y0..y1 {
            let i = ((y as u32 * self.width + x0 as u32) * 4) as usize;
            let j = ((y as u32 * self.width + x1.max(x0) as u32) * 4) as usize;
            self.pixels[i..j].fill(0);
        }
    }

    /// `color` over the whole span `x0..x1` of row `y` (fully covered).
    #[inline]
    fn blend_span(&mut self, y: i32, x0: i32, x1: i32, color: Color) {
        if x1 <= x0 {
            return;
        }
        let row = (y as u32 * self.width) as usize * 4;
        let px = &mut self.pixels[row + x0 as usize * 4..row + x1 as usize * 4];
        if color.a == 255 {
            for p in px.chunks_exact_mut(4) {
                p.copy_from_slice(&[color.r, color.g, color.b, 255]);
            }
            return;
        }
        if color.a == 0 {
            return;
        }
        // A window's own fill lies on a cleared canvas: nothing to blend.
        if px.chunks(64).all(|c| c.iter().fold(0, |a, b| a | b) == 0) {
            for p in px.chunks_exact_mut(4) {
                p.copy_from_slice(&[color.r, color.g, color.b, color.a]);
            }
            return;
        }
        let sa = color.a as f32 / 255.0;
        let inv = 1.0 - sa;
        let (sr, sg, sb) = (color.r as f32 * sa, color.g as f32 * sa, color.b as f32 * sa);
        // Fills lie on flat colour: long runs of one pixel, each worked out
        // and laid down once.
        let (px, _) = px.as_chunks_mut::<4>();
        let mut i = 0;
        while i < px.len() {
            let from = px[i];
            let mut j = i + 1;
            while j + 16 <= px.len() && px[j..j + 16].iter().fold(true, |same, p| same & (*p == from)) {
                j += 16;
            }
            while j < px.len() && px[j] == from {
                j += 1;
            }
            let to = if from[3] == 0 {
                [color.r, color.g, color.b, color.a]
            } else {
                let w = from[3] as f32 / 255.0 * inv;
                let out_a = sa + w;
                let k = 1.0 / out_a;
                let mix = |s: f32, d: u8| ((s + d as f32 * w) * k) as u8;
                [mix(sr, from[0]), mix(sg, from[1]), mix(sb, from[2]), (out_a * 255.0 + 0.5) as u8]
            };
            px[i..j].fill(to);
            i = j;
        }
    }

    #[inline]
    fn blend(&mut self, x: i32, y: i32, color: Color, coverage: f32) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let sa = (color.a as f32 / 255.0) * coverage.clamp(0.0, 1.0);
        if sa <= 0.0 {
            return;
        }
        let i = ((y as u32 * self.width + x as u32) * 4) as usize;
        let da = self.pixels[i + 3] as f32 / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
            self.pixels[i] = 0;
            self.pixels[i + 1] = 0;
            self.pixels[i + 2] = 0;
            self.pixels[i + 3] = 0;
            return;
        }
        // Straight-alpha source-over.
        let inv = 1.0 - sa;
        for (c, src) in [color.r, color.g, color.b].iter().enumerate() {
            let s = *src as f32;
            let d = self.pixels[i + c] as f32;
            self.pixels[i + c] = ((s * sa + d * da * inv) / out_a).clamp(0.0, 255.0) as u8;
        }
        self.pixels[i + 3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
    }

    /// Paint an RGBA image into `rect` (nearest-neighbour when scaling).
    /// Used by the preview wallpaper; the GL path uploads the same pixels as
    /// a memory buffer.
    pub fn draw_image(&mut self, rect: Rect, image: &crate::png::Image) {
        if image.width == 0 || image.height == 0 || rect.is_empty() {
            return;
        }
        let (x0, y0, x1, y1) = self.bounds(rect.x.floor() as i32, rect.y.floor() as i32, rect.right().ceil() as i32, rect.bottom().ceil() as i32);
        for y in y0..y1 {
            let v = ((y as f32 - rect.y) / rect.h).clamp(0.0, 0.999_999);
            let sy = (v * image.height as f32) as u32;
            for x in x0..x1 {
                let u = ((x as f32 - rect.x) / rect.w).clamp(0.0, 0.999_999);
                let sx = (u * image.width as f32) as u32;
                let i = ((sy * image.width + sx) * 4) as usize;
                let c = Color::rgba(
                    image.rgba[i],
                    image.rgba[i + 1],
                    image.rgba[i + 2],
                    image.rgba[i + 3],
                );
                self.blend(x, y, c, 1.0);
            }
        }
    }

    /// Signed distance to a rounded rect with per-corner radii
    /// (Glitter segment rule). Corners arrive already clamped to the rect.
    ///
    /// Standard rounded-box SDF: `q = |p - c| - (half - r)`,
    /// `d = len(max(q, 0)) + min(max(q.x, q.y), 0) - r`, with `r` picked
    /// from the corner in the point's quadrant. Negative inside.
    fn corner_sdf(px: f32, py: f32, rect: Rect, c: crate::scene::Corners) -> f32 {
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        let lx = px - cx;
        let ly = py - cy;
        let half_w = rect.w * 0.5;
        let half_h = rect.h * 0.5;
        let r_raw = if lx < 0.0 && ly < 0.0 {
            c.tl
        } else if lx >= 0.0 && ly < 0.0 {
            c.tr
        } else if lx >= 0.0 {
            c.br
        } else {
            c.bl
        };
        let r = r_raw.min(half_w).min(half_h).max(0.0);
        let qx = lx.abs() - (half_w - r);
        let qy = ly.abs() - (half_h - r);
        let ox = qx.max(0.0);
        let oy = qy.max(0.0);
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
    }

    /// Rounded-superellipse SDF for one corner. `n = 2` is a circular corner;
    /// larger `n` is the softer Material/Apple squircle. Per-corner radii keep
    /// the Glitter touching-corner rule intact.
    fn corner_sdf_n(px: f32, py: f32, rect: Rect, c: crate::scene::Corners, n: f32) -> f32 {
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        let lx = px - cx;
        let ly = py - cy;
        let half_w = rect.w * 0.5;
        let half_h = rect.h * 0.5;
        let r_raw = if lx < 0.0 && ly < 0.0 {
            c.tl
        } else if lx >= 0.0 && ly < 0.0 {
            c.tr
        } else if lx >= 0.0 {
            c.br
        } else {
            c.bl
        };
        let (ex, ey) = (lx.abs() - half_w, ly.abs() - half_h);
        let room = half_w.min(half_h).max(0.001);
        // Clear of any corner this radius can make: the straight edge, with
        // no root and no power.
        let most = -(r_raw * 2.7).min(room);
        if ex <= most || ey <= most {
            return ex.max(ey);
        }
        let (r, n) = smooth_corner(r_raw, room, n);
        let (qx, qy) = (ex + r, ey + r);
        if qx <= 0.0 || qy <= 0.0 {
            return ex.max(ey);
        }
        if n <= 2.001 {
            return (qx * qx + qy * qy).sqrt() - r;
        }
        (qx.powf(n) + qy.powf(n)).powf(1.0 / n) - r
    }

    /// More than `deep` pixels inside a rounded rect with corners up to `r`,
    /// told without a root or a power (a superellipse holds the circle).
    #[inline]
    fn well_inside(px: f32, py: f32, rect: Rect, r: f32, deep: f32) -> bool {
        let edge = (px - rect.x).min(rect.right() - px).min(py - rect.y).min(rect.bottom() - py);
        if edge <= deep {
            return false;
        }
        let qx = (rect.x + r - px).max(px - rect.right() + r);
        let qy = (rect.y + r - py).max(py - rect.bottom() + r);
        qx <= 0.0 || qy <= 0.0 || (r > deep && qx * qx + qy * qy < (r - deep) * (r - deep))
    }

    /// Fill a rounded rectangle with antialiased edges.
    pub fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        self.rounded_rect_corners(rect, crate::scene::Corners::uniform(radius), color);
    }

    /// Rounded rect minus a rounded hole, both antialiased and both using
    /// the frame's corner exponent.
    pub fn rounded_ring(
        &mut self,
        rect: Rect,
        corners: crate::scene::Corners,
        hole: Rect,
        hole_corners: crate::scene::Corners,
        color: Color,
    ) {
        if rect.is_empty() { return; }
        let n = self.squircle;
        let half = (rect.w * 0.5).min(rect.h * 0.5);
        let c = crate::scene::Corners { tl: corners.tl.min(half), tr: corners.tr.min(half), br: corners.br.min(half), bl: corners.bl.min(half) };
        let hh = (hole.w * 0.5).min(hole.h * 0.5);
        let hc = crate::scene::Corners { tl: hole_corners.tl.min(hh), tr: hole_corners.tr.min(hh), br: hole_corners.br.min(hh), bl: hole_corners.bl.min(hh) };
        let rc = smooth_corner(hc.tl.max(hc.tr).max(hc.br).max(hc.bl), hh, n).0;
        let (x0, y0, x1, y1) = self.bounds(rect.x.floor() as i32, rect.y.floor() as i32, rect.right().ceil() as i32, rect.bottom().ceil() as i32);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            // Pixels well inside the hole are fully transparent: skip them
            // (a full-screen corner ring would otherwise touch every pixel).
            let (sx0, sx1) = if py >= hole.y + rc + 1.0 && py <= hole.bottom() - rc - 1.0 {
                (hole.x + 1.0, hole.right() - 1.0)
            } else if py >= hole.y + 1.0 && py <= hole.bottom() - 1.0 {
                (hole.x + rc + 1.0, hole.right() - rc - 1.0)
            } else {
                (1.0, 0.0)
            };
            let mut x = x0;
            while x < x1 {
                let px = x as f32 + 0.5;
                if px >= sx0 && px <= sx1 {
                    x = (sx1.floor() as i32 + 1).max(x + 1);
                    continue;
                }
                let cov = (0.5 - Self::corner_sdf_n(px, py, rect, c, n)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    let inside_hole = (0.5 - Self::corner_sdf_n(px, py, hole, hc, n)).clamp(0.0, 1.0);
                    let a = cov * (1.0 - inside_hole);
                    if a > 0.0 { self.blend(x, y, color, a); }
                }
                x += 1;
            }
        }
    }

    pub fn rounded_rect_corners(
        &mut self,
        rect: Rect,
        corners: crate::scene::Corners,
        color: Color,
    ) {
        if rect.is_empty() {
            return;
        }
        let n = self.squircle;
        let (x0, y0, x1, y1) = self.bounds(rect.x.floor() as i32, rect.y.floor() as i32, rect.right().ceil() as i32, rect.bottom().ceil() as i32);
        let half_w = rect.w * 0.5;
        let half_h = rect.h * 0.5;
        let corners = crate::scene::Corners {
            tl: corners.tl.min(half_w).min(half_h).max(0.0),
            tr: corners.tr.min(half_w).min(half_h).max(0.0),
            br: corners.br.min(half_w).min(half_h).max(0.0),
            bl: corners.bl.min(half_w).min(half_h).max(0.0),
        };
        let room = half_w.min(half_h).max(0.001);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            // Worked out per row: where the shape begins and where it is
            // whole; only the few pixels between need a distance.
            let ey = (py - rect.y - half_h).abs() - half_h;
            let (cl, cr) = if py < rect.y + half_h { (corners.tl, corners.tr) } else { (corners.bl, corners.br) };
            let ((lo, li), (ro, ri)) = (Self::row_edge(ey, cl, room, n), Self::row_edge(ey, cr, room, n));
            let (from, to) = (((rect.x + lo).floor() as i32).max(x0), ((rect.right() - ro).ceil() as i32).min(x1));
            let (in0, in1) = match (li, ri) {
                (Some(l), Some(r)) => (((rect.x + l - 0.5).ceil() as i32).max(from), ((rect.right() - r - 0.5).floor() as i32 + 1).min(to)),
                _ => (to, to),
            };
            let mut x = from;
            while x < to {
                if x == in0 && in1 > in0 {
                    self.blend_span(y, in0, in1, color);
                    x = in1;
                    continue;
                }
                let cov = (0.5 - Self::corner_sdf_n(x as f32 + 0.5, py, rect, corners, n)).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov);
                }
                x += 1;
            }
        }
    }

    /// A row `ey` below (−: inside) the nearer flat edge of a rounded rect
    /// whose corner on this side is `r_raw`: how far from the side its first
    /// touched pixel can be, and from where on pixels are covered whole.
    fn row_edge(ey: f32, r_raw: f32, room: f32, n: f32) -> (f32, Option<f32>) {
        let whole = ey <= -0.5;
        let (r, n) = smooth_corner(r_raw, room, n);
        let qy = ey + r;
        if qy <= 0.0 {
            return (-1.0, whole.then_some(0.51));
        }
        let across = |rad: f32| if rad <= qy { 0.0 } else { (rad.powf(n) - qy.powf(n)).max(0.0).powf(1.0 / n) };
        let inner = if qy < r - 0.5 { r - across(r - 0.5) + 0.02 } else { r };
        (r - across(r + 0.5) - 1.0, whole.then_some(inner.max(0.51)))
    }

    fn atlas_sample(atlas: &Atlas, u: f32, v: f32) -> f32 {
        let w = atlas.width();
        let h = atlas.height();
        if atlas.pixels().is_empty() || w == 0 || h == 0 {
            return 0.0;
        }
        let x = u * (w as f32 - 1.0);
        let y = v * (h as f32 - 1.0);
        let x0 = x.floor().clamp(0.0, (w - 1) as f32) as u32;
        let y0 = y.floor().clamp(0.0, (h - 1) as f32) as u32;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let fx = x - x0 as f32;
        let fy = y - y0 as f32;
        let px = |xx: u32, yy: u32| atlas.pixels()[(yy * w + xx) as usize];
        let four = [px(x0, y0), px(x1, y0), px(x0, y1), px(x1, y1)];
        // Most of a letter's box is empty.
        if four == [0; 4] {
            return 0.0;
        }
        let four = four.map(|v| v as f32 / 255.0);
        let top = four[0] * (1.0 - fx) + four[1] * fx;
        let bottom = four[2] * (1.0 - fx) + four[3] * fx;
        top * (1.0 - fy) + bottom * fy
    }

    fn pixel_at(&self, x: i32, y: i32) -> [f32; 3] {
        let x = x.clamp(0, self.width as i32 - 1) as u32;
        let y = y.clamp(0, self.height as i32 - 1) as u32;
        let i = ((y * self.width + x) * 4) as usize;
        [self.pixels[i] as f32 / 255.0, self.pixels[i + 1] as f32 / 255.0, self.pixels[i + 2] as f32 / 255.0]
    }

    fn sample_backdrop(&self, x: f32, y: f32) -> [f32; 3] {
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let fx = (x - x0 as f32).clamp(0.0, 1.0);
        let fy = (y - y0 as f32).clamp(0.0, 1.0);
        let p00 = self.pixel_at(x0, y0);
        let p10 = self.pixel_at(x0 + 1, y0);
        let p01 = self.pixel_at(x0, y0 + 1);
        let p11 = self.pixel_at(x0 + 1, y0 + 1);
        let mut out = [0.0; 3];
        for c in 0..3 {
            let top = p00[c] + (p10[c] - p00[c]) * fx;
            let bot = p01[c] + (p11[c] - p01[c]) * fx;
            out[c] = top + (bot - top) * fy;
        }
        out
    }

    /// Cheap blurred backdrop sample: a 3×3 Gaussian (1-2-1 separable
    /// weights) at radius px. Same tap count as the old box, but no square
    /// ghosting on large panels.
    /// Cheap blur: a ring pattern of taps whose count follows the quality
    /// slider (1 = 5 taps ... 5 = 25). `rot` turns the pattern per pixel, so
    /// the few-tap banding turns into fine grain that the glass noise hides.
    fn sample_blurred(&self, x: f32, y: f32, radius: f32, quality: u8, rot: f32) -> [f32; 3] {
        let r = radius.max(0.0).clamp(0.0, 40.0);
        if r < 0.5 {
            return self.sample_backdrop(x, y);
        }
        let (inner, outer) = match quality {
            0 | 1 => (0usize, 4usize),
            2 => (4, 8),
            3 => (6, 12),
            4 => (8, 16),
            _ => (8, 24),
        };
        let mut acc = self.sample_backdrop(x, y);
        let mut wsum = 1.0f32;
        let ring = |this: &Self, n: usize, rad: f32, off: f32, acc: &mut [f32; 3], wsum: &mut f32| {
            if n == 0 { return; }
            for i in 0..n {
                let a = rot + off + i as f32 * std::f32::consts::TAU / n as f32;
                let s = this.sample_backdrop(x + a.cos() * rad, y + a.sin() * rad);
                // Gaussian-ish falloff with distance from the centre.
                let w = (-(rad * rad) / (2.0 * (r * 0.6).powi(2))).exp();
                acc[0] += s[0] * w;
                acc[1] += s[1] * w;
                acc[2] += s[2] * w;
                *wsum += w;
            }
        };
        if inner > 0 {
            ring(self, inner, r * 0.5, 0.0, &mut acc, &mut wsum);
        }
        ring(self, outer - if inner > 0 { 0 } else { 0 }, r, 0.5, &mut acc, &mut wsum);
        if quality >= 5 {
            ring(self, 8, r * 0.75, 0.25, &mut acc, &mut wsum);
        }
        [acc[0] / wsum, acc[1] / wsum, acc[2] / wsum]
    }

    fn adjust_color(rgb: [f32; 3], saturation: f32, contrast: f32, brightness: f32) -> [f32; 3] {
        // Same order as Claude's glitter-fx and our glass shader: saturation,
        // then contrast around mid gray, then brightness toward black/white.
        let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
        let mut out = [0.0; 3];
        for i in 0..3 {
            let mut v = luma + (rgb[i] - luma) * saturation;
            v = (v - 0.5) * contrast + 0.5;
            v = if brightness < 1.0 { v * brightness } else { v + (1.0 - v) * (brightness - 1.0) };
            out[i] = v.clamp(0.0, 1.0);
        }
        out
    }

    fn paint_glass(&mut self, g: &crate::scene::GlassCmd) {
        let rect = g.rect;
        if rect.is_empty() { return; }
        let glass = g.glass.sanitized();
        let tint = [glass.tint[0] as f32 / 255.0, glass.tint[1] as f32 / 255.0, glass.tint[2] as f32 / 255.0];
        let area = g.bounds();
        let (x0, y0, x1, y1) = self.bounds(area.x.floor() as i32, area.y.floor() as i32, area.right().ceil() as i32, area.bottom().ceil() as i32);
        let goo = g.goo.filter(|o| o.k > 0.0);
        // The shape: the panel, melted into its goo shape when it has one.
        let sdf = |px: f32, py: f32| {
            let d = Self::corner_sdf_n(px, py, rect, g.corners, glass.squircle.max(2.0));
            match goo {
                Some(o) => crate::scene::smooth_min(d, Self::corner_sdf_n(px, py, o.rect, o.corners, 2.0), o.k),
                None => d,
            }
        };
        let blur = glass.blur_radius;
        let quality = glass.blur_passes;
        let border = glass.border;
        let bends = glass.refraction > 0.001;
        // Thickness 0 (default) = no extra slab; refraction then uses a 10 px lens.
        let slab = glass.thickness.max(10.0);
        let split = glass.dispersion > 0.02;
        // A rim alone (`Theme::rim`, on a card): nothing inside the edge.
        let rim_only = glass.opacity <= 0.0 && glass.blur_radius <= 0.0;
        let rmax = smooth_corner(g.corners.max(), rect.w.min(rect.h) * 0.5, glass.squircle).0;
        let deep = border.max(0.0) + 1.5;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            // The middle of the row, past the edge and the corners: a rim has
            // nothing there, and flat glass needs no distance.
            let (ma, mb) = if goo.is_none() && !bends && py > rect.y + deep && py < rect.bottom() - deep {
                let side = if py > rect.y + rmax + 1.0 && py < rect.bottom() - rmax - 1.0 { deep } else { deep.max(rmax + 1.0) };
                ((rect.x + side).ceil() as i32, (rect.right() - side).floor() as i32)
            } else {
                (0, 0)
            };
            let mut next = x0;
            while next < x1 {
                let x = next;
                next += 1;
                let px = x as f32 + 0.5;
                let middle = x >= ma && x < mb;
                if middle && rim_only {
                    next = mb.max(next);
                    continue;
                }
                let middle = middle || (goo.is_none() && !bends && Self::well_inside(px, py, rect, rmax, deep));
                if middle && rim_only {
                    continue;
                }
                // Squircle-aware coverage. This is the path that makes the
                // Settings "Corner smoothing" slider visible in LeafyUI.
                let d = if middle { -1.0e4 } else { sdf(px, py) };
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 { continue; }
                if rim_only && -d >= border + 0.5 { continue; }
                // Refraction strongest near the rim, from the same SDF field.
                // Skipped entirely at 0 (the default): flat blur is the cheap
                // Android-style path.
                let (mut sx_off, mut sy_off, mut disp) = (px, py, 0.0);
                if bends {
                    let rim = ((-d) / slab).clamp(0.0, 1.0);
                    if rim > 0.01 {
                        let gx = sdf(px + 1.0, py) - sdf(px - 1.0, py);
                        let gy = sdf(px, py + 1.0) - sdf(px, py - 1.0);
                        let len = (gx * gx + gy * gy).sqrt().max(1e-4);
                        // Lens profile: bend falls off smoothly towards the
                        // middle, so text in the centre stays undistorted.
                        let k = (1.0 - rim).powi(2);
                        let refr = glass.refraction * slab * k * 0.9;
                        sx_off += gx / len * refr;
                        sy_off += gy / len * refr;
                        disp = glass.dispersion * 6.0 * k;
                    }
                }
                let br = (blur * 0.3).clamp(0.5, 30.0);
                let rot = (((x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA6B)) >> 8 & 0xffff) as f32 / 65535.0 * std::f32::consts::TAU;
                let mut bg = if rim_only {
                    [0.0; 3]
                } else if blur > 0.5 {
                    if split && disp > 0.05 {
                        let rr = self.sample_blurred(sx_off + disp, sy_off, br, quality, rot)[0];
                        let gg = self.sample_blurred(sx_off, sy_off, br, quality, rot)[1];
                        let bb = self.sample_blurred(sx_off - disp, sy_off, br, quality, rot)[2];
                        [rr, gg, bb]
                    } else {
                        self.sample_blurred(sx_off, sy_off, br, quality, rot)
                    }
                } else {
                    self.sample_backdrop(sx_off, sy_off)
                };
                bg = Self::adjust_color(bg, glass.saturation, glass.contrast, glass.brightness);
                // tint: with a backdrop the blur is always fully covered and
                // `opacity` says how much tint lies on it (see `Glass`).
                // An empty (transparent) canvas means no backdrop was laid
                // under this panel (compositor overlay without a wallpaper
                // copy): keep the old translucent tint there.
                let has_backdrop = blur > 0.5 && {
                    let (cx, cy) = (x.clamp(0, self.width as i32 - 1) as u32, y.clamp(0, self.height as i32 - 1) as u32);
                    self.pixels[((cy * self.width + cx) * 4 + 3) as usize] > 0
                };
                let k = if has_backdrop { glass.tint_strength * glass.opacity } else { glass.tint_strength };
                for i in 0..3 { bg[i] = bg[i] + (tint[i] - bg[i]) * k; }
                // No top sheen: Glitter glass is flat tint + blur, and the old
                // rim highlight is exactly the bright edge the user rejected.
                // grain (deterministic)
                let grain = (((x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663)) & 0xff) as f32 / 255.0 - 0.5;
                for i in 0..3 { bg[i] = (bg[i] + grain * glass.noise).clamp(0.0, 1.0); }
                let alpha = if has_backdrop { glass.fade } else { glass.opacity * glass.fade }.clamp(0.0, 1.0);
                let color = Color::rgba((bg[0]*255.0) as u8, (bg[1]*255.0) as u8, (bg[2]*255.0) as u8, (alpha*255.0) as u8);
                if !rim_only {
                    self.blend(x, y, color, cov);
                }
                // Optional Liquid Glass rim (as the GPU path): brighter where
                // the edge faces the top-left light or its reflection.
                if border > 0.0 && -d < border + 0.5 {
                    let (nx, ny) = (
                        (x as f32 + 0.5 - (rect.x + rect.w * 0.5)) / (rect.w * 0.5).max(1.0),
                        (y as f32 + 0.5 - (rect.y + rect.h * 0.5)) / (rect.h * 0.5).max(1.0),
                    );
                    let len = (nx * nx + ny * ny).sqrt().max(0.0001);
                    let spec = ((nx * -0.5547 + ny * -0.8321) / len).abs();
                    let spec = 0.18 + 0.82 * spec * spec;
                    let edge = (1.0 + d / border).clamp(0.0, 1.0);
                    let line = (1.0 + d / (border * 0.35).max(0.75)).clamp(0.0, 1.0);
                    // Fades with the glass (a panel sliding out of the bar).
                    let a = ((line * 0.7 + edge * edge * 0.25) * spec).min(0.85) * cov * glass.fade.clamp(0.0, 1.0);
                    if a > 0.0 {
                        self.blend(x, y, Color::rgba(255, 255, 255, 255), a);
                    }
                }
            }
        }
    }

    /// Fill `rect` (screen coordinates) with `img`, an already blurred image
    /// covering the whole screen. Used so the glass shader has a backdrop to
    /// sample in the compositor, where the overlay buffer is empty otherwise.
    pub fn draw_backdrop(&mut self, g: &crate::scene::GlassCmd, img: &crate::png::Image, screen: Rect) {
        let rect = g.bounds();
        let goo = g.goo.filter(|o| o.k > 0.0);
        if img.width == 0 || img.height == 0 || rect.is_empty() || screen.is_empty() {
            return;
        }
        let (x0, y0, x1, y1) = self.bounds(rect.x.floor() as i32, rect.y.floor() as i32, rect.right().ceil() as i32, rect.bottom().ceil() as i32);
        for y in y0..y1 {
            let v = ((y as f32 + 0.5 - screen.y) / screen.h).clamp(0.0, 0.999_999);
            let sy = (v * img.height as f32) as u32;
            for x in x0..x1 {
                // Only under the glass itself: what is beside it would stay
                // on the screen as a dark box.
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let mut d = Self::corner_sdf_n(px, py, g.rect, g.corners, g.glass.squircle.max(2.0));
                if let Some(o) = goo {
                    d = crate::scene::smooth_min(d, Self::corner_sdf_n(px, py, o.rect, o.corners, 2.0), o.k);
                }
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let u = ((x as f32 + 0.5 - screen.x) / screen.w).clamp(0.0, 0.999_999);
                let sx = (u * img.width as f32) as u32;
                let i = ((sy * img.width + sx) * 4) as usize;
                let c = Color::rgba(
                    img.rgba[i],
                    img.rgba[i + 1],
                    img.rgba[i + 2],
                    img.rgba[i + 3],
                );
                self.blend(x, y, c, cov);
            }
        }
    }

    /// Abramowitz-Stegun erf, max error 1.5e-7: plenty for an 8-bit shadow.
    fn erf(x: f32) -> f32 {
        let s = x.signum();
        let x = x.abs();
        let t = 1.0 / (1.0 + 0.327_591_1 * x);
        let y = 1.0
            - (((((1.061_405_4 * t - 1.453_152_1) * t) + 1.421_413_8) * t - 0.284_496_74) * t + 0.254_829_6)
                * t
                * (-x * x).exp();
        s * y
    }

    /// Gaussian-blurred rounded rectangle, evaluated analytically from the
    /// signed distance (no blur pass, no temporary image). The old ramp was
    /// painted at full strength *under* the panel and ended in a visible edge.
    fn paint_shadow(&mut self, sh: &crate::scene::ShadowCmd) {
        let rect = sh.rect;
        if rect.is_empty() { return; }
        let blur = sh.blur.max(1.0).min(96.0);
        let sigma = blur / 3.0;
        let k = 1.0 / (sigma * std::f32::consts::SQRT_2);
        let (x0, y0, x1, y1) = self.bounds(
            (rect.x - blur).floor() as i32,
            (rect.y - blur).floor() as i32,
            (rect.right() + blur).ceil() as i32,
            (rect.bottom() + blur).ceil() as i32,
        );
        let base_a = sh.color.a as f32 / 255.0;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                // Nothing under the casting panel itself.
                let mut keep = 1.0;
                if let Some((cr, cc)) = sh.cut {
                    let dc = Self::corner_sdf_n(px, py, cr, cc, self.squircle);
                    if dc < -1.0 { continue; }
                    keep = (dc + 0.5).clamp(0.0, 1.0);
                }
                let d = Self::corner_sdf(px, py, rect, sh.corners);
                if d > blur { continue; }
                // Fraction of a unit-height gaussian edge that lies inside the shape.
                let cov = 0.5 * (1.0 - Self::erf(d * k));
                let a = base_a * cov * keep;
                if a <= 0.002 { continue; }
                self.blend(x, y, sh.color.with_alpha(a), 1.0);
            }
        }
    }

    /// Paint a scene over the current canvas.
    /// The picture with its colours multiplied by their alpha, as the
    /// compositor's renderer blends them.
    pub fn premultiplied(mut self) -> Vec<u8> {
        for p in self.pixels.chunks_exact_mut(4) {
            let a = p[3] as u16;
            for c in &mut p[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
        self.pixels
    }

    pub fn paint(&mut self, scene: &Scene, atlas: &Atlas) {
        // A big picture (a window being scrolled) is painted in bands, one a
        // thread: three times sooner, and the cores sleep again.
        let [x0, y0, x1, y1] = self.clip.unwrap_or([0, 0, self.width as i32, self.height as i32]);
        let (y0, y1) = (y0.max(0), y1.min(self.height as i32));
        let big = (x1 - x0).max(0) as i64 * (y1 - y0).max(0) as i64 > 400_000;
        // Glass with something in it reads the rows around it; a rim does not.
        let apart = |c: &Cmd| !matches!(c, Cmd::Glass(g) if g.glass.opacity > 0.0 || g.glass.blur_radius > 0.0);
        let bands = std::thread::available_parallelism().map_or(1, |n| n.get().min(4)) as i32;
        if !big || bands < 2 || !scene.cmds.iter().all(apart) {
            return self.paint_part(scene, atlas);
        }
        struct Rows(*mut u8);
        // SAFETY: see below; each thread keeps to its own rows.
        unsafe impl Send for Rows {}
        let (width, height, len) = (self.width, self.height, self.pixels.len());
        let ptr = self.pixels.as_mut_ptr();
        std::thread::scope(|threads| {
            for i in 0..bands {
                let rows = Rows(ptr);
                let clip = [x0, y0 + (y1 - y0) * i / bands, x1, y0 + (y1 - y0) * (i + 1) / bands];
                threads.spawn(move || {
                    let rows = rows;
                    // SAFETY: the pixels outlive the scope and nobody else
                    // touches them during it; `clip` keeps this band's reads
                    // and writes to rows no other band has (`apart` leaves
                    // out what reads around itself), and the borrowed buffer
                    // is neither grown nor freed here.
                    let pixels = std::mem::ManuallyDrop::new(unsafe { Vec::from_raw_parts(rows.0, len, len) });
                    let mut part = std::mem::ManuallyDrop::new(Canvas { width, height, pixels: std::mem::ManuallyDrop::into_inner(pixels), squircle: 2.0, clip: Some(clip) });
                    part.paint_part(scene, atlas);
                });
            }
        });
        self.squircle = scene.squircle.max(2.0);
    }

    fn paint_part(&mut self, scene: &Scene, atlas: &Atlas) {
        self.squircle = if scene.squircle >= 2.0 { scene.squircle } else { 2.0 };
        let whole = self.clip;
        for cmd in &scene.cmds {
            self.clip = whole;
            if let Some(c) = cmd.clip() {
                let (x0, y0, x1, y1) = self.bounds(c.x.round() as i32, c.y.round() as i32, c.right().round() as i32, c.bottom().round() as i32);
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                self.clip = Some([x0, y0, x1, y1]);
            }
            match cmd {
                Cmd::Glass(g) => {
                    self.paint_glass(g);
                }
                Cmd::Solid(s) => match s.hole {
                    None => self.rounded_rect_corners(s.rect, s.corners, s.color),
                    Some((h, hc)) => self.rounded_ring(s.rect, s.corners, h, hc, s.color),
                },
                Cmd::Shadow(sh) => {
                    self.paint_shadow(sh);
                }
                Cmd::Image(img) => {
                    self.paint_image(img, scene);
                }
                Cmd::Text(t) => {
                    let first = t.first as usize;
                    let end = (first + t.vertices as usize).min(scene.vertices.len());
                    let mut i = first;
                    while i + 3 < end {
                        let quad = [
                            scene.vertices[i],
                            scene.vertices[i + 1],
                            scene.vertices[i + 2],
                            scene.vertices[i + 3],
                        ];
                        self.paint_text_quad(quad, atlas);
                        i += 4;
                    }
                }
            }
        }
        self.clip = whole;
    }

    /// Blit of a decoded image, clipped to the rounded rect (per-corner
    /// radii). Bilinear, or an average of the covered pixels when it is
    /// drawn at less than half its size, so photos neither pixelate nor
    /// shimmer; at its own size and on whole pixels it is an exact copy.
    fn paint_image(&mut self, img: &crate::scene::ImageCmd, scene: &Scene) {
        let Some(image) = scene.images.get(img.image as usize) else {
            return;
        };
        let rect = img.rect;
        if rect.is_empty() || image.width == 0 || image.height == 0 || img.alpha <= 0.002 {
            return;
        }
        let alpha = img.alpha.clamp(0.0, 1.0);
        let corners = crate::scene::Corners {
            tl: img.corners.tl.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
            tr: img.corners.tr.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
            br: img.corners.br.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
            bl: img.corners.bl.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
        };
        let (x0, y0, x1, y1) = self.bounds(rect.x.floor() as i32, rect.y.floor() as i32, rect.right().ceil() as i32, rect.bottom().ceil() as i32);
        let (iw, ih) = (image.width as i32, image.height as i32);
        if image.rgba.len() < (iw as usize * ih as usize) * 4 || x1 <= x0 || y1 <= y0 {
            return;
        }
        // Source pixels per canvas pixel, and how many samples a side.
        let (kx, ky) = (iw as f32 / rect.w, ih as f32 / rect.h);
        let (nx, ny) = ((kx.round() as i32).clamp(1, 6), (ky.round() as i32).clamp(1, 6));
        // Where a sample falls on an axis: two neighbours and the 0..=256
        // weight of the second.
        let axis = |lo: i32, hi: i32, origin: f32, k: f32, n: i32, size: i32| -> Vec<(u32, u32, u32)> {
            let mut out = Vec::with_capacity(((hi - lo) * n).max(0) as usize);
            for p in lo..hi {
                for s in 0..n {
                    let at = (p as f32 + (s as f32 + 0.5) / n as f32 - origin) * k - 0.5;
                    let f = at.floor();
                    let a = (f as i32).clamp(0, size - 1);
                    let b = (f as i32 + 1).clamp(0, size - 1);
                    out.push((a as u32, b as u32, ((at - f) * 256.0 + 0.5) as u32));
                }
            }
            out
        };
        let xs = axis(x0, x1, rect.x, kx, nx, iw);
        let ys = axis(y0, y1, rect.y, ky, ny, ih);
        let px = |x: u32, y: u32| {
            let o = (y as usize * iw as usize + x as usize) * 4;
            [image.rgba[o] as u32, image.rgba[o + 1] as u32, image.rgba[o + 2] as u32, image.rgba[o + 3] as u32]
        };
        let r = smooth_corner(corners.max(), rect.w.min(rect.h) * 0.5, self.squircle).0;
        // Photos have no clear pixels: their inside is copied, not blended
        // (a window full of thumbnails has to scroll).
        let solid = alpha >= 0.999 && image.rgba.chunks_exact(4).all(|p| p[3] == 255);
        // At its own size on whole pixels.
        let exact = kx == 1.0 && ky == 1.0 && xs.iter().all(|x| x.2 == 0);
        for y in y0..y1 {
            let cy = y as f32 + 0.5;
            // Rows and columns clear of the corners and edges are covered whole.
            let row_in = cy > rect.y + 1.0 && cy < rect.bottom() - 1.0;
            let row_mid = cy > rect.y + r + 1.0 && cy < rect.bottom() - r - 1.0;
            let inset = if row_mid { 1.0 } else { r + 1.0 };
            let (sa, sb) = if solid && row_in {
                let a = ((rect.x + inset + 0.5).ceil() as i32).clamp(x0, x1);
                (a, ((rect.right() - inset - 0.5).floor() as i32).clamp(a, x1))
            } else {
                (x0, x0)
            };
            if sb > sa {
                let line = |sy: u32| &image.rgba[sy as usize * iw as usize * 4..][..iw as usize * 4];
                let at = |x: i32| (y as usize * self.width as usize + x as usize) * 4;
                let out = &mut self.pixels[at(sa)..at(sb)];
                let cols = &xs[((sa - x0) * nx) as usize..((sb - x0) * nx) as usize];
                let rows = &ys[((y - y0) * ny) as usize..((y - y0 + 1) * ny) as usize];
                if exact && rows[0].2 == 0 {
                    let from = cols[0].0 as usize * 4;
                    out.copy_from_slice(&line(rows[0].0)[from..from + out.len()]);
                } else if let (&[(sy0, sy1, fy)], 1) = (rows, nx) {
                    let (up, down) = (line(sy0), line(sy1));
                    for (out, &(sx0, sx1, fx)) in out.chunks_exact_mut(4).zip(cols) {
                        let (a, b) = (sx0 as usize * 4, sx1 as usize * 4);
                        let (ua, ub, da, db) = (&up[a..a + 4], &up[b..b + 4], &down[a..a + 4], &down[b..b + 4]);
                        for i in 0..4 {
                            let u = ua[i] as u32 * (256 - fx) + ub[i] as u32 * fx;
                            let d = da[i] as u32 * (256 - fx) + db[i] as u32 * fx;
                            out[i] = ((u * (256 - fy) + d * fy + 32768) >> 16) as u8;
                        }
                    }
                } else {
                    let n = (nx * ny) as u32;
                    for (out, cols) in out.chunks_exact_mut(4).zip(cols.chunks_exact(nx as usize)) {
                        let mut c = [0u32; 4];
                        for &(sy0, sy1, fy) in rows {
                            let row = line(if fy >= 128 { sy1 } else { sy0 });
                            for &(sx0, sx1, fx) in cols {
                                let o = if fx >= 128 { sx1 } else { sx0 } as usize * 4;
                                for i in 0..4 {
                                    c[i] += row[o + i] as u32;
                                }
                            }
                        }
                        for i in 0..4 {
                            out[i] = ((c[i] + n / 2) / n) as u8;
                        }
                    }
                }
            }
            for x in (x0..sa).chain(sb..x1) {
                let cx = x as f32 + 0.5;
                if cx < rect.x || cx >= rect.right() || cy < rect.y || cy >= rect.bottom() {
                    continue;
                }
                let col_in = cx > rect.x + 1.0 && cx < rect.right() - 1.0;
                let col_mid = cx > rect.x + r + 1.0 && cx < rect.right() - r - 1.0;
                let cov = if (row_mid && col_in) || (col_mid && row_in) || Self::well_inside(cx, cy, rect, r, 1.0) { 1.0 } else { (0.5 - Self::corner_sdf_n(cx, cy, rect, corners, self.squircle)).clamp(0.0, 1.0) };
                if cov <= 0.0 {
                    continue;
                }
                // Colour weighted by alpha: clear pixels lend no fringe.
                let (mut c, mut a) = ([0u64; 3], 0u64);
                for &(sy0, sy1, fy) in &ys[((y - y0) * ny) as usize..((y - y0 + 1) * ny) as usize] {
                    for &(sx0, sx1, fx) in &xs[((x - x0) * nx) as usize..((x - x0 + 1) * nx) as usize] {
                        let mut add = |sx: u32, sy: u32, w: u32| {
                            if w > 0 {
                                let p = px(sx, sy);
                                let wa = (w * p[3]) as u64;
                                a += wa;
                                for i in 0..3 {
                                    c[i] += p[i] as u64 * wa;
                                }
                            }
                        };
                        add(sx0, sy0, (256 - fx) * (256 - fy));
                        add(sx1, sy0, fx * (256 - fy));
                        add(sx0, sy1, (256 - fx) * fy);
                        add(sx1, sy1, fx * fy);
                    }
                }
                if a == 0 {
                    continue;
                }
                let full = (nx * ny) as u64 * 65536;
                let ch = |v: u64| ((v + a / 2) / a) as u8;
                let color = Color::rgba(ch(c[0]), ch(c[1]), ch(c[2]), ((a + full / 2) / full) as u8);
                if color.a == 255 && cov * alpha >= 0.999 {
                    let o = (y as usize * self.width as usize + x as usize) * 4;
                    self.pixels[o..o + 4].copy_from_slice(&[color.r, color.g, color.b, 255]);
                } else {
                    self.blend(x, y, color, cov * alpha);
                }
            }
        }
    }

    fn paint_text_quad(&mut self, quad: [Vertex; 4], atlas: &Atlas) {
        let v = &quad[0];
        let color = Color::rgba(
            (v.color[0] * 255.0).round().clamp(0.0, 255.0) as u8,
            (v.color[1] * 255.0).round().clamp(0.0, 255.0) as u8,
            (v.color[2] * 255.0).round().clamp(0.0, 255.0) as u8,
            (v.color[3] * 255.0).round().clamp(0.0, 255.0) as u8,
        );
        let (x0, y0) = (quad[0].pos[0], quad[0].pos[1]);
        let (x1, y1) = (quad[3].pos[0], quad[3].pos[1]);
        let w = x1 - x0;
        let h = y1 - y0;
        if w <= 0.0 || h <= 0.0 {
            return;
        }
        let (px0, py0, px1, py1) = self.bounds(x0.floor() as i32, y0.floor() as i32, x1.ceil() as i32, y1.ceil() as i32);
        let (u0, v0) = (quad[0].uv[0], quad[0].uv[1]);
        let (u1, v1) = (quad[3].uv[0], quad[3].uv[1]);
        for y in py0..py1 {
            for x in px0..px1 {
                let fx = (x as f32 + 0.5 - x0) / w;
                let fy = (y as f32 + 0.5 - y0) / h;
                if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
                    continue;
                }
                let coverage = Self::atlas_sample(atlas, u0 + (u1 - u0) * fx, v0 + (v1 - v0) * fy);
                self.blend(x, y, color, coverage);
            }
        }
    }

    /// Encode as PNG (stored deflate blocks, no dependencies).
    pub fn to_png(&self) -> Vec<u8> {
        let mut raw = Vec::with_capacity((self.width * self.height * 4 + self.height) as usize);
        for y in 0..self.height {
            raw.push(0); // filter: none
            let start = (y * self.width * 4) as usize;
            raw.extend_from_slice(&self.pixels[start..start + (self.width * 4) as usize]);
        }
        let mut zlib = Vec::with_capacity(raw.len() + raw.len() / 65535 * 5 + 16);
        zlib.extend_from_slice(&[0x78, 0x01]);
        let total = raw.len();
        let mut offset = 0;
        while offset < total {
            let end = (offset + 65535).min(total);
            let chunk = &raw[offset..end];
            let last = end == total;
            zlib.push(if last { 1 } else { 0 });
            let len = chunk.len() as u16;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(chunk);
            offset = end;
        }
        zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut png = Vec::with_capacity(zlib.len() + 128);
        png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&self.width.to_be_bytes());
        ihdr.extend_from_slice(&self.height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
        write_chunk(&mut png, b"IHDR", &ihdr);
        write_chunk(&mut png, b"IDAT", &zlib);
        write_chunk(&mut png, b"IEND", &[]);
        png
    }
}

fn write_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    /// The row-wise fill gives the same pixels as asking every one of them.
    #[test]
    fn rounded_fill_matches_its_distance_field() {
        use crate::scene::Corners;
        for n in [2.0f32, 3.0, 4.4] {
            for (rect, c) in [
                (Rect::new(3.3, 2.7, 60.4, 41.2), Corners { tl: 14.0, tr: 3.0, br: 0.0, bl: 9.5 }),
                (Rect::new(1.0, 1.0, 70.0, 20.0), Corners::uniform(10.0)),
                (Rect::new(5.5, 5.5, 1.2, 30.0), Corners::uniform(0.4)),
                (Rect::new(-9.0, -8.0, 90.0, 70.0), Corners::uniform(30.0)),
            ] {
                let mut canvas = Canvas::new(76, 52);
                canvas.squircle = n;
                canvas.rounded_rect_corners(rect, c, Color::rgba(200, 100, 50, 255));
                let half = rect.w.min(rect.h) * 0.5;
                let k = Corners { tl: c.tl.min(half), tr: c.tr.min(half), br: c.br.min(half), bl: c.bl.min(half) };
                for y in 0..52 {
                    for x in 0..76 {
                        let want = (0.5 - Canvas::corner_sdf_n(x as f32 + 0.5, y as f32 + 0.5, rect, k, n)).clamp(0.0, 1.0) * 255.0;
                        let got = canvas.pixels[(y * 76 + x) * 4 + 3] as f32;
                        assert!((want - got).abs() <= 3.0, "n {n} {rect:?} at {x},{y}: {got} for {want}");
                    }
                }
            }
        }
    }

    use super::*;
    use crate::scene::Scene;
    use leafy_core::glass::Glass;

    #[test]
    fn draws_image_into_rect() {
        let mut c = Canvas::new(8, 8);
        c.fill(Color::BLACK);
        let img = crate::png::Image {
            width: 2,
            height: 2,
            rgba: [255u8, 0, 0, 255].repeat(4),
        };
        c.draw_image(Rect::new(0.0, 0.0, 8.0, 8.0), &img);
        let px = |x: u32, y: u32| {
            let i = ((y * 8 + x) * 4) as usize;
            (c.pixels[i], c.pixels[i + 1], c.pixels[i + 2])
        };
        assert_eq!(px(0, 0), (255, 0, 0));
        assert_eq!(px(7, 7), (255, 0, 0));
    }

    #[test]
    fn bands_paint_the_same_picture() {
        let img = crate::png::Image { width: 90, height: 70, rgba: (0..90 * 70 * 4).map(|i| if i % 4 == 3 { 255 } else { (i * 7 % 251) as u8 }).collect() };
        let mut scene = Scene::new();
        scene.clear(900.0, 700.0);
        scene.push_solid(Rect::new(0.0, 0.0, 900.0, 700.0), 0.0, Color::rgba(20, 30, 40, 180));
        scene.push_image(Rect::new(50.0, 40.0, 700.0, 600.0), 40.0, img);
        let mut glass = Glass::default();
        (glass.opacity, glass.blur_radius, glass.border) = (0.0, 0.0, 2.0);
        scene.push_glass(Rect::new(50.0, 40.0, 700.0, 600.0), 40.0, glass);
        let (mut a, mut b) = (Canvas::new(900, 700), Canvas::new(900, 700));
        a.fill(Color::TRANSPARENT);
        b.fill(Color::TRANSPARENT);
        a.paint(&scene, &Atlas::new(32, 32));
        b.paint_part(&scene, &Atlas::new(32, 32));
        assert!(a.pixels == b.pixels);
    }

    #[test]
    fn faded_scene_image_blends_by_its_alpha() {
        let img = crate::png::Image { width: 2, height: 2, rgba: [255u8, 0, 0, 255].repeat(4) };
        let paint = |alpha: f32| {
            let mut scene = Scene::new();
            scene.clear(8.0, 8.0);
            scene.push_image(Rect::new(0.0, 0.0, 8.0, 8.0), 0.0, img.clone());
            scene.fade_from(0, alpha);
            let mut c = Canvas::new(8, 8);
            c.fill(Color::BLACK);
            c.paint(&scene, &Atlas::new(64, 64));
            c.pixels[(4 * 8 + 4) * 4] // red channel at (4,4)
        };
        let full = paint(1.0);
        let half = paint(0.5);
        let none = paint(0.0);
        assert_eq!(full, 255);
        assert!((120..=135).contains(&half), "half faded red over black, got {half}");
        assert_eq!(none, 0);
    }

    #[test]
    fn smoothing_keeps_corners_as_round_to_the_eye() {
        let rect = Rect::new(0.0, 0.0, 100.0, 60.0);
        for r in [4.0f32, 12.0, 18.0, 25.0, 30.0] {
            let corners = crate::scene::Corners::uniform(r);
            for n in [2.0, 3.2, 4.4, 5.0] {
                // Where the diagonal crosses the edge is where a circle would.
                let at = r * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
                let d = Canvas::corner_sdf_n(at, at, rect, corners, n);
                assert!(d.abs() < 0.02, "r {r} n {n}: {d}");
            }
        }
        // Smooth all the same: the curve starts further along the edge.
        let c = crate::scene::Corners::uniform(12.0);
        assert!(Canvas::corner_sdf_n(13.0, 0.01, rect, c, 4.4) > Canvas::corner_sdf_n(13.0, 0.01, rect, c, 2.0) + 0.01);
        // A pill stays a circle.
        assert_eq!(smooth_corner(30.0, 30.0, 5.0), (30.0, 2.0));
        assert!(Canvas::corner_sdf_n(50.0, 30.0, rect, c, 4.0) < 0.0);
    }

    #[test]
    fn fills_and_blends() {
        let mut c = Canvas::new(8, 8);
        c.fill(Color::BLACK);
        c.rounded_rect(Rect::new(2.0, 2.0, 4.0, 4.0), 0.0, Color::WHITE);
        let px = |x: u32, y: u32| {
            let i = ((y * 8 + x) * 4) as usize;
            (c.pixels[i], c.pixels[i + 1], c.pixels[i + 2])
        };
        assert_eq!(px(4, 4), (255, 255, 255));
        assert_eq!(px(0, 0), (0, 0, 0));
    }

    #[test]
    fn rounded_corners_are_clear() {
        let mut c = Canvas::new(20, 20);
        c.fill(Color::BLACK);
        c.rounded_rect(Rect::new(2.0, 2.0, 16.0, 16.0), 8.0, Color::WHITE);
        let pixel = |x: u32, y: u32| {
            let i = ((y * 20 + x) * 4) as usize;
            c.pixels[i]
        };
        assert_eq!(pixel(10, 10), 255, "centre should be filled");
        assert!(
            pixel(3, 3) < 30,
            "corner should stay empty, got {}",
            pixel(3, 3)
        );
    }

    #[test]
    fn transparent_glyph_slot_does_not_paint() {
        let mut c = Canvas::new(10, 10);
        c.fill(Color::BLACK);
        let atlas = Atlas::new(32, 32);
        let mut scene = Scene::new();
        scene.clear(10.0, 10.0);
        let quad = crate::text::TextQuad {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            uv: [0.0; 4],
            color: Color::WHITE,
        };
        scene.push_text(&[quad], None);
        c.paint(&scene, &atlas);
        assert_eq!(c.pixels[0], 0);
    }

    #[test]
    fn glass_melts_into_its_goo_shape_across_the_gap() {
        let paint = |k: f32| {
            let mut c = Canvas::new(60, 60);
            c.fill(Color::BLACK);
            let mut scene = Scene::new();
            scene.clear(60.0, 60.0);
            let mut glass = Glass::default();
            glass.tint = [255, 0, 0];
            glass.tint_strength = 1.0;
            glass.opacity = 1.0;
            scene.push_glass(Rect::new(10.0, 30.0, 40.0, 24.0), 8.0, glass);
            if let Some(Cmd::Glass(g)) = scene.cmds.last_mut() {
                g.goo = Some(crate::scene::Goo { rect: Rect::new(20.0, 4.0, 20.0, 16.0), corners: crate::scene::Corners::uniform(8.0), k });
            }
            c.paint(&scene, &Atlas::new(32, 32));
            // A pixel in the 10 px gap between the shapes, in the middle.
            c.pixels[((25 * 60 + 30) * 4) as usize]
        };
        assert!(paint(24.0) > 120, "the neck fills the gap");
        assert!(paint(0.0) < 40, "no neck without a join");
    }

    #[test]
    fn glass_paints_tint() {
        let mut c = Canvas::new(20, 20);
        c.fill(Color::BLACK);
        let mut scene = Scene::new();
        scene.clear(20.0, 20.0);
        let mut glass = Glass::default();
        glass.tint = [255, 0, 0];
        glass.tint_strength = 1.0;
        glass.opacity = 1.0;
        scene.push_glass(Rect::new(0.0, 0.0, 20.0, 20.0), 0.0, glass);
        c.paint(&scene, &Atlas::new(32, 32));
        let i = ((10 * 20 + 10) * 4) as usize;
        assert!(c.pixels[i] > 120, "red tint expected, got {}", c.pixels[i]);
    }

    #[test]
    fn glass_hides_sharp_content_under_it() {
        // A white bar under the panel must not show through as a sharp bar:
        // only its blur may (Glitter / Hyprland blur behaviour).
        let mut c = Canvas::new(60, 40);
        c.fill(Color::BLACK);
        c.rounded_rect(Rect::new(28.0, 0.0, 4.0, 40.0), 0.0, Color::WHITE);
        let mut scene = Scene::new();
        scene.clear(60.0, 40.0);
        let mut glass = Glass::default();
        glass.blur_radius = 60.0;
        glass.blur_passes = 2;
        glass.tint = [0, 0, 0];
        scene.push_glass(Rect::new(0.0, 0.0, 60.0, 40.0), 0.0, glass);
        c.paint(&scene, &Atlas::new(32, 32));
        let at = |x: usize| c.pixels[(20 * 60 + x) * 4] as i32;
        assert!(at(30) - at(10) < 60, "bar leaks through: {} vs {}", at(30), at(10));
    }

    #[test]
    fn glass_without_a_backdrop_stays_translucent() {
        let mut c = Canvas::new(20, 20);
        c.fill(Color::TRANSPARENT);
        let mut scene = Scene::new();
        scene.clear(20.0, 20.0);
        scene.push_glass(Rect::new(0.0, 0.0, 20.0, 20.0), 0.0, Glass::default());
        c.paint(&scene, &Atlas::new(32, 32));
        let a = c.pixels[(10 * 20 + 10) * 4 + 3];
        assert!(a > 100 && a < 250, "translucent tint expected, alpha {a}");
    }

    #[test]
    fn png_signature_and_size() {
        let c = Canvas::new(4, 3);
        let png = c.to_png();
        assert_eq!(&png[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        // IHDR starts at 8: length, type, width, height.
        assert_eq!(&png[12..16], b"IHDR");
        assert_eq!(u32::from_be_bytes([png[16], png[17], png[18], png[19]]), 4);
        assert_eq!(u32::from_be_bytes([png[20], png[21], png[22], png[23]]), 3);
    }

    #[test]
    fn crc_matches_known_vector() {
        // CRC-32 of "123456789" is 0xCBF43926.
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn adler_matches_known_vector() {
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }
}
