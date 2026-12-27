//! Glass material parameters.
//!
//! LeafyUI glass is *refractive*, not decorative: there is no 1 px highlight
//! border and no "liquid glass" specular rim. What the user sees is the
//! background genuinely bent by a thick slab, with independent sliders for
//! refraction strength, colour dispersion, slab thickness, tint and blur.
//!
//! Everything is one uniform block, uploaded once per surface, so changing a
//! slider costs one `glUniform*` and no shader recompile.

/// Upper bounds keep a bad config from turning the GPU into a heater.
pub const MAX_BLUR_RADIUS: f32 = 64.0;
pub const MAX_PASSES: u8 = 5;
pub const MAX_BORDER: f32 = 8.0;
pub const MAX_THICKNESS: f32 = 40.0;
pub const MAX_REFRACTION: f32 = 2.0;
pub const MAX_DISPERSION: f32 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    /// Background blur radius in logical pixels (0 disables sampling the
    /// blur chain and falls back to the raw background).
    pub blur_radius: f32,
    /// Downsample passes for the blur chain (1..=4). More = smoother and
    /// slightly cheaper per pass because each pass halves the resolution.
    pub blur_passes: u8,
    /// Strength of the normal-based bend at the edges.
    pub refraction: f32,
    /// Per-channel split of the refraction offset (colour fringing).
    pub dispersion: f32,
    /// Simulated slab thickness in logical pixels; drives how deep the
    /// background is bent and how strong the chromatic shift is.
    pub thickness: f32,
    /// Surface tint colour (RGB in sRGB) and how strongly it is mixed in.
    pub tint: [u8; 3],
    pub tint_strength: f32,
    /// How much the tint covers the blur: 0 = clear frosted glass, 1 = the
    /// tint colour only. Glass always hides what is behind it; the blurred
    /// backdrop is what shows through, never the sharp content (that leaked
    /// through at `1 - opacity` and showed window text and buttons through
    /// every panel). Without a backdrop (no blur), it is the tint's alpha.
    pub opacity: f32,
    /// Layer fade for enter/exit animations (`Scene::fade_from`): 1 = fully
    /// shown. Kept apart from `opacity` so a half-faded panel does not turn
    /// into a see-through one.
    pub fade: f32,
    /// Post-blur image adjustments.
    pub saturation: f32,
    pub brightness: f32,
    pub contrast: f32,
    /// Animated film grain; also hides 8-bit banding in large gradients.
    pub noise: f32,
    /// Soft edge falloff of the shape (0 = hard SDF edge).
    pub edge_softness: f32,
    /// Squircle exponent used by the SDF (2.0 = plain rounded rectangle).
    pub squircle: f32,
    /// Composite the scene offscreen and blur it under glass (experimental:
    /// costs two extra fullscreen passes and needs a texture-shader mask).
    pub gpu_backdrop: bool,
    /// Width in px of an optional lighter rim just inside the glass edge.
    /// 0 = none (the default: the rim is exactly what users rejected).
    pub border: f32,
}

/// The user-facing glass sliders, shared by every panel through `Theme`.
/// Defaults follow Android: plain blur, no refraction, no dispersion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassFx {
    pub blur_radius: f32,
    /// Blur quality 1..=5 (taps per pixel in the software path).
    pub passes: u8,
    pub refraction: f32,
    pub dispersion: f32,
    pub thickness: f32,
    /// Multiplier on each panel's own opacity (1 = as designed).
    pub opacity_mul: f32,
    pub border: f32,
    /// Corner exponent (2 = plain round, ~4.4 = Apple continuous).
    pub squircle: f32,
    pub noise: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
}

impl Default for GlassFx {
    fn default() -> Self {
        Self { blur_radius: 16.0, passes: 1, refraction: 0.0, dispersion: 0.0, thickness: 0.0, opacity_mul: 0.79 / 0.55, border: 0.0, squircle: 4.4, noise: 0.05, brightness: 0.9, contrast: 0.9, saturation: 1.0 }
    }
}

