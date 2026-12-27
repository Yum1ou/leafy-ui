//! Glitter's hidden surprise: five clicks on the version on the "About"
//! page put a pride flag into the leaf (first the trans one, then others),
//! and its theme and three wallpapers appear among the rest.

use crate::config::ThemeConfig;
use crate::palettes::Palette;
use crate::Color;

pub const FLAGS: [(&str, &str, &[u32]); 9] = [
    ("trans", "Trans", &[0x5bcefa, 0xf5a9b8, 0xffffff, 0xf5a9b8, 0x5bcefa]),
    ("rainbow", "Rainbow", &[0xe40303, 0xff8c00, 0xffed00, 0x008026, 0x004dff, 0x750787]),
    ("bi", "Bi", &[0xd60270, 0xd60270, 0x9b4f96, 0x0038a8, 0x0038a8]),
    ("pan", "Pan", &[0xff218c, 0xffd800, 0x21b1ff]),
    ("lesbian", "Lesbian", &[0xd52d00, 0xef7627, 0xff9a56, 0xffffff, 0xd162a4, 0xb55690, 0xa30262]),
    ("nb", "Non-binary", &[0xfcf434, 0xffffff, 0x9c59d1, 0x2c2c2c]),
    ("ace", "Ace", &[0x000000, 0xa3a3a3, 0xffffff, 0x800080]),
    ("genderfluid", "Genderfluid", &[0xff75a2, 0xffffff, 0xbe18d6, 0x000000, 0x333ebd]),
    ("aro", "Aro", &[0x3da542, 0xa7d379, 0xffffff, 0xa9a9a9, 0x000000]),
];

/// The key of its theme.
pub const THEME: &str = "pride";

fn rgb(v: u32) -> Color {
    Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// The stripes of a flag, from the top; none for no flag.
pub fn stripes(id: &str) -> Vec<Color> {
    FLAGS.iter().find(|f| f.0 == id).map_or(Vec::new(), |f| f.2.iter().map(|c| rgb(*c)).collect())
}

/// Another flag than now; the very first is always trans. `chance`: any number.
pub fn next(t: &mut ThemeConfig, chance: u64) {
    let rest: Vec<&str> = FLAGS.iter().map(|f| f.0).filter(|f| *f != t.pride).collect();
    t.pride = if t.pride_seen { rest[(chance % rest.len() as u64) as usize] } else { FLAGS[0].0 }.to_string();
    t.pride_seen = true;
}

/// The leaf green again, and out of the flag's theme.
pub fn off(t: &mut ThemeConfig) {
    t.pride.clear();
    if t.palette == THEME {
        t.palette.clear();
    }
    if t.palette_day == THEME {
        t.palette_day.clear();
    }
}

pub fn palette(t: &ThemeConfig) -> Option<Palette> {
    let flag = FLAGS.iter().find(|f| f.0 == t.pride)?;
    let bright: Vec<u32> = flag.2.iter().copied().filter(|c| ![0xffffff, 0x000000, 0x2c2c2c].contains(c)).collect();
    let accent = rgb(bright[bright.len() / 2]);
    let mut p = Palette::make(&format!("Pride: {}", crate::i18n::t(flag.1)), rgb(0x16121c), rgb(0xf2ecf7), accent);
    p.key = THEME.into();
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_trans_then_another_and_away_again() {
        let mut t = ThemeConfig::default();
        assert!(stripes(&t.pride).is_empty() && palette(&t).is_none());
        next(&mut t, 7);
        assert_eq!((t.pride.as_str(), stripes("trans").len()), ("trans", 5));
        for i in 0..50 {
            let was = t.pride.clone();
            next(&mut t, i);
            assert_ne!(t.pride, was);
            assert!(palette(&t).is_some());
        }
        t.palette = THEME.into();
        assert!(crate::palettes::find(&t, THEME).is_some());
        assert!(crate::palettes::all(&t).iter().any(|p| p.key == THEME));
        off(&mut t);
        assert!(t.pride.is_empty() && t.palette.is_empty() && t.pride_seen);
    }
}
