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

/// Text face id for the bold label inside the battery (see `fonts`).
pub const FONT_BOLD: u8 = 2;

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
    pub const MAGNIFYING_GLASS: char = '\u{e30c}';
    pub const GEAR: char = '\u{e270}';
    pub const SPARKLE: char = '\u{e6a2}';
    pub const TERMINAL: char = '\u{eae8}';
    pub const FOLDER: char = '\u{e25a}';
    pub const GLOBE: char = '\u{e288}';
    pub const SQUARES: char = '\u{e464}';
    pub const BLUETOOTH: char = '\u{e0da}';
    pub const MOON: char = '\u{e330}';
    pub const SUN: char = '\u{e472}';
    pub const PENCIL: char = '\u{e3b4}';
    pub const CHECK: char = '\u{e182}';
    pub const LOCK: char = '\u{e2fa}';
    pub const CAMERA: char = '\u{e10e}';
    pub const PLAY: char = '\u{e3d0}';
    pub const PAUSE: char = '\u{e39e}';
    pub const SKIP_FORWARD: char = '\u{e5a6}';
    pub const SKIP_BACK: char = '\u{e5a4}';
    pub const MINUS: char = '\u{e32a}';
    pub const PLUS: char = '\u{e3d4}';
    pub const MUSIC_NOTES: char = '\u{e340}';
    pub const PALETTE: char = '\u{e6c8}';
    pub const IMAGE: char = '\u{e2ca}';
    pub const DESKTOP: char = '\u{e560}';
    pub const SLIDERS: char = '\u{e434}';
    pub const EYEDROPPER: char = '\u{e568}';
    pub const LEAF: char = '\u{e2da}';
    pub const CLIPBOARD: char = '\u{e196}';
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

/// Battery parts, so the caller can put the number in the cavity.
pub struct BatteryGeometry {
    /// Drawn extent of the outline glyph.
    pub ink: Rect,
    /// Inner cavity where the fill and the digits live.
    pub cavity: Rect,
    /// Filled part of the cavity (grows from the left).
    pub fill: Rect,
}

/// Inner cavity of the 256px Phosphor artwork, as fractions of its ink box.
/// The ink box includes the terminal nub on the right, which is why these are
/// not symmetric: measured stroke bounds are x 24..208, y 72..184 inside an
/// ink box of x 7..256, y 56..200.
const CAVITY_X: (f32, f32) = (17.0 / 249.0, 201.0 / 249.0);
const CAVITY_Y: (f32, f32) = (16.0 / 144.0, 128.0 / 144.0);

/// Stroke width of the outline, as fractions of the ink box.
const STROKE_X: f32 = 17.0 / 249.0;
const STROKE_Y: f32 = 16.0 / 144.0;

/// How far the fill reaches into the stroke. The outline is drawn on top, so
/// the fill blends with the border instead of leaving a visible gap.
const FILL_OVERLAP: f32 = 0.5;

/// Battery: Regular empty-battery outline with a fill inside that tracks the
/// exact level (Android 14+), instead of five stepped variants.
pub fn battery(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    level: f32,
    outline: Color,
    fill: Color,
) -> BatteryGeometry {
    let ink = glyph_box(text, area, glyph::BATTERY_EMPTY, REGULAR)
        .map(|(ink, ..)| ink)
        .unwrap_or(area);
    let grow_x = ink.w * STROKE_X * FILL_OVERLAP;
    let grow_y = ink.h * STROKE_Y * FILL_OVERLAP;
    let cavity = Rect::new(
        ink.x + ink.w * CAVITY_X.0 - grow_x,
        ink.y + ink.h * CAVITY_Y.0 - grow_y,
        ink.w * (CAVITY_X.1 - CAVITY_X.0) + grow_x * 2.0,
        ink.h * (CAVITY_Y.1 - CAVITY_Y.0) + grow_y * 2.0,
    );
    let w = cavity.w * level.clamp(0.0, 1.0);
    let filled = Rect::new(cavity.x, cavity.y, w, cavity.h);
    // Square corners, and under the outline so the stroke stays crisp on top.
    if w > 0.5 {
        scene.push_solid(filled, 0.0, fill);
    }
    let _ = draw_ink(scene, text, area, glyph::BATTERY_EMPTY, REGULAR, outline);
    BatteryGeometry {
        ink,
        cavity,
        fill: filled,
    }
}