impl Glass {
    /// Apply the shared sliders to a panel's glass.
    pub fn with_fx(mut self, fx: &GlassFx) -> Self {
        self.blur_radius = fx.blur_radius;
        self.blur_passes = fx.passes;
        self.refraction = fx.refraction;
        self.dispersion = fx.dispersion;
        self.thickness = fx.thickness;
        self.border = fx.border;
        self.squircle = fx.squircle;
        self.noise = fx.noise;
        self.brightness = fx.brightness;
        self.contrast = fx.contrast;
        self.saturation = fx.saturation;
        self.opacity = (self.opacity * fx.opacity_mul).clamp(0.2, 0.98);
        if fx.blur_radius <= 0.0 && fx.opacity_mul >= 1.79 {
            // Nothing to see through (Ultra Leafy): a plain, full colour.
            (self.opacity, self.tint_strength) = (1.0, 1.0);
        }
        self
    }
}

impl Default for Glass {
    fn default() -> Self {
        // Calm defaults: enough bend to read as glass, not enough to distort
        // text underneath.
        Self {
            blur_radius: 16.0,
            blur_passes: 1,
            refraction: 0.0,
            dispersion: 0.0,
            thickness: 0.0,
            tint: [18, 20, 24],
            tint_strength: 0.28,
            opacity: 0.79,
            fade: 1.0,
            saturation: 1.0,
            brightness: 0.9,
            contrast: 0.9,
            noise: 0.05,
            edge_softness: 1.0,
            squircle: 2.4,
            gpu_backdrop: false,
            border: 0.0,
        }
    }
}

impl Glass {
    /// Clamp every field into a range the compositor can render at speed.
    /// Blur taps for the quality slider, 1..5.
    pub fn taps(&self) -> f32 {
        match self.blur_passes {
            0 | 1 => 4.0,
            2 => 6.0,
            3 => 8.0,
            4 => 12.0,
            _ => 16.0,
        }
    }

    /// How far those taps reach in the down-sampled scene, px. Panels and
    /// windows both use this, so side by side they are one glass.
    pub fn tap_radius(&self) -> f32 {
        (self.blur_radius.clamp(1.0, 96.0) * 0.3).clamp(0.5, 30.0) * 0.5
    }

    pub fn sanitized(mut self) -> Self {
        self.blur_radius = self.blur_radius.clamp(0.0, MAX_BLUR_RADIUS);
        self.blur_passes = self.blur_passes.clamp(1, MAX_PASSES);
        self.refraction = self.refraction.clamp(0.0, MAX_REFRACTION);
        self.dispersion = self.dispersion.clamp(0.0, MAX_DISPERSION);
        self.thickness = self.thickness.clamp(0.0, MAX_THICKNESS);
        self.tint_strength = self.tint_strength.clamp(0.0, 1.0);
        self.opacity = self.opacity.clamp(0.0, 1.0);
        self.fade = self.fade.clamp(0.0, 1.0);
        self.saturation = self.saturation.clamp(0.0, 2.0);
        self.brightness = self.brightness.clamp(0.5, 1.5);
        self.contrast = self.contrast.clamp(0.5, 1.5);
        self.noise = self.noise.clamp(0.0, 0.1);
        self.edge_softness = self.edge_softness.clamp(0.0, 4.0);
        self.squircle = self.squircle.clamp(2.0, 6.0);
        self.border = self.border.clamp(0.0, MAX_BORDER);
        self
    }

    /// Uniform block layout shared with `leafy-render` and the GLSL sources.
    ///
    /// ```text
    /// [0]  refraction        [1]  dispersion       [2]  thickness
    /// [3]  tint_strength     [4]  opacity          [5]  saturation
    /// [6]  brightness         [7]  contrast         [8]  noise
    /// [9]  edge_softness      [10] squircle         [11] blur_radius
    /// [12..15] tint rgb + passes
    /// [16] surface width      [17] surface height   [18] time (seconds)
    /// [19] density scale
    /// ```
    pub fn uniforms(&self, width: f32, height: f32, time: f32, scale: f32) -> [f32; 20] {
        let t = self.tint;
        [
            self.refraction,
            self.dispersion,
            self.thickness,
            self.tint_strength,
            self.opacity,
            self.saturation,
            self.brightness,
            self.contrast,
            self.noise,
            self.edge_softness,
            self.squircle,
            self.blur_radius,
            t[0] as f32 / 255.0,
            t[1] as f32 / 255.0,
            t[2] as f32 / 255.0,
            self.blur_passes as f32,
            width,
            height,
            time,
            scale,
        ]
    }

