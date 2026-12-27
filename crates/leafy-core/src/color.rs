//! Colour: sRGB <-> Oklab/Oklch <-> tonal palettes.
//!
//! LeafyUI does not ship a palette table. It ships a colour engine: a wallpaper
//! seed produces a full Material 3 tonal system, so any wallpaper looks
//! intentional and there is no per-theme binary data to load.
//!
//! Schemes are built in HCT (`crate::hct`), so a seed gives Android's palette;
//! Oklch stays for mixing and pastel tints.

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

/// A Material 3 tonal palette: one HCT hue and chroma, tones 0..100.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TonalPalette {
    /// Degrees.
    pub hue: f64,
    pub chroma: f64,
}

impl TonalPalette {
    pub fn new(hue: f64, chroma: f64) -> Self {
        Self { hue, chroma }
    }

    /// The lightest tone that still holds the palette's colour (Material's
    /// `tMaxC`): pastel tones of blue or violet cannot be vivid.
    fn vivid_tone(&self) -> f32 {
        let chroma = |tone: f32| crate::hct::Hct::of(self.tone(tone)).chroma;
        let (mut best, mut most) = (80.0, 0.0);
        for tone in (30..=90).rev().step_by(3) {
            let c = chroma(tone as f32);
            if c > most + 1.0 {
                (best, most) = (tone as f32, c);
            }
        }
        best
    }

    pub fn tone(&self, tone: f32) -> Color {
        crate::hct::Hct::new(self.hue, self.chroma, tone as f64).color()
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

/// Build an M3 scheme from a wallpaper seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

/// How a palette is made from its seed: Android's scheme styles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    TonalSpot,
    Vibrant,
    Expressive,
    FruitSalad,
    Rainbow,
    Content,
    Fidelity,
    Neutral,
    Monochrome,
}

impl Variant {
    pub const ALL: [Variant; 9] = [
        Variant::TonalSpot,
        Variant::Vibrant,
        Variant::Expressive,
        Variant::FruitSalad,
        Variant::Rainbow,
        Variant::Content,
        Variant::Fidelity,
        Variant::Neutral,
        Variant::Monochrome,
    ];

    /// Its name in the config file.
    pub fn name(self) -> &'static str {
        match self {
            Variant::TonalSpot => "tonal_spot",
            Variant::Vibrant => "vibrant",
            Variant::Expressive => "expressive",
            Variant::FruitSalad => "fruit_salad",
            Variant::Rainbow => "rainbow",
            Variant::Content => "content",
            Variant::Fidelity => "fidelity",
            Variant::Neutral => "neutral",
            Variant::Monochrome => "monochrome",
        }
    }

    pub fn parse(name: &str) -> Option<Variant> {
        if name == "standard" {
            return Some(Variant::TonalSpot);
        }
        Variant::ALL.into_iter().find(|v| v.name() == name)
    }

