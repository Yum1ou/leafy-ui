//! Built-in bar widgets.
//!
//! A widget is a `kind` string plus properties. There is no per-widget object
//! allocated at runtime: `width` and `draw` match on the kind, so an unused
//! widget costs no memory and adding one costs one match arm.
//!
//! Widgets read live data from `Env`, which the shell fills from the module
//! registry once per frame. Nothing here touches a socket, a file or a clock.

use crate::icons;
use crate::Color;
use leafy_core::config::IconWeight;
use leafy_core::layout::{Rect, WidgetSpec};
use leafy_core::theme::Theme;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};

pub const FONT_REGULAR: u8 = 0;
pub const FONT_MEDIUM: u8 = 1;
pub const FONT_BOLD: u8 = 2;
pub const FONT_MONO: u8 = 3;

pub struct Env<'a> {
    pub theme: &'a Theme,
    pub scale: f32,
    pub text: &'a mut TextEngine,
    pub quads: &'a mut Vec<TextQuad>,
    pub clock: &'a str,
    pub date: &'a str,
    pub workspaces: &'a [(u8, usize, bool)],
    /// What the windows of each workspace are: a sign a kind of app.
    pub signs: &'a [Vec<char>],
    /// Animated activeness (0..1) per workspace pill; empty = use the flags.
    pub workspace_fx: &'a [f32],
    pub battery: Option<f32>,
    pub charging: bool,
    pub online: bool,
    /// Caps Lock is on; how many texts were copied.
    pub caps: bool,
    pub clips: usize,
    /// The recorder: 0 off, 1 paused, 2 on.
    pub rec: u8,
    /// The timer, pomodoro or stopwatch.
    pub timer: Option<leafy_core::clock::Shown>,
    /// Wi-Fi bars 0..=4 (None: wired or unknown).
    pub signal: Option<u8>,
    pub volume: f32,
    pub media: Option<&'a str>,
    pub media_progress: f32,
    pub media_playing: bool,
    /// Seconds since the session started; drives procedural visualisers.
    pub time: f32,
    /// Unread notification count for the bell badge (0 = no badge).
    pub notifications: usize,
    /// Phosphor weight for the flat icons (Fill or Bold).
    pub icon_weight: IconWeight,
    /// Painting the Android status bar (tablet mode): AOSP sizes, flat.
    pub status: bool,
    /// Apps with a notification, newest first (status bar icons).
    pub notif_apps: &'a [String],
    /// What stands by the clock for them, and how many icons at most.
    pub notif_mark: (leafy_core::config::NotifMark, usize),
    /// Do not disturb is on (status bar icon).
    pub dnd: bool,
    pub battery_style: leafy_core::config::BatteryStyle,
    /// The song's small cover.
    pub cover: Option<std::sync::Arc<leafy_render::png::Image>>,
    /// How loud eight bands of what plays are (`leafy_core::audio`); without
    /// it the strokes move on their own.
    pub levels: Option<[f32; 8]>,
    /// Timed lyrics and where the song is.
    pub lyric: Option<(&'a crate::lyrics::Lyrics, f64)>,
    /// The bar runs down a side of the screen.
    pub vertical: bool,
    pub artist: &'a str,
    /// What the element being measured or drawn sets for itself (`own`).
    pub mine: Own,
    pub song: SongFx<'a>,
}

/// An element's own options from its properties (bar editor).
#[derive(Default)]
pub struct Own {
    tint: Option<Color>,
    clock: Option<String>,
    date: Option<String>,
}

/// A colour an element or a bar can be given by name, or `#rrggbb`.
pub fn named_color(name: &str, theme: &Theme) -> Option<Color> {
    let r = &theme.roles;
    Some(match name {
        "" => return None,
        "accent" => r.primary,
        "secondary" => r.secondary,
        "tertiary" => r.tertiary,
        "container" => r.primary_container,
        "container2" => r.secondary_container,
        "container3" => r.tertiary_container,
        "surface" => r.surface,
        "panel" => r.container,
        "panel2" => r.container_highest,
        "outline" => r.outline,
        "inverse" => r.inverse_surface,
        "text" => r.on_surface,
        "white" => Color::WHITE,
        "black" => Color::BLACK,
        hex => return Color::from_hex(hex),
    })
}

/// Extra room at both ends of an element (`pad`), logical px.
pub fn own_pad(spec: &WidgetSpec) -> f32 {
    spec.get("pad").and_then(|p| p.parse::<f32>().ok()).unwrap_or(0.0).clamp(0.0, 60.0)
}

/// Workspaces as icons: one icon's step, the room round them, the element's ends.
const SIGN_STEP: f32 = 21.0;
const SIGN_PAD: f32 = 5.0;
const SIGN_ENDS: f32 = 10.0;

/// Length of workspace `i`: its icons, or a dot's room when it is empty.
fn sign_len(signs: &[Vec<char>], i: usize) -> f32 {
    match signs.get(i).map_or(0, Vec::len) {
        0 => 22.0,
        n => n as f32 * SIGN_STEP + SIGN_PAD * 2.0,
    }
}

/// Where each workspace is drawn and clicked in `area`.
/// `signs`: what each one's windows are (style "icons").
pub fn workspace_slots(spec: &WidgetSpec, area: Rect, items: &[(u8, usize, bool)], signs: &[Vec<char>]) -> Vec<(u8, Rect)> {
    if spec.get("style") == Some("icons") {
        let vertical = area.h > area.w;
        let lens: Vec<f32> = (0..items.len()).map(|i| sign_len(signs, i)).collect();
        let total = lens.iter().sum::<f32>() + SIGN_ENDS;
        let k = if vertical { area.h } else { area.w } / total.max(1.0);
        let mut at = if vertical { area.y } else { area.x } + SIGN_ENDS * 0.5 * k;
        return items
            .iter()
            .zip(lens)
            .map(|((id, _, _), len)| {
                let r = if vertical { Rect::new(area.x, at, area.w, len * k) } else { Rect::new(at, area.y, len * k, area.h) };
                at += len * k;
                (*id, r)
            })
            .collect();
    }
    if spec.get("style") != Some("numbers") {
        return icons::workspace_rects(area, items);
    }
    let vertical = area.h > area.w;
    let n = items.len().max(1) as f32;
    let step = if vertical { area.h } else { area.w } / n;
    let place = |i: f32| if vertical { Rect::new(area.x, area.y + step * i, area.w, step) } else { Rect::new(area.x + step * i, area.y, step, area.h) };
    items.iter().enumerate().map(|(i, (id, _, _))| (*id, place(i as f32))).collect()
}

/// Glitter's dot before the time while notifications wait.
const NOTIF_DOT: f32 = 7.0;
const NOTIF_DOT_GAP: f32 = 8.0;

/// The song's title changing, and its module stretching meanwhile.
#[derive(Clone, Copy, Debug, Default)]
pub struct SongFx<'a> {
    /// The title before, and how far the new one has come in (0..1).
    pub was: Option<(&'a str, f32)>,
    /// How much longer the module will be than it is drawn now, px.
    pub grow: f32,
}

/// Slot and size of an app's icon after the time.
const MARK_SLOT: f32 = 20.0;
const MARK_ICON: f32 = 15.0;

