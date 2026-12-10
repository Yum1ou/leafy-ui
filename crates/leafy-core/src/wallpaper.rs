//! Wallpaper effects, authored as one GLSL program and described by plain
//! parameters so the config stays readable.
//!
//! The compositor samples this shader once per output (not per frame): effects
//! are time-driven in the shader, so the CPU cost is zero while the GPU cost is
//! one fullscreen pass. Ripples are added only when the pointer moves, which
//! keeps an idle desktop at the wallpaper's single static frame.

use crate::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallpaperEffect {
    /// Static vertical gradient, no shader work beyond the colour write.
    Solid,
    /// Slow flowing colour field.
    Aurora,
    /// Pointer-centred ripples over the gradient.
    Ripple,
    /// Soft mesh-gradient blobs.
    Mesh,
}

impl WallpaperEffect {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "solid" | "none" => WallpaperEffect::Solid,
            "aurora" => WallpaperEffect::Aurora,
            "ripple" | "ripples" => WallpaperEffect::Ripple,
            "mesh" | "mesh-gradient" => WallpaperEffect::Mesh,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            WallpaperEffect::Solid => "solid",
            WallpaperEffect::Aurora => "aurora",
            WallpaperEffect::Ripple => "ripple",
            WallpaperEffect::Mesh => "mesh",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wallpaper {
    pub effect: WallpaperEffect,
    /// 0..1, animation speed multiplier.
    pub speed: f32,
    /// 0..1, effect strength.
    pub intensity: f32,
    /// Feature scale in screen heights.
    pub scale: f32,
    pub tint: Color,
    /// Add a pointer ripple layer (only meaningful for `Ripple`).
    pub pointer_ripples: bool,
}

impl Default for Wallpaper {
    fn default() -> Self {
        Self {
            effect: WallpaperEffect::Aurora,
            speed: 0.35,
            intensity: 0.55,
            scale: 1.4,
            tint: Color::rgb(124, 156, 255),
            pointer_ripples: true,
        }
    }
}

impl Wallpaper {
    /// The shader is compiled into the binary; there are no runtime files.
    pub fn shader() -> &'static str {
        include_str!("../../../assets/shaders/wallpaper.frag")
    }

    /// GLSL ES 1.00 variant for Smithay's `compile_custom_pixel_shader`, which
    /// prepends the `#version` directive and supplies `size`, `v_coords` and
    /// `alpha`.
    pub fn shader_legacy() -> &'static str {
        include_str!("../../../assets/shaders/wallpaper100.frag")
    }

    /// Uniform block written once per frame: tint rgb, time, speed, intensity,
    /// scale, pointer xy, ripple age.
    pub fn uniforms(&self, time: f32, _pointer: [f32; 2], ripple_age: f32) -> [f32; 8] {
        [
            self.tint.r as f32 / 255.0,
            self.tint.g as f32 / 255.0,
            self.tint.b as f32 / 255.0,
            time,
            self.speed.clamp(0.0, 1.0),
            self.intensity.clamp(0.0, 1.0),
            self.scale.clamp(0.2, 8.0),
            if self.pointer_ripples {
                ripple_age
            } else {
                -1.0
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_names_round_trip() {
        for effect in [
            WallpaperEffect::Solid,
            WallpaperEffect::Aurora,
            WallpaperEffect::Ripple,
            WallpaperEffect::Mesh,
        ] {
            assert_eq!(WallpaperEffect::parse(effect.name()), Some(effect));
        }
        assert_eq!(WallpaperEffect::parse("liquid-glass"), None);
    }

    #[test]
    fn shader_has_effects_and_no_import_directives() {
        let shader = Wallpaper::shader();
        assert!(shader.contains("aurora"));
        assert!(shader.contains("ripple"));
        assert!(!shader.contains("#include"));
        let legacy = Wallpaper::shader_legacy();
        assert!(legacy.contains("gl_FragColor"));
        assert!(legacy.contains("uniform vec3 u_tint"));
        assert!(!legacy
            .lines()
            .any(|line| line.trim_start().starts_with("#version")));
    }

    #[test]
    fn uniforms_are_clamped_and_ripple_can_be_disabled() {
        let mut w = Wallpaper::default();
        w.speed = 9.0;
        w.intensity = -2.0;
        let u = w.uniforms(1.5, [0.5, 0.25], 0.4);
        assert_eq!(u[0], 124.0 / 255.0);
        assert_eq!(u[4], 1.0);
        assert_eq!(u[5], 0.0);
        w.pointer_ripples = false;
        assert_eq!(w.uniforms(0.0, [0.0, 0.0], 1.0)[7], -1.0);
    }
}