    /// Its name for people (English, the translation key).
    pub fn label(self) -> &'static str {
        match self {
            Variant::TonalSpot => "Tonal spot",
            Variant::Vibrant => "Vibrant",
            Variant::Expressive => "Expressive",
            Variant::FruitSalad => "Fruit salad",
            Variant::Rainbow => "Rainbow",
            Variant::Content => "Content",
            Variant::Fidelity => "Fidelity",
            Variant::Neutral => "Neutral",
            Variant::Monochrome => "Monochrome",
        }
    }

    /// Primary, secondary, tertiary, neutral and neutral variant palettes
    /// (the numbers of Android's `SchemeTonalSpot`…; Vibrant and Expressive
    /// after the Material 3 Expressive edition of 2025, with still more colour
    /// in the backgrounds: glass over a wallpaper washes it out).
    /// Content and Fidelity take their tertiary by turning the hue instead
    /// of Google's colour temperature table.
    pub fn palettes(self, seed: Color) -> [TonalPalette; 5] {
        let crate::hct::Hct { hue: h, chroma: c, .. } = crate::hct::Hct::of(seed);
        // Hue turned by the step its range of the circle has.
        let turned = |ranges: &[f64], turns: &[f64]| {
            let i = ranges.windows(2).position(|r| h >= r[0] && h < r[1]).unwrap_or(0);
            h + turns[i]
        };
        let p = |list: [(f64, f64); 5]| list.map(|(hue, chroma)| TonalPalette::new(hue.rem_euclid(360.0), chroma));
        match self {
            Variant::TonalSpot => p([(h, 36.0), (h, 16.0), (h + 60.0, 24.0), (h, 6.0), (h, 8.0)]),
            Variant::Neutral => p([(h, 12.0), (h, 8.0), (h, 16.0), (h, 2.0), (h, 2.0)]),
            Variant::Vibrant => {
                let s = turned(&[0.0, 38.0, 105.0, 140.0, 333.0, 360.0], &[-14.0, 10.0, -14.0, 10.0, -14.0]);
                let t = turned(&[0.0, 38.0, 71.0, 105.0, 140.0, 161.0, 253.0, 333.0, 360.0], &[-72.0, 35.0, 24.0, -24.0, 62.0, 50.0, 62.0, -72.0]);
                p([(h, 74.0), (s, 56.0), (t, 56.0), (s, 40.0), (s, 36.0)])
            }
            Variant::Expressive => {
                // The turns of 2021: those of 2025 put olive beside blue.
                let hues = [0.0, 21.0, 51.0, 121.0, 151.0, 191.0, 271.0, 321.0, 360.0];
                let s = turned(&hues, &[45.0, 95.0, 45.0, 20.0, 45.0, 90.0, 45.0, 45.0, 45.0]);
                let t = turned(&hues, &[120.0, 120.0, 20.0, 45.0, 20.0, 15.0, 20.0, 120.0, 120.0]);
                let n = turned(&[0.0, 71.0, 124.0, 253.0, 278.0, 300.0, 360.0], &[10.0, 0.0, 10.0, 0.0, 10.0, 0.0]);
                p([(h, 48.0), (s, 32.0), (t, 48.0), (n, 26.0), (n, 28.0)])
            }
            Variant::FruitSalad => p([(h - 50.0, 48.0), (h - 50.0, 36.0), (h, 36.0), (h, 10.0), (h, 16.0)]),
            Variant::Rainbow => p([(h, 48.0), (h, 16.0), (h + 60.0, 24.0), (h, 0.0), (h, 0.0)]),
            Variant::Content => p([(h, c), (h, (c - 32.0).max(c * 0.5)), (h + 60.0, (c - 32.0).max(c * 0.5)), (h, c / 8.0), (h, c / 8.0 + 4.0)]),
            Variant::Fidelity => p([(h, c), (h, (c - 32.0).max(c * 0.5)), (h + 180.0, (c - 32.0).max(c * 0.5)), (h, c / 8.0), (h, c / 8.0 + 4.0)]),
            Variant::Monochrome => p([(h, 0.0); 5]),
        }
    }
}

/// Adjustments on top of a scheme (Settings → Appearance).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tweaks {
    /// Accent and background chroma, 0..2 of the scheme's own.
    pub accent: f32,
    pub background: f32,
    /// How far backgrounds are from black (dark) or white (light), 0..2.
    pub lightness: f32,
    /// Black backgrounds in dark mode.
    pub amoled: bool,
}

impl Default for Tweaks {
    fn default() -> Self {
        Tweaks { accent: 1.0, background: 1.0, lightness: 1.0, amoled: false }
    }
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
    scheme_with(seed, mode, variant, Tweaks::default())
}

