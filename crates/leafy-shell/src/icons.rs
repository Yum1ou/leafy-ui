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

/// Activeness of each item (1 = the wide active pill) taken from the plain
/// `active` flags — the resting state and what hit testing uses.
fn rest_fx(items: &[(u8, usize, bool)]) -> Vec<f32> {
    items.iter().map(|(_, _, a)| if *a { 1.0 } else { 0.0 }).collect()
}

/// Geometry of the workspace indicator, shared by painting and hit testing so
/// the two can never disagree. Glitter Bar.qml: idle 12×12 (r4), active
/// 26×12 (r6), gap 7. `fx[i]` is how active item `i` is (0..1, may overshoot a
/// little while a spring settles); a missing entry falls back to the flag.
///
/// Taller than wide: the pills of a bar on a side of the screen, top to bottom.
pub fn workspace_rects_fx(area: Rect, items: &[(u8, usize, bool)], fx: &[f32]) -> Vec<(u8, Rect)> {
    if area.h > area.w {
        let turned = Rect::new(area.y, area.x, area.h, area.w);
        return workspace_rects_fx(turned, items, fx).into_iter().map(|(id, r)| (id, Rect::new(r.y, r.x, r.h, r.w))).collect();
    }
    // A thick bar has bigger pills, but only as big as its element allows.
    let rest = items.iter().map(|(_, _, a)| if *a { 26.0 } else { 12.0 }).sum::<f32>() + 7.0 * items.len().saturating_sub(1) as f32;
    let scale = (area.h / 38.0).min(area.w / (rest + 20.0)).clamp(0.3, 3.0);
    let (idle, active, gap) = (12.0 * scale, 26.0 * scale, 7.0 * scale);
    let h = 12.0 * scale;
    let width = |i: usize, flag: bool| {
        let t = fx.get(i).copied().unwrap_or(if flag { 1.0 } else { 0.0 });
        (idle + (active - idle) * t).max(idle * 0.6)
    };
    let total_w: f32 = items.iter().enumerate().map(|(i, (_, _, a))| width(i, *a)).sum::<f32>()
        + gap * (items.len().saturating_sub(1) as f32);
    let mut x = area.x + (area.w - total_w) * 0.5;
    let y = area.y + (area.h - h) * 0.5;
    items
        .iter()
        .enumerate()
        .map(|(i, (id, _, a))| {
            let w = width(i, *a);
            let r = Rect::new(x, y, w, h);
            x += w + gap;
            (*id, r)
        })
        .collect()
}

/// Resting geometry (hit testing): the active pill at full width.
pub fn workspace_rects(area: Rect, items: &[(u8, usize, bool)]) -> Vec<(u8, Rect)> {
    workspace_rects_fx(area, items, &rest_fx(items))
}

/// Workspace indicator: thick pills. Active = wide primary pill, occupied =
/// solid dot, empty = muted dot. `fx` animates the pills between states:
/// width, corner radius and colour all follow the same 0..1 value, so moving
/// to another workspace stretches one pill while the old one shrinks back.
pub fn workspaces_fx(
    scene: &mut Scene,
    area: Rect,
    items: &[(u8, usize, bool)],
    fx: &[f32],
    color: Color,
    active_color: Color,
) {
    let scale = (area.h.min(area.w) / 38.0).clamp(0.5, 3.0);
    for (i, ((_, occupied, active), (_, item))) in items
        .iter()
        .zip(workspace_rects_fx(area, items, fx).iter())
        .enumerate()
    {
        let t = fx
            .get(i)
            .copied()
            .unwrap_or(if *active { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0);
        let idle_color = if *occupied > 0 { color } else { color.with_alpha(0.45) };
        let fill = idle_color.mix(active_color, t);
        // Rounded square (r4) ↔ wide pill (r6).
        rect(scene, *item, (4.0 + 2.0 * t) * scale, fill);
    }
}

/// Resting indicator (no animation state).
pub fn workspaces(
    scene: &mut Scene,
    area: Rect,
    items: &[(u8, usize, bool)],
    color: Color,
    active_color: Color,
) {
    workspaces_fx(scene, area, items, &rest_fx(items), color, active_color);
}

/// The flag in the leaf (`leafy_core::pride`), none: its plain colour.
static STRIPES: std::sync::Mutex<Vec<Color>> = std::sync::Mutex::new(Vec::new());

pub fn set_pride(flag: &str) {
    let new = leafy_core::pride::stripes(flag);
    if let Ok(mut s) = STRIPES.lock() {
        if *s != new {
            *s = new;
        }
    }
}

/// Launcher / start mark: a leaf (Leafy).
pub fn start_star(
    scene: &mut Scene,
    text: &mut TextEngine,
    area: Rect,
    color: Color,
    weight: IconWeight,
) {
    let stripes = STRIPES.lock().map(|s| s.clone()).unwrap_or_default();
    if stripes.is_empty() {
        return iconfont::draw(scene, text, area, glyph::LEAF, weight, color);
    }
    // The leaf's own height, cut into the flag's stripes.
    let (top, h) = (area.y + area.h * 0.08, area.h * 0.84 / stripes.len() as f32);
    for (i, c) in stripes.iter().enumerate() {
        let y0 = if i == 0 { area.y } else { (top + h * i as f32).round() };
        let y1 = if i + 1 == stripes.len() { area.bottom() } else { (top + h * (i + 1) as f32).round() };
        iconfont::draw_part(scene, text, area, glyph::LEAF, weight, c.with_alpha(color.a as f32 / 255.0), Rect::new(area.x - 2.0, y0, area.w + 4.0, y1 - y0));
    }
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
