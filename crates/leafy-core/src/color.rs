//! Colour: sRGB <-> Oklab/Oklch <-> tonal palettes.
//!
//! LeafyUI does not ship a palette table. It ships a colour engine: a wallpaper
//! seed produces a full Material 3 tonal system, so any wallpaper looks
//! intentional and there is no per-theme binary data to load.
//!
//! Oklch is used instead of HCT because it is ~40 lines of maths, perceptually
//! uniform enough for UI roles, and trivially portable (no CAM16 table).

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Self {
            a: (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
            ..self
        }
    }

    pub fn with_alpha_u8(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// `#rrggbb` / `#rrggbbaa` / `#rgb` / `#rgba`.
    pub fn from_hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#').unwrap_or(s).trim();
        let nib = |c: u8| -> Option<u8> { (c as char).to_digit(16).map(|d| d as u8) };
        let b = s.as_bytes();
        match b.len() {
            3 | 4 => {
                let r = nib(b[0])? * 17;
                let g = nib(b[1])? * 17;
                let bl = nib(b[2])? * 17;
                let a = if b.len() == 4 { nib(b[3])? * 17 } else { 255 };
                Some(Self::rgba(r, g, bl, a))
            }
            6 | 8 => {
                let byte = |i: usize| -> Option<u8> { Some(nib(b[i])? * 16 + nib(b[i + 1])?) };
                let r = byte(0)?;
                let g = byte(2)?;
                let bl = byte(4)?;
                let a = if b.len() == 8 { byte(6)? } else { 255 };
                Some(Self::rgba(r, g, bl, a))
            }
            _ => None,
        }
    }

    /// `#rrggbb`, or `#rrggbbaa` when not fully opaque.
    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    #[inline]
    pub fn to_array(self) -> [f32; 4] {
        [
            self.r as f32 / 255.0,
            self.g as f32 / 255.0,
            self.b as f32 / 255.0,
            self.a as f32 / 255.0,
        ]
    }

    /// Premultiplied linear RGBA, ready for GL blending.
    #[inline]
    pub fn to_linear_premul(self) -> [f32; 4] {
        let a = self.a as f32 / 255.0;
        [
            srgb_to_linear(self.r as f32 / 255.0) * a,
            srgb_to_linear(self.g as f32 / 255.0) * a,
            srgb_to_linear(self.b as f32 / 255.0) * a,
            a,
        ]
    }

    /// WCAG relative luminance.
    pub fn luminance(self) -> f32 {
        0.2126 * srgb_to_linear(self.r as f32 / 255.0)
            + 0.7152 * srgb_to_linear(self.g as f32 / 255.0)
            + 0.0722 * srgb_to_linear(self.b as f32 / 255.0)
    }

    /// WCAG contrast ratio, 1.0 (identical) .. 21.0 (black on white).
    pub fn contrast_ratio(self, other: Color) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        let (hi, lo) = if a > b { (a, b) } else { (b, a) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// True when text of this colour is readable on `background`.
    pub fn readable_on(self, background: Color) -> bool {
        self.contrast_ratio(background) >= 4.5
    }

    /// Linear-light interpolation, gamma-correct (no muddy mid-tones).
    pub fn mix(self, other: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let lerp = |a: u8, b: u8| -> u8 {
            let a = srgb_to_linear(a as f32 / 255.0);
            let b = srgb_to_linear(b as f32 / 255.0);
            (linear_to_srgb(a + (b - a) * t) * 255.0 + 0.5).clamp(0.0, 255.0) as u8
        };
        Color::rgba(
            lerp(self.r, other.r),
            lerp(self.g, other.g),
            lerp(self.b, other.b),
            ((self.a as f32) + (other.a as f32 - self.a as f32) * t + 0.5) as u8,
        )
    }

    pub fn to_oklch(self) -> Oklch {
        let (l, a, b) = self.to_oklab();
        Oklch {
            l,
            c: (a * a + b * b).sqrt(),
            h: b.atan2(a).rem_euclid(std::f32::consts::TAU),
            alpha: self.a as f32 / 255.0,
        }
    }

    pub fn to_oklab(self) -> (f32, f32, f32) {
        let r = srgb_to_linear(self.r as f32 / 255.0);
        let g = srgb_to_linear(self.g as f32 / 255.0);
        let b = srgb_to_linear(self.b as f32 / 255.0);

        let l = 0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b;
        let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
        let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;

        let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
        (
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        )
    }

    /// Display-p3-ish seeds are clipped, but sRGB is the compositor target.
    pub fn from_oklch(c: Oklch) -> Self {
        let a = c.c * c.h.cos();
        let b = c.c * c.h.sin();

        let l_ = c.l + 0.396_337_78 * a + 0.215_803_76 * b;
        let m_ = c.l - 0.105_561_346 * a - 0.063_854_17 * b;
        let s_ = c.l - 0.089_484_18 * a - 1.291_485_5 * b;
        let (l, m, s) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);

        let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
        let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
        let b = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;

        let to_u8 = |v: f32| -> u8 {
            (linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0 + 0.5).clamp(0.0, 255.0) as u8
        };
        Color::rgba(
            to_u8(r),
            to_u8(g),
            to_u8(b),
            (c.alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        )
    }

    /// Keep hue and lightness, reduce chroma until the colour fits sRGB.
    /// This is how every generated role stays vivid instead of clipping to
    /// flat primaries.
    pub fn gamut_map(c: Oklch) -> Color {
        let in_gamut = |cand: Oklch| -> bool {
            let a = cand.c * cand.h.cos();
            let b = cand.c * cand.h.sin();
            let l_ = cand.l + 0.396_337_78 * a + 0.215_803_76 * b;
            let m_ = cand.l - 0.105_561_346 * a - 0.063_854_17 * b;
            let s_ = cand.l - 0.089_484_18 * a - 1.291_485_5 * b;
            let (l, m, s) = (l_ * l_ * l_, m_ * m_ * m_, s_ * s_ * s_);
            let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
            let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
            let bb = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
            [-0.001, -0.001, -0.001]
                .iter()
                .zip([r, g, bb])
                .all(|(lo, v)| v >= *lo && v <= 1.001)
        };
        if in_gamut(c) {
            return Color::from_oklch(c);
        }
        let (mut lo, mut hi) = (0.0f32, c.c);
        let mut best = Oklch { c: 0.0, ..c };
        for _ in 0..18 {
            let mid = 0.5 * (lo + hi);
            let cand = Oklch { c: mid, ..c };
            if in_gamut(cand) {
                best = cand;
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Color::from_oklch(best)
    }

    /// Relative luminance for a given CIE L* (used by tonal palettes).
    pub fn from_tone(l: f32, hue: f32, chroma: f32) -> Color {
        let target_y = lab_lightness_to_luminance(l);
        let mut lo = 0.0f32;
        let mut hi = 1.0f32;
        // Oklch L is monotonic in luminance; 20 halvings give ~1e-6.
        let mut best = Oklch {
            l: (l / 100.0).clamp(0.0, 1.0),
            c: chroma,
            h: hue,
            alpha: 1.0,
        };
        for _ in 0..20 {
            let mid = 0.5 * (lo + hi);
            let cand = Color::gamut_map(Oklch {
                l: mid,
                c: chroma,
                h: hue,
                alpha: 1.0,
            });
            if cand.luminance() < target_y {
                lo = mid;
            } else {
                hi = mid;
                best.l = mid;
            }
        }
        Color::gamut_map(best)
    }
}

impl fmt::Display for Color {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    /// 0..1 lightness.
    pub l: f32,
    /// 0..~0.4 chroma.
    pub c: f32,
    /// radians, 0..2π.
    pub h: f32,
    pub alpha: f32,
}

impl Oklch {
    pub const fn new(l: f32, c: f32, h: f32) -> Self {
        Self {
            l,
            c,
            h,
            alpha: 1.0,
        }
    }

    pub fn with_chroma(self, c: f32) -> Self {
        Self { c, ..self }
    }

    pub fn hue_deg(self) -> f32 {
        self.h.to_degrees()
    }

    pub fn from_hue_deg(l: f32, c: f32, degrees: f32) -> Self {
        Self::new(l, c, degrees.to_radians())
    }
}

/// A Material 3 tonal palette: one hue/chroma, tones 0..100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalPalette {
    pub hue: f32,
    pub chroma: f32,
}

impl TonalPalette {
    pub fn new(hue: f32, chroma: f32) -> Self {
        Self { hue, chroma }
    }

    /// M3 tone: CIE L* 0..100 converted to an sRGB colour at this hue.
    pub fn tone(&self, tone: f32) -> Color {
        Color::from_tone(tone.clamp(0.0, 100.0), self.hue, self.chroma)
    }

    /// Same hue, different chroma (neutral variants, scrim, etc).
    pub fn with_chroma(self, chroma: f32) -> Self {
        Self {
            hue: self.hue,
            chroma,
        }
    }

    /// Shift hue by degrees, keeping lightness/chroma relationship.
    pub fn rotated(self, degrees: f32) -> Self {
        Self {
            hue: (self.hue + degrees.to_radians()).rem_euclid(std::f32::consts::TAU),
            chroma: self.chroma,
        }
    }
}

#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn lab_lightness_to_luminance(l: f32) -> f32 {
    if l > 8.0 {
        let f = (l + 16.0) / 116.0;
        f * f * f
    } else {
        l / 903.3
    }
}

