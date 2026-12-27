//! Text: lazy glyph rasterisation, bounded cache, pixel-perfect placement.
//!
//! There is no Pango, no fontconfig, no HarfBuzz. A font is parsed on first
//! use (fontdue turns every glyph outline into geometry up front: ~1 MB for a
//! text face, ~8 MB for an icon font, so a face a process never draws must
//! cost only its file), glyphs are rasterised once into the atlas, and
//! unloading a font drops both the font data and its cached glyphs. Complex scripts that need shaping
//! are out of scope for v0.1 and are listed in the roadmap.

use crate::atlas::{raster_px, Atlas, AtlasSlot, GlyphKey, GlyphMap, MAX_BLUR};

/// From this blur radius up, glyphs are rasterised at half size (see
/// `ensure_glyph`).
pub const HALF_RES_FROM: u8 = 4;
use crate::Color;
use fontdue::{Font, FontSettings};

#[derive(Debug)]
pub enum TextError {
    NoFont,
    BadFont(&'static str),
    Io(std::io::Error),
}

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextError::NoFont => f.write_str("font not loaded"),
            TextError::BadFont(e) => write!(f, "invalid font: {e}"),
            TextError::Io(e) => write!(f, "io: {e}"),
        }
    }
}

impl std::error::Error for TextError {}

/// One positioned glyph, ready to become six vertices.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextQuad {
    /// Top-left corner in pixels.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub uv: [f32; 4],
    pub color: Color,
}

impl TextQuad {
    /// The part of this glyph between `x0` and `x1` (absolute pixels), or
    /// `None` when nothing of it lies there. The texture window shrinks with
    /// the quad, so a cut on a whole pixel samples exactly the texels that were
    /// already there: slicing a glyph into strips and drawing them all gives the
    /// same picture as drawing it whole.
    pub fn slice(&self, x0: f32, x1: f32) -> Option<TextQuad> {
        let left = x0.max(self.x);
        let right = x1.min(self.x + self.w);
        if self.w <= 0.0 || right <= left {
            return None;
        }
        let span = self.uv[2] - self.uv[0];
        let u0 = self.uv[0] + span * ((left - self.x) / self.w);
        let u1 = self.uv[0] + span * ((right - self.x) / self.w);
        Some(TextQuad {
            x: left,
            w: right - left,
            uv: [u0, self.uv[1], u1, self.uv[3]],
            ..*self
        })
    }
}

pub struct Face {
    pub id: u8,
    pub name: String,
    /// The file: borrowed when it is built into the binary.
    src: std::borrow::Cow<'static, [u8]>,
    /// Parsed on first use; `None` when the file turned out to be broken.
    font: std::sync::OnceLock<Option<Font>>,
    /// Size of the font file, reported by memory diagnostics.
    pub bytes: usize,
}

impl Face {
    fn font(&self) -> Option<&Font> {
        self.font
            .get_or_init(|| Font::from_bytes(&*self.src, FontSettings::default()).ok())
            .as_ref()
    }
}

