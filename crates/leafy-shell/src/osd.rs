//! The little card under the bar when a key changes the volume, the
//! brightness or Caps Lock (Glitter's `Flyout.qml`). It drops out from under
//! the bar, its slider runs to the new value, another kind stretches it.

use crate::iconfont::{self, glyph};
use leafy_core::config::Config;
use leafy_core::i18n::t;
use leafy_core::spring::{tokens, Spring, SpringState};
use leafy_core::theme::Theme;
use leafy_render::{Rect, Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

/// Glitter keeps it for 1.8 s.
const STAY: Duration = Duration::from_millis(1800);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdKind {
    Volume,
    Brightness,
    /// On or off: `value` 1 or 0.
    Caps,
    /// The microphone listens or not.
    Mic,
}

impl OsdKind {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "volume" => Self::Volume,
            "brightness" => Self::Brightness,
            "caps" => Self::Caps,
            "mic" => Self::Mic,
            _ => return None,
        })
    }

    fn slides(self) -> bool {
        matches!(self, Self::Volume | Self::Brightness)
    }
}

#[derive(Clone, Debug)]
pub struct Osd {
    pub kind: OsdKind,
    pub value: f32,
    pub until: Instant,
    open: SpringState,
    shown: SpringState,
    width: SpringState,
    /// Where it was drawn, and its slider.
    pub rect: Rect,
    pub track: Rect,
    /// The slider is held.
    pub drag: bool,
}

impl Osd {
    /// Show `value`; `was` is the card still there, which carries on.
    pub fn new(kind: OsdKind, value: f32, was: Option<Osd>) -> Osd {
        let value = value.clamp(0.0, 1.0);
        let until = Instant::now() + STAY;
        match was {
            Some(o) if o.kind == kind => Osd { value, until, ..o },
            Some(o) => Osd { kind, value, until, shown: SpringState::at(value), track: Rect::default(), drag: false, ..o },
            None => Osd { kind, value, until, open: SpringState::at(0.0), shown: SpringState::at(value), width: SpringState::at(0.0), rect: Rect::default(), track: Rect::default(), drag: false },
        }
    }

    /// `false` once it is gone.
    pub fn tick(&mut self, now: Instant, dt: f32, animate: bool) -> bool {
        if self.drag {
            self.until = now + STAY;
        }
        let open = if now < self.until { 1.0 } else { 0.0 };
        for (s, to, token) in [(&mut self.open, open, tokens::SPATIAL_DEFAULT), (&mut self.shown, self.value, tokens::SPATIAL_FAST)] {
            if animate {
                s.set_target(to);
                s.update(Spring::token(token), dt);
            } else {
                s.reset_to(to);
            }
        }
        if animate {
            self.width.update(Spring::token(tokens::SPATIAL_DEFAULT), dt);
        }
        open > 0.0 || self.open.position > 0.01
    }

    pub fn is_moving(&self) -> bool {
        self.open.is_moving() || self.shown.is_moving() || self.width.is_moving() || (Instant::now() >= self.until && self.open.position > 0.01)
    }

    /// The value a press at `x` on the slider means.
    pub fn value_at(&self, x: f32) -> f32 {
        ((x - self.track.x) / self.track.w.max(1.0)).clamp(0.0, 1.0)
    }
}

