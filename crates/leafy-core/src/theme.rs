//! The theme is the single source of truth for every visual constant:
//! colour roles, type scale, shape scale, elevation and motion tokens.
//!
//! It is built once at startup (or when the wallpaper changes) and handed to
//! the renderer as an immutable borrow. Nothing here allocates per frame.

use crate::bezier;
use crate::color::{scheme_from_seed, Color, Mode, Roles, TonalPalette, Variant};
use crate::spring::tokens as spring_tokens;
use crate::spring::Spring;

/// Motion tokens resolved from configuration values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    SpatialFast,
    SpatialDefault,
    SpatialSlow,
    EffectsFast,
    EffectsDefault,
    Hover,
    /// Glitter Seg press feedback (`spring: 6, damping: 0.3`, Qt `SpringAnimation`).
    SegPress,
    /// Glitter dock across/hide and bar hide (`spring: 3.4, damping: 0.3`).
    GlitterPos,
    /// Glitter tile scale / StartBtn (`spring: 5, damping: 0.26`).
    GlitterScale,
    /// Glitter mac-lift tile scale (`spring: 9, damping: 0.5`).
    GlitterMac,
    /// Glitter AppIcon hover/press (`spring: 5, damping: 0.28`).
    GlitterIcon,
    /// Glitter window traffic-light (`spring: 5, damping: 0.28`).
    GlitterTraffic,
}

impl Motion {
    pub fn spring(self) -> Spring {
        Spring::token(match self {
            Motion::SpatialFast => spring_tokens::SPATIAL_FAST,
            Motion::SpatialDefault => spring_tokens::SPATIAL_DEFAULT,
            Motion::SpatialSlow => spring_tokens::SPATIAL_SLOW,
            Motion::EffectsFast => spring_tokens::EFFECTS_FAST,
            Motion::EffectsDefault => spring_tokens::EFFECTS_DEFAULT,
            Motion::Hover => spring_tokens::HOVER,
            Motion::SegPress => spring_tokens::GLITTER_SEG_PRESS,
            Motion::GlitterPos => spring_tokens::GLITTER_POS,
            Motion::GlitterScale => spring_tokens::GLITTER_SCALE,
            Motion::GlitterMac => spring_tokens::GLITTER_MAC,
            Motion::GlitterIcon => spring_tokens::GLITTER_ICON,
            Motion::GlitterTraffic => spring_tokens::GLITTER_TRAFFIC,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Motion::SpatialFast => "spatial-fast",
            Motion::SpatialDefault => "spatial-default",
            Motion::SpatialSlow => "spatial-slow",
            Motion::EffectsFast => "effects-fast",
            Motion::EffectsDefault => "effects-default",
            Motion::Hover => "hover",
            Motion::SegPress => "seg-press",
            Motion::GlitterPos => "glitter-pos",
            Motion::GlitterScale => "glitter-scale",
            Motion::GlitterMac => "glitter-mac",
            Motion::GlitterIcon => "glitter-icon",
            Motion::GlitterTraffic => "glitter-traffic",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "spatial-fast" => Motion::SpatialFast,
            "spatial-default" => Motion::SpatialDefault,
            "spatial-slow" => Motion::SpatialSlow,
            "effects-fast" => Motion::EffectsFast,
            "effects-default" => Motion::EffectsDefault,
            "hover" => Motion::Hover,
            "seg-press" => Motion::SegPress,
            "glitter-pos" => Motion::GlitterPos,
            "glitter-scale" => Motion::GlitterScale,
            "glitter-mac" => Motion::GlitterMac,
            "glitter-icon" => Motion::GlitterIcon,
            "glitter-traffic" => Motion::GlitterTraffic,
            _ => return None,
        })
    }
}

/// Material 3 Expressive type scale. Sizes are logical pixels at density 1.0;
/// the renderer multiplies by the output scale and rounds to whole pixels.
#[derive(Clone, Copy, Debug)]
pub struct TypeStyle {
    pub size: f32,
    pub line_height: f32,
    pub weight: u16,
    /// Letter spacing in em.
    pub tracking: f32,
}

