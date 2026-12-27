//! HCT, the colour space of Android's Material You: hue and chroma from
//! CAM16, tone from CIE L*. The same seed gives the same palette as on
//! Android. Written from the CAM16 paper's formulas with Google's viewing
//! conditions (a mid-grey surround on an sRGB screen).

use crate::color::{linear_to_srgb, srgb_to_linear, Color};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hct {
    /// Degrees, 0..360.
    pub hue: f64,
    /// 0..~120 within sRGB.
    pub chroma: f64,
    /// CIE L*, 0..100.
    pub tone: f64,
}

const TO_XYZ: [[f64; 3]; 3] = [[0.41233895, 0.35762064, 0.18051042], [0.2126, 0.7152, 0.0722], [0.01932141, 0.11916382, 0.95034478]];
const TO_RGB: [[f64; 3]; 3] = [
    [3.2413774792388685, -1.5376652402851851, -0.49885366846268053],
    [-0.9691452513005321, 1.8758853451067872, 0.04156585616912061],
    [0.05562093689691305, -0.20395524564742123, 1.0571799111220335],
];
const M16: [[f64; 3]; 3] = [[0.401288, 0.650173, -0.051461], [-0.250268, 1.204414, 0.045854], [-0.002079, 0.048952, 0.953127]];
const M16_INV: [[f64; 3]; 3] =
    [[1.86206786, -1.01125463, 0.14918677], [0.38752654, 0.62144744, -0.00897398], [-0.01584150, -0.03412294, 1.04996444]];
const WHITE: [f64; 3] = [95.047, 100.0, 108.883];

fn mul(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// Luminance (0..100) of a tone, and back.
pub fn y_of_tone(tone: f64) -> f64 {
    if tone > 8.0 {
        ((tone + 16.0) / 116.0).powi(3) * 100.0
    } else {
        tone / 903.2962962962963 * 100.0
    }
}

fn tone_of_y(y: f64) -> f64 {
    let y = y / 100.0;
    if y > 216.0 / 24389.0 {
        116.0 * y.cbrt() - 16.0
    } else {
        y * 903.2962962962963
    }
}

/// The viewing conditions' constants.
struct View {
    n: f64,
    aw: f64,
    nbb: f64,
    z: f64,
    fl: f64,
    rgb_d: [f64; 3],
}

const C: f64 = 0.69;

fn view() -> &'static View {
    static VIEW: OnceLock<View> = OnceLock::new();
    VIEW.get_or_init(|| {
        let la = 200.0 / std::f64::consts::PI * y_of_tone(50.0) / 100.0;
        let rgb_w = mul(&M16, WHITE);
        let d = (1.0 - (1.0 / 3.6) * ((-la - 42.0) / 92.0).exp()).clamp(0.0, 1.0);
        let rgb_d = rgb_w.map(|w| d * (100.0 / w) + 1.0 - d);
        let k4 = (1.0 / (5.0 * la + 1.0)).powi(4);
        let fl = k4 * la + 0.1 * (1.0 - k4) * (1.0 - k4) * (5.0 * la).cbrt();
        let n = y_of_tone(50.0) / WHITE[1];
        let nbb = 0.725 / n.powf(0.2);
        let a = [0, 1, 2].map(|i| {
            let f = (fl * rgb_d[i] * rgb_w[i] / 100.0).powf(0.42);
            400.0 * f / (f + 27.13)
        });
        View { n, aw: (2.0 * a[0] + a[1] + 0.05 * a[2]) * nbb, nbb, z: 1.48 + n.sqrt(), fl, rgb_d }
    })
}

fn hue_weight(hue: f64) -> f64 {
    0.25 * ((hue.to_radians() + 2.0).cos() + 3.8)
}