/// A TrueType/OpenType file or collection, by its first four bytes: enough to
/// refuse garbage at load time without parsing the whole font.
fn looks_like_a_font(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && matches!(&bytes[..4], [0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf")
}

#[derive(Clone, Copy)]
struct CachedGlyph {
    slot: AtlasSlot,
    advance: f32,
    xmin: i32,
    ymin: i32,
    w: u32,
    h: u32,
}

pub struct TextEngine {
    atlas: Atlas,
    faces: Vec<Option<Face>>,
    cache: GlyphMap<CachedGlyph>,
    backups: crate::backup::Backups,
    /// Monotonic counter used for cache statistics.
    cache_hits: u64,
    cache_misses: u64,
}

impl TextEngine {
    pub fn new(atlas_size: u32) -> Self {
        Self {
            atlas: Atlas::new(atlas_size, atlas_size),
            faces: Vec::new(),
            cache: GlyphMap::default(),
            backups: Default::default(),
            cache_hits: 0,
            cache_misses: 0,
        }
    }

    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }

    pub fn atlas_mut(&mut self) -> &mut Atlas {
        &mut self.atlas
    }

    /// Load a font from bytes under a small integer id (0 = regular,
    /// 1 = medium, 2 = bold, 3 = mono by convention).
    pub fn load_font(&mut self, id: u8, name: &str, bytes: Vec<u8>) -> Result<(), TextError> {
        self.load_face(id, name, std::borrow::Cow::Owned(bytes))
    }

    /// The same for a font built into the binary: nothing is copied.
    pub fn load_font_static(&mut self, id: u8, name: &str, bytes: &'static [u8]) -> Result<(), TextError> {
        self.load_face(id, name, std::borrow::Cow::Borrowed(bytes))
    }

    fn load_face(&mut self, id: u8, name: &str, src: std::borrow::Cow<'static, [u8]>) -> Result<(), TextError> {
        if !looks_like_a_font(&src) {
            return Err(TextError::BadFont("not a TrueType or OpenType file"));
        }
        let face = Face {
            id,
            name: name.to_string(),
            bytes: src.len(),
            src,
            font: std::sync::OnceLock::new(),
        };
        self.forget_font_glyphs(id);
        let index = id as usize;
        if self.faces.len() <= index {
            self.faces.resize_with(index + 1, || None);
        }
        self.faces[index] = Some(face);
        Ok(())
    }

    pub fn load_font_file(
        &mut self,
        id: u8,
        name: &str,
        path: &std::path::Path,
    ) -> Result<(), TextError> {
        let bytes = std::fs::read(path).map_err(TextError::Io)?;
        self.load_font(id, name, bytes)
    }

    pub fn has_font(&self, id: u8) -> bool {
        self.faces.get(id as usize).map_or(false, |f| f.is_some())
    }

    /// The parsed font under `id`, parsing it now if it never was.
    fn font(&self, id: u8) -> Option<&Font> {
        self.faces.get(id as usize)?.as_ref()?.font()
    }

    /// Another font for a letter a text face (0–3) lacks.
    fn stand_in(&self, id: u8, ch: char) -> Option<std::sync::Arc<Font>> {
        // Latin is in all of them.
        if (ch as u32) < 0x250 || id > 3 || self.font(id)?.lookup_glyph_index(ch) != 0 {
            return None;
        }
        self.backups.font(ch, id == 1 || id == 2)
    }

    /// Whether the face under `id` has been parsed (drawn or measured).
    pub fn font_parsed(&self, id: u8) -> bool {
        self.faces
            .get(id as usize)
            .and_then(|f| f.as_ref())
            .map_or(false, |f| f.font.get().is_some())
    }

    /// Drop the font data and every glyph rasterised from it. This is the
    /// unload path used when a font is no longer needed (theme change) — no
    /// cached bitmap survives it.
    pub fn unload_font(&mut self, id: u8) {
        if let Some(slot) = self.faces.get_mut(id as usize) {
            *slot = None;
        }
        self.forget_font_glyphs(id);
    }

    fn forget_font_glyphs(&mut self, id: u8) {
        self.cache.retain(|k, _| k.font != id);
        self.atlas.forget_font(id);
    }

    /// Bytes held by fonts + atlas + glyph cache.
    pub fn heap_bytes(&self) -> usize {
        let fonts: usize = self
            .faces
            .iter()
            .filter_map(|f| f.as_ref())
            .map(|f| f.bytes + f.name.len())
            .sum();
        fonts + self.atlas.bytes() + self.cache.len() * std::mem::size_of::<CachedGlyph>()
    }

    pub fn cached_glyphs(&self) -> usize {
        self.cache.len()
    }

    pub fn stats(&self) -> (u64, u64) {
        (self.cache_hits, self.cache_misses)
    }

    fn ensure_glyph(&mut self, key: GlyphKey) -> Option<CachedGlyph> {
        if let Some(glyph) = self.cache.get(&key).copied() {
            // Whitespace has no ink and no atlas slot, so it is always valid;
            // anything else is valid until the atlas is cleared (new
            // generation), after which its UVs point at nothing.
            if glyph.w == 0 || glyph.h == 0 || glyph.slot.generation == self.atlas.generation() {
                self.cache_hits += 1;
                return Some(glyph);
            }
        }

        let ch = char::from_u32(key.ch)?;
        let other = self.stand_in(key.font, ch);
        let font = match &other {
            Some(f) => f,
            None => self.font(key.font)?,
        };
        let full = font.metrics(ch, key.px as f32);
        // Strong blurs hold no fine detail, so they are rasterised at half the
        // size and drawn at twice the size: the same picture for a quarter of
        // the atlas and a quarter of the blur work.
        let half = key.blur >= HALF_RES_FROM && full.width > 1 && full.height > 1;
        let (metrics, mut bitmap) = if half {
            font.rasterize(ch, key.px as f32 * 0.5)
        } else {
            font.rasterize(ch, key.px as f32)
        };
        self.cache_misses += 1;
        let (mut w, mut h) = (metrics.width, metrics.height);
        let (mut xmin, mut ymin) = (metrics.xmin, metrics.ymin);
        let (mut quad_w, mut quad_h) = (w, h);
        if key.blur > 0 && w > 0 && h > 0 {
            if half {
                let radius = (key.blur as usize + 1) / 2;
                let pad = blur_pad(radius);
                bitmap = blur_coverage(&bitmap, w, h, radius);
                w += 2 * pad;
                h += 2 * pad;
                quad_w = w * 2;
                quad_h = h * 2;
                // Centre the doubled bitmap on the sharp glyph's ink.
                let cx = full.xmin as f32 + full.width as f32 * 0.5;
                let cy = full.ymin as f32 + full.height as f32 * 0.5;
                xmin = (cx - quad_w as f32 * 0.5).round() as i32;
                ymin = (cy - quad_h as f32 * 0.5).round() as i32;
            } else {
                // The blurred bitmap is bigger on every side; the origin moves
                // out by the same amount so the glyph stays where it was.
                let radius = key.blur as usize;
                let pad = blur_pad(radius);
                bitmap = blur_coverage(&bitmap, w, h, radius);
                w += 2 * pad;
                h += 2 * pad;
                quad_w = w;
                quad_h = h;
                xmin -= pad as i32;
                ymin -= pad as i32;
            }
        }
        let slot = self.atlas.insert(key, w as u32, h as u32, &bitmap)?;
        let glyph = CachedGlyph {
            slot,
            advance: full.advance_width,
            xmin,
            ymin,
            w: quad_w as u32,
            h: quad_h as u32,
        };
        self.cache.insert(key, glyph);
        Some(glyph)
    }

    /// `text` cut to `max` wide, with "…" where something is missing.
    pub fn fit(&self, text: &str, font: u8, px: f32, max: f32) -> String {
        if self.measure(text, font, px) <= max {
            return text.to_string();
        }
        // The most characters that fit, by halves: rows do this every frame.
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let cut = |n: usize| format!("{}…", text[..ends[n]].trim_end());
        let most = (1..ends.len()).collect::<Vec<_>>().partition_point(|n| self.measure(&cut(*n), font, px) <= max);
        if ends.is_empty() { String::new() } else { cut(most) }
    }

    /// Advance width of one line, without rasterising. Measured at the size
    /// the glyphs are actually drawn at (whole pixels), so what is measured is
    /// what `layout` lays out.
    pub fn measure(&self, text: &str, font: u8, px: f32) -> f32 {
        let px = raster_px(px);
        let Some(face) = self.font(font) else {
            return 0.0;
        };
        let mut width = 0.0f32;
        let mut longest = 0.0f32;
        for ch in text.chars() {
            if ch == '\n' {
                longest = longest.max(width);
                width = 0.0;
                continue;
            }
            width += self.stand_in(font, ch).as_deref().unwrap_or(face).metrics(ch, px).advance_width;
        }
        longest.max(width)
    }

    /// Ink box of one glyph at `px`: `(width, height, xmin, ymin, advance)`.
    /// Icon fonts use this to centre a glyph by its drawn shape, not by the
    /// line metrics.
    pub fn glyph_metrics(&self, font: u8, ch: char, px: f32) -> Option<(u32, u32, i32, i32, f32)> {
        let other = self.stand_in(font, ch);
        let m = other.as_deref().or(self.font(font))?.metrics(ch, raster_px(px));
        Some((
            m.width as u32,
            m.height as u32,
            m.xmin,
            m.ymin,
            m.advance_width,
        ))
    }

    /// Place one line (or several, split on `\n`) with its baseline at
    /// `baseline`. Returns the maximum advance width of the laid-out lines.
    ///
    /// Every glyph quad lands on a whole pixel. The glyph bitmaps are rasterised
    /// at offset zero and the atlas is sampled bilinearly, so a quad at a
    /// fractional position is resampled: each letter gets a different amount of
    /// blur and the stems come out uneven. The pen itself keeps the fractional
    /// advances, so the run is still the right width; only each glyph is rounded
    /// to the grid.
    pub fn layout(
        &mut self,
        text: &str,
        font: u8,
        px: f32,
        x: f32,
        baseline: f32,
        color: Color,
        out: &mut Vec<TextQuad>,
    ) -> f32 {
        self.layout_blurred(text, font, px, x, baseline, color, 0, out)
    }

    /// [`layout`](Self::layout) with every glyph softened by a Gaussian of
    /// `blur` pixels (`0` is sharp, at most [`MAX_BLUR`]). A blurred glyph
    /// keeps the pen position and advance of the sharp one, so the same text at
    /// two blur levels lines up exactly and can be cross-faded.
    pub fn layout_blurred(
        &mut self,
        text: &str,
        font: u8,
        px: f32,
        x: f32,
        baseline: f32,
        color: Color,
        blur: u8,
        out: &mut Vec<TextQuad>,
    ) -> f32 {
        let px = raster_px(px);
        let blur = blur.min(MAX_BLUR);
        let mut pen_x = x;
        let mut pen_y = baseline;
        let mut widest: f32 = 0.0;
        let line_height = px * 1.35;
        for ch in text.chars() {
            if ch == '\n' {
                widest = widest.max(pen_x - x);
                pen_x = x;
                pen_y += line_height;
                continue;
            }
            let key = GlyphKey::blurred(font, ch, px, blur);
            let Some(glyph) = self.ensure_glyph(key) else {
                continue;
            };
            if glyph.w > 0 && glyph.h > 0 {
                // `xmin`, `ymin` and `h` are whole numbers, so rounding the sum
                // rounds the pen position and keeps the baseline straight.
                let qx = (pen_x + glyph.xmin as f32).round();
                let qy = (pen_y - glyph.ymin as f32 - glyph.h as f32).round();
                out.push(TextQuad {
                    x: qx,
                    y: qy,
                    w: glyph.w as f32,
                    h: glyph.h as f32,
                    uv: glyph.slot.uv,
                    color,
                });
            }
            pen_x += glyph.advance;
        }
        widest.max(pen_x - x)
    }

    /// Vertical distance from the top of a line box to the baseline.
    pub fn ascent(&self, font: u8, px: f32) -> f32 {
        let px = raster_px(px);
        self.font(font)
            .and_then(|f| f.horizontal_line_metrics(px))
            .map(|m| m.ascent)
            .unwrap_or(px * 0.8)
    }

    pub fn line_height(&self, font: u8, px: f32) -> f32 {
        let px = raster_px(px);
        self.font(font)
            .and_then(|f| f.horizontal_line_metrics(px))
            .map(|m| m.new_line_size)
            .unwrap_or(px * 1.3)
    }
}

/// How far a blur of `radius` pixels spreads a glyph on each side: the radius
/// plus one clear pixel, so the outermost row and column of the blurred bitmap
/// are exactly empty and the quad has no faint box edge.
pub fn blur_pad(radius: usize) -> usize {
    if radius == 0 {
        0
    } else {
        radius + 1
    }
}

/// Gaussian-blur an 8-bit coverage bitmap (`w`×`h`, row-major).
///
/// The result is `(w + 2·pad)`×`(h + 2·pad)` with `pad = blur_pad(radius)`, the
/// source sitting in the middle. The Gaussian has σ = radius / 2 and is cut off
/// at ±radius, then normalised, so the total coverage is preserved (a blurred
/// glyph is as much ink, just spread out) and a flat area stays flat. The
/// kernel is separable: one horizontal and one vertical pass.
pub fn blur_coverage(src: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    if radius == 0 || w == 0 || h == 0 || src.len() < w * h {
        return src.to_vec();
    }
    let pad = blur_pad(radius);
    let (ow, oh) = (w + 2 * pad, h + 2 * pad);
    let taps = 2 * radius + 1;
    let sigma = radius as f32 * 0.5;
    let mut kernel: Vec<f32> = (0..taps)
        .map(|i| {
            let d = i as f32 - radius as f32;
            (-(d * d) / (2.0 * sigma * sigma)).exp()
        })
        .collect();
    let total: f32 = kernel.iter().sum();
    for k in kernel.iter_mut() {
        *k /= total;
    }

    // Horizontal pass, scattering each lit source pixel; glyph bitmaps are
    // mostly empty, so skipping zeros removes most of the work.
    let mut rows = vec![0.0f32; ow * h];
    for y in 0..h {
        let out = &mut rows[y * ow..(y + 1) * ow];
        for (x, &c) in src[y * w..(y + 1) * w].iter().enumerate() {
            if c == 0 {
                continue;
            }
            let c = c as f32;
            let first = x + pad - radius;
            for (k, weight) in kernel.iter().enumerate() {
                out[first + k] += c * weight;
            }
        }
    }

    // Vertical pass, gathering for each output row.
    let mut result = vec![0u8; ow * oh];
    let mut acc = vec![0.0f32; ow];
    for y in 0..oh {
        acc.fill(0.0);
        for (k, weight) in kernel.iter().enumerate() {
            // Source row that lands on output row `y` through tap `k`.
            let sy = y as isize + radius as isize - pad as isize - k as isize;
            if sy < 0 || sy >= h as isize {
                continue;
            }
            let row = &rows[sy as usize * ow..(sy as usize + 1) * ow];
            for (a, v) in acc.iter_mut().zip(row) {
                *a += v * weight;
            }
        }
        for (dst, a) in result[y * ow..(y + 1) * ow].iter_mut().zip(&acc) {
            *dst = (*a + 0.5).min(255.0) as u8;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests are skipped when the host has no TrueType font installed; the
    /// atlas itself is fully covered by unit tests.
    fn system_font() -> Option<(String, Vec<u8>)> {
        let dirs = ["/usr/share/fonts", "/usr/local/share/fonts"];
        for dir in dirs {
            if let Some(found) = find_ttf(std::path::Path::new(dir), 0) {
                return Some(found);
            }
        }
        None
    }

    fn find_ttf(dir: &std::path::Path, depth: u32) -> Option<(String, Vec<u8>)> {
        if depth > 4 {
            return None;
        }
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = find_ttf(&path, depth + 1) {
                    return Some(found);
                }
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("ttf") | Some("otf")
            ) {
                if let Ok(bytes) = std::fs::read(&path) {
                    return Some((path.display().to_string(), bytes));
                }
            }
        }
        None
    }

    #[test]
    fn missing_font_is_reported() {
        let mut t = TextEngine::new(256);
        assert!(!t.has_font(7));
        assert_eq!(t.measure("hi", 7, 16.0), 0.0);
        let mut out = Vec::new();
        assert_eq!(
            t.layout("hi", 7, 16.0, 0.0, 16.0, Color::WHITE, &mut out),
            0.0
        );
        assert!(out.is_empty());
        assert_eq!(t.ascent(7, 16.0), 12.8);
    }

    #[test]
    fn invalid_font_bytes_are_rejected() {
        let mut t = TextEngine::new(256);
        assert!(matches!(
            t.load_font(0, "bad", vec![0, 1, 2, 3]),
            Err(TextError::BadFont(_))
        ));
    }

    #[test]
    fn lays_out_text_with_a_real_font() {
        let Some((name, bytes)) = system_font() else {
            eprintln!("no system font, skipping");
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        let width = t.measure("Leafy", 0, 20.0);
        assert!(width > 10.0, "width {width}");
        let mut quads = Vec::new();
        let laid = t.layout("Leafy", 0, 20.0, 10.0, 30.0, Color::WHITE, &mut quads);
        assert!((laid - width).abs() < 1.0);
        assert!(!quads.is_empty());
        for q in &quads {
            assert!(q.x >= 9.0 && q.x <= 10.0 + width);
            assert!(q.uv[2] >= q.uv[0] && q.uv[3] >= q.uv[1]);
        }
        assert!(t.atlas().len() > 0);
    }

    #[test]
    fn every_glyph_lands_on_a_whole_pixel() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        // Fractional origin, fractional baseline, fractional size.
        for (x, y, px) in [(10.3, 30.7, 13.5), (0.49, 17.51, 12.5), (99.9, 5.05, 21.0)] {
            let mut quads = Vec::new();
            t.layout("Midnight Drive, 3:40", 0, px, x, y, Color::WHITE, &mut quads);
            assert!(!quads.is_empty());
            for q in &quads {
                assert_eq!(q.x, q.x.round(), "x {} at origin {x}", q.x);
                assert_eq!(q.y, q.y.round(), "y {} at baseline {y}", q.y);
            }
        }
    }

    #[test]
    fn the_baseline_stays_straight_whatever_the_fraction() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        // Letters without descenders all sit on the same row: the bottom edge
        // of every quad is the same whole number.
        for baseline in [40.0f32, 40.25, 40.49, 40.5, 40.75] {
            let mut quads = Vec::new();
            t.layout("HEIL", 0, 20.0, 5.5, baseline, Color::WHITE, &mut quads);
            let bottoms: Vec<f32> = quads.iter().map(|q| q.y + q.h).collect();
            assert!(
                bottoms.windows(2).all(|w| w[0] == w[1]),
                "baseline {baseline}: {bottoms:?}"
            );
        }
    }

    #[test]
    fn what_is_measured_is_what_is_laid_out() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        for px in [12.5f32, 13.5, 14.4, 15.0, 21.7] {
            let measured = t.measure("Night Garden · 5 songs", 0, px);
            let mut quads = Vec::new();
            let laid = t.layout("Night Garden · 5 songs", 0, px, 0.0, 30.0, Color::WHITE, &mut quads);
            assert!(
                (measured - laid).abs() < 0.01,
                "px {px}: measured {measured}, laid out {laid}"
            );
            // And a half pixel up or down in size is the same whole-pixel size
            // either way: no fractional size draws smaller than it measures.
            let rounded = raster_px(px);
            assert!((t.measure("Night Garden", 0, px) - t.measure("Night Garden", 0, rounded)).abs() < 0.001);
        }
    }

    #[test]
    fn blurring_keeps_the_ink_and_spreads_it() {
        // An 8x8 block of full coverage.
        let src = vec![255u8; 64];
        for radius in [1usize, 2, 3, 5] {
            let pad = blur_pad(radius);
            let out = blur_coverage(&src, 8, 8, radius);
            let (ow, oh) = (8 + 2 * pad, 8 + 2 * pad);
            assert_eq!(out.len(), ow * oh);
            let before: u32 = src.iter().map(|&v| v as u32).sum();
            let after: u32 = out.iter().map(|&v| v as u32).sum();
            // Rounding to whole levels may move a little coverage, no more.
            assert!(
                (before as i64 - after as i64).abs() < before as i64 / 50,
                "radius {radius}: ink {before} became {after}"
            );
            // The middle of a block bigger than the kernel stays solid...
            if 8 > 2 * radius {
                assert_eq!(out[(oh / 2) * ow + ow / 2], 255, "radius {radius}");
            }
            // ...the edge is a soft ramp, so there are in-between values...
            assert!(out.iter().any(|&v| v > 20 && v < 235), "radius {radius}");
            // ...and the outermost ring is exactly empty: no faint box edge.
            for x in 0..ow {
                assert_eq!(out[x], 0);
                assert_eq!(out[(oh - 1) * ow + x], 0);
            }
            for y in 0..oh {
                assert_eq!(out[y * ow], 0);
                assert_eq!(out[y * ow + ow - 1], 0);
            }
        }
    }

    #[test]
    fn blurring_is_symmetric_and_does_nothing_at_zero() {
        // A single lit pixel becomes a symmetric bump with its peak in the
        // middle, and a radius of zero hands the bitmap back untouched.
        let src = [0, 0, 0, 0, 255, 0, 0, 0, 0u8];
        assert_eq!(blur_coverage(&src, 3, 3, 0), src.to_vec());
        let out = blur_coverage(&src, 3, 3, 2);
        let pad = blur_pad(2);
        let n = 3 + 2 * pad;
        assert_eq!(out.len(), n * n);
        for y in 0..n {
            for x in 0..n {
                assert_eq!(out[y * n + x], out[y * n + (n - 1 - x)], "mirror x at {x},{y}");
                assert_eq!(out[y * n + x], out[(n - 1 - y) * n + x], "mirror y at {x},{y}");
                assert_eq!(out[y * n + x], out[x * n + y], "transpose at {x},{y}");
            }
        }
        let peak = *out.iter().max().unwrap();
        assert_eq!(out[(n / 2) * n + n / 2], peak);
        assert!(peak < 255 && peak > 20, "peak {peak}");
        // Empty and degenerate bitmaps are safe.
        assert!(blur_coverage(&[], 0, 0, 3).is_empty());
        // One pixel at radius 1: a clear ring of two on every side.
        assert_eq!(blur_coverage(&[7], 1, 1, 1).len(), 5 * 5);
    }

    #[test]
    fn a_blurred_glyph_stays_where_the_sharp_one_was() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        let mut sharp = Vec::new();
        let sw = t.layout("HIL", 0, 20.0, 10.0, 40.0, Color::WHITE, &mut sharp);
        for blur in [1u8, 2, 3, 4, 6, 8] {
            let mut soft = Vec::new();
            let bw = t.layout_blurred("HIL", 0, 20.0, 10.0, 40.0, Color::WHITE, blur, &mut soft);
            assert_eq!(sw, bw, "blur must not change the advance");
            assert_eq!(sharp.len(), soft.len());
            for (a, b) in sharp.iter().zip(&soft) {
                // The soft glyph is bigger than the sharp one and has the same
                // middle. Whole-size bitmaps grow by an exact padding; half-size
                // ones are doubled and centred, which is right to a pixel.
                assert!(b.w > a.w && b.h > a.h, "blur {blur}: {b:?} vs {a:?}");
                let (acx, acy) = (a.x + a.w * 0.5, a.y + a.h * 0.5);
                let (bcx, bcy) = (b.x + b.w * 0.5, b.y + b.h * 0.5);
                let slack = if blur < HALF_RES_FROM { 0.0 } else { 1.0 };
                assert!((acx - bcx).abs() <= slack, "blur {blur}: x centre {acx} vs {bcx}");
                assert!((acy - bcy).abs() <= slack, "blur {blur}: y centre {acy} vs {bcy}");
                if blur < HALF_RES_FROM {
                    let pad = blur_pad(blur as usize) as f32;
                    assert_eq!((b.w, b.h), (a.w + 2.0 * pad, a.h + 2.0 * pad));
                }
            }
        }
    }

    #[test]
    fn strong_blurs_cost_a_quarter_of_the_atlas() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        let mut out = Vec::new();
        // Same glyph, drawn through the cache at two blur levels.
        t.layout_blurred("W", 0, 40.0, 0.0, 40.0, Color::WHITE, 6, &mut out);
        let half = out[0];
        let mut full = Vec::new();
        t.layout_blurred("W", 0, 40.0, 0.0, 40.0, Color::WHITE, 3, &mut full);
        // The strong blur is drawn bigger (more spread) from a smaller bitmap.
        let bitmap_w = |q: &TextQuad| ((q.uv[2] - q.uv[0]) * 512.0).round();
        assert!(half.w > full[0].w);
        assert!(bitmap_w(&half) < bitmap_w(&full[0]));
        assert_eq!(half.w, bitmap_w(&half) * 2.0, "drawn at exactly twice the bitmap");
    }

    #[test]
    fn spaces_and_repeats_are_rasterised_once() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        let mut out = Vec::new();
        t.layout("a b a b", 0, 16.0, 0.0, 20.0, Color::WHITE, &mut out);
        let (_, first) = t.stats();
        assert_eq!(first, 3, "'a', 'b' and the space, once each");
        for _ in 0..5 {
            t.layout("a b a b", 0, 16.0, 0.0, 20.0, Color::WHITE, &mut out);
        }
        let (hits, misses) = t.stats();
        assert_eq!(misses, 3, "nothing new to rasterise on later frames");
        assert!(hits > 20);
    }

    #[test]
    fn slicing_a_glyph_into_strips_draws_the_same_picture() {
        let quad = TextQuad {
            x: 10.0,
            y: 4.0,
            w: 8.0,
            h: 12.0,
            uv: [0.25, 0.5, 0.35, 0.75],
            color: Color::WHITE,
        };
        // The whole thing, and a window wider than it, are the glyph itself.
        assert_eq!(quad.slice(0.0, 100.0), Some(quad));
        // Nothing outside, nothing for an empty or backwards window.
        assert!(quad.slice(18.0, 30.0).is_none());
        assert!(quad.slice(0.0, 10.0).is_none());
        assert!(quad.slice(14.0, 14.0).is_none());
        assert!(quad.slice(16.0, 12.0).is_none());
        // Strips tile the glyph: widths add up and the texture windows meet.
        let a = quad.slice(0.0, 13.0).unwrap();
        let b = quad.slice(13.0, 16.0).unwrap();
        let c = quad.slice(16.0, 99.0).unwrap();
        assert_eq!(a.w + b.w + c.w, quad.w);
        assert_eq!((a.x, b.x, c.x), (10.0, 13.0, 16.0));
        assert!((a.uv[2] - b.uv[0]).abs() < 1e-6 && (b.uv[2] - c.uv[0]).abs() < 1e-6);
        assert_eq!((a.uv[0], c.uv[2]), (quad.uv[0], quad.uv[2]));
        assert_eq!((b.y, b.h, b.uv[1], b.uv[3]), (quad.y, quad.h, quad.uv[1], quad.uv[3]));
    }

    #[test]
    fn newlines_advance_the_baseline() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        let mut single = Vec::new();
        t.layout("A", 0, 18.0, 0.0, 20.0, Color::WHITE, &mut single);
        let mut multi = Vec::new();
        t.layout("A\nA", 0, 18.0, 0.0, 20.0, Color::WHITE, &mut multi);
        assert!(multi.len() >= single.len() * 2);
        let second_row = multi.iter().filter(|q| q.y > 25.0).count();
        assert!(second_row >= 1, "second line missing");
    }

    #[test]
    fn a_font_is_parsed_only_when_it_is_first_used() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(256);
        t.load_font(0, &name, bytes.clone()).unwrap();
        t.load_font(1, &name, bytes).unwrap();
        assert!(!t.font_parsed(0) && !t.font_parsed(1));
        assert!(t.measure("hi", 0, 16.0) > 0.0);
        assert!(t.font_parsed(0) && !t.font_parsed(1), "only the face that was measured");
        // A file that only starts like a font draws nothing and breaks nothing.
        let mut broken = vec![0u8, 1, 0, 0];
        broken.extend([0u8; 60]);
        t.load_font(2, "broken", broken).unwrap();
        assert_eq!(t.measure("hi", 2, 16.0), 0.0);
        let mut out = Vec::new();
        t.layout("hi", 2, 16.0, 0.0, 16.0, Color::WHITE, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn unloading_a_font_frees_glyphs() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        let mut t = TextEngine::new(512);
        t.load_font(0, &name, bytes).unwrap();
        let mut out = Vec::new();
        t.layout("abc", 0, 18.0, 0.0, 20.0, Color::WHITE, &mut out);
        assert!(t.cached_glyphs() >= 3);
        t.unload_font(0);
        assert_eq!(t.cached_glyphs(), 0);
        assert!(!t.has_font(0));
        assert!(t.heap_bytes() > 0, "atlas stays allocated but empty");
    }

    #[test]
    fn atlas_reset_triggers_rerasterisation() {
        let Some((name, bytes)) = system_font() else {
            return;
        };
        // Tiny atlas so repeated text overflows it.
        let mut t = TextEngine::new(64);
        t.load_font(0, &name, bytes).unwrap();
        let mut quads = Vec::new();
        for _ in 0..40 {
            t.layout("abcdefghij", 0, 32.0, 0.0, 32.0, Color::WHITE, &mut quads);
        }
        assert!(quads.len() > 40);
        let (_, misses) = t.stats();
        assert!(
            misses > 10,
            "expected re-rasterisation, got {misses} misses"
        );
    }
}

