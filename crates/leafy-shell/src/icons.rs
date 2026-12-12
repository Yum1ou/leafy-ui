//! Iconography: Phosphor glyphs from an embedded `.ttf`.
//!
//! Every flat icon (status bar, tray chevron, launcher mark, dock fallbacks)
//! comes from the Phosphor icon font through `iconfont`. Only the workspace
//! pills and the notification badge stay geometric primitives: they are
//! shapes, not icons.

use crate::iconfont::{self, glyph};
use crate::Color;
use leafy_core::config::IconWeight;
use leafy_render::{Rect, Scene, TextEngine};

pub fn rect(scene: &mut Scene, r: Rect, radius: f32, color: Color) {
    scene.push_solid(r, radius, color);
}

pub fn dot(scene: &mut Scene, cx: f32, cy: f32, radius: f32, color: Color) {
    rect(
        scene,
        Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0),
        radius,
        color,
    );
}

/// Geometry of the workspace indicator, shared by painting and hit testing so
/// the two can never disagree. Glitter Bar.qml: idle 12×12 (r4), active
/// 26×12 (r6), gap 7.
pub fn workspace_rects(area: Rect, items: &[(u8, usize, bool)]) -> Vec<(u8, Rect)> {
    let scale = (area.h / 38.0).clamp(0.5, 3.0);
    let (idle, active, gap) = (12.0 * scale, 26.0 * scale, 7.0 * scale);
    let h = 12.0 * scale;
    let total_w: f32 = items.iter().map(|(_, _, a)| if *a { active } else { idle }).sum::<f32>()
        + gap * (items.len().saturating_sub(1) as f32);
    let mut x = area.x + (area.w - total_w) * 0.5;
    let y = area.y + (area.h - h) * 0.5;
    items
        .iter()
        .map(|(id, _, a)| {
            let w = if *a { active } else { idle };
            let r = Rect::new(x, y, w, h);
            x += w + gap;
            (*id, r)
        })
        .collect()
}

/// Workspace indicator: thick pills. Active = wide primary pill, occupied =
/// solid dot, empty = muted dot.
pub fn workspaces(
    scene: &mut Scene,
    area: Rect,
    items: &[(u8, usize, bool)],
    color: Color,
    active_color: Color,
) {
    let scale = (area.h / 38.0).clamp(0.5, 3.0);
    for ((_, occupied, active), (_, item)) in items.iter().zip(workspace_rects(area, items).iter()) {
        if *active {
            // Wide pill: 26×12, radius 6.
            rect(scene, *item, 6.0 * scale, active_color);
        } else {
            // Rounded square: 12×12, radius 4.
            rect(
                scene,
                *item,
                4.0 * scale,
                if *occupied > 0 { color } else { color.with_alpha(0.45) },
            );
        }
    }
}

/// Launcher / start mark: a Phosphor sparkle.
pub fn start_star(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    color: Color,
    weight: IconWeight,
) {
    iconfont::draw(scene, text, area, glyph::SPARKLE, weight, color);
}

/// Battery: Phosphor Regular empty-battery outline with a fill inside that
/// tracks the exact level (Android 14+), not five stepped variants.
pub fn battery(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    level: f32,
    outline: Color,
    fill: Color,
) -> iconfont::BatteryGeometry {
    iconfont::battery(scene, text, area, level, outline, fill)
}

/// Number inside the battery, knocked out of the fill at `split`. The label
/// is fitted to the cavity and centred on its drawn pixels.
pub fn battery_label(
    scene: &mut Scene,
    text: &mut TextEngine,
    label: &str,
    cavity: Rect,
    split: f32,
    over: Color,
    under: Color,
) {
    iconfont::knockout_text(
        scene,
        text,
        label,
        iconfont::FONT_BOLD,
        cavity,
        split,
        over,
        under,
    );
}

/// Power: a Phosphor power glyph.
pub fn power(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    color: Color,
    weight: IconWeight,
) {
    iconfont::draw(scene, text, area, glyph::POWER, weight, color);
}