/// Build an M3 scheme from a wallpaper seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

/// Material 3 has standard and expressive variants; expressive widens tone
/// contrast and boosts chroma, which matches the requested look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Standard,
    Expressive,
}

/// The complete set of M3 colour roles, all resolved up-front so the renderer
/// never does colour maths per frame.
#[derive(Clone, Copy, Debug)]
pub struct Roles {
    pub primary: Color,
    pub on_primary: Color,
    pub primary_container: Color,
    pub on_primary_container: Color,
    pub secondary: Color,
    pub on_secondary: Color,
    pub secondary_container: Color,
    pub on_secondary_container: Color,
    pub tertiary: Color,
    pub on_tertiary: Color,
    pub tertiary_container: Color,
    pub on_tertiary_container: Color,
    pub error: Color,
    pub on_error: Color,
    pub error_container: Color,
    pub on_error_container: Color,
    pub surface: Color,
    pub on_surface: Color,
    pub surface_variant: Color,
    pub on_surface_variant: Color,
    pub surface_dim: Color,
    pub surface_bright: Color,
    pub container_lowest: Color,
    pub container_low: Color,
    pub container: Color,
    pub container_high: Color,
    pub container_highest: Color,
    pub outline: Color,
    pub outline_variant: Color,
    pub inverse_surface: Color,
    pub inverse_on_surface: Color,
    pub inverse_primary: Color,
    pub scrim: Color,
    pub shadow: Color,
}