/// `anchor`: the middle of the card's top edge.
#[allow(clippy::too_many_arguments)]
pub fn paint(screen: Rect, osd: &mut Osd, theme: &Theme, config: &Config, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32, anchor: (f32, f32)) {
    let open = osd.open.position;
    if open <= 0.01 {
        return;
    }
    let u = |v: f32| v * scale;
    let r = &theme.roles;
    let on = osd.value > 0.5;
    let label = match osd.kind {
        OsdKind::Caps => t(if on { "Caps Lock is on" } else { "Caps Lock is off" }),
        OsdKind::Mic => t(if on { "Microphone is on" } else { "Microphone is muted" }),
        _ => "",
    };
    let px = u(14.0);
    let percent = osd.kind.slides() && config.theme.osd_percent;
    let icon = u(24.0);
    let pad = u(18.0);
    let need = if osd.kind.slides() {
        pad * 2.0 + icon + u(12.0) + u(236.0).min(screen.w * 0.6) + if percent { u(12.0 + 40.0) } else { 0.0 }
    } else {
        pad * 2.0 + icon + u(10.0) + text.measure(label, crate::fonts::MEDIUM, px)
    };
    // The first time as wide as it is; then it stretches.
    if osd.width.position <= 0.0 || !config.theme.animations {
        osd.width.reset_to(need);
    } else {
        osd.width.set_target(need);
    }
    let (w, h) = (osd.width.position.max(u(80.0)), u(56.0));
    let x = (anchor.0 - w * 0.5).clamp(screen.x + u(8.0), (screen.right() - w - u(8.0)).max(screen.x + u(8.0)));
    let rect = Rect::new(x, anchor.1 + u(8.0), w, h);
    let start = scene.cmds.len();
    let radius = if theme.sharp { 0.0 } else { h * 0.5 };
    scene.push_shadow_off(rect, u(5.0), radius, leafy_core::Color::BLACK.with_alpha(0.24), u(16.0));
    scene.push_glass(rect, radius, theme.panel_glass(r.container, 0.96));
    let cy = rect.y + h * 0.5;
    let place = Rect::new(rect.x + pad, cy - icon * 0.5, icon, icon);
    let weight = config.theme.icon_weight;
    let value = osd.shown.position.clamp(0.0, 1.0);
    match osd.kind {
        OsdKind::Volume => crate::icons::volume(scene, text, place, osd.value, r.on_surface, weight),
        OsdKind::Brightness => iconfont::draw(scene, text, place, glyph::SUN, weight, r.on_surface),
        OsdKind::Caps => iconfont::draw_mat(scene, text, place, if on { iconfont::mat::SHIFT_LOCK } else { iconfont::mat::SHIFT }, on, if on { r.primary } else { r.on_surface_variant }),
        OsdKind::Mic => {
            iconfont::draw(scene, text, place, glyph::MICROPHONE_STAGE, weight, if on { r.primary } else { r.on_surface_variant });
        }
    }
    let mut put = |scene: &mut Scene, text: &mut TextEngine, s: &str, x: f32, color| {
        quads.clear();
        text.layout(s, crate::fonts::MEDIUM, px, x, cy + px * 0.36, color, quads);
        scene.push_text(quads, Some(rect));
    };
    if osd.kind.slides() {
        let left = place.right() + u(12.0);
        let right = rect.right() - pad - if percent { u(12.0 + 40.0) } else { 0.0 };
        osd.track = Rect::new(left, cy - u(12.0), (right - left).max(1.0), u(24.0));
        crate::widgets::slider(scene, osd.track, value, theme, scale);
        if percent {
            let s = format!("{:.0}%", value * 100.0);
            let tw = text.measure(&s, crate::fonts::MEDIUM, px);
            put(scene, text, &s, rect.right() - pad - tw, r.on_surface_variant);
        }
    } else {
        put(scene, text, label, place.right() + u(10.0), r.on_surface);
    }
    osd.rect = rect;
    // Out from under the bar.
    let k = open.clamp(0.0, 1.2);
    if k < 0.999 || k > 1.001 {
        scene.transform_from(start, (rect.x + w * 0.5, rect.y), 0.9 + 0.1 * k, 0.0, (k - 1.0) * u(14.0));
        scene.fade_from(start, (k * 1.4).min(1.0));
    }
}

/// What a media key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    /// Steps of 5 %.
    Volume(i32),
    Brightness(i32),
    Mute,
    MicMute,
    Player(&'static str),
}

/// The XF86 keysyms of the laptop's upper row.
pub fn media_key(keysym: u32) -> Option<MediaKey> {
    Some(match keysym {
        0x1008_ff11 => MediaKey::Volume(-1),
        0x1008_ff13 => MediaKey::Volume(1),
        0x1008_ff12 => MediaKey::Mute,
        0x1008_ffb2 => MediaKey::MicMute,
        0x1008_ff02 => MediaKey::Brightness(1),
        0x1008_ff03 => MediaKey::Brightness(-1),
        0x1008_ff14 | 0x1008_ff31 => MediaKey::Player("play-pause"),
        0x1008_ff15 => MediaKey::Player("stop"),
        0x1008_ff16 => MediaKey::Player("previous"),
        0x1008_ff17 => MediaKey::Player("next"),
        _ => return None,
    })
}