impl Env<'_> {
    /// Room the clock keeps for its notifications: before the time, after it.
    fn mark_room(&self) -> (f32, f32) {
        use leafy_core::config::NotifMark;
        let n = self.notif_apps.len();
        match self.notif_mark {
            (NotifMark::Dot, _) if self.notifications > 0 => (self.px(NOTIF_DOT + NOTIF_DOT_GAP), 0.0),
            (NotifMark::Icons, max) if n > 0 => (0.0, self.px(4.0 + MARK_SLOT * n.min(max) as f32 + if n > max { 6.0 } else { 0.0 })),
            _ => (0.0, 0.0),
        }
    }

    fn shows_dot(&self) -> bool {
        // Standing bars have no room for a row of icons.
        self.notifications > 0 && self.notif_mark.0 != leafy_core::config::NotifMark::Off
    }

    /// The apps' icons from `x` on, and a dot for those left out.
    fn mark_icons(&mut self, scene: &mut Scene, x: f32, rect: Rect, color: Color) {
        let (slot, d) = (self.px(MARK_SLOT), self.px(MARK_ICON));
        let max = self.notif_mark.1;
        for (i, app) in self.notif_apps.iter().take(max).enumerate() {
            let r = Rect::new(x + i as f32 * slot + (slot - d) * 0.5, (rect.y + (rect.h - d) * 0.5).round(), d, d);
            crate::iconfont::draw_mat(scene, self.text, r, status_bar::notif_glyph(app), true, color);
        }
        if self.notif_apps.len() > max {
            let r = self.px(2.0);
            scene.push_solid(Rect::new(x + max as f32 * slot + self.px(2.0), rect.y + rect.h * 0.5 - r, r * 2.0, r * 2.0), r, color);
        }
    }

    /// Take on the options of element `spec`; `scale` is the bar's.
    pub fn own(&mut self, spec: &WidgetSpec, dt: &crate::datetime::DateTime, scale: f32) {
        let size = spec.get("scale").and_then(|s| s.parse::<f32>().ok()).unwrap_or(100.0).clamp(40.0, 250.0);
        self.scale = scale * size / 100.0;
        let plate_text = (spec.get("plate") == Some("accent")).then_some(self.theme.roles.on_primary);
        self.mine = Own {
            tint: named_color(spec.get("color").unwrap_or(""), self.theme).or(plate_text),
            clock: spec.get("format").filter(|_| spec.kind == "clock").map(|f| dt.format(f)),
            date: spec.get("format").filter(|_| spec.kind == "date").map(|f| dt.format(f)),
        };
    }

    fn clock(&self) -> String {
        self.mine.clock.clone().unwrap_or_else(|| self.clock.to_string())
    }

    fn date(&self) -> String {
        self.mine.date.clone().unwrap_or_else(|| self.date.to_string())
    }

    /// The song as element `spec` words it.
    fn song(&self, spec: &WidgetSpec) -> Option<String> {
        let title = self.media?;
        Some(if spec.as_bool("artist", false) && !self.artist.is_empty() { format!("{title} · {}", self.artist) } else { title.to_string() })
    }

    #[inline]
    pub fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).max(1.0)
    }

    /// Stroke `i` of four, 0..1: the music itself, or (when nothing can
    /// listen to it) two sines that read as music. Paused: flat.
    fn level(&self, i: usize) -> f32 {
        if !self.media_playing {
            return 0.0;
        }
        if let Some(l) = &self.levels {
            return l[i * 2].max(l[i * 2 + 1]);
        }
        let second = (self.time * 1.7 + i as f32 * 2.3).sin();
        (((self.time * 3.1 + i as f32 * 0.85).sin() * 0.6 + second * 0.4 + 1.0) * 0.5).clamp(0.0, 1.0)
    }

    fn battery_pct(&self) -> String {
        format!("{:.0}%", (self.battery.unwrap_or(0.0) * 100.0).round())
    }

    /// Width of the battery: the icon (`icon_w`), the percent, or both.
    fn battery_w(&mut self, icon_w: f32) -> f32 {
        let st = self.battery_style;
        let mut w = if st.icon() { icon_w } else { 0.0 };
        if st.text() {
            let s = self.battery_pct();
            w += self.text.measure(&s, FONT_MEDIUM, self.px(13.0)) + if st.icon() { self.px(4.0) } else { 0.0 };
        }
        w
    }

    fn color(&self) -> Color {
        if let Some(c) = self.mine.tint {
            return c;
        }
        if self.status {
            // SystemUI single-tone icon colours: white on dark, #99000000 on
            // light.
            if self.theme.mode == leafy_core::color::Mode::Dark {
                Color::WHITE
            } else {
                Color::rgba(0, 0, 0, 0x99)
            }
        } else {
            self.theme.roles.on_surface
        }
    }

    fn muted(&self) -> Color {
        self.mine.tint.map_or(self.theme.roles.on_surface_variant, |c| c.with_alpha(0.8))
    }

    fn accent(&self) -> Color {
        if let Some(c) = self.mine.tint {
            return c;
        }
        self.theme.roles.primary
    }

    fn centered_baseline(&self, rect: Rect, px: f32) -> f32 {
        let ascent = self.text.ascent(FONT_REGULAR, px);
        let descent = (self.text.line_height(FONT_REGULAR, px) - ascent).max(0.0);
        rect.y + (rect.h - (ascent + descent)) * 0.5 + ascent
    }
}

fn is_material() -> bool {
    crate::iconfont::style() == leafy_core::config::IconStyle::Material
}

pub(crate) fn battery_icon_w(u: f32, charging: bool) -> f32 {
    if is_material() { 16.0 * u * crate::iconfont::android_battery_units(charging) / 13.0 } else { 30.0 * u }
}

/// The battery as the bar and the console screen show it, in the middle of
/// `rect`; `now` is the level, whether it charges, and whether the number is
/// inside. `under` is the colour of the number on the fill.
pub(crate) fn battery_icon(scene: &mut Scene, text: &mut TextEngine, rect: Rect, u: f32, now: (f32, bool, bool), color: Color, under: Color) {
    let (level, charging, show_percent) = now;
    let w = battery_icon_w(u, charging);
    // Android 17's is 26.5×13 with the percent inside.
    let h = if is_material() { 16.0 * u } else { w };
    let icon = Rect::new(rect.x + (rect.w - w) * 0.5, rect.y + (rect.h - h) * 0.5, w, h);
    if is_material() {
        let state = crate::iconfont::AndroidBattery { level, charging, saver: crate::iconfont::saver(), show_percent };
        crate::iconfont::android_battery(scene, text, icon, state, color);
        return;
    }
    // Android 14+: Regular empty-battery outline, a fill that tracks the
    // exact level, and the number knocked out of the fill inside the
    // battery. The label shrinks to fit, so 100 fits too.
    let geo = icons::battery(scene, text, icon, level, color, color);
    if show_percent {
        icons::battery_label(scene, text, &format!("{:.0}", (level * 100.0).round()), geo.cavity, geo.fill.right(), under, color);
    }
}

/// The network's icon, the same way; `now` is online and the signal.
pub(crate) fn network_icon(scene: &mut Scene, text: &mut TextEngine, rect: Rect, u: f32, now: (bool, Option<u8>), weight: leafy_core::config::IconWeight, color: Color) {
    if is_material() && now.0 {
        // Android 17 Wi-Fi; wired counts as full signal.
        let h = 13.5 * u;
        let w = h * 16.21 / 12.0;
        let icon = Rect::new(rect.x + (rect.w - w) * 0.5, rect.y + (rect.h - h) * 0.5, w, h);
        crate::iconfont::android_wifi(scene, text, icon, Some(now.1.unwrap_or(4)), color);
    } else {
        // (As wide as the one that is on.)
        let d = if is_material() { 18.4 } else { 20.0 };
        icons::network(scene, text, icon_box(rect, d * u), now.0, color, weight);
    }
}

/// The battery percent as text (when the style asks for it), right of the
/// icon as in Android: returns the box left for an `icon_w` wide icon, centred
/// together with the number in `rect`.
fn battery_text(rect: Rect, env: &mut Env, scene: &mut Scene, color: Color, icon_w: f32) -> Rect {
    let st = env.battery_style;
    if !st.text() {
        return rect;
    }
    let s = env.battery_pct();
    let px = env.px(13.0);
    let tw = env.text.measure(&s, FONT_MEDIUM, px);
    let gap = if st.icon() { env.px(4.0) } else { 0.0 };
    let total = tw + gap + if st.icon() { icon_w } else { 0.0 };
    let x = (rect.x + (rect.w - total) * 0.5).round();
    let mut quads = std::mem::take(env.quads);
    quads.clear();
    let after = if st.icon() { icon_w + gap } else { 0.0 };
    env.text.layout(&s, FONT_MEDIUM, px, x + after, (rect.y + rect.h * 0.5 + px * 0.36).round(), color, &mut quads);
    scene.push_text(&quads, None);
    quads.clear();
    *env.quads = quads;
    Rect::new(x, rect.y, icon_w, rect.h)
}

/// The one slider for the whole shell (Glitter103 `Slide.qml`): thick track,
/// a thin protruding handle, and a 5px gap between the active part and the
/// inactive track. `track.h` is the track thickness; the handle sticks out
/// 5px above and below it, exactly like the QML original. Used by the OSD,
/// the music progress bar and Settings so every slider reads identically.
pub fn slider(scene: &mut Scene, track: Rect, value: f32, theme: &Theme, scale: f32) {
    slider_impl(scene, track, value, theme, scale, false);
}

/// Settings slider: same shape plus M3-expressive dots — one at the end of
/// the track and ticks at 25/50/75 %, tinted to read on the part they sit on.
pub fn slider_dotted(scene: &mut Scene, track: Rect, value: f32, theme: &Theme, scale: f32) {
    slider_impl(scene, track, value, theme, scale, true);
}