/// sRGB (linear, 0..100) of a CAM16 colour.
fn cam_to_linear(j: f64, chroma: f64, hue: f64) -> [f64; 3] {
    let v = view();
    if j <= 0.0 {
        return [0.0; 3];
    }
    let alpha = chroma / (j / 100.0).sqrt();
    let t = (alpha / (1.64 - 0.29f64.powf(v.n)).powf(0.73)).powf(1.0 / 0.9);
    let (sin, cos) = hue.to_radians().sin_cos();
    let p1 = hue_weight(hue) * (50000.0 / 13.0) * v.nbb;
    let p2 = v.aw * (j / 100.0).powf(1.0 / C / v.z) / v.nbb;
    let gamma = 23.0 * (p2 + 0.305) * t / (23.0 * p1 + 11.0 * t * cos + 108.0 * t * sin);
    let (a, b) = (gamma * cos, gamma * sin);
    let adapted = [
        (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0,
        (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0,
        (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0,
    ];
    let rgb = [0, 1, 2].map(|i| {
        let x = adapted[i];
        let base = (27.13 * x.abs() / (400.0 - x.abs())).max(0.0);
        x.signum() * (100.0 / v.fl) * base.powf(1.0 / 0.42) / v.rgb_d[i]
    });
    mul(&TO_RGB, mul(&M16_INV, rgb))
}

impl Hct {
    pub fn new(hue: f64, chroma: f64, tone: f64) -> Hct {
        Hct { hue: hue.rem_euclid(360.0), chroma: chroma.max(0.0), tone: tone.clamp(0.0, 100.0) }
    }

    pub fn of(color: Color) -> Hct {
        let v = view();
        let linear = [color.r, color.g, color.b].map(|c| srgb_to_linear(c as f32 / 255.0) as f64 * 100.0);
        let xyz = mul(&TO_XYZ, linear);
        let rgb = mul(&M16, xyz);
        let ad = [0, 1, 2].map(|i| {
            let x = rgb[i] * v.rgb_d[i];
            let f = (v.fl * x.abs() / 100.0).powf(0.42);
            x.signum() * 400.0 * f / (f + 27.13)
        });
        let a = (11.0 * ad[0] - 12.0 * ad[1] + ad[2]) / 11.0;
        let b = (ad[0] + ad[1] - 2.0 * ad[2]) / 9.0;
        let u = (20.0 * ad[0] + 20.0 * ad[1] + 21.0 * ad[2]) / 20.0;
        let p2 = (40.0 * ad[0] + 20.0 * ad[1] + ad[2]) / 20.0;
        let hue = b.atan2(a).to_degrees().rem_euclid(360.0);
        let j = 100.0 * (p2 * v.nbb / v.aw).max(0.0).powf(C * v.z);
        let t = 50000.0 / 13.0 * hue_weight(hue) * v.nbb * a.hypot(b) / (u + 0.305);
        let chroma = t.powf(0.9) * (1.64 - 0.29f64.powf(v.n)).powf(0.73) * (j / 100.0).sqrt();
        Hct { hue, chroma, tone: tone_of_y(xyz[1]) }
    }

    /// The sRGB colour of this hue and tone, with as much of the chroma as
    /// fits.
    pub fn color(self) -> Color {
        let out = |rgb: [f64; 3]| {
            let c = rgb.map(|v| (linear_to_srgb((v / 100.0).clamp(0.0, 1.0) as f32) * 255.0).round() as u8);
            Color::rgb(c[0], c[1], c[2])
        };
        let y = y_of_tone(self.tone);
        if self.tone <= 0.01 || self.tone >= 99.99 || self.chroma < 0.5 {
            return out([y; 3]);
        }
        // Lightness J that gives the tone's luminance at this chroma.
        let at = |chroma: f64| -> Option<[f64; 3]> {
            let (mut lo, mut hi) = (0.0, 100.0);
            let mut rgb = [0.0; 3];
            for _ in 0..26 {
                let mid = 0.5 * (lo + hi);
                rgb = cam_to_linear(mid, chroma, self.hue);
                let got = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                if got < y {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            rgb.iter().all(|v| (-0.02..=100.02).contains(v)).then_some(rgb)
        };
        if let Some(rgb) = at(self.chroma) {
            return out(rgb);
        }
        let (mut lo, mut hi) = (0.0, self.chroma);
        let mut best = [y; 3];
        for _ in 0..12 {
            let mid = 0.5 * (lo + hi);
            match at(mid) {
                Some(rgb) => {
                    best = rgb;
                    lo = mid;
                }
                None => hi = mid,
            }
        }
        out(best)
    }
}

/// Where a wallpaper's accents are kept (`leafy_shell::accent` writes them,
/// the browser theme reads them).
pub fn accent_cache(path: &std::path::Path, modified: Option<std::time::SystemTime>, len: u64) -> std::path::PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, modified, len).hash(&mut h);
    crate::paths::cache_dir().join("accents-1").join(format!("{:016x}", h.finish()))
}

/// Up to four accents from a picture's pixels, best first, as Android picks
/// them: a colour scores by how much of the picture its hue covers and by
/// how vivid it is; greys and specks do not count; the four are as far
/// apart in hue as the picture allows.
pub fn accents(pixels: &[[u8; 3]]) -> Vec<Color> {
    let mut buckets = vec![[0u32; 4]; 1 << 12];
    for p in pixels {
        let b = &mut buckets[((p[0] as usize >> 4) << 8) | ((p[1] as usize >> 4) << 4) | (p[2] as usize >> 4)];
        for i in 0..3 {
            b[i] += p[i] as u32;
        }
        b[3] += 1;
    }
    let total = pixels.len().max(1) as f64;
    let mut by_hue = [0.0f64; 360];
    let mut seen = Vec::new();
    for b in buckets.iter().filter(|b| b[3] > 0) {
        let color = Color::rgb((b[0] / b[3]) as u8, (b[1] / b[3]) as u8, (b[2] / b[3]) as u8);
        let hct = Hct::of(color);
        let share = b[3] as f64 / total;
        by_hue[hct.hue as usize % 360] += share;
        if share >= 0.002 {
            seen.push((color, hct));
        }
    }
    let mut scored: Vec<(f64, Color, f64)> = seen
        .into_iter()
        .filter_map(|(color, hct)| {
            let around: f64 = (-14..=15).map(|d| by_hue[(hct.hue as i32 + d).rem_euclid(360) as usize]).sum();
            if hct.chroma < 5.0 || around <= 0.01 {
                return None;
            }
            let weight = if hct.chroma < 48.0 { 0.1 } else { 0.3 };
            Some((around * 100.0 * 0.7 + (hct.chroma - 48.0) * weight, color, hct.hue))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut best: Vec<(Color, f64)> = Vec::new();
    for apart in (15..=90).rev() {
        best.clear();
        for (_, color, hue) in &scored {
            let far = |h: &f64| 180.0 - ((h - hue).abs() - 180.0).abs() >= apart as f64;
            if best.iter().all(|(_, h)| far(h)) {
                best.push((*color, *hue));
                if best.len() == 4 {
                    break;
                }
            }
        }
        if best.len() == 4 {
            break;
        }
    }
    best.into_iter().map(|b| b.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64, by: f64) {
        assert!((a - b).abs() <= by, "{a} is not {b}");
    }

    #[test]
    fn known_colours_have_googles_numbers() {
        // From material-color-utilities' own tests.
        for (hex, hue, chroma, tone) in [("#ff0000", 27.408, 113.358, 53.24), ("#00ff00", 142.139, 108.410, 87.73), ("#0000ff", 282.788, 87.231, 32.30)] {
            let h = Hct::of(Color::from_hex(hex).unwrap());
            near(h.hue, hue, 0.05);
            near(h.chroma, chroma, 0.1);
            near(h.tone, tone, 0.05);
        }
    }

    #[test]
    fn colours_survive_the_round_trip() {
        for hex in ["#3a8cdc", "#ff8800", "#112233", "#fefefe", "#7c9cff", "#00ff80", "#010101"] {
            let c = Color::from_hex(hex).unwrap();
            let back = Hct::of(c).color();
            for (a, b) in [(c.r, back.r), (c.g, back.g), (c.b, back.b)] {
                assert!(a.abs_diff(b) <= 2, "{hex} came back as {back}");
            }
        }
    }

    #[test]
    fn a_tone_keeps_its_lightness_whatever_the_chroma() {
        for hue in (0..360).step_by(30) {
            for tone in [10.0, 40.0, 80.0, 95.0] {
                let c = Hct::new(hue as f64, 200.0, tone).color();
                near(Hct::of(c).tone, tone, 0.8);
            }
        }
    }

    #[test]
    fn accents_are_the_pictures_colours_and_apart() {
        let mut px = vec![[128, 128, 128]; 500];
        px.extend(vec![[30, 90, 220]; 200]);
        px.extend(vec![[220, 60, 40]; 100]);
        px.push([0, 255, 0]);
        let got = accents(&px);
        assert_eq!(got.len(), 2, "no grey, no speck: {got:?}");
        assert!(got[0].b > got[0].r && got[1].r > got[1].b);
        assert!(accents(&[]).is_empty());
        assert!(accents(&[[90, 90, 90]; 50]).is_empty());
    }
}