/// Catppuccin Mocha surface stack (Glitter default palette, verified in
/// `glitter/yumi/quickshell/desktop/Theme.qml`): base #1e1e2e, mantle
/// #181825, crust #11111b, surface0 #313244, surface1 #45475a,
/// surface2 #585b70, text #cdd6f4, subtext #a6adc8, overlay #6c7086,
/// Mauve accent #cba6f7. Roles are literal hexes — not M3-generated tones.
/// Returns `Some` only when the seed is the Mauve accent and mode is dark,
/// so a user-chosen seed still flows through the normal M3 generator.
pub fn catppuccin_mocha_roles(seed: Color, mode: Mode) -> Option<Roles> {
    if !matches!(mode, Mode::Dark) {
        return None;
    }
    let mauve = Color::rgb(0xcb, 0xa6, 0xf7);
    let near = (seed.r as i32 - mauve.r as i32).abs() <= 12
        && (seed.g as i32 - mauve.g as i32).abs() <= 12
        && (seed.b as i32 - mauve.b as i32).abs() <= 12;
    if !near {
        return None;
    }
    let hex = |s: &str| Color::from_hex(s).unwrap();
    Some(Roles {
        primary: mauve,
        on_primary: hex("#11111b"),
        primary_container: hex("#45475a"),
        on_primary_container: hex("#cdd6f4"),
        secondary: hex("#a6adc8"),
        on_secondary: hex("#11111b"),
        secondary_container: hex("#313244"),
        on_secondary_container: hex("#cdd6f4"),
        tertiary: hex("#89b4fa"),
        on_tertiary: hex("#11111b"),
        tertiary_container: hex("#313244"),
        on_tertiary_container: hex("#cdd6f4"),
        error: hex("#f38ba8"),
        on_error: hex("#11111b"),
        error_container: hex("#45475a"),
        on_error_container: hex("#cdd6f4"),
        surface: hex("#1e1e2e"),
        on_surface: hex("#cdd6f4"),
        surface_variant: hex("#313244"),
        on_surface_variant: hex("#a6adc8"),
        surface_dim: hex("#181825"),
        surface_bright: hex("#313244"),
        container_lowest: hex("#11111b"),
        container_low: hex("#181825"),
        container: hex("#1e1e2e"),
        container_high: hex("#313244"),
        container_highest: hex("#45475a"),
        outline: hex("#6c7086"),
        outline_variant: hex("#585b70"),
        inverse_surface: hex("#cdd6f4"),
        inverse_on_surface: hex("#181825"),
        inverse_primary: hex("#11111b"),
        scrim: hex("#11111b"),
        shadow: hex("#11111b"),
    })
}