fn slider_impl(scene: &mut Scene, track: Rect, value: f32, theme: &Theme, scale: f32, dots: bool) {
    // Android 16 / Material 3: 16dp pill track (not the old 6px Glitter
    // rule), 4dp handle protruding 4dp past the track on both sides, and a
    // 5dp gap before the handle. The track centres inside `track`.
    let thick = track.h.max(20.0 * scale);
    let handle_w = 5.0 * scale;
    let gap = 5.0 * scale;
    let avail = (track.w - handle_w).max(1.0);
    let pos = value.clamp(0.0, 1.0) * avail;
    let cy = track.y + track.h * 0.5;
    let ty = cy - thick * 0.5;
    let r = thick * 0.5;
    let sq = r; // inactive track: fully round ends
    let act = thick * 0.3; // active part: same rounding as active buttons (h*0.3)
    let act_in = act;
    let act_w = (pos - gap).max(0.0);
    if act_w > 1.0 {
        scene.push_solid_corners(
            Rect::new(track.x, ty, act_w, thick),
            Corners { tl: act, tr: act_in, bl: act, br: act_in },
            theme.roles.primary,
        );
        crate::rim(scene, theme, Rect::new(track.x, ty, act_w, thick), Corners { tl: act, tr: act_in, bl: act, br: act_in }, 1.0);
    }
    let in_x = track.x + pos + handle_w + gap;
    let in_w = track.right() - in_x;
    if in_w > 1.0 {
        scene.push_solid_corners(
            Rect::new(in_x, ty, in_w, thick),
            Corners { tl: sq, tr: r, bl: sq, br: r },
            theme.roles.on_surface_variant.with_alpha(0.2),
        );
        crate::rim(scene, theme, Rect::new(in_x, ty, in_w, thick), Corners { tl: sq, tr: r, bl: sq, br: r }, 1.0);
    }
    if dots {
        let dot = (thick * 0.2).max(3.0 * scale);
        let handle_x = track.x + pos;
        let mut put = |x: f32, on_active: bool, strong: bool| {
            // Keep clear of the handle and its gap.
            if (x - handle_x).abs() < handle_w + gap + dot {
                return;
            }
            let c = if on_active {
                theme.roles.on_primary.with_alpha(0.55)
            } else {
                theme.roles.primary.with_alpha(if strong { 0.95 } else { 0.5 })
            };
            scene.push_solid(Rect::new(x - dot * 0.5, cy - dot * 0.5, dot, dot), dot * 0.5, c);
        };
        for f in [0.25_f32, 0.5, 0.75] {
            let x = track.x + f * track.w;
            put(x, x < handle_x, false);
        }
        put(track.right() - thick * 0.5, false, true);
    }
    let hh = thick + 8.0 * scale;
    scene.push_solid(
        Rect::new(track.x + pos, cy - hh * 0.5, handle_w, hh),
        handle_w * 0.5,
        theme.roles.primary,
    );
}

/// Widgets that share the one status pill (Wi-Fi, volume, battery).
pub fn is_status(kind: &str) -> bool {
    matches!(kind, "notifications" | "volume" | "network" | "battery")
}

/// Status pill rhythm, in px at scale 1: the glyph boxes, and the single gap
/// used both between neighbouring glyphs and between the outer glyphs and the
/// pill's edge. Equal spacing everywhere is what made the old 36/36/48 slots
/// look off: glyphs were 20 px apart but only 8 px from the pill's ends.
pub const STATUS_ICON_BOX: f32 = 20.0;
pub const STATUS_BATTERY_BOX: f32 = 30.0;
pub const STATUS_GAP: f32 = 14.0;

/// Which end(s) of a status pill a widget slot forms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PillEnds {
    pub first: bool,
    pub last: bool,
}

/// Mark the first and last member of every run of status widgets in layout
/// order, given `(kind, extent along the bar)` per widget. Separators,
/// spacers, docks and slots shorter than `min_extent` do not break a run
/// (exactly how the pill is assembled when painting); any other widget does.
/// `space_status_pill` then makes the pill's end padding equal the gap
/// between glyphs.
pub fn status_ends(items: &[(&str, f32)], min_extent: f32) -> Vec<PillEnds> {
    let mut out = vec![PillEnds::default(); items.len()];
    let mut first: Option<usize> = None;
    let mut last: Option<usize> = None;
    let close = |first: &mut Option<usize>, last: &mut Option<usize>, out: &mut Vec<PillEnds>| {
        if let (Some(f), Some(l)) = (first.take(), last.take()) {
            out[f].first = true;
            out[l].last = true;
        }
    };
    for (i, (kind, extent)) in items.iter().enumerate() {
        if matches!(*kind, "separator" | "dock" | "spacer") || *extent < min_extent {
            continue;
        }
        if is_status(kind) {
            first.get_or_insert(i);
            last = Some(i);
        } else {
            close(&mut first, &mut last, &mut out);
        }
    }
    close(&mut first, &mut last, &mut out);
    out
}

/// Glyph box of a status widget, px at scale 1.
fn status_box(kind: &str) -> f32 {
    if kind == "battery" {
        STATUS_BATTERY_BOX
    } else {
        STATUS_ICON_BOX
    }
}

/// Final lengths of the widget slots of a bar, given `(kind, natural length)`
/// per widget in layout order, the bar's `gap` between slots and the density
/// `scale` (all px). Status slots shrink by the bar gap (the layout adds it
/// back between slots) so neighbouring glyphs end up exactly `STATUS_GAP`
/// apart, and the two end slots grow by `(STATUS_GAP + gap) / 2` so the pill's
/// edge is `STATUS_GAP` away from the outer glyphs. Other widgets keep their
/// natural length.
pub fn space_status_pill(items: &[(&str, f32)], gap: f32, scale: f32) -> Vec<f32> {
    let ends = status_ends(items, 4.0 * scale);
    items
        .iter()
        .zip(ends)
        .map(|((kind, length), end)| {
            if !is_status(kind) || *length < 4.0 * scale {
                return *length;
            }
            // The battery is as long as its style makes it (the percent
            // beside the icon, or alone).
            let glyph = if *kind == "battery" { length - STATUS_GAP * scale } else { status_box(kind) * scale };
            let slot = glyph + (STATUS_GAP * scale - gap).max(0.0);
            slot + status_end_pad(gap, scale) * (end.first as u32 + end.last as u32) as f32
        })
        .collect()
}

/// Extra room on the outer side of a pill's end slot (px).
pub fn status_end_pad(gap: f32, scale: f32) -> f32 {
    (STATUS_GAP * scale + gap) * 0.5
}

/// The part of a slot a glyph is drawn in: the slot minus the extra end room.
/// `vertical` bars run along y.
pub fn status_content(slot: Rect, end: PillEnds, vertical: bool, gap: f32, scale: f32) -> Rect {
    let pad = status_end_pad(gap, scale);
    let mut r = slot;
    if vertical {
        if end.first {
            r.y += pad;
            r.h -= pad;
        }
        if end.last {
            r.h -= pad;
        }
    } else {
        if end.first {
            r.x += pad;
            r.w -= pad;
        }
        if end.last {
            r.w -= pad;
        }
    }
    r
}

