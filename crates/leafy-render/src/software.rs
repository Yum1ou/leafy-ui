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
}

#[inline]
fn rounded_axis(qx: f32, qy: f32) -> f32 {
    qx.max(0.0).max(qy.max(0.0))
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            squircle: 2.0,
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    pub fn fill(&mut self, color: Color) {
        let c = [color.r, color.g, color.b, color.a];
        for px in self.pixels.chunks_exact_mut(4) {
            px.copy_from_slice(&c);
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
        let x0 = rect.x.floor().max(0.0) as i32;
        let y0 = rect.y.floor().max(0.0) as i32;
        let x1 = rect.right().ceil().min(self.width as f32) as i32;
        let y1 = rect.bottom().ceil().min(self.height as f32) as i32;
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
        let r = r_raw.min(half_w).min(half_h).max(0.0);
        let qx = (lx.abs() - (half_w - r)).max(0.0);
        let qy = (ly.abs() - (half_h - r)).max(0.0);
        let ox = (lx.abs() - (half_w - r)).min(0.0);
        let oy = (ly.abs() - (half_h - r)).min(0.0);
        // A corner that spans the whole short side is a pill: the squircle
        // exponent there turns the caps into boxes, so relax it to a circle
        // as the radius approaches half the short side.
        let short = half_w.min(half_h).max(0.001);
        let k = (r / short).clamp(0.0, 1.0);
        let n = 2.0 + (n.clamp(2.0, 6.0) - 2.0) * (1.0 - k * k * k);
        // Straight edges and the interior need no pow(): the superellipse
        // only differs from a circle inside the corner square.
        if qx <= 0.0 || qy <= 0.0 {
            return rounded_axis(qx, qy) + ox.max(oy) - r;
        }
        let rounded = (qx.powf(n) + qy.powf(n)).powf(1.0 / n);
        rounded + ox.max(oy) - r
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
        let rc = hc.tl.max(hc.tr).max(hc.br).max(hc.bl);
        let x0 = (rect.x.floor() as i32).max(0);
        let x1 = (rect.right().ceil() as i32).min(self.width as i32);
        let y0 = (rect.y.floor() as i32).max(0);
        let y1 = (rect.bottom().ceil() as i32).min(self.height as i32);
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
        let x0 = (rect.x.floor() as i32).max(0);
        let y0 = (rect.y.floor() as i32).max(0);
        let x1 = (rect.right().ceil() as i32).min(self.width as i32);
        let y1 = (rect.bottom().ceil() as i32).min(self.height as i32);
        let half_w = rect.w * 0.5;
        let half_h = rect.h * 0.5;
        let corners = crate::scene::Corners {
            tl: corners.tl.min(half_w).min(half_h).max(0.0),
            tr: corners.tr.min(half_w).min(half_h).max(0.0),
            br: corners.br.min(half_w).min(half_h).max(0.0),
            bl: corners.bl.min(half_w).min(half_h).max(0.0),
        };
        let rmax = corners.tl.max(corners.tr).max(corners.br).max(corners.bl);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let mid_row = py >= rect.y + rmax && py <= rect.bottom() - rmax;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                // Interior fast path: no SDF, no sqrt.
                if px >= rect.x + 1.0 && px <= rect.right() - 1.0 && py >= rect.y + 1.0 && py <= rect.bottom() - 1.0
                    && (mid_row || (px >= rect.x + rmax && px <= rect.right() - rmax))
                {
                    self.blend(x, y, color, 1.0);
                    continue;
                }
                let d = Self::corner_sdf_n(px, py, rect, corners, n);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, color, cov);
                }
            }
        }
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
        let px =
            |xx: u32, yy: u32| -> f32 { atlas.pixels()[(yy * w + xx) as usize] as f32 / 255.0 };
        let top = px(x0, y0) * (1.0 - fx) + px(x1, y0) * fx;
        let bottom = px(x0, y1) * (1.0 - fx) + px(x1, y1) * fx;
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
        let x0 = rect.x.floor() as i32;
        let y0 = rect.y.floor() as i32;
        let x1 = rect.right().ceil() as i32;
        let y1 = rect.bottom().ceil() as i32;
        let blur = glass.blur_radius;
        let n = glass.squircle.max(2.0);
        let quality = glass.blur_passes;
        let border = glass.border;
        let bends = glass.refraction > 0.001;
        // Thickness 0 (default) = no extra slab; refraction then uses a 10 px lens.
        let slab = glass.thickness.max(10.0);
        let split = glass.dispersion > 0.02;
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                // Squircle-aware coverage. This is the path that makes the
                // Settings "Corner smoothing" slider visible in LeafyUI.
                let d = Self::corner_sdf_n(px, py, rect, g.corners, n);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 { continue; }
                // Refraction strongest near the rim, from the same SDF field.
                // Skipped entirely at 0 (the default): flat blur is the cheap
                // Android-style path.
                let (mut sx_off, mut sy_off, mut disp) = (px, py, 0.0);
                if bends {
                    let rim = ((-d) / slab).clamp(0.0, 1.0);
                    if rim > 0.01 {
                        let gx = Self::corner_sdf_n(px + 1.0, py, rect, g.corners, n)
                            - Self::corner_sdf_n(px - 1.0, py, rect, g.corners, n);
                        let gy = Self::corner_sdf_n(px, py + 1.0, rect, g.corners, n)
                            - Self::corner_sdf_n(px, py - 1.0, rect, g.corners, n);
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
                let mut bg = if blur > 0.5 {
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
                // tint
                for i in 0..3 { bg[i] = bg[i] + (tint[i] - bg[i]) * glass.tint_strength; }
                // No top sheen: Glitter glass is flat tint + blur, and the old
                // rim highlight is exactly the bright edge the user rejected.
                // grain (deterministic)
                let grain = (((x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663)) & 0xff) as f32 / 255.0 - 0.5;
                for i in 0..3 { bg[i] = (bg[i] + grain * glass.noise).clamp(0.0, 1.0); }
                let alpha = glass.opacity.clamp(0.0, 1.0);
                let color = Color::rgba((bg[0]*255.0) as u8, (bg[1]*255.0) as u8, (bg[2]*255.0) as u8, (alpha*255.0) as u8);
                self.blend(x, y, color, cov);
                // Optional lighter rim just inside the edge.
                if border > 0.0 && -d < border + 0.5 {
                    let edge = (1.0 - (-d - 0.0) / border).clamp(0.0, 1.0);
                    let a = (edge * edge * 0.55).min(0.55) * cov;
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
    pub fn draw_backdrop(&mut self, rect: Rect, img: &crate::png::Image, screen: Rect) {
        if img.width == 0 || img.height == 0 || rect.is_empty() || screen.is_empty() {
            return;
        }
        let x0 = rect.x.floor().max(0.0) as i32;
        let y0 = rect.y.floor().max(0.0) as i32;
        let x1 = rect.right().ceil().min(self.width as f32) as i32;
        let y1 = rect.bottom().ceil().min(self.height as f32) as i32;
        for y in y0..y1 {
            let v = ((y as f32 + 0.5 - screen.y) / screen.h).clamp(0.0, 0.999_999);
            let sy = (v * img.height as f32) as u32;
            for x in x0..x1 {
                let u = ((x as f32 + 0.5 - screen.x) / screen.w).clamp(0.0, 0.999_999);
                let sx = (u * img.width as f32) as u32;
                let i = ((sy * img.width + sx) * 4) as usize;
                let c = Color::rgba(
                    img.rgba[i],
                    img.rgba[i + 1],
                    img.rgba[i + 2],
                    img.rgba[i + 3],
                );
                self.blend(x, y, c, 1.0);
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
        let x0 = ((rect.x - blur).floor() as i32).max(0);
        let y0 = ((rect.y - blur).floor() as i32).max(0);
        let x1 = ((rect.right() + blur).ceil() as i32).min(self.width as i32);
        let y1 = ((rect.bottom() + blur).ceil() as i32).min(self.height as i32);
        let base_a = sh.color.a as f32 / 255.0;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                // Nothing under the casting panel itself.
                let mut keep = 1.0;
                if let Some((cr, cc)) = sh.cut {
                    let dc = Self::corner_sdf(px, py, cr, cc);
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
    pub fn paint(&mut self, scene: &Scene, atlas: &Atlas) {
        self.squircle = if scene.squircle >= 2.0 { scene.squircle } else { 2.0 };
        for cmd in &scene.cmds {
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
    }

    /// Nearest-neighbour blit of a decoded icon, clipped to the rounded rect
    /// (per-corner radii) and blended with the existing `blend` path.
    fn paint_image(&mut self, img: &crate::scene::ImageCmd, scene: &Scene) {
        let Some(image) = scene.images.get(img.image as usize) else {
            return;
        };
        let rect = img.rect;
        if rect.is_empty() || image.width == 0 || image.height == 0 {
            return;
        }
        let corners = crate::scene::Corners {
            tl: img.corners.tl.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
            tr: img.corners.tr.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
            br: img.corners.br.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
            bl: img.corners.bl.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0),
        };
        let x0 = rect.x.floor() as i32;
        let y0 = rect.y.floor() as i32;
        let x1 = rect.right().ceil() as i32;
        let y1 = rect.bottom().ceil() as i32;
        let iw = image.width as f32;
        let ih = image.height as f32;
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                if px < rect.x || px >= rect.right() || py < rect.y || py >= rect.bottom() {
                    continue;
                }
                let d = Self::corner_sdf(px, py, rect, corners);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let fx = ((px - rect.x) / rect.w * iw) as i32;
                let fy = ((py - rect.y) / rect.h * ih) as i32;
                let sx = fx.clamp(0, image.width as i32 - 1) as u32;
                let sy = fy.clamp(0, image.height as i32 - 1) as u32;
                let o = ((sy * image.width + sx) * 4) as usize;
                if o + 3 >= image.rgba.len() {
                    continue;
                }
                let c = Color::rgba(image.rgba[o], image.rgba[o + 1], image.rgba[o + 2], image.rgba[o + 3]);
                self.blend(x, y, c, cov);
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
        let px0 = x0.floor() as i32;
        let py0 = y0.floor() as i32;
        let px1 = x1.ceil() as i32;
        let py1 = y1.ceil() as i32;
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
    fn squircle_smoothing_changes_the_corner_sdf() {
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let corners = crate::scene::Corners::uniform(20.0);
        let round = Canvas::corner_sdf_n(2.0, 2.0, rect, corners, 2.0);
        let soft = Canvas::corner_sdf_n(2.0, 2.0, rect, corners, 5.0);
        assert!(round > 0.0 && soft > 0.0);
        assert!((round - soft).abs() > 0.1, "smoothing must affect the edge");
        let inside = Canvas::corner_sdf_n(50.0, 50.0, rect, corners, 4.0);
        assert!(inside < 0.0);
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