impl TypeStyle {
    const fn new(size: f32, line_height: f32, weight: u16, tracking: f32) -> Self {
        Self {
            size,
            line_height,
            weight,
            tracking,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Typography {
    pub display_large: TypeStyle,
    pub display_medium: TypeStyle,
    pub display_small: TypeStyle,
    pub headline_large: TypeStyle,
    pub headline_medium: TypeStyle,
    pub headline_small: TypeStyle,
    pub title_large: TypeStyle,
    pub title_medium: TypeStyle,
    pub title_small: TypeStyle,
    pub body_large: TypeStyle,
    pub body_medium: TypeStyle,
    pub body_small: TypeStyle,
    pub label_large: TypeStyle,
    pub label_medium: TypeStyle,
    pub label_small: TypeStyle,
}

impl Default for Typography {
    fn default() -> Self {
        // Expressive weights: display/headline are heavier than standard M3.
        Self {
            display_large: TypeStyle::new(57.0, 64.0, 500, -0.25),
            display_medium: TypeStyle::new(45.0, 52.0, 500, 0.0),
            display_small: TypeStyle::new(36.0, 44.0, 500, 0.0),
            headline_large: TypeStyle::new(32.0, 40.0, 500, 0.0),
            headline_medium: TypeStyle::new(28.0, 36.0, 500, 0.0),
            headline_small: TypeStyle::new(24.0, 32.0, 500, 0.0),
            title_large: TypeStyle::new(22.0, 28.0, 500, 0.0),
            title_medium: TypeStyle::new(16.0, 24.0, 560, 0.15),
            title_small: TypeStyle::new(14.0, 20.0, 560, 0.1),
            body_large: TypeStyle::new(16.0, 24.0, 400, 0.5),
            body_medium: TypeStyle::new(14.0, 20.0, 400, 0.25),
            body_small: TypeStyle::new(12.0, 16.0, 400, 0.4),
            label_large: TypeStyle::new(14.0, 20.0, 560, 0.1),
            label_medium: TypeStyle::new(12.0, 16.0, 560, 0.5),
            label_small: TypeStyle::new(11.0, 16.0, 560, 0.5),
        }
    }
}

/// Corner radii. `expressive` morphs containers between two radii; the
/// renderer lerps by the pressed/expanded progress, which is the signature
/// Material 3 Expressive shape behaviour.
#[derive(Clone, Copy, Debug)]
pub struct Shapes {
    pub none: f32,
    pub extra_small: f32,
    pub small: f32,
    pub medium: f32,
    pub large: f32,
    pub extra_large: f32,
    pub full: f32,
    /// Glitter `Theme.r(v)` base radius: 18 for panels, 6 where surfaces touch.
    pub radius: f32,
    pub inner_radius: f32,
    /// Spatial "squircle" exponent for the SDF: 2.0 = rounded rect,
    /// higher = more superelliptical (Apple-like) corners. Leafy uses 2.4.
    pub squircle: f32,
}

impl Default for Shapes {
    fn default() -> Self {
        Self {
            none: 0.0,
            extra_small: 4.0,
            small: 8.0,
            medium: 12.0,
            large: 16.0,
            extra_large: 28.0,
            full: 9999.0,
            radius: 28.0,
            inner_radius: 8.0,
            squircle: 2.4,
        }
    }
}

impl Shapes {
    /// Radius of the panel/bar surface, optionally overridden by config.
    /// Glitter `Theme.radius` is 18 (`Theme.qml:113`), so the un-overridden
    /// default is `radius`, not the M3 `large` step.
    pub fn panel(&self, override_radius: Option<f32>) -> f32 {
        override_radius.unwrap_or(self.radius)
    }
}

/// Resolution density, used for pixel snapping and icon raster sizes.
#[derive(Clone, Copy, Debug)]
pub struct Density {
    pub scale: f32,
}

impl Density {
    pub const fn new(scale: f32) -> Self {
        Self { scale }
    }

    #[inline]
    pub fn px(&self, logical: f32) -> f32 {
        (logical * self.scale).round()
    }

    #[inline]
    pub fn px_i(&self, logical: f32) -> i32 {
        ((logical * self.scale).round()) as i32
    }
}

impl Default for Density {
    fn default() -> Self {
        Self::new(1.0)
    }
}

/// Wallpaper-derived accent, with an optional manual override.
#[derive(Clone, Copy, Debug)]
pub struct Accent {
    pub seed: Color,
    /// User picked an accent manually; the wallpaper no longer overrides it.
    pub pinned: bool,
    /// 0 = follow seed exactly, >0 pulls toward the user hue.
    pub vividness: f32,
}

impl Default for Accent {
    fn default() -> Self {
        Self {
            seed: Color::rgb(120, 160, 255),
            pinned: false,
            vividness: 1.0,
        }
    }
}

/// The full resolved theme.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub roles: Roles,
    pub typography: Typography,
    pub shapes: Shapes,
    pub density: Density,
    pub mode: Mode,
    pub variant: Variant,
    pub accent: Accent,
    pub font_family: &'static str,
    pub monospace_family: &'static str,
    /// Opacity of glass surfaces (0..1) before blur.
    pub glass_alpha: f32,
    /// Extra tonal shift for elevation; higher = stronger contrast between
    /// stacked surfaces.
    pub elevation_tint: f32,
    /// Glitter `Theme.floatGap` — gap between floating surfaces and the
    /// screen edge (SPEC-103 §2). Default 5.
    pub float_gap: f32,
    /// Glitter `Theme.sharp` — when true every `Theme.r(v)` returns 0 and
    /// the black screen corners (`Corner.qml`, 22×22) disappear.
    pub sharp: bool,
    /// Glitter `Theme.frameShadow` (global QML Theme): draws the 4-ring frame
    /// shadow under Decor when enabled. Default false (Glitter default).
    pub frame_shadow: bool,
    /// Compositor composites an offscreen blurred scene under the shell.
    pub gpu_backdrop: bool,
    /// Glitter cubic-bezier curves (`Theme.easeDecel/Accel/Std`).
    pub ease_decel: bezier::CubicBezier,
    pub ease_accel: bezier::CubicBezier,
    pub ease_std: bezier::CubicBezier,
    /// Glitter durations in milliseconds (`Theme.durFast/durBase/durSlow`).
    pub dur_fast_ms: u32,
    pub dur_base_ms: u32,
    pub dur_slow_ms: u32,
    /// Shared glass sliders (Settings → Glass), applied by `panel_glass`.
    pub fx: crate::glass::GlassFx,
}

/// Font families are compile-time known so the theme stays `Copy`.
pub const DEFAULT_FONT: &str = "Google Sans";
pub const DEFAULT_MONO: &str = "JetBrains Mono";

impl Theme {
    pub fn from_seed(seed: Color, mode: Mode, variant: Variant) -> Self {
        Self {
            roles: scheme_from_seed(seed, mode, variant),
            typography: Typography::default(),
            shapes: Shapes::default(),
            density: Density::default(),
            mode,
            variant,
            accent: Accent {
                seed,
                ..Accent::default()
            },
            font_family: DEFAULT_FONT,
            monospace_family: DEFAULT_MONO,
            glass_alpha: 0.55,
            elevation_tint: 0.05,
            float_gap: 5.0,
            sharp: false,
            frame_shadow: false,
            gpu_backdrop: false,
            ease_decel: bezier::CubicBezier::new(0.05, 0.7, 0.1, 1.0),
            ease_accel: bezier::CubicBezier::new(0.3, 0.0, 0.8, 0.15),
            ease_std: bezier::CubicBezier::new(0.2, 0.0, 0.0, 1.0),
            dur_fast_ms: 120,
            dur_base_ms: 240,
            dur_slow_ms: 400,
            fx: crate::glass::GlassFx::default(),
        }
    }

    /// Pick an accent from a wallpaper, Android-style.
    ///
    /// Ported from Claude's `glitter-color::extract` scorer: quantise to a
    /// 5-bit-per-channel histogram, then score each swatch by how much of the
    /// image its hue neighbourhood covers and how vivid it is. That is what
    /// stops a 20-pixel red icon from becoming the whole theme (the old
    /// max-chroma scan did exactly that). Near-greys are dropped.
    pub fn seed_from_pixels(pixels: &[[u8; 3]], sample_step: usize) -> Color {
        let step = sample_step.max(1);
        let mut buckets = vec![[0u64; 4]; 1 << 15];
        let mut i = 0;
        while i < pixels.len() {
            let p = pixels[i];
            let key = ((p[0] as usize >> 3) << 10)
                | ((p[1] as usize >> 3) << 5)
                | (p[2] as usize >> 3);
            let b = &mut buckets[key];
            b[0] += p[0] as u64;
            b[1] += p[1] as u64;
            b[2] += p[2] as u64;
            b[3] += 1;
            i += step;
        }
        struct Swatch {
            seed: Color,
            population: f32,
            hue: f32,
            chroma: f32,
        }
        let swatches: Vec<Swatch> = buckets
            .iter()
            .filter(|b| b[3] > 0)
            .map(|b| {
                let n = b[3] as u64;
                let seed = Color::rgb(
                    (b[0] / n) as u8,
                    (b[1] / n) as u8,
                    (b[2] / n) as u8,
                );
                let lch = seed.to_oklch();
                (seed, n, lch.h, lch.c)
            })
            .map(|(seed, n, hue, chroma)| Swatch {
                seed,
                population: n as f32,
                hue,
                chroma,
            })
            .collect();
        let total: f32 = swatches.iter().map(|s| s.population).sum();
        if total == 0.0 {
            return Accent::default().seed;
        }
        // Android's constants, in Oklch terms: chroma 5/120 HCT is ~0.02,
        // the 48 target is ~0.14.
        const CUTOFF_CHROMA: f32 = 0.02;
        const TARGET_CHROMA: f32 = 0.14;
        const CUTOFF_PROPORTION: f32 = 0.01;
        const HUE_WINDOW: f32 = 15.0_f32.to_radians();
        let mut best: Option<(Color, f32)> = None;
        for s in &swatches {
            let proportion = s.population / total;
            if s.chroma < CUTOFF_CHROMA || proportion < CUTOFF_PROPORTION {
                continue;
            }
            let mut hue_mass = 0.0;
            for t in &swatches {
                if t.chroma < CUTOFF_CHROMA {
                    continue;
                }
                let mut d = (t.hue - s.hue).abs();
                if d > std::f32::consts::PI {
                    d = std::f32::consts::TAU - d;
                }
                if d < HUE_WINDOW {
                    hue_mass += t.population / total;
                }
            }
            let chroma_score = (s.chroma / TARGET_CHROMA).min(1.5);
            let score = 0.7 * hue_mass + 0.3 * chroma_score;
            if best.map_or(true, |(_, b)| score > b) {
                best = Some((s.seed, score));
            }
        }
        best.map(|(c, _)| c).unwrap_or(Accent::default().seed)
    }

    /// THE glass material of the shell: bars, dock, panels, Control Center,
    /// settings, search, windows' frames all use this one recipe (same tint
    /// strength, same opacity, same blur). `opacity` is only a fade factor
    /// (0.96 = fully shown); callers must not use it to build a different
    /// material.
    pub fn panel_glass(&self, base: Color, opacity: f32) -> crate::glass::Glass {
        const MATERIAL_OPACITY: f32 = 0.62;
        let mut g = crate::glass::Glass::default();
        g.tint = [base.r, base.g, base.b];
        g.tint_strength = 0.78;
        g.opacity = MATERIAL_OPACITY * (opacity / 0.96).clamp(0.0, 1.0);
        g.noise = 0.01;
        g.with_fx(&self.fx)
    }

    /// A brighter/darker surface tone for stacked cards, computed on demand
    /// (once per card change, never per frame).
    pub fn elevated_surface(&self, level: u8) -> Color {
        let base = self.roles.container;
        let target = match level {
            0 => self.roles.container,
            1 => self.roles.container_high,
            2 => self.roles.container_highest,
            _ => self.roles.container_highest,
        };
        base.mix(target, 1.0 - self.elevation_tint)
    }

    /// Glitter `Theme.r(v)`: `sharp` collapses every radius to 0.
    #[inline]
    pub fn r(&self, v: f32) -> f32 {
        if self.sharp { 0.0 } else { v }
    }

    /// Radius with the touching-corner rule: outer corners get `r`, corners
    /// that touch a sibling surface get `inner` (SPEC §3.5 / §6).
    #[inline]
    pub fn panel_radius(&self) -> f32 {
        self.r(self.shapes.radius)
    }

    #[inline]
    pub fn inner_radius(&self) -> f32 {
        self.r(self.shapes.inner_radius)
    }

    /// True when text of this colour is readable on `bg`.
    pub fn text_on(&self, bg: Color) -> Color {
        if self.roles.on_surface.readable_on(bg) {
            return self.roles.on_surface;
        }
        // Fallback: pick whichever extreme has more contrast. Coloured
        // containers (primary, error) are the usual reason we get here.
        if Color::BLACK.contrast_ratio(bg) >= Color::WHITE.contrast_ratio(bg) {
            Color::BLACK
        } else {
            Color::WHITE
        }
    }

    /// Glitter `Theme.glass(c)`: translucent tinted surface colour.
    /// Alpha is clamped to at least the Glitter minimum (0.45) so a
    /// millisecond of slider travel cannot produce a fully clear panel.
    pub fn glass_color(&self, base: Color, alpha: f32) -> Color {
        base.mix(self.roles.surface, 0.0).with_alpha(alpha.max(0.45))
    }

    /// Motion token resolver, honouring a global animations switch.
    pub fn motion(&self, token: Motion, animations_enabled: bool) -> Option<Spring> {
        animations_enabled.then(|| token.spring())
    }

    /// Tonal palette used by the wallpaper/theme editor UI so users can explore
    /// the generated ramps.
    pub fn palette(&self) -> TonalPalette {
        let lch = self.accent.seed.to_oklch();
        TonalPalette::new(lch.h, lch.c.max(0.06))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::Color;

    #[test]
    fn palette_seed_prefers_colourful_pixels() {
        let grey = [120u8, 120, 120];
        let blue = [30u8, 90, 220];
        let mut px = vec![grey; 100];
        for p in px.iter_mut().take(10) {
            *p = blue;
        }
        let seed = Theme::seed_from_pixels(&px, 1);
        assert!(seed.b > seed.r, "expected blue seed, got {seed}");
    }

    #[test]
    fn seed_from_pixels_handles_empty_input() {
        let seed = Theme::seed_from_pixels(&[], 4);
        assert_eq!(seed, Accent::default().seed);
    }

    #[test]
    fn elevated_surfaces_are_ordered() {
        let t = Theme::from_seed(Color::rgb(90, 140, 255), Mode::Light, Variant::Expressive);
        let l0 = t.elevated_surface(0).luminance();
        let l1 = t.elevated_surface(1).luminance();
        let l2 = t.elevated_surface(2).luminance();
        assert!(l0 > l1 && l1 >= l2, "elevation ramp not monotonic");
    }

    #[test]
    fn text_on_is_readable() {
        for mode in [Mode::Light, Mode::Dark] {
            let t = Theme::from_seed(Color::rgb(200, 120, 40), mode, Variant::Standard);
            for bg in [t.roles.surface, t.roles.container_high, t.roles.primary] {
                assert!(
                    t.text_on(bg).contrast_ratio(bg) >= 4.5,
                    "unreadable text on {bg} in {mode:?}"
                );
            }
        }
    }

    #[test]
    fn motion_disabled_returns_none() {
        let t = Theme::from_seed(Color::WHITE, Mode::Dark, Variant::Standard);
        assert!(t.motion(Motion::SpatialFast, false).is_none());
        assert!(t.motion(Motion::SpatialFast, true).is_some());
    }

    #[test]
    fn px_snapping() {
        let d = Density::new(1.5);
        assert_eq!(d.px(10.0), 15.0);
        assert_eq!(d.px_i(10.0), 15);
    }
}