/// [`scheme_from_seed`] with the user's adjustments.
pub fn scheme_with(seed: Color, mode: Mode, variant: Variant, tweaks: Tweaks) -> Roles {
    if variant == Variant::TonalSpot && tweaks == Tweaks::default() {
        if let Some(roles) = catppuccin_mocha_roles(seed, mode) {
            return roles;
        }
    }
    let mut palettes = variant.palettes(seed);
    for (i, p) in palettes.iter_mut().enumerate() {
        p.chroma *= if i < 3 { tweaks.accent } else { tweaks.background }.clamp(0.0, 2.0) as f64;
    }
    let [primary, secondary, tertiary, neutral, neutral_variant] = palettes;
    let error = TonalPalette::new(25.0, 84.0);
    let lively = matches!(variant, Variant::Vibrant | Variant::Expressive);

    let light = matches!(mode, Mode::Light);
    let (p, on_p) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (pc, on_pc) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let (s, on_s) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (sc, on_sc) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let (t, on_t) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (tc, on_tc) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    let (e, on_e) = if light { (40.0, 100.0) } else { (80.0, 20.0) };
    let (ec, on_ec) = if light { (90.0, 10.0) } else { (30.0, 90.0) };
    // Accents as strong as their hue allows, still readable on the background
    // (4.5 : 1), with whichever ink reads better on them.
    let strong = |palette: &TonalPalette, plain: (f32, f32)| {
        if !lively {
            return plain;
        }
        let tone = if light { palette.vivid_tone().clamp(35.0, 48.0) } else { palette.vivid_tone().clamp(62.0, 90.0) };
        (tone, if tone < 50.0 { 100.0 } else { 8.0 })
    };
    let ((p, on_p), (s, on_s), (t, on_t)) = (strong(&primary, (p, on_p)), strong(&secondary, (s, on_s)), strong(&tertiary, (t, on_t)));
    let surf = if light { 98.0 } else { 6.0 };
    let on_surf = if light { 10.0 } else { 90.0 };
    let surf_var = if light { 90.0 } else { 30.0 };
    let on_surf_var = if light { 30.0 } else { 80.0 };
    let dim = if light { 87.0 } else { 6.0 };
    let bright = if light { 98.0 } else { 24.0 };
    let (cl, c, ch, chh) = if light {
        (100.0, 96.0, 92.0, 90.0)
    } else {
        (4.0, 10.0, 17.0, 22.0)
    };
    let container = if light { 94.0 } else { 12.0 };
    // Near black no colour shows: the lively ones stand a little higher.
    let (c, container, ch, chh) = if lively && !light { (14.0, 17.0, 23.0, 28.0) } else { (c, container, ch, chh) };
    let ground = |tone: f32| {
        let k = tweaks.lightness.clamp(0.0, 2.0);
        neutral.tone(match (light, tweaks.amoled) {
            (true, _) => 100.0 - (100.0 - tone) * k,
            // Never so light that text on it could not be read.
            (false, false) => (tone * k).min(36.0),
            // Black, with the cards only as light as they must be to show.
            (false, true) => (tone - 6.0).max(0.0) * k,
        })
    };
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
        surface: ground(surf),
        on_surface: neutral_variant.tone(on_surf),
        surface_variant: neutral_variant.tone(surf_var),
        on_surface_variant: neutral_variant.tone(on_surf_var),
        surface_dim: ground(dim),
        surface_bright: ground(bright),
        container_lowest: ground(cl),
        container_low: ground(c),
        container: ground(container),
        container_high: ground(ch),
        container_highest: ground(chh),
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
        let p = TonalPalette::new(60.0, 40.0);
        let mut last = -1.0;
        for tone in [0.0, 10.0, 30.0, 50.0, 70.0, 90.0, 100.0] {
            let y = p.tone(tone).luminance();
            assert!(y > last, "tone {tone} not brighter: {y} <= {last}");
            last = y;
        }
        assert_eq!((p.tone(0.0), p.tone(100.0)), (Color::BLACK, Color::WHITE));
    }

    #[test]
    fn every_style_is_readable_in_both_modes() {
        let extreme = [
            Tweaks::default(),
            Tweaks { accent: 2.0, background: 2.0, lightness: 2.0, amoled: false },
            Tweaks { accent: 0.0, background: 0.0, lightness: 0.0, amoled: true },
        ];
        for seed in ["#7c9cff", "#d93025", "#fbbc04", "#0b8043", "#808080"].map(|h| Color::from_hex(h).unwrap()) {
            for variant in Variant::ALL {
                for (mode, tweaks) in [Mode::Light, Mode::Dark].into_iter().flat_map(|m| extreme.map(|t| (m, t))) {
                    let r = scheme_with(seed, mode, variant, tweaks);
                    for (bg, fg, name) in [
                        (r.surface, r.on_surface, "surface"),
                        (r.primary, r.on_primary, "primary"),
                        (r.primary_container, r.on_primary_container, "primaryContainer"),
                        (r.secondary_container, r.on_secondary_container, "secondaryContainer"),
                        (r.tertiary_container, r.on_tertiary_container, "tertiaryContainer"),
                        (r.container_highest, r.on_surface, "containerHighest"),
                        (r.error, r.on_error, "error"),
                    ] {
                        let ratio = bg.contrast_ratio(fg);
                        assert!(ratio >= 4.5, "{seed} {variant:?} {mode:?} {name} contrast {ratio:.2} ({bg} on {fg})");
                    }
                }
            }
        }
    }

    #[test]
    fn tonal_spot_matches_android() {
        // material-color-utilities: blue seed, light and dark primary.
        let blue = Color::rgb(0, 0, 255);
        assert_eq!(scheme_from_seed(blue, Mode::Light, Variant::TonalSpot).primary, Color::from_hex("#555992").unwrap());
        assert_eq!(scheme_from_seed(blue, Mode::Dark, Variant::TonalSpot).primary, Color::from_hex("#bec2ff").unwrap());
        for v in Variant::ALL {
            assert_eq!(Variant::parse(v.name()), Some(v));
        }
    }

    #[test]
    fn amoled_backgrounds_are_black() {
        let r = scheme_with(Color::rgb(30, 80, 220), Mode::Dark, Variant::TonalSpot, Tweaks { amoled: true, ..Default::default() });
        assert_eq!(r.surface, Color::BLACK);
        assert_ne!(r.container_high, Color::BLACK, "cards still show");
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
        let blue = scheme_from_seed(Color::rgb(30, 80, 220), Mode::Light, Variant::TonalSpot);
        let red = scheme_from_seed(Color::rgb(220, 50, 40), Mode::Light, Variant::TonalSpot);
        assert!(blue.primary.b > blue.primary.r);
        assert!(red.primary.r > red.primary.b);
    }
}

#[cfg(test)]
mod catppuccin_tests {
    use super::*;

    #[test]
    fn mocha_seed_gets_literal_glitter_roles() {
        let r = scheme_from_seed(Color::rgb(0xcb, 0xa6, 0xf7), Mode::Dark, Variant::TonalSpot);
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