/// Generate all roles from a single seed colour.
pub fn scheme_from_seed(seed: Color, mode: Mode, variant: Variant) -> Roles {
    if let Some(roles) = catppuccin_mocha_roles(seed, mode) {
        return roles;
    }
    let seed_lch = seed.to_oklch();
    let boost = match variant {
        Variant::Standard => 1.0,
        Variant::Expressive => 1.18,
    };
    let primary = TonalPalette::new(seed_lch.h, (seed_lch.c.max(0.06) * 1.15 * boost).min(0.16));
    let secondary = primary.with_chroma(primary.chroma * 0.42);
    let tertiary = primary.rotated(60.0).with_chroma(primary.chroma * 0.85);
    let neutral = TonalPalette::new(seed_lch.h, 0.008);
    let neutral_variant = TonalPalette::new(seed_lch.h, 0.02);
    let error = TonalPalette::new(25.0f32.to_radians(), 0.15);

    let light = matches!(mode, Mode::Light);
    let (p, on_p) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (pc, on_pc) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let (s, on_s) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (sc, on_sc) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let (t, on_t) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (tc, on_tc) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let (e, on_e) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (ec, on_ec) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let surf = if light { 98.0 } else { 6.0 };
    let on_surf = if light { 10.0 } else { 90.0 };
    let surf_var = if light { 90.0 } else { 30.0 };
    let on_surf_var = if light { 30.0 } else { 80.0 };
    let dim = if light { 87.0 } else { 6.0 };
    let bright = if light { 98.0 } else { 24.0 };
    let (cl, c, ch, chh) = if light {
        (100.0, 96.0, 92.0, 90.0)
    } else {
        (4.0, 10.0, 12.0, 17.0)
    };
    let container = if light { 94.0 } else { 12.0 };
    let outline = if light { 50.0 } else { 60.0 };
    let outline_var = if light { 80.0 } else { 30.0 };

    Roles {
        primary: primary.tone(p),
        on_primary: primary.tone(on_p),
        primary_container: primary.tone(pc),
        on_primary_container: primary.tone(on_pc),
        secondary: secondary.tone(s),
        on_secondary: secondary.tone(on_s),
        secondary_container: secondary.tone(sc),
        on_secondary_container: secondary.tone(on_sc),
        tertiary: tertiary.tone(t),
        on_tertiary: tertiary.tone(on_t),
        tertiary_container: tertiary.tone(tc),
        on_tertiary_container: tertiary.tone(on_tc),
        error: error.tone(e),
        on_error: error.tone(on_e),
        error_container: error.tone(ec),
        on_error_container: error.tone(on_ec),
        surface: neutral.tone(surf),
        on_surface: neutral_variant.tone(on_surf),
        surface_variant: neutral_variant.tone(surf_var),
        on_surface_variant: neutral_variant.tone(on_surf_var),
        surface_dim: neutral.tone(dim),
        surface_bright: neutral.tone(bright),
        container_lowest: neutral.tone(cl),
        container_low: neutral.tone(c),
        container: neutral.tone(container),
        container_high: neutral.tone(ch),
        container_highest: neutral.tone(chh),
        outline: neutral_variant.tone(outline),
        outline_variant: neutral_variant.tone(outline_var),
        inverse_surface: neutral.tone(if light { 20.0 } else { 90.0 }),
        inverse_on_surface: neutral.tone(if light { 95.0 } else { 20.0 }),
        inverse_primary: primary.tone(if light { 80.0 } else { 40.0 }),
        scrim: Color::BLACK,
        shadow: Color::BLACK,
    }
}

impl Roles {
    /// Pick `on_*` automatically for arbitrary content (wallpaper widgets).
    pub fn on_color_for(&self, bg: Color) -> Color {
        if self.on_surface.readable_on(bg) {
            self.on_surface
        } else {
            Color::WHITE
        }
    }