/// Network: Wi-Fi glyph, dimmed and slashed when offline.
pub fn network(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    online: bool,
    color: Color,
    weight: IconWeight,
) {
    if online {
        iconfont::draw(scene, text, area, glyph::WIFI_HIGH, weight, color);
    } else {
        iconfont::draw(
            scene,
            text,
            area,
            glyph::WIFI_SLASH,
            weight,
            color.with_alpha(0.45),
        );
    }
}

/// Volume: muted, low or high speaker with the matching sound-wave count.
pub fn volume(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    level: f32,
    color: Color,
    weight: IconWeight,
) {
    let level = level.clamp(0.0, 1.0);
    let ch = if level <= 0.001 {
        glyph::SPEAKER_SLASH
    } else if level < 0.5 {
        glyph::SPEAKER_LOW
    } else {
        glyph::SPEAKER_HIGH
    };
    iconfont::draw(scene, text, area, ch, weight, color);
}

/// Tray expander: a Phosphor caret.
pub fn tray_arrow(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    color: Color,
    weight: IconWeight,
) {
    iconfont::draw(scene, text, area, glyph::CARET_DOWN, weight, color);
}

/// Notifications bell with an optional primary badge dot (count > 0).
pub fn bell(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    color: Color,
    badge: Color,
    count: usize,
    weight: IconWeight,
) {
    iconfont::draw(scene, text, area, glyph::BELL, weight, color);
    if count > 0 {
        let s = area.w.min(area.h);
        dot(
            scene,
            area.x + area.w * 0.5 + s * 0.30,
            area.y + area.h * 0.5 - s * 0.30,
            (s * 0.11).max(2.0),
            badge,
        );
    }
}

/// Which fallback mark an app gets when no PNG icon is installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppGlyph {
    Terminal,
    Files,
    Web,
    Generic,
}

pub fn app_glyph_kind(id: &str, name: &str) -> AppGlyph {
    let s = format!("{id} {name}").to_lowercase();
    if ["term", "kitty", "foot", "alacritty", "wezterm", "konsole", "console"]
        .iter()
        .any(|k| s.contains(k))
    {
        AppGlyph::Terminal
    } else if ["dolphin", "nautilus", "files", "pcmanfm", "thunar", "file manager"]
        .iter()
        .any(|k| s.contains(k))
    {
        AppGlyph::Files
    } else if ["firefox", "chrom", "browser", "webkit", "epiphany", "brave"]
        .iter()
        .any(|k| s.contains(k))
    {
        AppGlyph::Web
    } else {
        AppGlyph::Generic
    }
}

/// Draw the fallback mark centred in `area` (the dock tile).
pub fn app_glyph(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    kind: AppGlyph,
    color: Color,
    weight: IconWeight,
) {
    let s = area.w.min(area.h) * 0.62;
    let draw = Rect::new(
        area.x + (area.w - s) * 0.5,
        area.y + (area.h - s) * 0.5,
        s,
        s,
    );
    let ch = match kind {
        AppGlyph::Terminal => glyph::TERMINAL,
        AppGlyph::Files => glyph::FOLDER,
        AppGlyph::Web => glyph::GLOBE,
        AppGlyph::Generic => glyph::SQUARES,
    };
    iconfont::draw(scene, text, draw, ch, weight, color);
}

/// Generic app tile: a letter on the uniform disc. The caller already paints
/// the disc (Glitter `IconShape`), so this only draws the glyph.
pub fn app_tile(
    scene: &mut Scene,
    area: Rect,
    _color: Color,
    glyph: char,
    text: &mut leafy_render::TextEngine,
    fg: Color,
) {
    if glyph.is_ascii_alphanumeric() {
        let size = area.h * 0.44;
        let mut quads = Vec::new();
        text.layout(
            &glyph.to_uppercase().to_string(),
            2,
            size,
            area.x + area.w * 0.5 - size * 0.32,
            area.y + area.h * 0.5 + size * 0.34,
            fg,
            &mut quads,
        );
        scene.push_text(&quads, None);
    }
}
