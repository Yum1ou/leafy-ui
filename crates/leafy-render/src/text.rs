//! Text: lazy glyph rasterisation, bounded cache, pixel-perfect placement.
//!
//! There is no Pango, no fontconfig, no HarfBuzz. A font is loaded on first
//! use, glyphs are rasterised once into the atlas, and unloading a font drops
//! both the font data and its cached glyphs. Complex scripts that need shaping
//! are out of scope for v0.1 and are listed in the roadmap.

use crate::atlas::{Atlas, AtlasSlot, GlyphKey};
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

pub struct Face {
    pub id: u8,
    pub name: String,
    pub font: Font,
    /// Size of the font file, reported by memory diagnostics.
    pub bytes: usize,
}

struct CachedGlyph {
    key: GlyphKey,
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
    cache: Vec<CachedGlyph>,
    /// Monotonic counter used for cache statistics.
    cache_hits: u64,
    cache_misses: u64,
}

impl TextEngine {
    pub fn new(atlas_size: u32) -> Self {
        Self {
            atlas: Atlas::new(atlas_size, atlas_size),
            faces: Vec::new(),
            cache: Vec::new(),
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
        let font =
            Font::from_bytes(bytes.clone(), FontSettings::default()).map_err(TextError::BadFont)?;
        let face = Face {
            id,
            name: name.to_string(),
            font,
            bytes: bytes.len(),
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
        self.cache.retain(|g| g.key.font != id);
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

    fn ensure_glyph(&mut self, key: GlyphKey) -> Option<usize> {
        let generation = self.atlas.generation();
        if let Some(index) = self.cache.iter().position(|g| g.key == key) {
            if self.cache[index].slot.generation == generation {
                if let Some(slot) = self.atlas.lookup(key) {
                    self.cache[index].slot = slot;
                    self.cache_hits += 1;
                    return Some(index);
                }
            }
        }

        let (metrics, bitmap) = {
            let face = self.faces.get(key.font as usize)?.as_ref()?;
            face.font.rasterize(char::from_u32(key.ch)?, key.px as f32)
        };
        self.cache_misses += 1;
        let slot = self
            .atlas
            .insert(key, metrics.width as u32, metrics.height as u32, &bitmap)?;
        let entry = CachedGlyph {
            key,
            slot,
            advance: metrics.advance_width,
            xmin: metrics.xmin,
            ymin: metrics.ymin,
            w: metrics.width as u32,
            h: metrics.height as u32,
        };
        match self.cache.iter().position(|g| g.key == key) {
            Some(index) => {
                self.cache[index] = entry;
                Some(index)
            }
            None => {
                self.cache.push(entry);
                Some(self.cache.len() - 1)
            }
        }
    }

    /// Advance width of one line, without rasterising.
    pub fn measure(&self, text: &str, font: u8, px: f32) -> f32 {
        let Some(face) = self.faces.get(font as usize).and_then(|f| f.as_ref()) else {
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
            width += face.font.metrics(ch, px).advance_width;
        }
        longest.max(width)
    }

    /// Ink box of one glyph at `px`: `(width, height, xmin, ymin, advance)`.
    /// Icon fonts use this to centre a glyph by its drawn shape, not by the
    /// line metrics.
    pub fn glyph_metrics(&self, font: u8, ch: char, px: f32) -> Option<(u32, u32, i32, i32, f32)> {
        let face = self.faces.get(font as usize)?.as_ref()?;
        let m = face.font.metrics(ch, px);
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
            let key = GlyphKey::new(font, ch, px);
            let Some(index) = self.ensure_glyph(key) else {
                continue;
            };
            let glyph = &self.cache[index];
            if glyph.w > 0 && glyph.h > 0 {
                let qx = pen_x + glyph.xmin as f32;
                let qy = pen_y - glyph.ymin as f32 - glyph.h as f32;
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
        self.faces
            .get(font as usize)
            .and_then(|f| f.as_ref())
            .and_then(|f| f.font.horizontal_line_metrics(px))
            .map(|m| m.ascent)
            .unwrap_or(px * 0.8)
    }

    pub fn line_height(&self, font: u8, px: f32) -> f32 {
        self.faces
            .get(font as usize)
            .and_then(|f| f.as_ref())
            .and_then(|f| f.font.horizontal_line_metrics(px))
            .map(|m| m.new_line_size)
            .unwrap_or(px * 1.3)
    }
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