/// Natural width of a widget, in physical pixels.
pub fn width(kind: &str, spec: &WidgetSpec, env: &mut Env) -> f32 {
    if env.status {
        if let Some(w) = status_bar::width(kind, env) {
            return w;
        }
    }
    if env.vertical {
        // Heights: a bar on a side of the screen is as wide as it is thick.
        match kind {
            "clock" => {
                let dot = if env.shows_dot() { env.px(NOTIF_DOT + 6.0) } else { 0.0 };
                let lines = stacked(&env.clock()).len().max(1) as f32;
                return env.px(20.0) * lines + env.px(20.0) + dot;
            }
            "date" => return env.px(15.0) * stacked(&env.date()).len().clamp(1, 3) as f32 + env.px(14.0),
            "media" | "music" => return if env.media.is_some() { env.px(26.0 + 9.0 + 16.0 + 24.0) } else { 0.0 },
            "battery" => return env.px(STATUS_ICON_BOX + STATUS_GAP),
            "winctl" => return 0.0,
            _ => {}
        }
    }
    match kind {
        "launcher" => env.px(40.0),
        "workspaces" => {
            // Glitter Bar.qml: idle 12×12, active 26×12, gap 7, segment
            // padding 28 (14 either side).
            let n = env.workspaces.len().max(1) as f32;
            if spec.get("style") == Some("numbers") {
                return env.px(28.0) * n;
            }
            if spec.get("style") == Some("icons") {
                return env.px((0..env.workspaces.len()).map(|i| sign_len(env.signs, i)).sum::<f32>() + SIGN_ENDS);
            }
            let pills = env.workspaces.iter().fold(0.0, |acc, w| {
                acc + if w.2 { env.px(26.0) } else { env.px(12.0) }
            });
            pills + env.px(7.0) * (n - 1.0).max(0.0) + env.px(28.0)
        }
        "clock" => {
            // Digits all as wide as "0", so running seconds do not shake the bar.
            let text: String = env.clock().chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
            // Glitter clock: 17px medium inside a segment padded by 17 a side.
            let (before, after) = env.mark_room();
            let wide = if text.contains('|') {
                // Two lines, smaller (Windows, Plasma).
                text.split('|').map(|l| env.text.measure(l, FONT_MEDIUM, env.px(12.5))).fold(0.0, f32::max) + env.px(20.0)
            } else {
                env.text.measure(&text, FONT_MEDIUM, env.px(17.0)) + env.px(34.0)
            };
            wide + before + after
        }
        "date" => env.text.measure(&env.date(), FONT_REGULAR, env.px(12.0)) + env.px(20.0),
        "media" | "music" => {
            let Some(title) = env.song(spec) else {
                return 0.0;
            };
            let (cover, strokes) = (spec.as_bool("cover", true), spec.as_bool("strokes", true));
            let most = spec.get("max").and_then(|m| m.parse::<f32>().ok()).unwrap_or(170.0);
            // Glitter `songSeg`: cover 26, title 16 px up to 170, four
            // strokes in 22, 9 between them, 17 either side.
            let title = env.text.measure(&title, FONT_MEDIUM, env.px(16.0)).min(env.px(most));
            title + env.px(34.0 + if cover { 35.0 } else { 0.0 } + if strokes { 31.0 } else { 0.0 })
        }
        // As wide for every line: the bar must not shake at each one.
        "lyrics" => match env.lyric.filter(|_| !env.vertical && env.media.is_some()) {
            Some(_) => env.px(spec.get("max").and_then(|m| m.parse::<f32>().ok()).unwrap_or(320.0) + 34.0 + if spec.as_bool("cover", false) { 35.0 } else { 0.0 }),
            None if spec.as_bool("title", false) => width("music", &as_title(spec), env),
            None => 0.0,
        },
        "visualizer" => {
            if env.media.is_none() {
                return 0.0;
            }
            let title = env.song(spec).filter(|_| spec.as_bool("title", false) && !env.vertical);
            let most = spec.get("max").and_then(|m| m.parse::<f32>().ok()).unwrap_or(170.0);
            let title = title.map_or(0.0, |t| env.text.measure(&t, FONT_MEDIUM, env.px(16.0)).min(env.px(most)) + env.px(9.0));
            let cover = if spec.as_bool("cover", false) && !env.vertical { 35.0 } else { 0.0 };
            title + if title + cover > 0.0 { env.px(48.0 + 26.0 + cover) } else { env.px(48.0) }
        }
        // Status glyphs: slot = glyph box + one gap, so neighbouring glyphs
        // sit `STATUS_GAP` apart and the pill's ends get the same gap (see
        // `status_ends`).
        "battery" => env.battery_w(battery_icon_w(env.px(1.0), env.charging)) + env.px(STATUS_GAP),
        // The bell chip is gone (notifications live in the clock popup).
        "notifications" => 0.0,
        "network" | "volume" => env.px(STATUS_ICON_BOX + STATUS_GAP),
        "tray" => env.px(40.0),
        "caps" => if env.caps { env.px(40.0) } else { 0.0 },
        "rec" => if env.rec > 0 { env.px(36.0) } else { 0.0 },
        // (As wide with every digit: it must not shake.)
        "timer" => env.timer.map_or(0.0, |s| env.px(46.0) + env.text.measure(&leafy_core::clock::digits(s.secs).replace(|c: char| c.is_ascii_digit(), "0"), crate::fonts::MEDIUM, env.px(14.0))),
        "clips" => if env.clips > 1 { env.px(40.0) } else { 0.0 },
        "power" | "ai" => env.px(40.0),
        "separator" => env.px(9.0),
        "spacer" => env.px(16.0),
        k if k.starts_with("addon/") => {
            let Some(it) = crate::addons::item(k) else { return 0.0 };
            let text = if env.vertical { String::new() } else { crate::addons::text(k) };
            let icon = if crate::addons::glyph(&it.icon).is_some() { env.px(18.0) } else { 0.0 };
            // Digits all as wide as "0": a changing number does not shake the bar.
            let even: String = text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect();
            let said = if text.is_empty() { 0.0 } else { env.text.measure(&even, FONT_MEDIUM, env.px(14.0)) };
            if icon + said == 0.0 {
                return 0.0;
            }
            icon + said + env.px(24.0) + if icon > 0.0 && said > 0.0 { env.px(7.0) } else { 0.0 }
        }
        "dock" => 0.0, // the dock computes its own width from app count
        _ => env.px(30.0),
    }
}

/// The lines a clock or a date takes on a bar down the side: "14:05" over
/// two, "Thu, 24 Dec" over three.
fn stacked(s: &str) -> Vec<&str> {
    s.split([':', ' ', ',', '.', '|']).filter(|p| !p.is_empty()).collect()
}

/// The playing song's small cover, or a note while it has none.
fn song_cover(scene: &mut Scene, env: &mut Env, art: Rect, accent: Color) {
    let radius = art.w * 0.3;
    match &env.cover {
        Some(image) => {
            scene.push_image(art, radius, image.clone());
        }
        None => {
            scene.push_solid(art, radius, env.theme.roles.container_highest.with_alpha(0.6));
            let note = crate::iconfont::glyph::MUSIC_NOTES;
            crate::iconfont::draw(scene, env.text, icon_box(art, art.w * 0.62), note, env.icon_weight, accent);
        }
    }
}

/// A lyrics tile without lyrics: the song's title, as the music tile has it.
fn as_title(spec: &WidgetSpec) -> WidgetSpec {
    let mut s = spec.clone();
    s.kind = "music".into();
    if spec.get("cover").is_none() {
        s.props.push(("cover".into(), "off".into()));
    }
    s
}

/// The song's title from `text_x`, `room` wide; a new one follows the last
/// one out.
fn draw_title(scene: &mut Scene, env: &mut Env, rect: Rect, text_x: f32, room: f32, title: &str, color: Color) {
    let px = env.px(16.0);
    let baseline = env.centered_baseline(rect, px);
    // Cut to the length it is stretching to, so letters do not
    // come and go on the way: what does not fit yet is clipped.
    let window = Rect::new(text_x - env.px(1.0), rect.y, room + env.px(2.0), rect.h);
    let mut quads = std::mem::take(env.quads);
    let mix = env.song.was.map_or(1.0, |w| w.1);
    let rise = rect.h * 0.45;
    if let Some((was, m)) = env.song.was {
        // The old title leaves upward, the new one follows it in.
        quads.clear();
        env.text.layout(was, FONT_MEDIUM, px, text_x, baseline - rise * m, color.with_alpha(color.a as f32 / 255.0 * (1.0 - m * 1.6).max(0.0)), &mut quads);
        scene.push_text(&quads, Some(window));
    }
    let fitted = fit_text(env.text, title, FONT_MEDIUM, px, room + env.song.grow.max(0.0) + 0.5);
    quads.clear();
    env.text.layout(&fitted, FONT_MEDIUM, px, text_x, baseline + rise * (1.0 - mix), color.with_alpha(color.a as f32 / 255.0 * mix), &mut quads);
    scene.push_text(&quads, Some(window));
    quads.clear();
    *env.quads = quads;
}

/// `lines` centred one under another in `rect`.
fn draw_stacked(scene: &mut Scene, env: &mut Env, rect: Rect, lines: &[&str], font: u8, px: f32, step: f32, color: Color) {
    let mut quads = std::mem::take(env.quads);
    quads.clear();
    let top = rect.y + (rect.h - step * lines.len() as f32) * 0.5;
    for (i, line) in lines.iter().enumerate() {
        let px = px.min(px * (rect.w - env.px(6.0)).max(1.0) / env.text.measure(line, font, px).max(1.0));
        let w = env.text.measure(line, font, px);
        env.text.layout(line, font, px, rect.x + (rect.w - w) * 0.5, top + step * (i as f32 + 0.5) + px * 0.36, color, &mut quads);
    }
    scene.push_text(&quads, Some(rect));
    quads.clear();
    *env.quads = quads;
}

/// Draw a widget into `rect`. Returns extra hit areas (app tiles), appended by
/// the caller through the `hits` callback.
/// Centred square for a glyph inside a widget slot. Glitter's status icons
/// are ~20px inside a 38px bar; drawing them at the full slot height made the
/// whole right side read as oversized clip-art.
fn icon_box(rect: Rect, size: f32) -> Rect {
    let s = size.min(rect.h).min(rect.w);
    Rect::new(
        rect.x + (rect.w - s) * 0.5,
        rect.y + (rect.h - s) * 0.5,
        s,
        s,
    )
}

