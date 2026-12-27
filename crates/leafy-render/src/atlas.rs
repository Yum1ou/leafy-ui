//! Bounded glyph atlas.
//!
//! One 8-bit texture holds every rasterised glyph. Rasterisation is lazy (a
//! glyph enters the atlas the first time it is drawn) and bounded: when the
//! atlas is full it is cleared and the generation bumps, which invalidates
//! callers' cached UVs. Nothing grows without limit and there is no separate
//! cache to leak.

/// The size a glyph is really rasterised at: the nearest whole pixel.
///
/// Rounding (not truncating) keeps 13.5 px text at 14 px instead of 13, and
/// measuring, placing and drawing all go through this one function so the
/// width a caller measures is the width that ends up on screen.
pub fn raster_px(px: f32) -> f32 {
    // `max` before `min` also maps NaN to 1.0.
    px.max(1.0).min(512.0).round()
}

/// Largest blur radius a glyph can be rasterised with, in pixels.
pub const MAX_BLUR: u8 = 12;

/// Identity of a rasterised glyph. `px` is quantised to whole pixels so a
/// slider drag cannot explode the atlas with fractional sizes, and `blur` is a
/// whole-pixel radius (0 = sharp) for the same reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font: u8,
    pub ch: u32,
    pub px: u16,
    pub blur: u8,
}

impl GlyphKey {
    pub fn new(font: u8, ch: char, px: f32) -> Self {
        Self::blurred(font, ch, px, 0)
    }

    /// A glyph softened by a Gaussian of `blur` pixels (clamped to
    /// [`MAX_BLUR`]); `0` is the ordinary sharp glyph.
    pub fn blurred(font: u8, ch: char, px: f32, blur: u8) -> Self {
        Self {
            font,
            ch: ch as u32,
            px: raster_px(px) as u16,
            blur: blur.min(MAX_BLUR),
        }
    }
}

/// A small multiplicative hasher for glyph keys. The default SipHash is built
/// to resist hostile input; a key made of four small integers needs none of
/// that, and the atlas is hit once per glyph per frame.
#[derive(Default, Clone, Copy)]
pub struct GlyphHasher(u64);

impl std::hash::Hasher for GlyphHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b as u64);
        }
    }

    fn write_u8(&mut self, n: u8) {
        self.write_u64(n as u64);
    }

    fn write_u16(&mut self, n: u16) {
        self.write_u64(n as u64);
    }

    fn write_u32(&mut self, n: u32) {
        self.write_u64(n as u64);
    }

    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

/// Map keyed by glyph, with the cheap hasher above.
pub type GlyphMap<V> = std::collections::HashMap<GlyphKey, V, std::hash::BuildHasherDefault<GlyphHasher>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AtlasSlot {
    /// Normalised `u0, v0, u1, v1`.
    pub uv: [f32; 4],
    pub width: u32,
    pub height: u32,
    pub generation: u32,
}

#[derive(Clone, Copy, Debug)]
struct Shelf {
    y: u32,
    height: u32,
    x: u32,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    last_used: u64,
}

/// A shelf-packed single-channel atlas.
pub struct Atlas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    shelves: Vec<Shelf>,
    entries: GlyphMap<Entry>,
    /// Whole-atlas re-upload marker: `true` when `pixels` changed wholesale.
    pub full_upload: bool,
    /// Dirty rectangle in pixels, if any.
    pub dirty: Option<(u32, u32, u32, u32)>,
    generation: u32,
    /// Incremented on every lookup for LRU bookkeeping.
    clock: u64,
}

