//! Shared M3 Expressive pieces for the app windows, so they look like one
//! family: round tonal buttons (switched on: corners 0.3 × height),
//! connected button groups, grouped list rows with dynamic corners, a
//! checkbox, labels. Every interactive piece has a hover and press motion.

use crate::app::Ui;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Corners;

/// A menu's rows without a card behind them, as the shell's menus: one soft
/// shadow a row, then the rows themselves (`row_corners`).
pub fn menu_shadow(ui: &mut Ui, r: Rect, round: f32) {
    let s = ui.scale;
    ui.scene.push_shadow_off(r, 3.0 * s, round, Color::BLACK.with_alpha(0.2), 10.0 * s);
}

/// Phosphor Bold codepoints (the whole face is loaded).
pub mod glyph {
    pub use leafy_apps::icon::*;
    pub const PLUS: char = '\u{e3d4}';
    pub const CHECK: char = '\u{e182}';
    pub const TERMINAL: char = '\u{eae8}';
    pub const NOTE: char = '\u{e348}';
    pub const LIST_CHECKS: char = '\u{eadc}';
    pub const PUSH_PIN: char = '\u{e3e2}';
    pub const BACKSPACE: char = '\u{e0ae}';
    pub const DIVIDE: char = '\u{e1fa}';
    pub const MINUS: char = '\u{e32a}';
    pub const EQUALS: char = '\u{e21c}';
    pub const PERCENT: char = '\u{e3b6}';
    pub const HISTORY: char = '\u{e1a0}';
    pub const PLAY: char = '\u{e3d0}';
    pub const PAUSE: char = '\u{e39e}';
    pub const SKIP_BACK: char = '\u{e5a4}';
    pub const SKIP_FORWARD: char = '\u{e5a6}';
    pub const SHUFFLE: char = '\u{e422}';
    pub const SPEAKER: char = '\u{e44a}';
    pub const QUEUE: char = '\u{e6ac}';
    pub const IMAGES: char = '\u{e836}';
    pub const STAR: char = '\u{e46a}';
    pub const ARROW_LEFT: char = '\u{e058}';
    pub const ZOOM_IN: char = '\u{e310}';
    pub const ZOOM_OUT: char = '\u{e30e}';
    pub const ARROWS_OUT: char = '\u{e0a2}';
    pub const INFO: char = '\u{e2ce}';
    pub const FLAG: char = '\u{e244}';
    pub const MONITOR: char = '\u{e32e}';
    pub const CURSOR: char = '\u{e7c8}';
    pub const ROTATE: char = '\u{e094}';
    pub const UNDO: char = '\u{e038}';
    pub const PLUS_MINUS: char = '\u{e3d8}';
    pub const MUSIC_NOTE: char = '\u{e33c}';
    pub const MICROPHONE: char = '\u{e326}';
}

/// Text: regular face 0, medium/bold face 1.
pub const REGULAR: u8 = 0;
pub const BOLD: u8 = 1;

/// Returns where the text ends (x).
pub fn label(ui: &mut Ui, s: &str, font: u8, px: f32, x: f32, mid_y: f32, color: Color, clip: Rect) -> f32 {
    ui.quads.clear();
    let w = ui.text.layout(s, font, px * ui.scale, x, mid_y + px * ui.scale * 0.35, color, ui.quads);
    ui.scene.push_text(ui.quads, Some(clip));
    x + w
}

/// `s` cut with "…" to `max` pixels.
pub fn fit(ui: &Ui, s: &str, font: u8, px: f32, max: f32) -> String {
    ui.text.fit(s, font, px * ui.scale, max)
}

pub fn label_centered(ui: &mut Ui, s: &str, font: u8, px: f32, r: Rect, color: Color) {
    let w = ui.text.measure(s, font, px * ui.scale);
    label(ui, s, font, px, r.x + (r.w - w) * 0.5, r.y + r.h * 0.5, color, r);
}

pub fn icon(ui: &mut Ui, r: Rect, ch: char, px: f32, color: Color) {
    leafy_apps::icon::draw(ui.scene, ui.text, ui.quads, r, ch, px * ui.scale, color, "");
}

/// A card, a panel, a button, a chip or a key: its fill with the theme's
/// glass edge. Every control has it, so they all look alike.
pub use leafy_shell::pane;