pub fn draw(kind: &str, spec: &WidgetSpec, rect: Rect, env: &mut Env, scene: &mut Scene) {
    if env.status && status_bar::draw(kind, rect, env, scene) {
        return;
    }
    let color = env.color();
    let accent = env.accent();
    if env.vertical {
        match kind {
            "clock" => {
                let clock = env.clock();
                let mut area = rect;
                if env.shows_dot() {
                    let (dot, room) = (env.px(NOTIF_DOT), env.px(NOTIF_DOT + 6.0));
                    scene.push_solid(Rect::new(rect.x + (rect.w - dot) * 0.5, rect.y + env.px(10.0), dot, dot), dot * 0.5, accent);
                    area.y += room;
                    area.h -= room;
                }
                let (lines, px, step) = (stacked(&clock), env.px(17.0), env.px(20.0));
                return draw_stacked(scene, env, area, &lines, FONT_MEDIUM, px, step, color);
            }
            "date" => {
                let date = env.date();
                let lines: Vec<&str> = stacked(&date).into_iter().take(3).collect();
                let (px, step, muted) = (env.px(12.0), env.px(15.0), env.muted());
                return draw_stacked(scene, env, rect, &lines, FONT_REGULAR, px, step, muted);
            }
            "music" | "media" => {
                if env.media.is_none() || rect.h < env.px(44.0) {
                    return;
                }
                let side = env.px(26.0).min(rect.w * 0.76);
                let art = Rect::new(rect.x + (rect.w - side) * 0.5, rect.y + env.px(12.0), side, side);
                song_cover(scene, env, art, accent);
                let (w, gap) = (env.px(3.0), env.px(3.0));
                let left = rect.x + (rect.w - 4.0 * w - 3.0 * gap) * 0.5;
                let cy = art.bottom() + env.px(9.0 + 8.0);
                for i in 0..4 {
                    let h = (4.0 + env.level(i) * 12.0) * env.scale;
                    scene.push_solid(Rect::new(left + i as f32 * (w + gap), cy - h * 0.5, w, h), w * 0.5, accent);
                }
                return;
            }
            "separator" => {
                let line = env.px(1.0);
                scene.push_solid(Rect::new(rect.x + rect.w * 0.25, rect.y + rect.h * 0.5, rect.w * 0.5, line), 0.0, env.theme.roles.outline_variant);
                return;
            }
            _ => {}
        }
    }
    match kind {
        // On a thick bar the leaf keeps the size it has beside the dock's.
        "launcher" => {
            use crate::iconfont::glyph;
            let r = icon_box(rect, env.px(29.0).max(rect.h.min(rect.w) * 0.62 * env.px(1.0) / env.scale.max(0.01)));
            let sign = match spec.get("icon") {
                Some("apps") => glyph::SQUARES,
                Some("sparkle") => glyph::SPARKLE,
                Some("search") => glyph::MAGNIFYING_GLASS,
                _ => return icons::start_star(scene, env.text, r, accent, env.icon_weight),
            };
            crate::iconfont::draw(scene, env.text, icon_box(rect, r.h * 0.84), sign, env.icon_weight, accent);
        }
        "workspaces" if spec.get("style") == Some("numbers") => {
            let on_accent = if env.mine.tint.is_some() { env.theme.roles.surface } else { env.theme.roles.on_primary };
            for ((id, r), (_, occupied, active)) in workspace_slots(spec, rect, env.workspaces, env.signs).into_iter().zip(env.workspaces) {
                let d = env.px(24.0).min(r.w).min(r.h);
                let disc = Rect::new(r.x + (r.w - d) * 0.5, r.y + (r.h - d) * 0.5, d, d);
                if *active {
                    scene.push_solid(disc, d * 0.3, accent);
                }
                let ink = if *active { on_accent } else { color.with_alpha(if *occupied > 0 { 0.95 } else { 0.5 }) };
                let px = env.px(14.0);
                draw_stacked(scene, env, disc.outset(leafy_core::layout::Edges::all(4.0)), &[&id.to_string()], FONT_MEDIUM, px, px, ink);
            }
        }
        "workspaces" if spec.get("style") == Some("icons") => {
            let on_accent = if env.mine.tint.is_some() { env.theme.roles.surface } else { env.theme.roles.on_primary };
            let slots = workspace_slots(spec, rect, env.workspaces, env.signs);
            let thick = env.px(28.0).min(rect.w.min(rect.h) - env.px(4.0));
            for (i, ((_, r), (_, _, active))) in slots.iter().zip(env.workspaces).enumerate() {
                let t = env.workspace_fx.get(i).copied().unwrap_or(if *active { 1.0 } else { 0.0 }).clamp(0.0, 1.0);
                let down = rect.h > rect.w;
                if t > 0.01 {
                    // The plate grows out of the middle of its workspace.
                    let len = (if down { r.h } else { r.w } - env.px(1.0)) * (0.6 + 0.4 * t);
                    let (w, h) = if down { (thick, len) } else { (len, thick) };
                    let plate = Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5, w, h);
                    scene.push_solid(plate, thick * (0.5 - 0.2 * t), accent.with_alpha(t));
                }
                let signs = env.signs.get(i).map_or(&[][..], |s| s.as_slice());
                let ink = color.with_alpha(if signs.is_empty() { 0.4 } else { 0.8 }).mix(on_accent, t);
                let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
                if signs.is_empty() {
                    let d = env.px(7.0);
                    scene.push_solid(Rect::new(cx - d * 0.5, cy - d * 0.5, d, d), d * 0.5, ink);
                }
                let (step, d) = (if down { r.h } else { r.w } * SIGN_STEP / sign_len(env.signs, i), env.px(17.0));
                for (k, sign) in signs.iter().enumerate() {
                    let off = (k as f32 - (signs.len() - 1) as f32 * 0.5) * step;
                    let (x, y) = if down { (cx, cy + off) } else { (cx + off, cy) };
                    crate::iconfont::draw(scene, env.text, Rect::new(x - d * 0.5, y - d * 0.5, d, d), *sign, env.icon_weight, ink);
                }
            }
        }
        "workspaces" => {
            icons::workspaces_fx(scene, rect, env.workspaces, env.workspace_fx, color.with_alpha(0.55), accent)
        }
        "clock" if env.clock().contains('|') => {
            let clock = env.clock();
            let lines: Vec<&str> = clock.split('|').collect();
            let (before, after) = env.mark_room();
            let body = Rect::new(rect.x + before, rect.y, rect.w - before - after, rect.h);
            if before > 0.0 {
                let dot = env.px(NOTIF_DOT);
                scene.push_solid(Rect::new(rect.x + env.px(6.0), rect.y + (rect.h - dot) * 0.5, dot, dot), dot * 0.5, accent);
            }
            let step = env.px(15.5).min(rect.h / lines.len() as f32);
            let px = env.px(12.5).min(step * 0.86);
            draw_stacked(scene, env, body, &lines, FONT_MEDIUM, px, step, color);
            if after > 0.0 {
                env.mark_icons(scene, body.right() - env.px(4.0), rect, color);
            }
        }
        "clock" => {
            let px = env.px(17.0);
            let baseline = env.centered_baseline(rect, px);
            env.quads.clear();
            let clock = env.clock();
            let w = env.text.layout(
                &clock,
                FONT_MEDIUM,
                px,
                rect.x,
                baseline,
                color,
                env.quads,
            );
            let mut quads = std::mem::take(env.quads);
            // Re-centre horizontally without a second layout pass; with
            // notifications waiting, a dot in the accent goes before the time.
            let dot = env.px(NOTIF_DOT);
            let (extra, after) = env.mark_room();
            let dx = (rect.w - w - extra - after) * 0.5 + extra;
            if extra > 0.0 {
                let r = Rect::new(rect.x + dx - extra, rect.y + (rect.h - dot) * 0.5, dot, dot);
                scene.push_solid(r, dot * 0.5, accent);
            }
            for q in &mut quads {
                q.x += dx;
            }
            scene.push_text(&quads, Some(rect));
            *env.quads = quads;
            env.quads.clear();
            if after > 0.0 {
                env.mark_icons(scene, rect.x + dx + w + env.px(4.0), rect, color);
            }
        }
        "date" => {
            let px = env.px(12.0);
            let baseline = env.centered_baseline(rect, px);
            env.quads.clear();
            let mut quads = std::mem::take(env.quads);
            let date = env.date();
            env.text.layout(
                &date,
                FONT_REGULAR,
                px,
                rect.x + env.px(6.0),
                baseline,
                env.muted(),
                &mut quads,
            );
            scene.push_text(&quads, Some(rect));
            quads.clear();
            *env.quads = quads;
        }
        "lyrics" if env.lyric.is_none() => {
            if spec.as_bool("title", false) {
                draw("music", &as_title(spec), rect, env, scene);
            }
        }
        "visualizer" if !env.vertical && rect.w >= env.px(64.0) && (spec.as_bool("title", false) || spec.as_bool("cover", false)) => {
            let Some(title) = env.song(spec) else { return };
            // What the title leaves on the right is the visualizer's.
            let ends = env.px(13.0);
            let mut left = rect.x + ends;
            if spec.as_bool("cover", false) {
                let side = env.px(26.0).min(rect.h * 0.76);
                song_cover(scene, env, Rect::new(left, rect.y + (rect.h - side) * 0.5, side, side), accent);
                left += side + env.px(9.0);
            }
            let viz = env.px(48.0);
            let room = rect.right() - ends - viz - env.px(9.0) - left;
            if spec.as_bool("title", false) && room > env.px(12.0) {
                draw_title(scene, env, rect, left, room, &title, color);
            }
            draw_visualizer(scene, Rect::new(rect.right() - ends - viz, rect.y, viz, rect.h), spec.get("style").unwrap_or("bars"), env, accent);
        }
        "music" | "media" => {
            let Some(title) = env.song(spec).filter(|_| rect.w >= env.px(44.0)) else {
                return;
            };
            let (with_cover, with_strokes) = (spec.as_bool("cover", true), spec.as_bool("strokes", true));
            let cy = rect.y + rect.h * 0.5;
            // A bar thinner than Glitter's takes a smaller cover.
            let side = env.px(26.0).min(rect.h * 0.76);
            let art = Rect::new(rect.x + env.px(17.0).min((rect.w - side) * 0.5), cy - side * 0.5, side, side);
            if with_cover {
                song_cover(scene, env, art, accent);
            }
            let strokes = env.px(22.0);
            let text_x = if with_cover { art.right() + env.px(9.0) } else { art.x };
            let room = rect.right() - env.px(17.0) - if with_strokes { strokes + env.px(9.0) } else { 0.0 } - text_x;
            if room < env.px(12.0) {
                return;
            }
            draw_title(scene, env, rect, text_x, room, &title, color);
            let (w, gap) = (env.px(3.0), env.px(3.0));
            let left = rect.right() - env.px(17.0) - (strokes + 4.0 * w + 3.0 * gap) * 0.5;
            for i in 0..if with_strokes { 4 } else { 0 } {
                let lv = env.level(i);
                let h = ((4.0 + lv * 16.0) * env.scale).min(rect.h * 0.7);
                scene.push_solid(Rect::new(left + i as f32 * (w + gap), cy - h * 0.5, w, h), w * 0.5, accent);
            }
        }
        "lyrics" => {
            let Some((lyrics, at)) = env.lyric.filter(|_| rect.w >= env.px(60.0)) else { return };
            let pad = env.px(15.0);
            let mut left = rect.x + pad;
            if spec.as_bool("cover", false) {
                let side = env.px(26.0).min(rect.h * 0.76);
                song_cover(scene, env, Rect::new(left, rect.y + (rect.h - side) * 0.5, side, side), accent);
                left += side + env.px(9.0);
            }
            crate::lyrics::paint_bar(scene, env.text, Rect::new(left, rect.y, rect.right() - pad - left, rect.h), env.px(1.0), lyrics, at, color, accent, env.icon_weight);
        }
        "visualizer" => {
            // Collapsing (no room, or the song stopped): nothing, not a
            // sliver of one-pixel bars.
            if env.media.is_none() || rect.w < env.px(16.0) {
                return;
            }
            let style = spec.get("style").unwrap_or("bars");
            draw_visualizer(scene, rect, style, env, accent);
        }
        "battery" => {
            let w = battery_icon_w(env.px(1.0), env.charging);
            let rect = battery_text(rect, env, scene, color, w);
            if env.battery_style.icon() {
                let inside = env.battery_style == leafy_core::config::BatteryStyle::Inside;
                battery_icon(scene, env.text, rect, env.px(1.0), (env.battery.unwrap_or(0.0), env.charging, inside), color, env.theme.roles.surface);
            }
        }
        "network" => network_icon(scene, env.text, rect, env.px(1.0), (env.online, env.signal), env.icon_weight, color),
        "volume" => icons::volume(
            scene,
            env.text,
            // Material: the speaker's ink as tall as the Android Wi-Fi and
            // battery next to it (13.5–14 px); at 20 it stood a size above.
            icon_box(rect, env.px(if crate::iconfont::style() == leafy_core::config::IconStyle::Material { 17.5 } else { 20.0 })),
            env.volume,
            color,
            env.icon_weight,
        ),
        k if k.starts_with("addon/") => {
            let Some(it) = crate::addons::item(k) else { return };
            let text = if env.vertical { String::new() } else { crate::addons::text(k) };
            let size = env.px(18.0);
            let mut x = rect.x + env.px(12.0);
            if let Some(g) = crate::addons::glyph(&it.icon) {
                let at = if text.is_empty() { icon_box(rect, size) } else { Rect::new(x, rect.y + (rect.h - size) * 0.5, size, size) };
                crate::iconfont::draw(scene, env.text, at, g, env.icon_weight, accent);
                x += size + env.px(7.0);
            }
            if !text.is_empty() {
                let px = env.px(14.0);
                let base = env.centered_baseline(rect, px).round();
                let mut quads = std::mem::take(env.quads);
                quads.clear();
                env.text.layout(&text, FONT_MEDIUM, px, x.round(), base, color, &mut quads);
                scene.push_text(&quads, Some(rect));
                quads.clear();
                *env.quads = quads;
            }
        }
        "ai" => {
            let size = env.px(21.0);
            crate::iconfont::draw(scene, env.text, icon_box(rect, size), crate::iconfont::glyph::SPARKLE, env.icon_weight, accent);
        }
        "rec" => {
            // A red dot in a ring; hollow while paused.
            let red = Color::rgb(255, 69, 58);
            let b = icon_box(rect, env.px(18.0));
            let hole = env.px(2.0);
            let inner = Rect::new(b.x + hole, b.y + hole, b.w - 2.0 * hole, b.h - 2.0 * hole);
            scene.push_ring_corners(b, leafy_render::Corners::uniform(b.h * 0.5), inner, leafy_render::Corners::uniform(inner.h * 0.5), red);
            if env.rec == 2 {
                let d = env.px(5.0);
                scene.push_solid(Rect::new(b.x + d, b.y + d, b.w - 2.0 * d, b.h - 2.0 * d), b.h, red);
            }
        }
        "timer" => {
            if let Some(s) = env.timer {
                use leafy_core::clock::{digits, Phase, What};
                // (Phosphor's: timer, hourglass, coffee, brain.)
                let ch = match s.what {
                    What::Watch => '\u{e492}',
                    What::Timer => '\u{e2b2}',
                    What::Pomodoro(Phase::Work) => '\u{e74e}',
                    What::Pomodoro(_) => '\u{e1c2}',
                };
                let tint = if s.paused { color.with_alpha(0.6) } else { accent };
                let (words, px, d) = (digits(s.secs), env.px(14.0), env.px(17.0));
                let w = d + env.px(5.0) + env.text.measure(&words, crate::fonts::MEDIUM, px);
                let x = rect.x + (rect.w - w) * 0.5;
                let mid = rect.y + rect.h * 0.5 - env.px(1.0);
                crate::iconfont::draw_material(scene, env.text, Rect::new(x, mid - d * 0.5, d, d), ch, true, tint);
                env.quads.clear();
                env.text.layout(&words, crate::fonts::MEDIUM, px, x + d + env.px(5.0), mid + px * 0.36, if s.paused { tint } else { color }, env.quads);
                scene.push_text(env.quads, Some(rect));
                if s.what != What::Watch {
                    let track = Rect::new(x, mid + env.px(10.0), w, env.px(2.5));
                    scene.push_solid(track, track.h * 0.5, tint.with_alpha(0.25));
                    scene.push_solid(Rect::new(track.x, track.y, (track.w * s.part).max(track.h), track.h), track.h * 0.5, tint);
                }
            }
        }
        "caps" | "clips" => {
            let at = icon_box(rect, env.px(20.0));
            if kind == "caps" {
                // (Only Material has this sign.)
                crate::iconfont::draw_mat(scene, env.text, at, crate::iconfont::mat::SHIFT_LOCK, true, accent);
            } else {
                crate::iconfont::draw(scene, env.text, at, crate::iconfont::glyph::CLIPBOARD, env.icon_weight, color);
            }
        }
        "tray" => icons::tray_arrow(
            scene,
            env.text,
            icon_box(rect, env.px(18.0)),
            color.with_alpha(0.85),
            env.icon_weight,
        ),
        "notifications" => icons::bell(
            scene,
            env.text,
            icon_box(rect, env.px(20.0)),
            color,
            accent,
            env.notifications,
            env.icon_weight,
        ),
        "power" => icons::power(
            scene,
            env.text,
            icon_box(rect, env.px(20.0)),
            color,
            env.icon_weight,
        ),
        "spacer" => {}
        "separator" => {
            scene.push_solid(
                Rect::new(
                    rect.x + rect.w * 0.5,
                    rect.y + rect.h * 0.25,
                    1.0,
                    rect.h * 0.5,
                ),
                0.0,
                env.theme.roles.outline_variant,
            );
        }
        _ => {
            icons::dot(
                scene,
                rect.x + rect.w * 0.5,
                rect.y + rect.h * 0.5,
                env.px(2.0),
                color,
            );
            let _ = spec;
        }
    }
}