impl Atlas {
    pub fn new(width: u32, height: u32) -> Self {
        let w = width.clamp(64, 4096);
        let h = height.clamp(64, 4096);
        Self {
            width: w,
            height: h,
            pixels: vec![0; (w * h) as usize],
            shelves: Vec::new(),
            entries: GlyphMap::default(),
            full_upload: true,
            dirty: None,
            generation: 0,
            clock: 0,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Bytes of RAM held by the atlas texture.
    pub fn bytes(&self) -> usize {
        self.pixels.len()
    }

    /// Fraction of the atlas in use, for diagnostics and budget warnings.
    pub fn fill_ratio(&self) -> f32 {
        let used: u32 = self.entries.values().map(|e| e.w * e.h).sum();
        used as f32 / (self.width * self.height) as f32
    }

    pub fn lookup(&mut self, key: GlyphKey) -> Option<AtlasSlot> {
        self.clock += 1;
        let clock = self.clock;
        let entry = self.entries.get_mut(&key)?;
        entry.last_used = clock;
        let entry = *entry;
        Some(self.slot_of(&entry))
    }

    fn slot_of(&self, entry: &Entry) -> AtlasSlot {
        let w = self.width as f32;
        let h = self.height as f32;
        AtlasSlot {
            uv: [
                entry.x as f32 / w,
                entry.y as f32 / h,
                (entry.x + entry.w) as f32 / w,
                (entry.y + entry.h) as f32 / h,
            ],
            width: entry.w,
            height: entry.h,
            generation: self.generation,
        }
    }

    /// Insert a glyph bitmap. On overflow the atlas is cleared once and the
    /// insertion retried, so a pathological font/zoom can never stall the
    /// renderer in an eviction loop.
    pub fn insert(&mut self, key: GlyphKey, w: u32, h: u32, bitmap: &[u8]) -> Option<AtlasSlot> {
        if w == 0 || h == 0 {
            // Whitespace: represented by a zero-size slot at the origin.
            return Some(AtlasSlot {
                uv: [0.0, 0.0, 0.0, 0.0],
                width: 0,
                height: 0,
                generation: self.generation,
            });
        }
        if let Some(slot) = self.lookup(key) {
            return Some(slot);
        }
        if let Some(entry) = self.allocate(key, w, h, bitmap) {
            return Some(self.slot_of(&entry));
        }
        self.reset();
        self.allocate(key, w, h, bitmap).map(|e| self.slot_of(&e))
    }

    fn allocate(&mut self, key: GlyphKey, w: u32, h: u32, bitmap: &[u8]) -> Option<Entry> {
        if w + 2 > self.width || h + 2 > self.height {
            return None;
        }
        // 1 px padding stops bilinear sampling from bleeding between glyphs.
        let (x, y) = self.find_space(w + 1, h + 1)?;
        for (row, chunk) in bitmap.chunks(w as usize).enumerate() {
            let dst = ((y + row as u32) * self.width + x) as usize;
            let len = chunk.len().min(w as usize);
            self.pixels[dst..dst + len].copy_from_slice(&chunk[..len]);
        }
        self.clock += 1;
        let entry = Entry {
            x,
            y,
            w,
            h,
            last_used: self.clock,
        };
        self.entries.insert(key, entry);
        self.mark_dirty(x, y, w, h);
        Some(entry)
    }

    fn find_space(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        // Try existing shelves first.
        for shelf in self.shelves.iter_mut() {
            if shelf.height >= h && shelf.x + w <= self.width {
                let x = shelf.x;
                let y = shelf.y;
                shelf.x += w;
                return Some((x, y));
            }
        }
        // New shelf below the last one.
        let next_y = self.shelves.last().map(|s| s.y + s.height).unwrap_or(0);
        if next_y + h > self.height {
            return None;
        }
        self.shelves.push(Shelf {
            y: next_y,
            height: h,
            x: w,
        });
        Some((0, next_y))
    }

    fn mark_dirty(&mut self, x: u32, y: u32, w: u32, h: u32) {
        self.dirty = Some(match self.dirty {
            None => (x, y, w, h),
            Some((dx, dy, dw, dh)) => {
                let nx = dx.min(x);
                let ny = dy.min(y);
                let nr = (dx + dw).max(x + w);
                let nb = (dy + dh).max(y + h);
                (nx, ny, nr - nx, nb - ny)
            }
        });
    }

    /// Clear pixels and packing state. The texture size never changes, so the
    /// GL object can be reused; only the contents are re-uploaded.
    pub fn reset(&mut self) {
        self.pixels.fill(0);
        self.shelves.clear();
        self.entries.clear();
        self.generation = self.generation.wrapping_add(1);
        self.full_upload = true;
        self.dirty = None;
    }

    /// Number of cached glyphs.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove one glyph (font unload). Compaction happens on `reset`.
    pub fn forget_glyph(&mut self, key: GlyphKey) {
        self.entries.remove(&key);
    }

    pub fn forget_font(&mut self, font: u8) {
        self.entries.retain(|k, _| k.font != font);
    }

    /// Total bytes the caller must upload: whole atlas when `full_upload`.
    pub fn take_upload(&mut self) -> Option<(bool, (u32, u32, u32, u32))> {
        if self.full_upload {
            self.full_upload = false;
            self.dirty = None;
            return Some((true, (0, 0, self.width, self.height)));
        }
        let dirty = self.dirty.take()?;
        Some((false, dirty))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(ch: char) -> GlyphKey {
        GlyphKey::new(0, ch, 16.0)
    }

    #[test]
    fn inserts_and_looks_up() {
        let mut atlas = Atlas::new(64, 64);
        let bitmap = vec![255u8; 8 * 8];
        let slot = atlas.insert(key('A'), 8, 8, &bitmap).unwrap();
        assert_eq!(slot.width, 8);
        assert!(slot.uv[2] > slot.uv[0]);
        assert_eq!(atlas.lookup(key('A')).unwrap().uv, slot.uv);
        assert_eq!(atlas.len(), 1);
    }

    #[test]
    fn zero_size_glyphs_are_free() {
        let mut atlas = Atlas::new(64, 64);
        let slot = atlas.insert(key(' '), 0, 0, &[]).unwrap();
        assert_eq!(slot.width, 0);
        assert_eq!(atlas.len(), 0);
    }

    #[test]
    fn overflow_resets_and_reuses() {
        let mut atlas = Atlas::new(64, 64);
        let bitmap = vec![1u8; 32 * 32];
        atlas.insert(key('A'), 32, 32, &bitmap).unwrap();
        let gen = atlas.generation();
        let slot = atlas.insert(key('B'), 32, 32, &bitmap).unwrap();
        assert_eq!(slot.generation, gen + 1, "atlas should reset once");
        // Second glyph is present after the reset.
        assert!(atlas.lookup(key('B')).is_some());
        assert!(atlas.full_upload);
    }

    #[test]
    fn oversized_glyph_fails_without_hanging() {
        let mut atlas = Atlas::new(64, 64);
        assert!(atlas.insert(key('X'), 100, 100, &[]).is_none());
    }

    #[test]
    fn dirty_region_tracks_edits() {
        let mut atlas = Atlas::new(64, 64);
        let bitmap = vec![9u8; 8 * 8];
        atlas.insert(key('A'), 8, 8, &bitmap).unwrap();
        let (full, (_, _, w, h)) = atlas.take_upload().unwrap();
        assert!(full, "first upload is always full");
        assert_eq!((w, h), (64, 64));
        atlas.insert(key('B'), 4, 4, &bitmap[..16]).unwrap();
        let (full, (x, y, w, h)) = atlas.take_upload().unwrap();
        assert!(!full);
        assert!(x + w <= 64 && y + h <= 64);
        assert!(atlas.take_upload().is_none());
    }

    #[test]
    fn forget_font_removes_entries() {
        let mut atlas = Atlas::new(64, 64);
        let bitmap = vec![1u8; 4 * 4];
        atlas
            .insert(GlyphKey::new(1, 'a', 12.0), 4, 4, &bitmap)
            .unwrap();
        atlas
            .insert(GlyphKey::new(2, 'a', 12.0), 4, 4, &bitmap)
            .unwrap();
        atlas.forget_font(1);
        assert_eq!(atlas.len(), 1);
        assert!(atlas.lookup(GlyphKey::new(1, 'a', 12.0)).is_none());
    }

    #[test]
    fn sizes_round_to_the_nearest_whole_pixel() {
        assert_eq!(raster_px(13.4), 13.0);
        assert_eq!(raster_px(13.5), 14.0);
        assert_eq!(raster_px(13.6), 14.0);
        assert_eq!(raster_px(0.2), 1.0);
        assert_eq!(raster_px(9000.0), 512.0);
        assert_eq!(raster_px(f32::NAN), 1.0);
        // Same pixel size, same glyph: a fractional request never makes a
        // second bitmap for a size that renders identically.
        assert_eq!(GlyphKey::new(0, 'a', 13.6), GlyphKey::new(0, 'a', 14.0));
        assert_ne!(GlyphKey::new(0, 'a', 13.4), GlyphKey::new(0, 'a', 14.0));
    }

    #[test]
    fn the_blur_level_is_part_of_the_identity() {
        let sharp = GlyphKey::new(0, 'a', 20.0);
        let soft = GlyphKey::blurred(0, 'a', 20.0, 3);
        assert_ne!(sharp, soft);
        assert_eq!(sharp, GlyphKey::blurred(0, 'a', 20.0, 0));
        // Absurd radii are clamped instead of allocating absurd bitmaps.
        assert_eq!(GlyphKey::blurred(0, 'a', 20.0, 200).blur, MAX_BLUR);

        let mut atlas = Atlas::new(64, 64);
        atlas.insert(sharp, 8, 8, &[9u8; 64]).unwrap();
        atlas.insert(soft, 10, 10, &[3u8; 100]).unwrap();
        assert_eq!(atlas.len(), 2);
        assert_eq!(atlas.lookup(sharp).unwrap().width, 8);
        assert_eq!(atlas.lookup(soft).unwrap().width, 10);
        atlas.forget_glyph(soft);
        assert!(atlas.lookup(soft).is_none());
        assert!(atlas.lookup(sharp).is_some());
    }

    #[test]
    fn the_glyph_hasher_spreads_neighbouring_keys() {
        use std::hash::{BuildHasher, BuildHasherDefault};
        let build = BuildHasherDefault::<GlyphHasher>::default();
        let mut seen = std::collections::HashSet::new();
        for ch in 'a'..='z' {
            for blur in 0..6u8 {
                seen.insert(build.hash_one(GlyphKey::blurred(0, ch, 20.0, blur)));
            }
        }
        assert_eq!(seen.len(), 26 * 6, "no two of these keys may collide");
    }

    #[test]
    fn memory_is_fixed() {
        let mut atlas = Atlas::new(256, 256);
        let before = atlas.bytes();
        for i in 0..200u32 {
            atlas.insert(
                GlyphKey::new(
                    0,
                    char::from_u32('a' as u32 + i % 26).unwrap(),
                    i as f32 % 20.0 + 1.0,
                ),
                6,
                6,
                &[7u8; 36],
            );
        }
        assert_eq!(atlas.bytes(), before);
    }
}