/// Colour `i` of a set that belongs to the theme: its accent first, then
/// hues spread round it, all as strong and as light as each other.
pub fn tint(theme: &leafy_core::theme::Theme, i: usize) -> Color {
    const TURNS: [f64; 7] = [0.0, 60.0, -50.0, 130.0, -100.0, 180.0, 95.0];
    type Set = (Color, bool, [Color; 7]);
    thread_local!(static LAST: std::cell::Cell<Option<Set>> = const { std::cell::Cell::new(None) });
    let (base, light) = (theme.roles.primary, theme.roles.surface.luminance() > 0.5);
    let set = match LAST.get().filter(|l| l.0 == base && l.1 == light) {
        Some(l) => l.2,
        None => {
            use leafy_core::hct::Hct;
            let h = Hct::of(base);
            let set = TURNS.map(|d| if d == 0.0 { base } else { Hct::new(h.hue + d, h.chroma.clamp(26.0, 44.0), if light { 45.0 } else { 80.0 }).color() });
            LAST.set(Some((base, light, set)));
            set
        }
    };
    set[i % 7]
}

thread_local!(static TIP: std::cell::RefCell<Option<(Rect, String, f32)>> = const { std::cell::RefCell::new(None) });

/// An icon of a connected group: glyph, what it does (shown under the
/// pointer), switched on, can be used.
pub type Tool<'a> = (char, &'a str, bool, bool);

/// How wide `n` tools are.
pub fn tools_w(ui: &Ui, h: f32, n: usize) -> f32 {
    n as f32 * (h * 1.1 + 3.0 * ui.scale) - 3.0 * ui.scale
}

/// Icons that belong together as one connected group; returns their rects.
pub fn tools(ui: &mut Ui, id: &str, x: f32, y: f32, h: f32, list: &[Tool]) -> Vec<Rect> {
    let step = h * 1.1 + 3.0 * ui.scale;
    let n = list.len();
    let mut out = Vec::with_capacity(n);
    for (i, (ch, tip, on, enabled)) in list.iter().enumerate() {
        let r = Rect::new(x + i as f32 * step, y, h * 1.1, h);
        let key = format!("{id}:{i}");
        let (hov, k) = if *enabled { (ui.hover_mix(&key, r), ui.press_scale(&key, r)) } else { (0.0, 1.0) };
        let mix = ui.fx.mix(&format!("{key}:on"), *on as u8 as f32);
        let end = |outer: bool| {
            let rest = h * if outer { 0.5 } else { 0.18 };
            rest + (h * 0.3 - rest) * mix
        };
        let (l, rr) = (end(i == 0), end(i + 1 == n));
        let t = &ui.theme.roles;
        let bg = ui.theme.control().mix(t.container_highest, hov).mix(t.primary, mix);
        let fg = t.on_surface.mix(t.on_primary, mix).with_alpha(if *enabled { 1.0 } else { 0.35 });
        leafy_shell::pane(ui.scene, ui.theme, r, Corners { tl: l, bl: l, tr: rr, br: rr }, bg);
        icon(ui, r, *ch, h / ui.scale * 0.47 * k, fg);
        let over = ui.hovered(r) && !ui.pressed;
        let m = ui.fx.mix(&format!("{key}:tip"), over as u8 as f32);
        if over && !tip.is_empty() {
            TIP.set(Some((r, tip.to_string(), ((m - 0.94) / 0.06).clamp(0.0, 1.0))));
        }
        out.push(r);
    }
    out
}

/// Something else is open: no explanations over it.
pub fn no_tip() {
    TIP.take();
}

/// What the icon under the pointer does, over everything else.
pub fn paint_tip(ui: &mut Ui, area: Rect) {
    let Some((r, text, a)) = TIP.take().filter(|t| t.2 > 0.0) else { return };
    let s = ui.scale;
    let (w, h) = (ui.text.measure(&text, REGULAR, 12.5 * s) + 20.0 * s, 28.0 * s);
    let x = (r.x + (r.w - w) * 0.5).clamp(area.x + 4.0 * s, (area.right() - w - 4.0 * s).max(area.x));
    let y = if r.bottom() + h + 8.0 * s < area.bottom() { r.bottom() + 6.0 * s } else { r.y - h - 6.0 * s };
    let d = Rect::new(x, y, w, h);
    let at = ui.scene.cmds.len();
    ui.scene.push_solid(d, 9.0 * s, ui.theme.roles.on_surface);
    label_centered(ui, &text, REGULAR, 12.5, d, ui.theme.roles.surface.with_alpha(1.0));
    ui.scene.fade_from(at, a);
}