/// Trim a string to fit `max_width`, appending an ellipsis when needed. This
/// is what keeps a long track title inside the bar instead of painting over
/// its neighbours (the GPU scene has no scissor state).
pub(crate) fn fit_text(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32) -> String {
    if max_width <= 0.0 || text.measure(value, font, px) <= max_width {
        return value.to_string();
    }
    let ellipsis = "…";
    let mut best = String::new();
    let mut current = String::new();
    for ch in value.chars() {
        current.push(ch);
        let candidate = format!("{current}{ellipsis}");
        if text.measure(&candidate, font, px) > max_width {
            break;
        }
        best = candidate;
    }
    if best.is_empty() {
        ellipsis.to_string()
    } else {
        best
    }
}

fn draw_visualizer(scene: &mut Scene, rect: Rect, style: &str, env: &mut Env, accent: Color) {
    let t = env.time;
    // Glitter Bar.qml song viz: 4 bars, w3, h = 4 + lv*16 (lv 0..1);
    // wave style follows WaveSlide amplitude cue. Paused = low idle level.
    let slot = rect.w / 12.0;
    let bar_w = (slot * 0.55).max(1.0);
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.5;
    let max_h = rect.h * 0.52;
    let heard = env.levels;
    let playing = env.media_playing;
    // `i` of `n`, from the low notes to the high ones.
    let level = |i: usize, n: usize| -> f32 {
        if !playing {
            return 0.08;
        }
        if let Some(l) = heard {
            let at = i as f32 * 7.0 / (n - 1) as f32;
            let (a, k) = (at as usize, at.fract());
            return (l[a] * (1.0 - k) + l[(a + 1).min(7)] * k).clamp(0.08, 1.0);
        }
        // Two incommensurate sines read as music, not as a spinner.
        let phase = t * 3.1 + i as f32 * 0.85;
        let second = (t * 1.7 + i as f32 * 2.3).sin();
        (((phase.sin() * 0.6 + second * 0.4) + 1.0) * 0.5).clamp(0.08, 1.0)
    };
    match style {
        "wave" => {
            let points = 14;
            for i in 0..points {
                let x = cx - rect.w * 0.45 + rect.w * 0.9 * i as f32 / (points - 1) as f32;
                let y = cy + (t * 2.4 + i as f32 * 0.7).sin() * max_h * 0.6 * if heard.is_some() || !playing { level(i, points) } else { 0.75 };
                icons::dot(scene, x, y, bar_w * 0.5, accent.with_alpha(0.85));
            }
        }
        "dots" => {
            for i in 0..8 {
                let x = cx - rect.w * 0.42 + rect.w * 0.84 * i as f32 / 7.0;
                let r = bar_w * 0.35 + max_h * 0.22 * level(i, 8);
                icons::dot(scene, x, cy, r, accent.with_alpha(0.55 + level(i, 8) * 0.4));
            }
        }
        "blocks" => {
            for i in 0..6 {
                let x = cx - rect.w * 0.42 + rect.w * 0.84 * i as f32 / 5.0;
                let h = max_h * (0.25 + level(i, 6) * 0.75);
                scene.push_solid(
                    Rect::new(x - bar_w * 0.5, cy - h * 0.5, bar_w, h),
                    bar_w * 0.25,
                    accent.with_alpha(0.75),
                );
            }
        }
        _ => {
            // Glitter song viz height law: 4 + lv*16 (scaled, capped), 12 slots
            // on wide rects but the same law on narrow bar rects.
            for i in 0..12 {
                let x = cx - rect.w * 0.45 + slot * i as f32;
                let h = ((4.0 + level(i, 12) * 16.0) * env.scale).min(max_h).max(env.px(2.0));
                scene.push_solid(
                    Rect::new(x, cy - h * 0.5, bar_w, h),
                    bar_w * 0.5,
                    accent.with_alpha(0.55 + level(i, 12) * 0.4),
                );
            }
        }
    }
}

