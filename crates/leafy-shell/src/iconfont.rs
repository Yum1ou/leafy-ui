//! Phosphor icon font: every flat icon in the shell is a `.ttf` glyph.
//!
//! The font is embedded, so no theme, no SVG and no PNG is needed for the
//! status bar, the dock fallbacks or the launcher mark. Two weights ship:
//! Fill (default) and Bold, picked in Settings → Appearance → Icon weight.
//!
//! Glyphs are drawn through the text engine, so they share its atlas, its
//! cache and its colour control. The battery is the one exception: it uses the
//! Regular empty-battery outline and a level fill drawn inside it.

use crate::Color;
use leafy_core::config::IconWeight;
use leafy_render::{Rect, Scene, TextEngine};

/// Font ids 0..3 belong to the text faces (see `fonts`); icons use 4..=6.
pub const FILL: u8 = 4;
pub const BOLD: u8 = 5;
/// Regular weight. Only the battery outline uses it, so the level fill reads
/// the same in both icon weights.
pub const REGULAR: u8 = 6;

const FILL_TTF: &[u8] = include_bytes!("../assets/fonts/Phosphor-Fill.ttf");
const BOLD_TTF: &[u8] = include_bytes!("../assets/fonts/Phosphor-Bold.ttf");
const REGULAR_TTF: &[u8] = include_bytes!("../assets/fonts/Phosphor.ttf");

/// Phosphor codepoints (identical in every weight).
pub mod glyph {
    pub const BATTERY_EMPTY: char = '\u{e0be}';
    pub const BELL: char = '\u{e0ce}';
    pub const POWER: char = '\u{e3da}';
    pub const WIFI_HIGH: char = '\u{e4ea}';
    pub const WIFI_SLASH: char = '\u{e4f2}';
    pub const SPEAKER_SLASH: char = '\u{e45a}';
    pub const SPEAKER_LOW: char = '\u{e44c}';
    pub const SPEAKER_HIGH: char = '\u{e44a}';
    pub const CARET_DOWN: char = '\u{e136}';
    pub const SPARKLE: char = '\u{e6a2}';
    pub const TERMINAL: char = '\u{eae8}';
    pub const FOLDER: char = '\u{e25a}';
    pub const GLOBE: char = '\u{e288}';
    pub const SQUARES: char = '\u{e464}';
}

pub fn font_for(weight: IconWeight) -> u8 {
    match weight {
        IconWeight::Bold => BOLD,
        IconWeight::Fill => FILL,
    }
}

/// Load Fill, Bold and Regular. Returns false when a face is missing, in
/// which case the callers draw nothing instead of half an icon set.
pub fn load(engine: &mut TextEngine) -> bool {
    let fill = engine
        .load_font(FILL, "Phosphor Fill", FILL_TTF.to_vec())
        .is_ok();
    let bold = engine
        .load_font(BOLD, "Phosphor Bold", BOLD_TTF.to_vec())
        .is_ok();
    let regular = engine
        .load_font(REGULAR, "Phosphor", REGULAR_TTF.to_vec())
        .is_ok();
    fill && bold && regular
}

/// Draw one glyph, centred, as large as fits in `area` with its ink box.
pub fn draw(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    weight: IconWeight,
    color: Color,
) {
    let _ = draw_ink(scene, text, area, ch, font_for(weight), color);
}

/// Battery: Regular empty-battery outline with a fill inside that tracks the
/// exact level (Android 16), instead of five stepped variants.
pub fn battery(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    level: f32,
    color: Color,
    fill: Color,
) -> Rect {
    let ink = draw_ink(scene, text, area, glyph::BATTERY_EMPTY, REGULAR, color);
    let Some(ink) = ink else {
        return area;
    };
    // Inner cavity of the 256px Phosphor artwork, as a fraction of its ink box.
    let (left, right, top, bottom) = (0.125, 0.797, 0.36, 0.64);
    let inner = Rect::new(
        ink.x + ink.w * left,
        ink.y + ink.h * top,
        ink.w * (right - left),
        ink.h * (bottom - top),
    );
    let w = inner.w * level.clamp(0.0, 1.0);
    if w > 0.5 {
        scene.push_solid(
            Rect::new(inner.x, inner.y, w, inner.h),
            (inner.h * 0.32).min(w * 0.5),
            fill,
        );
    }
    ink
}

/// Rasterise and place one glyph, then return its ink box on screen.
fn draw_ink(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    font: u8,
    color: Color,
) -> Option<Rect> {
    if area.w <= 0.0 || area.h <= 0.0 {
        return None;
    }
    let (pw, ph, _, _, _) = text.glyph_metrics(font, ch, area.h)?;
    if pw == 0 || ph == 0 {
        return None;
    }
    let fit = (area.w / pw as f32).min(area.h / ph as f32);
    let px = area.h * fit;
    let (w, h, xmin, ymin, _) = text.glyph_metrics(font, ch, px)?;
    let (w, h) = (w as f32, h as f32);
    let left = area.x + (area.w - w) * 0.5;
    let top = area.y + (area.h - h) * 0.5;
    let baseline = top + ymin as f32 + h;
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    let mut quads = Vec::with_capacity(1);
    text.layout(s, font, px, left - xmin as f32, baseline, color, &mut quads);
    scene.push_text(&quads, Some(area));
    Some(Rect::new(left, top, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_codepoint_exists_in_all_weights() {
        let mut text = TextEngine::new(512);
        assert!(load(&mut text), "embedded Phosphor fonts must load");
        let chars = [
            glyph::BATTERY_EMPTY,
            glyph::BELL,
            glyph::POWER,
            glyph::WIFI_HIGH,
            glyph::WIFI_SLASH,
            glyph::SPEAKER_SLASH,
            glyph::SPEAKER_LOW,
            glyph::SPEAKER_HIGH,
            glyph::CARET_DOWN,
            glyph::SPARKLE,
            glyph::TERMINAL,
            glyph::FOLDER,
            glyph::GLOBE,
            glyph::SQUARES,
        ];
        for font in [FILL, BOLD, REGULAR] {
            for ch in chars {
                let (w, h, ..) = text
                    .glyph_metrics(font, ch, 24.0)
                    .unwrap_or_else(|| panic!("{ch:?} missing in font {font}"));
                assert!(w > 0 && h > 0, "{ch:?} has an empty bitmap in font {font}");
            }
        }
    }
}
