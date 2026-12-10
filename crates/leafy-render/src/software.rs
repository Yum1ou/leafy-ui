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
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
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

    /// Fill a rounded rectangle with antialiased edges.
    pub fn rounded_rect(&mut self, rect: Rect, radius: f32, color: Color) {
        if rect.is_empty() {
            return;
        }
        let x0 = rect.x.floor() as i32;
        let y0 = rect.y.floor() as i32;
        let x1 = rect.right().ceil() as i32;
        let y1 = rect.bottom().ceil() as i32;
        let r = radius.min(rect.w * 0.5).min(rect.h * 0.5).max(0.0);
        for y in y0..y1 {
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let qx = (px - (rect.x + rect.w * 0.5)).abs() - (rect.w * 0.5 - r);
                let qy = (py - (rect.y + rect.h * 0.5)).abs() - (rect.h * 0.5 - r);
                let outside = qx.max(0.0).powi(2) + qy.max(0.0).powi(2);
                let d = outside.sqrt() + qx.max(qy).min(0.0) - r;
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

    /// Paint a scene over the current canvas.
    pub fn paint(&mut self, scene: &Scene, atlas: &Atlas) {
        for cmd in &scene.cmds {
            match cmd {
                Cmd::Glass(g) => {
                    let tint = Color::rgb(g.glass.tint[0], g.glass.tint[1], g.glass.tint[2]);
                    let strength = g.glass.tint_strength.clamp(0.0, 1.0);
                    let base = tint.with_alpha(g.glass.opacity * (0.55 + strength * 0.45));
                    self.rounded_rect(g.rect, g.radius, base);
                }
                Cmd::Solid(s) => {
                    self.rounded_rect(s.rect, s.radius, s.color);
                }
                Cmd::Shadow(sh) => {
                    // Cheap approximation: a soft edge behind the surface.
                    let spread = sh.blur.min(24.0);
                    let steps = 6;
                    for i in (1..=steps).rev() {
                        let grow = spread * i as f32 / steps as f32;
                        let r = Rect::new(
                            sh.rect.x - grow * 0.5,
                            sh.rect.y - grow * 0.5 + 2.0,
                            sh.rect.w + grow,
                            sh.rect.h + grow,
                        );
                        let alpha =
                            sh.color.a as f32 / 255.0 * 0.12 * (1.0 - i as f32 / steps as f32);
                        self.rounded_rect(r, sh.radius + grow * 0.5, sh.color.with_alpha(alpha));
                    }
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