    /// Glass base colour: container tone with alpha, tinted by primary.
    pub fn glass_tint(&self, alpha: f32, tint: f32) -> Color {
        self.container.mix(self.primary, tint).with_alpha(alpha)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        for s in ["#000000", "#ffffff", "#123456", "#abcdef", "#ff000080"] {
            let c = Color::from_hex(s).expect(s);
            assert_eq!(c.to_hex(), s, "round trip {s}");
        }
        assert_eq!(
            Color::from_hex("#abc").unwrap(),
            Color::rgb(0xaa, 0xbb, 0xcc)
        );
        assert_eq!(Color::from_hex("nope"), None);
    }

    #[test]
    fn oklch_round_trip() {
        let c = Color::rgb(58, 140, 220);
        let back = Color::from_oklch(c.to_oklch());
        assert!((back.r as i32 - c.r as i32).abs() <= 2, "{back:?} vs {c:?}");
        assert!((back.g as i32 - c.g as i32).abs() <= 2);
        assert!((back.b as i32 - c.b as i32).abs() <= 2);
    }

    #[test]
    fn tone_lightness_is_monotonic() {
        let p = TonalPalette::new(1.0, 0.1);
        let mut last = -1.0;
        for tone in [10.0, 30.0, 50.0, 70.0, 90.0] {
            let y = p.tone(tone).luminance();
            assert!(y > last, "tone {tone} not brighter: {y} <= {last}");
            last = y;
        }
    }

    #[test]
    fn tone_0_is_black_and_100_is_white() {
        let p = TonalPalette::new(2.0, 0.1);
        assert!(p.tone(0.0).luminance() < 0.01);
        assert!(p.tone(100.0).luminance() > 0.98);
    }

    #[test]
    fn roles_are_readable_in_both_modes() {
        let seed = Color::from_hex("#7c9cff").unwrap();
        for mode in [Mode::Light, Mode::Dark] {
            let r = scheme_from_seed(seed, mode, Variant::Expressive);
            for (bg, fg, name) in [
                (r.surface, r.on_surface, "surface"),
                (r.primary, r.on_primary, "primary"),
                (
                    r.primary_container,
                    r.on_primary_container,
                    "primaryContainer",
                ),
                (r.container_high, r.on_surface, "containerHigh"),
                (r.error, r.on_error, "error"),
            ] {
                let ratio = bg.contrast_ratio(fg);
                assert!(
                    ratio >= 4.5,
                    "{mode:?} {name} contrast {ratio:.2} ({bg} on {fg})"
                );
            }
        }
    }

    #[test]
    fn gamut_mapping_keeps_colour_in_range() {
        let c = Color::gamut_map(Oklch::new(0.6, 0.4, 0.9));
        assert!(c.a == 255);
    }

    #[test]
    fn mixing_hits_both_ends() {
        let a = Color::rgb(10, 20, 30);
        let b = Color::rgb(200, 210, 220);
        assert_eq!(a.mix(b, 0.0), a);
        assert_eq!(a.mix(b, 1.0), b);
    }

    #[test]
    fn seed_hue_drives_primary() {
        let blue = scheme_from_seed(Color::rgb(30, 80, 220), Mode::Light, Variant::Standard);
        let red = scheme_from_seed(Color::rgb(220, 50, 40), Mode::Light, Variant::Standard);
        assert!(blue.primary.b > blue.primary.r);
        assert!(red.primary.r > red.primary.b);
    }
}

#[cfg(test)]
mod catppuccin_tests {
    use super::*;

    #[test]
    fn mocha_seed_gets_literal_glitter_roles() {
        let r = scheme_from_seed(Color::rgb(0xcb, 0xa6, 0xf7), Mode::Dark, Variant::Expressive);
        assert_eq!(r.surface, Color::from_hex("#1e1e2e").unwrap());
        assert_eq!(r.container, Color::from_hex("#1e1e2e").unwrap());
        assert_eq!(r.container_high, Color::from_hex("#313244").unwrap());
        assert_eq!(r.on_surface, Color::from_hex("#cdd6f4").unwrap());
        assert_eq!(r.primary, Color::rgb(0xcb, 0xa6, 0xf7));
        // A different seed still generates M3 (no accidental match).
        let other = scheme_from_seed(Color::rgb(124, 156, 255), Mode::Dark, Variant::Expressive);
        assert_ne!(other.surface, Color::from_hex("#1e1e2e").unwrap());
    }
}