/// Kinds that need a live module; the shell subscribes lazily.
pub fn module_for(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "battery" => crate::sources::BATTERY,
        "network" => crate::sources::NETWORK,
        "volume" => crate::sources::AUDIO,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use leafy_core::color::{Mode, Variant};
    use leafy_core::spring::tokens;
    use leafy_render::TextEngine;

    fn theme() -> Theme {
        Theme::from_seed(Color::rgb(80, 140, 255), Mode::Dark, Variant::Expressive)
    }

    fn with_env<R>(f: impl FnOnce(&mut Env) -> R) -> R {
        let mut text = TextEngine::new(256);
        crate::iconfont::load(&mut text);
        let mut quads = Vec::new();
        let t = theme();
        let ws = [(1u8, 1usize, true), (2, 0, false)];
        let mut env = Env {
            theme: &t,
            scale: 1.0,
            text: &mut text,
            quads: &mut quads,
            clock: "12:34",
            date: "Thu, 10 Dec",
            workspaces: &ws,
            signs: &[],
            workspace_fx: &[],
            battery: Some(0.62),
            charging: false,
            online: true,
            caps: false,
            clips: 0,
            rec: 0,
            timer: None,
            signal: Some(3),
            volume: 0.4,
            media: Some("Track"),
            media_progress: 0.3,
            media_playing: true,
            time: 1.0,
            notifications: 0,
            icon_weight: IconWeight::Fill,
            status: false,
            notif_apps: &[],
            notif_mark: (Default::default(), 4),
            dnd: false,
            battery_style: Default::default(),
            cover: None,
            levels: None,
            lyric: None,
            vertical: false,
            artist: "",
            mine: Own::default(),
            song: SongFx::default(),
        };
        f(&mut env)
    }

    #[test]
    fn every_known_kind_has_a_width() {
        let _ = tokens::SPATIAL_DEFAULT;
        with_env(|env| {
            for kind in [
                "launcher",
                "workspaces",
                "clock",
                "date",
                "media",
                "music",
                "visualizer",
                "battery",
                "network",
                "volume",
                "tray",
                "power",
                "separator",
                "spacer",
            ] {
                let w = width(kind, &WidgetSpec::new(kind), env);
                assert!(w > 0.0, "{kind} has zero width");
            }
        });
    }

    #[test]
    fn drawing_emits_geometry() {
        with_env(|env| {
            for kind in [
                "launcher",
                "workspaces",
                "battery",
                "network",
                "volume",
                "power",
                "music",
                "visualizer",
            ] {
                // Text-only widgets need a real font; the unit-test engine has
                // none, so only assert geometry for the primitive icons.
                if kind == "music" && !env.text.has_font(0) {
                    continue;
                }
                let mut scene = Scene::new();
                scene.clear(100.0, 40.0);
                draw(
                    kind,
                    &WidgetSpec::new(kind),
                    Rect::new(0.0, 0.0, 40.0, 40.0),
                    env,
                    &mut scene,
                );
                assert!(!scene.cmds.is_empty(), "{kind} drew nothing");
            }
        });
    }

    #[test]
    fn dock_reserves_no_bar_width() {
        with_env(|env| {
            assert_eq!(width("dock", &WidgetSpec::new("dock"), env), 0.0);
        });
    }

    #[test]
    fn module_mapping_is_consistent() {
        assert_eq!(module_for("battery"), Some("battery"));
        assert_eq!(module_for("network"), Some("network"));
        assert_eq!(module_for("clock"), None);
    }

    #[test]
    fn scaling_multiplies_intrinsic_width() {
        let mut text = TextEngine::new(256);
        crate::iconfont::load(&mut text);
        let mut quads = Vec::new();
        let t = theme();
        let ws: [(u8, usize, bool); 0] = [];
        let mut env = Env {
            theme: &t,
            scale: 2.0,
            text: &mut text,
            quads: &mut quads,
            clock: "1",
            date: "d",
            workspaces: &ws,
            signs: &[],
            workspace_fx: &[],
            battery: None,
            charging: false,
            online: false,
            caps: false,
            clips: 0,
            rec: 0,
            timer: None,
            signal: None,
            volume: 0.0,
            media: None,
            media_progress: 0.0,
            media_playing: false,
            time: 0.0,
            notifications: 0,
            icon_weight: IconWeight::Fill,
            status: false,
            notif_apps: &[],
            notif_mark: (Default::default(), 4),
            dnd: false,
            battery_style: Default::default(),
            cover: None,
            levels: None,
            lyric: None,
            vertical: false,
            artist: "",
            mine: Own::default(),
            song: SongFx::default(),
        };
        assert_eq!(
            width("launcher", &WidgetSpec::new("launcher"), &mut env),
            80.0
        );
    }
}