/// Cut what was drawn since `start` to the page `r`, with room at the sides
/// for buttons that grow under the pointer.
pub fn clip_page(ui: &mut Ui, start: usize, r: Rect) {
    let m = 3.0 * ui.scale;
    ui.scene.clip_from(start, Rect::new(r.x - m, r.y, r.w + 2.0 * m, r.h));
}

/// A rect scaled by `k` about its middle.
pub fn scaled(r: Rect, k: f32) -> Rect {
    let (w, h) = (r.w * k, r.h * k);
    Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5, w, h)
}

/// Round tonal icon button. `on`: switched on (primary container, corners
/// 0.3 × height). Returns the drawn rect.
pub fn icon_button(ui: &mut Ui, id: &str, r: Rect, ch: char, on: bool, enabled: bool) -> Rect {
    let t = &ui.theme.roles;
    let (hov, k) = if enabled { (ui.hover_mix(id, r), ui.press_scale(id, r)) } else { (0.0, 1.0) };
    let shape = ui.fx.mix(&format!("{id}:on"), if on { 1.0 } else { 0.0 });
    let d = scaled(r, k);
    let radius = d.h * (0.5 - 0.2 * shape);
    let base = ui.theme.control().mix(t.primary_container, shape);
    let lit = if on { t.primary_container.mix(t.primary, 0.14) } else { t.container_highest };
    leafy_shell::pane(ui.scene, ui.theme, d, Corners::uniform(radius), base.mix(lit, hov));
    let fg = if on { t.on_primary_container } else { t.on_surface };
    let fg = if enabled { fg } else { fg.with_alpha(0.35) };
    icon(ui, d, ch, 18.0 * k, fg);
    d
}

/// Filled (primary) or tonal pill with a label and an optional glyph.
pub fn pill_button(ui: &mut Ui, id: &str, r: Rect, ch: Option<char>, text: &str, filled: bool) -> Rect {
    let t = &ui.theme.roles;
    let hov = ui.hover_mix(id, r);
    let k = ui.press_scale(id, r);
    let d = scaled(r, k);
    let (bg, fg) = if filled { (t.primary, t.on_primary) } else { (ui.theme.control(), t.on_surface) };
    let lit = if filled { t.primary.mix(t.on_primary, 0.12) } else { t.container_highest };
    // Pressed: the pill squares a little (M3 Expressive shape morph).
    let held = ui.pressed && ui.hovered(r);
    leafy_shell::pane(ui.scene, ui.theme, d, Corners::uniform(d.h * if held { 0.3 } else { 0.5 }), bg.mix(lit, hov));
    let px = 14.0;
    let tw = ui.text.measure(text, BOLD, px * ui.scale);
    let gw = if ch.is_some() { 26.0 * ui.scale } else { 0.0 };
    let x = d.x + (d.w - tw - gw) * 0.5;
    if let Some(ch) = ch {
        icon(ui, Rect::new(x, d.y, 20.0 * ui.scale, d.h), ch, 17.0, fg);
    }
    label(ui, text, BOLD, px, x + gw, d.y + d.h * 0.5, fg, d);
    d
}

/// Corners of row `i` of `n` in a grouped list (Android 16): big at the
/// ends of the group, small where rows touch.
pub fn row_corners(i: usize, n: usize, big: f32, small: f32) -> Corners {
    let top = if i == 0 { big } else { small };
    let bottom = if i + 1 == n { big } else { small };
    Corners { tl: top, tr: top, br: bottom, bl: bottom }
}

