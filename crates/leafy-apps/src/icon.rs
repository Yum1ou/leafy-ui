//! Icons of the apps' buttons, named by their Phosphor codepoints
//! ([`set_faces`] lets the shell draw another family in their place). The shell loads the icon faces
//! into the text engine everything shares (`leafy_shell::iconfont::load`,
//! Bold is face 5); without them the buttons fall back to a text label.

use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::text::{TextEngine, TextQuad};
use leafy_render::Scene;

const BOLD: u8 = 5;

static FACES: std::sync::OnceLock<fn(char) -> (char, u8)> = std::sync::OnceLock::new();

/// Who knows the icon family in use: a glyph's stand-in and its face.
pub fn set_faces(f: fn(char) -> (char, u8)) {
    let _ = FACES.set(f);
}

pub const X: char = '\u{e4f6}';
pub const CARET_LEFT: char = '\u{e138}';
pub const CARET_RIGHT: char = '\u{e13a}';
pub const CARET_UP: char = '\u{e13c}';
pub const ARROW_UP: char = '\u{e08e}';
pub const HOUSE: char = '\u{e2c6}';
pub const DESKTOP: char = '\u{e560}';
pub const FILE: char = '\u{e230}';
pub const FILE_TEXT: char = '\u{e23a}';
pub const FILE_IMAGE: char = '\u{ea24}';
pub const FILE_AUDIO: char = '\u{ea20}';
pub const FILE_VIDEO: char = '\u{ea22}';
pub const FILE_CODE: char = '\u{e914}';
pub const FILE_PDF: char = '\u{e702}';
pub const FILE_ZIP: char = '\u{e958}';
pub const DOWNLOAD: char = '\u{e20c}';
pub const IMAGE: char = '\u{e2ca}';
pub const MUSIC_NOTES: char = '\u{e340}';
pub const FILM_STRIP: char = '\u{e792}';
pub const TRASH: char = '\u{e4a6}';
pub const FOLDER: char = '\u{e25a}';
pub const FOLDER_PLUS: char = '\u{e25e}';
pub const MAGNIFYING_GLASS: char = '\u{e30c}';
pub const EYE: char = '\u{e220}';
pub const EYE_SLASH: char = '\u{e224}';
pub const LIST: char = '\u{e2f0}';
pub const SQUARES_FOUR: char = '\u{e464}';
pub const ARROWS_DOWN_UP: char = '\u{e098}';
pub const COPY: char = '\u{e1ca}';
pub const SCISSORS: char = '\u{eae0}';
pub const CLIPBOARD: char = '\u{e196}';
pub const PENCIL: char = '\u{e3b4}';
pub const HARD_DRIVE: char = '\u{e29e}';
pub const EJECT: char = '\u{e212}';

/// `ch` centred in `button`, its ink box `size` px tall; `fallback` as
/// text when the icon face is not loaded.
#[allow(clippy::too_many_arguments)]
pub fn draw(scene: &mut Scene, text: &mut TextEngine, quads: &mut Vec<TextQuad>, button: Rect, ch: char, size: f32, color: Color, fallback: &str) {
    let (ch, face) = FACES.get().map_or((ch, BOLD), |f| f(ch));
    let area = Rect::new(button.x + (button.w - size) * 0.5, button.y + (button.h - size) * 0.5, size, size);
    let fit = text.glyph_metrics(face, ch, area.h).filter(|m| m.0 > 0 && m.1 > 0).and_then(|(pw, ph, ..)| {
        let px = area.h * (area.w / pw as f32).min(area.h / ph as f32);
        text.glyph_metrics(face, ch, px).map(|m| (px, m))
    });
    quads.clear();
    match fit {
        Some((px, (w, h, xmin, ymin, _))) => {
            let (w, h) = (w as f32, h as f32);
            let left = area.x + (area.w - w) * 0.5;
            let top = area.y + (area.h - h) * 0.5;
            let mut buf = [0u8; 4];
            text.layout(ch.encode_utf8(&mut buf), face, px, left - xmin as f32, top + ymin as f32 + h, color, quads);
        }
        None => {
            let px = size * 1.1;
            let w = text.measure(fallback, 1, px);
            text.layout(fallback, 1, px, button.x + (button.w - w) * 0.5, button.y + button.h * 0.5 + px * 0.36, color, quads);
        }
    }
    scene.push_text(quads, Some(button));
}