/// The Android 16/17 status bar look of the widgets (tablet mode). Sizes from
/// AOSP SystemUI `dimens.xml`: clock 14sp Google Sans Medium with 4dp start
/// padding, notification icons drawn at 15dp in 20dp slots, Wi-Fi in a 15sp
/// box, the Android 17 battery (26.5×13 frame) at 24.5×12sp, 6dp between the signal cluster and
/// the battery. Kinds without an Android look keep their bar look.
mod status_bar {
    use super::*;

    const CLOCK_SP: f32 = 14.0;
    const CLOCK_PAD: f32 = 4.0;
    const NOTIF_SLOT: f32 = 20.0;
    const NOTIF_ICON: f32 = 15.0;
    const SYSTEM_ICON: f32 = 15.0;
    // Android 17: the 26.5×13 frame, 12 px tall in this bar.
    const BATTERY_H: f32 = 12.0;
    const BATTERY_PAD: f32 = 6.0;
    const ICON_GAP: f32 = 4.0;

    fn battery_w(charging: bool) -> f32 {
        24.5 * crate::iconfont::android_battery_units(charging) / 26.5
    }

    fn notif_count(env: &Env) -> usize {
        match env.notif_mark {
            (leafy_core::config::NotifMark::Off, _) => 0,
            // As on the desktop: just the dot.
            (leafy_core::config::NotifMark::Dot, _) => (env.notifications > 0) as usize,
            (_, max) => env.notif_apps.len().min(max + 1),
        }
    }

    pub fn width(kind: &str, env: &mut Env) -> Option<f32> {
        Some(match kind {
            "clock" => env.text.measure(env.clock, FONT_MEDIUM, env.px(CLOCK_SP)) + env.px(CLOCK_PAD * 2.0),
            "notifications" => {
                let (n, most) = (notif_count(env), env.notif_mark.1);
                if n == 0 {
                    0.0
                } else if env.notif_mark.0 == leafy_core::config::NotifMark::Dot {
                    env.px(CLOCK_PAD + super::NOTIF_DOT + 2.0)
                } else {
                    env.px(CLOCK_PAD + NOTIF_SLOT * n.min(most) as f32 + if n > most { 8.0 } else { 0.0 })
                }
            }
            // Android shows the volume only when it is muted, and DND here.
            "volume" => {
                let icons = (env.volume <= 0.001) as u32 + env.dnd as u32;
                env.px((SYSTEM_ICON + ICON_GAP) * icons as f32)
            }
            "network" => env.px(SYSTEM_ICON + BATTERY_PAD),
            "battery" => env.battery_w(env.px(battery_w(env.charging))),
            _ => return None,
        })
    }

    /// Material Symbols codepoint for an app's notification icon. AOSP
    /// draws the app's monochrome small icon; desktop apps rarely ship one,
    /// so the kind of app picks a matching symbol.
    pub fn notif_glyph(app: &str) -> char {
        use crate::iconfont::{glyph, mat, material};
        let m = |g: char| material(g).unwrap_or(g);
        let a = app.to_lowercase();
        let has = |keys: &[&str]| keys.iter().any(|k| a.contains(k));
        match crate::icons::app_glyph_kind(app, app) {
            crate::icons::AppGlyph::Terminal => m(glyph::TERMINAL),
            crate::icons::AppGlyph::Files => m(glyph::FOLDER),
            crate::icons::AppGlyph::Web => m(glyph::GLOBE),
            crate::icons::AppGlyph::Generic => {
                if has(&["discord", "telegram", "signal", "element", "slack", "whatsapp", "chat", "messag", "teams", "matrix"]) {
                    mat::CHAT
                } else if has(&["mail", "thunderbird", "evolution", "geary", "outlook"]) {
                    mat::MAIL
                } else if has(&["steam", "lutris", "heroic", "game", "retro"]) {
                    mat::SPORTS_ESPORTS
                } else if has(&["download", "torrent", "transmission", "qbittorrent"]) {
                    mat::DOWNLOAD
                } else if has(&["spotify", "music", "player", "rhythmbox", "elisa", "mpv"]) {
                    m(glyph::MUSIC_NOTES)
                } else if has(&["clock", "zegar", "timer", "alarm"]) {
                    m('\u{e006}')
                } else if has(&["settings", "update", "system"]) {
                    m(glyph::GEAR)
                } else {
                    m(glyph::BELL)
                }
            }
        }
    }

    fn centered(rect: Rect, w: f32, h: f32) -> Rect {
        Rect::new(rect.x + (rect.w - w) * 0.5, (rect.y + (rect.h - h) * 0.5).round(), w, h)
    }

    pub fn draw(kind: &str, rect: Rect, env: &mut Env, scene: &mut Scene) -> bool {
        let color = env.color();
        match kind {
            "clock" => {
                let px = env.px(CLOCK_SP);
                let baseline = env.centered_baseline(rect, px).round();
                env.quads.clear();
                let mut quads = std::mem::take(env.quads);
                env.text.layout(env.clock, FONT_MEDIUM, px, (rect.x + env.px(CLOCK_PAD)).round(), baseline, color, &mut quads);
                scene.push_text(&quads, Some(rect));
                quads.clear();
                *env.quads = quads;
            }
            "notifications" => {
                let (n, most) = (notif_count(env), env.notif_mark.1);
                let slot = env.px(NOTIF_SLOT);
                let icon = env.px(NOTIF_ICON);
                let x0 = rect.x + env.px(CLOCK_PAD);
                if n > 0 && env.notif_mark.0 == leafy_core::config::NotifMark::Dot {
                    let d = env.px(super::NOTIF_DOT);
                    scene.push_solid(Rect::new(x0, (rect.y + (rect.h - d) * 0.5).round(), d, d), d * 0.5, env.theme.roles.primary);
                    return true;
                }
                for (i, app) in env.notif_apps.iter().take(n.min(most)).enumerate() {
                    let cell = Rect::new(x0 + i as f32 * slot, rect.y, slot, rect.h);
                    crate::iconfont::draw_mat(scene, env.text, centered(cell, icon, icon), notif_glyph(app), true, color);
                }
                if n > most {
                    // AOSP overflow dot: 2dp radius.
                    let r = env.px(2.0);
                    let cx = x0 + most as f32 * slot + env.px(4.0);
                    let cy = rect.y + rect.h * 0.5;
                    scene.push_solid(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, color);
                }
            }
            "volume" => {
                let size = env.px(SYSTEM_ICON);
                let mut x = rect.x;
                let mut glyphs = Vec::new();
                if env.dnd {
                    glyphs.push(crate::iconfont::glyph::BELL_SLASH);
                }
                if env.volume <= 0.001 {
                    glyphs.push(crate::iconfont::glyph::SPEAKER_SLASH);
                }
                for ch in glyphs {
                    let cell = Rect::new(x, rect.y, size, rect.h);
                    crate::iconfont::draw_material(scene, env.text, centered(cell, size, size), ch, true, color);
                    x += size + env.px(ICON_GAP);
                }
            }
            "network" => {
                // 16.21×12 artwork fit into the 15sp box.
                let w = env.px(SYSTEM_ICON) * 1.12;
                let h = w * 12.0 / 16.21;
                let cell = Rect::new(rect.x, rect.y, w, rect.h);
                if env.online {
                    crate::iconfont::android_wifi(scene, env.text, centered(cell, w, h), Some(env.signal.unwrap_or(4)), color);
                } else {
                    let s = env.px(SYSTEM_ICON);
                    crate::iconfont::draw_material(scene, env.text, centered(cell, s, s), crate::iconfont::glyph::WIFI_SLASH, true, color);
                }
            }
            "battery" => {
                let w = env.px(battery_w(env.charging));
                let h = env.px(BATTERY_H);
                let rect = battery_text(rect, env, scene, color, w);
                if env.battery_style.icon() {
                    let state = crate::iconfont::AndroidBattery {
                        level: env.battery.unwrap_or(0.0),
                        charging: env.charging,
                        saver: crate::iconfont::saver(),
                        show_percent: env.battery_style == leafy_core::config::BatteryStyle::Inside,
                    };
                    crate::iconfont::android_battery(scene, env.text, centered(rect, w, h), state, color);
                }
            }
            _ => return false,
        }
        true
    }
}