/// A connected button group (M3 Expressive): the picked segment is primary
/// and rounder, the others tonal. Returns the segment rects.
pub fn segmented(ui: &mut Ui, id: &str, r: Rect, labels: &[(&str, char)], picked: usize) -> Vec<Rect> {
    let n = labels.len().max(1);
    let gap = 3.0 * ui.scale;
    let w = (r.w - gap * (n as f32 - 1.0)) / n as f32;
    let mut out = Vec::new();
    // Words before icons: these go when a label would be cut beside them.
    let room = w - 38.0 * ui.scale;
    let tight = labels.iter().any(|(text, _)| ui.text.measure(text, BOLD, 14.0 * ui.scale) > room);
    for (i, (text, ch)) in labels.iter().enumerate() {
        let seg = Rect::new(r.x + i as f32 * (w + gap), r.y, w, r.h);
        let key = format!("{id}:{i}");
        let on = ui.fx.mix(&format!("{key}:on"), if i == picked { 1.0 } else { 0.0 });
        let hov = ui.hover_mix(&key, seg);
        let k = ui.press_scale(&key, seg);
        let d = scaled(seg, k);
        let full = d.h * 0.5;
        let small = d.h * 0.18;
        // Outer ends round, inner ends small; the picked one 0.3 × height
        // all round, like every active button.
        let active = d.h * 0.3;
        let inner = small + (active - small) * on;
        let full = full + (active - full) * on;
        let c = Corners {
            tl: if i == 0 { full } else { inner },
            bl: if i == 0 { full } else { inner },
            tr: if i + 1 == n { full } else { inner },
            br: if i + 1 == n { full } else { inner },
        };
        let t = &ui.theme.roles;
        let bg = ui.theme.control().mix(t.primary, on);
        let lit = if i == picked { t.primary } else { t.container_highest };
        leafy_shell::pane(ui.scene, ui.theme, d, c, bg.mix(lit, hov * (1.0 - on)));
        let fg = t.on_surface.mix(t.on_primary, on);
        let px = 14.0;
        // `'\0'`: text alone.
        let lead = if *ch == '\0' || tight { 0.0 } else { 26.0 * ui.scale };
        let text = fit(ui, text, BOLD, px, d.w - lead - 12.0 * ui.scale);
        let tw = ui.text.measure(&text, BOLD, px * ui.scale);
        let x = d.x + (d.w - tw - lead) * 0.5;
        if lead > 0.0 {
            icon(ui, Rect::new(x, d.y, 20.0 * ui.scale, d.h), *ch, 17.0, fg);
        }
        label(ui, &text, BOLD, px, x + lead, d.y + d.h * 0.5, fg, d);
        out.push(seg);
    }
    out
}

/// The app's pages along the bottom, a sign over each name (as Android's
/// Clock). Takes its strip off `area`.
pub fn nav_bar(ui: &mut Ui, area: &mut Rect, items: &[(&str, char)], picked: usize) -> Vec<Rect> {
    let s = ui.scale;
    let bar = Rect::new(area.x, area.bottom() - 72.0 * s, area.w, 72.0 * s);
    area.h -= bar.h;
    let n = items.len().max(1) as f32;
    let w = ((bar.w - 16.0 * s) / n).min(132.0 * s);
    let x = bar.x + (bar.w - w * n) * 0.5;
    let c = ui.theme.roles.clone();
    let mut out = Vec::new();
    for (i, (text, ch)) in items.iter().enumerate() {
        let r = Rect::new(x + i as f32 * w, bar.y, w, bar.h);
        let key = format!("nav:{i}");
        let on = ui.fx.mix(&format!("{key}:on"), if i == picked { 1.0 } else { 0.0 });
        let hov = ui.hover_mix(&key, r);
        let k = ui.press_scale(&key, r);
        // The sign's plate widens out of its middle.
        let (pw, ph) = ((60.0 * s).min(w - 6.0 * s), 32.0 * s);
        let full = Rect::new(r.x + (w - pw) * 0.5, r.y + 7.0 * s, pw, ph);
        let d = scaled(full, k);
        if on > 0.01 || hov > 0.01 {
            let grown = ph + (d.w - ph) * on.max(hov);
            let plate = Rect::new(d.x + (d.w - grown) * 0.5, d.y, grown, d.h);
            let bg = c.on_surface.with_alpha(0.08 * hov).mix(c.primary, on);
            let round = Corners::uniform(d.h * (0.5 - 0.2 * on));
            if on > 0.5 {
                pane(ui.scene, ui.theme, plate, round, bg);
            } else {
                ui.scene.push_solid_corners(plate, round, bg);
            }
        }
        icon(ui, d, *ch, 20.0, c.on_surface_variant.mix(c.on_primary, on));
        let text = fit(ui, text, if on > 0.5 { BOLD } else { REGULAR }, 12.5, w - 4.0 * s);
        label_centered(ui, &text, if on > 0.5 { BOLD } else { REGULAR }, 12.5, Rect::new(r.x, full.bottom() + 3.0 * s, w, 20.0 * s), c.on_surface_variant.mix(c.on_surface, on));
        out.push(r);
    }
    out
}