    /// True when this surface needs the blur chain at all. Panels that are
    /// opaque or fully transparent skip the whole render-to-texture path,
    /// which is the single biggest GPU saving on a desktop.
    pub fn needs_backdrop(&self) -> bool {
        self.blur_radius > 0.0 && self.opacity < 0.999
    }

    /// Approximate VRAM cost of the blur chain for a surface of this size.
    /// Used by the lazy module/render budget to decide whether to keep a
    /// panel's blur target alive while hidden.
    pub fn blur_chain_bytes(&self, width: u32, height: u32) -> usize {
        if !self.needs_backdrop() {
            return 0;
        }
        let mut total = 0usize;
        let mut w = width.max(1) as usize;
        let mut h = height.max(1) as usize;
        for _ in 0..self.blur_passes {
            total += w * h * 4;
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
        total
    }

    /// Blend two presets; used by the settings UI for the "glass" slider.
    pub fn lerp(self, other: Glass, t: f32) -> Glass {
        let t = t.clamp(0.0, 1.0);
        let l = |a: f32, b: f32| a + (b - a) * t;
        Glass {
            blur_radius: l(self.blur_radius, other.blur_radius),
            blur_passes: self.blur_passes,
            refraction: l(self.refraction, other.refraction),
            dispersion: l(self.dispersion, other.dispersion),
            thickness: l(self.thickness, other.thickness),
            tint: [
                l(self.tint[0] as f32, other.tint[0] as f32) as u8,
                l(self.tint[1] as f32, other.tint[1] as f32) as u8,
                l(self.tint[2] as f32, other.tint[2] as f32) as u8,
            ],
            gpu_backdrop: self.gpu_backdrop,
            tint_strength: l(self.tint_strength, other.tint_strength),
            opacity: l(self.opacity, other.opacity),
            fade: l(self.fade, other.fade),
            saturation: l(self.saturation, other.saturation),
            brightness: l(self.brightness, other.brightness),
            contrast: l(self.contrast, other.contrast),
            noise: l(self.noise, other.noise),
            edge_softness: l(self.edge_softness, other.edge_softness),
            squircle: l(self.squircle, other.squircle),
            border: l(self.border, other.border),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let g = Glass::default();
        assert_eq!(g.sanitized(), g);
        assert!(g.needs_backdrop());
    }

    #[test]
    fn clamps_hostile_values() {
        let g = Glass {
            blur_radius: 10_000.0,
            blur_passes: 200,
            refraction: -5.0,
            dispersion: 9.0,
            thickness: 900.0,
            opacity: 3.0,
            ..Glass::default()
        }
        .sanitized();
        assert_eq!(g.blur_radius, MAX_BLUR_RADIUS);
        assert_eq!(g.blur_passes, MAX_PASSES);
        assert_eq!(g.refraction, 0.0);
        assert_eq!(g.dispersion, MAX_DISPERSION);
        assert_eq!(g.thickness, MAX_THICKNESS);
        assert_eq!(g.opacity, 1.0);
    }

    #[test]
    fn opaque_surfaces_skip_backdrop() {
        let g = Glass {
            opacity: 1.0,
            ..Glass::default()
        };
        assert!(!g.needs_backdrop());
        assert_eq!(g.blur_chain_bytes(1920, 1080), 0);
    }

    #[test]
    fn blur_chain_shrinks() {
        let g = Glass { blur_passes: 2, ..Glass::default() };
        let bytes = g.blur_chain_bytes(1920, 1080);
        // Two halves: 1920*1080*4 + 960*540*4.
        assert_eq!(bytes, 1920 * 1080 * 4 + 960 * 540 * 4);
    }

    #[test]
    fn uniforms_have_stable_layout() {
        let g = Glass::default();
        let u = g.uniforms(1920.0, 40.0, 12.5, 2.0);
        assert_eq!(u.len(), 20);
        assert_eq!(u[0], g.refraction);
        assert_eq!(u[10], g.squircle);
        assert_eq!(u[15], g.blur_passes as f32);
        assert_eq!(u[16], 1920.0);
        assert_eq!(u[18], 12.5);
    }

    #[test]
    fn lerp_endpoints() {
        let a = Glass::default();
        let mut b = Glass::default();
        b.blur_radius = 4.0;
        b.refraction = 1.0;
        assert_eq!(a.lerp(b, 0.0).blur_radius, a.blur_radius);
        assert_eq!(a.lerp(b, 1.0).refraction, b.refraction);
    }
}