/// Draw `label` centred in `area`, split vertically at `split`.
///
/// Text cannot be cut by a rectangle in this renderer, so the glyph quads are
/// cropped at the split instead: the part over the fill takes `over`, the rest
/// takes `under`. That is the Android battery look, where the number is
/// knocked out of the fill.
pub fn knockout_text(
    scene: &mut Scene,
    text: &mut TextEngine,
    label: &str,
    font: u8,
    area: Rect,
    split: f32,
    over: Color,
    under: Color,
) {
    if label.is_empty() || area.w <= 1.0 || area.h <= 1.0 {
        return;
    }
    // Fit to the drawn pixels, not to line metrics: a probe layout gives the
    // exact ink box the digits will occupy.
    let mut probe = Vec::new();
    text.layout(label, font, area.h, 0.0, 0.0, under, &mut probe);
    let Some(ink) = quad_bounds(&probe) else {
        return;
    };
    let scale = (area.w * 0.88 / ink.w.max(0.01))
        .min(area.h * 0.8 / ink.h.max(0.01))
        .min(1.0);
    let px = area.h * scale;
    let mut quads = Vec::new();
    text.layout(label, font, px, 0.0, 0.0, under, &mut quads);
    let Some(ink) = quad_bounds(&quads) else {
        return;
    };
    let dx = area.x + (area.w - ink.w) * 0.5 - ink.x;
    let dy = area.y + (area.h - ink.h) * 0.5 - ink.y;
    for q in &mut quads {
        q.x += dx;
        q.y += dy;
    }
    let inside = crop_quads(&quads, area.x, split.min(area.right()), over);
    let outside = crop_quads(&quads, split.max(area.x), area.right(), under);
    scene.push_text(&inside, Some(area));
    scene.push_text(&outside, Some(area));
}

/// Bounding box of a laid-out run.
fn quad_bounds(quads: &[leafy_render::TextQuad]) -> Option<Rect> {
    let mut min_x = f32::MAX;
    let mut min_y = f32::MAX;
    let mut max_x = f32::MIN;
    let mut max_y = f32::MIN;
    for q in quads {
        min_x = min_x.min(q.x);
        min_y = min_y.min(q.y);
        max_x = max_x.max(q.x + q.w);
        max_y = max_y.max(q.y + q.h);
    }
    (max_x > min_x && max_y > min_y).then(|| Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
}

/// Keep only the part of every quad between `x0` and `x1`, with the UVs
/// adjusted so the glyph pixels stay put.
fn crop_quads(
    quads: &[leafy_render::TextQuad],
    x0: f32,
    x1: f32,
    color: Color,
) -> Vec<leafy_render::TextQuad> {
    let mut out = Vec::with_capacity(quads.len());
    for q in quads {
        if q.w <= 0.0 {
            continue;
        }
        let left = q.x.max(x0);
        let right = (q.x + q.w).min(x1);
        if right - left <= 0.01 {
            continue;
        }
        let t0 = (left - q.x) / q.w;
        let t1 = (right - q.x) / q.w;
        let u0 = q.uv[0] + (q.uv[2] - q.uv[0]) * t0;
        let u1 = q.uv[0] + (q.uv[2] - q.uv[0]) * t1;
        out.push(leafy_render::TextQuad {
            x: left,
            y: q.y,
            w: right - left,
            h: q.h,
            uv: [u0, q.uv[1], u1, q.uv[3]],
            color,
        });
    }
    out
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
    let (ink, px, xmin, ymin) = glyph_box(text, area, ch, font)?;
    let baseline = ink.y + ymin as f32 + ink.h;
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    let mut quads = Vec::with_capacity(1);
    text.layout(
        s,
        font,
        px,
        ink.x - xmin as f32,
        baseline,
        color,
        &mut quads,
    );
    scene.push_text(&quads, Some(area));
    Some(ink)
}

/// Where one glyph lands in `area`, plus the pixel size and the ink offsets
/// needed to lay it out.
fn glyph_box(
    text: &mut TextEngine,
    area: Rect,
    ch: char,
    font: u8,
) -> Option<(Rect, f32, i32, i32)> {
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
    Some((Rect::new(left, top, w, h), px, xmin, ymin))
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
            glyph::MAGNIFYING_GLASS,
            glyph::GEAR,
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