/// M3 checkbox: unchecked an outlined circle, checked a primary rounded
/// square (0.3 × size) with a tick.
pub fn checkbox(ui: &mut Ui, id: &str, r: Rect, checked: bool) {
    let t = &ui.theme.roles;
    let on = ui.fx.mix(id, if checked { 1.0 } else { 0.0 });
    let k = ui.press_scale(&format!("{id}:p"), r);
    let d = scaled(r, k);
    let radius = d.h * (0.5 - 0.2 * on);
    if on < 0.999 {
        let w = 2.0 * ui.scale;
        let hole = Rect::new(d.x + w, d.y + w, d.w - w * 2.0, d.h - w * 2.0);
        ui.scene.push_ring_corners(d, leafy_render::Corners::uniform(radius), hole, leafy_render::Corners::uniform((radius - w).max(0.0)), t.on_surface_variant.with_alpha(1.0 - on));
    }
    if on > 0.001 {
        ui.scene.push_solid(scaled(d, 0.6 + 0.4 * on), radius, t.primary.with_alpha(on));
        icon(ui, d, glyph::CHECK, 14.0 * on.max(0.3), t.on_primary.with_alpha(on));
    }
}

/// A search / input pill with a leading glyph (the text inside is the
/// caller's `TextEdit`). Returns the text area.
pub fn field(ui: &mut Ui, id: &str, r: Rect, ch: char, focused: bool) -> Rect {
    field_in(ui, id, r, ch, focused, Corners::uniform(r.h * 0.5))
}

/// The same with corners of its own (fields joined into one).
pub fn field_in(ui: &mut Ui, id: &str, r: Rect, ch: char, focused: bool, corners: Corners) -> Rect {
    let t = &ui.theme.roles;
    let hov = ui.hover_mix(id, r);
    if focused {
        ui.scene.push_solid_corners(r, corners, t.primary);
        let w = 2.0 * ui.scale;
        let inside = Corners { tl: corners.tl - w, tr: corners.tr - w, br: corners.br - w, bl: corners.bl - w };
        ui.scene.push_solid_corners(Rect::new(r.x + w, r.y + w, r.w - 2.0 * w, r.h - 2.0 * w), inside, t.container_highest);
    } else {
        pane(ui.scene, ui.theme, r, corners, ui.theme.control().mix(t.container_highest, hov));
    }
    // `'\0'`: a plain field, room for a unit at its right.
    if ch == '\0' {
        return Rect::new(r.x + 16.0 * ui.scale, r.y + (r.h - 22.0 * ui.scale) * 0.5, r.w - 48.0 * ui.scale, 22.0 * ui.scale);
    }
    icon(ui, Rect::new(r.x + 8.0 * ui.scale, r.y, 26.0 * ui.scale, r.h), ch, 16.0, t.on_surface_variant);
    Rect::new(r.x + 40.0 * ui.scale, r.y + (r.h - 22.0 * ui.scale) * 0.5, r.w - 54.0 * ui.scale, 22.0 * ui.scale)
}

/// Short date: "14:05" today, "Wczoraj", else "12 gru".
pub fn short_date(t: std::time::SystemTime) -> String {
    use leafy_shell::datetime::{days_from_civil, DateTime};
    let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let a = DateTime::from_unix(secs);
    let b = DateTime::now();
    let (da, db) = (days_from_civil(a.year, a.month, a.day), days_from_civil(b.year, b.month, b.day));
    if da == db {
        return format!("{:02}:{:02}", a.hour, a.minute);
    }
    if da + 1 == db {
        return leafy_core::i18n::t("Yesterday").to_string();
    }
    format!("{} {}", a.day, a.month_name(true))
}
