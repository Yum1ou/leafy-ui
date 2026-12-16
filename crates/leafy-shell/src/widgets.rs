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
    pub battery: Option<f32>,
    pub charging: bool,
    pub online: bool,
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
}

impl Env<'_> {
    #[inline]
    pub fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).max(1.0)
    }

    fn color(&self) -> Color {
        self.theme.roles.on_surface
    }

    fn muted(&self) -> Color {
        self.theme.roles.on_surface_variant
    }

    fn accent(&self) -> Color {
        self.theme.roles.primary
    }

    fn centered_baseline(&self, rect: Rect, px: f32) -> f32 {
        let ascent = self.text.ascent(FONT_REGULAR, px);
        let descent = (self.text.line_height(FONT_REGULAR, px) - ascent).max(0.0);
        rect.y + (rect.h - (ascent + descent)) * 0.5 + ascent
    }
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
    }
    let in_x = track.x + pos + handle_w + gap;
    let in_w = track.right() - in_x;
    if in_w > 1.0 {
        scene.push_solid_corners(
            Rect::new(in_x, ty, in_w, thick),
            Corners { tl: sq, tr: r, bl: sq, br: r },
            theme.roles.surface_variant.with_alpha(0.5),
        );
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

/// Natural width of a widget, in physical pixels.
pub fn width(kind: &str, spec: &WidgetSpec, env: &mut Env) -> f32 {
    match kind {
        "launcher" => env.px(40.0),
        "workspaces" => {
            // Glitter Bar.qml: idle 12×12, active 26×12, gap 7, segment
            // padding 28 (14 either side).
            let n = env.workspaces.len().max(1) as f32;
            let pills = env.workspaces.iter().fold(0.0, |acc, w| {
                acc + if w.2 { env.px(26.0) } else { env.px(12.0) }
            });
            pills + env.px(7.0) * (n - 1.0).max(0.0) + env.px(28.0)
        }
        "clock" => {
            let format = spec.get("format").unwrap_or("%H:%M");
            let text = if format.len() < 8 {
                env.clock.to_string()
            } else {
                env.clock.to_string()
            };
            // Glitter clock: 17px medium inside a segment padded by 17 a side.
            env.text.measure(&text, FONT_MEDIUM, env.px(17.0)) + env.px(34.0)
        }
        "date" => env.text.measure(env.date, FONT_REGULAR, env.px(12.0)) + env.px(20.0),
        "media" | "music" => {
            let Some(title) = env.media else {
                return 0.0;
            };
            let w = env.text.measure(title, FONT_MEDIUM, env.px(12.5)) + env.px(26.0);
            w.clamp(env.px(64.0), env.px(260.0))
        }
        "visualizer" => {
            if env.media.is_none() {
                return 0.0;
            }
            env.px(48.0)
        }
        "battery" => env.px(48.0),
        "notifications" => env.px(36.0),
        "network" => env.px(36.0),
        "volume" => env.px(36.0),
        "tray" => env.px(40.0),
        "power" => env.px(40.0),
        "separator" => env.px(9.0),
        "spacer" => env.px(16.0),
        "dock" => 0.0, // the dock computes its own width from app count
        _ => env.px(30.0),
    }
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
    let color = env.color();
    let accent = env.accent();
    match kind {
        "launcher" => icons::start_star(scene, env.text, rect, accent, env.icon_weight),
        "workspaces" => {
            icons::workspaces(scene, rect, env.workspaces, color.with_alpha(0.55), accent)
        }
        "clock" => {
            let px = env.px(17.0);
            let baseline = env.centered_baseline(rect, px);
            env.quads.clear();
            let w = env.text.layout(
                env.clock,
                FONT_MEDIUM,
                px,
                rect.x,
                baseline,
                color,
                env.quads,
            );
            let mut quads = std::mem::take(env.quads);
            // Re-centre horizontally without a second layout pass.
            let dx = (rect.w - w) * 0.5;
            for q in &mut quads {
                q.x += dx;
            }
            scene.push_text(&quads, Some(rect));
            *env.quads = quads;
            env.quads.clear();
        }
        "date" => {
            let px = env.px(12.0);
            let baseline = env.centered_baseline(rect, px);
            env.quads.clear();
            let mut quads = std::mem::take(env.quads);
            env.text.layout(
                env.date,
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
        "music" => {
            let Some(title) = env.media else {
                return;
            };
            let px = env.px(12.5);
            let baseline = env.centered_baseline(rect, px);
            let fitted = fit_text(env.text, title, FONT_MEDIUM, px, rect.w - env.px(16.0));
            let mut quads = std::mem::take(env.quads);
            env.text.layout(
                &fitted,
                FONT_MEDIUM,
                px,
                rect.x + env.px(8.0),
                baseline,
                color,
                &mut quads,
            );
            scene.push_text(&quads, Some(rect));
            quads.clear();
            *env.quads = quads;
        }
        "visualizer" => {
            if env.media.is_none() {
                return;
            }
            let style = spec.get("style").unwrap_or("bars");
            draw_visualizer(scene, rect, style, env, accent);
        }
        "media" => {
            let Some(title) = env.media else {
                return;
            };
            let px = env.px(12.5);
            let baseline = env.centered_baseline(rect, px);
            // Glitter Bar.qml 4-bar viz: w3, h = 4 + lv*16 (scaled), gap 1.6.
            let bar_w = env.px(3.0);
            let left = rect.x + env.px(10.0);
            let cy = rect.y + rect.h * 0.5;
            for i in 0..4usize {
                let lv = if env.media_playing {
                    let phase = env.time * 3.1 + i as f32 * 0.85;
                    let second = (env.time * 1.7 + i as f32 * 2.3).sin();
                    (((phase.sin() * 0.6 + second * 0.4) + 1.0) * 0.5).clamp(0.08, 1.0)
                } else {
                    0.08
                };
                let h = ((4.0 + lv * 16.0) * env.scale).min(rect.h * 0.72).max(env.px(2.0));
                let a = if env.media_playing { 0.9 } else { 0.35 };
                scene.push_solid(
                    Rect::new(
                        left + i as f32 * (bar_w + env.px(1.6)),
                        cy - h * 0.5,
                        bar_w,
                        h,
                    ),
                    bar_w * 0.5,
                    accent.with_alpha(a),
                );
            }
            let text_x = left + env.px(22.0);
            env.quads.clear();
            let mut quads = std::mem::take(env.quads);
            env.text
                .layout(title, FONT_REGULAR, px, text_x, baseline, color, &mut quads);
            scene.push_text(&quads, Some(rect));
            quads.clear();
            *env.quads = quads;
        }
        "battery" => {
            // Android 14+: Regular empty-battery outline, a fill that tracks
            // the exact level, and the number knocked out of the fill inside
            // the battery. The label shrinks to fit, so 100 fits too.
            let level = env.battery.unwrap_or(0.0);
            let size = env.px(30.0);
            let icon = Rect::new(
                rect.x + (rect.w - size) * 0.5,
                rect.y + (rect.h - size) * 0.5,
                size,
                size,
            );
            let geo = icons::battery(scene, env.text, icon, level, color, color);
            let pct = (level * 100.0).round();
            icons::battery_label(
                scene,
                env.text,
                &format!("{pct:.0}"),
                geo.cavity,
                geo.fill.right(),
                env.theme.roles.surface,
                color,
            );
        }
        "network" => icons::network(
            scene,
            env.text,
            icon_box(rect, env.px(20.0)),
            env.online,
            color,
            env.icon_weight,
        ),
        "volume" => icons::volume(
            scene,
            env.text,
            icon_box(rect, env.px(20.0)),
            env.volume,
            color,
            env.icon_weight,
        ),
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
fn fit_text(text: &TextEngine, value: &str, font: u8, px: f32, max_width: f32) -> String {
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
    let level = |i: usize| -> f32 {
        if !env.media_playing {
            return 0.08;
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
                let y = cy + (t * 2.4 + i as f32 * 0.7).sin() * max_h * 0.45;
                icons::dot(scene, x, y, bar_w * 0.5, accent.with_alpha(0.85));
            }
        }
        "dots" => {
            for i in 0..8 {
                let x = cx - rect.w * 0.42 + rect.w * 0.84 * i as f32 / 7.0;
                let r = bar_w * 0.35 + max_h * 0.22 * level(i);
                icons::dot(scene, x, cy, r, accent.with_alpha(0.55 + level(i) * 0.4));
            }
        }
        "blocks" => {
            for i in 0..6 {
                let x = cx - rect.w * 0.42 + rect.w * 0.84 * i as f32 / 5.0;
                let h = max_h * (0.25 + level(i) * 0.75);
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
                let h = ((4.0 + level(i) * 16.0) * env.scale).min(max_h).max(env.px(2.0));
                scene.push_solid(
                    Rect::new(x, cy - h * 0.5, bar_w, h),
                    bar_w * 0.5,
                    accent.with_alpha(0.55 + level(i) * 0.4),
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
            battery: Some(0.62),
            charging: false,
            online: true,
            volume: 0.4,
            media: Some("Track"),
            media_progress: 0.3,
            media_playing: true,
            time: 1.0,
            notifications: 0,
            icon_weight: IconWeight::Fill,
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
            battery: None,
            charging: false,
            online: false,
            volume: 0.0,
            media: None,
            media_progress: 0.0,
            media_playing: false,
            time: 0.0,
            notifications: 0,
            icon_weight: IconWeight::Fill,
        };
        assert_eq!(
            width("launcher", &WidgetSpec::new("launcher"), &mut env),
            80.0
        );
    }
}
