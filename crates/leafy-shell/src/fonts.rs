//! Font discovery without fontconfig.
//!
//! Walks the handful of directories every distribution uses and picks the best
//! available family for regular / medium / bold / mono. Loading is lazy per
//! face: if no bold exists, the regular face is reused instead of failing.

use leafy_render::TextEngine;
use std::path::{Path, PathBuf};

pub const REGULAR: u8 = 0;
pub const MEDIUM: u8 = 1;
pub const BOLD: u8 = 2;
pub const MONO: u8 = 3;

#[derive(Clone, Copy, Debug, Default)]
pub struct Loaded {
    pub regular: bool,
    pub medium: bool,
    pub bold: bool,
    pub mono: bool,
}

/// Families in order of preference. "La chata" is the face Glitter used
/// (`Theme.fontFamily` default, `fontFamilies` fallback chain); Inter and the
/// rest are fallbacks for machines without it.
const SANS: &[&str] = &[
    "lachata",
    "inter",
    "notosans",
    "dejavusans",
    "liberationsans",
    "cantarell",
    "adwaitasans",
    "freesans",
];
const MONO_FAMILIES: &[&str] = &[
    "jetbrainsmono",
    "notosansmono",
    "dejavusansmono",
    "liberationmono",
    "freesansmono",
];

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
        PathBuf::from("/run/current-system/sw/share/X11/fonts"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        dirs.push(home.join(".local/share/fonts"));
        dirs.push(home.join(".fonts"));
    }
    dirs
}

fn collect(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    if depth > 6 || out.len() > 4096 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, depth + 1, out);
        } else if matches!(
            path.extension().and_then(|e| e.to_str()),
            // `.ttc` collections need a face index; fontdue's `from_bytes`
            // reads only the first face, which can be a non-Latin or thin
            // display face (that is how Inter.ttc renders as tofu). Skip them
            // in favour of standalone faces.
            Some("ttf") | Some("otf")
        ) {
            out.push(path);
        }
    }
}

fn normalized(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase()
        .replace([' ', '-', '_', '.'], "")
}

/// Score a file for a desired family list and style.
fn score(file: &str, families: &[&str], want_bold: bool, want_medium: bool) -> Option<i32> {
    // `file` is already lowercased and stripped of separators.
    let family_rank = families
        .iter()
        .position(|family| file.contains(&family.replace([' ', '-', '_'], "")))?;
    // Family preference must dominate style: a Medium cut of a script-subset
    // font (NotoSansVithkuqi-Medium) used to beat Inter because the style
    // bonus outweighed one family rank, which rendered every label as tofu.
    let mut score = 1000 - family_rank as i32 * 200;
    let bold = file.contains("bold");
    let medium = file.contains("medium") || file.contains("semibold");
    let italic = file.contains("italic") || file.contains("oblique");
    if italic {
        score -= 80;
    }
    // Hairline and display cuts read badly as body text (NotoSansMono-Thin
    // used to tie with Regular and win by file order).
    let extreme = ["thin", "hairline", "extralight", "ultralight", "light", "black", "heavy", "extrabold", "ultrabold", "condensed", "narrow", "expanded"];
    if extreme.iter().any(|w| file.contains(w)) {
        score -= 60;
    }
    if file.contains("regular") || file.contains("book") {
        score += 5;
    }
    if want_bold {
        score += if bold { 30 } else { -20 };
    } else if want_medium {
        score += if medium { 30 } else { -10 };
    } else if !bold && !medium {
        score += 20;
    } else {
        score -= 10;
    }
    Some(score)
}

fn pick(
    files: &[PathBuf],
    families: &[&str],
    want_bold: bool,
    want_medium: bool,
) -> Option<PathBuf> {
    files
        .iter()
        .filter_map(|path| {
            let name = normalized(path);
            score(&name, families, want_bold, want_medium).map(|s| (s, path.clone()))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, path)| path)
}

fn load(engine: &mut TextEngine, id: u8, path: &Path) -> bool {
    let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("font");
    engine.load_font_file(id, name, path).is_ok()
}

/// Load the best available faces. Missing styles fall back to the regular
/// face, so text always renders.
pub fn load_defaults(engine: &mut TextEngine) -> Loaded {
    // Google Sans Flex (OFL), subset to Latin + Latin Extended and baked into
    // three static weights (~70 KB each). It is the default face on every
    // machine, so the UI looks the same everywhere; system fonts remain the
    // fallback for the mono face and for a broken build.
    let mut loaded = Loaded::default();
    let embedded: [(u8, &str, &[u8]); 3] = [
        (REGULAR, "GoogleSans-Regular", include_bytes!("../../../assets/fonts/GoogleSans-Regular.ttf")),
        (MEDIUM, "GoogleSans-Medium", include_bytes!("../../../assets/fonts/GoogleSans-Medium.ttf")),
        (BOLD, "GoogleSans-Bold", include_bytes!("../../../assets/fonts/GoogleSans-Bold.ttf")),
    ];
    leafy_browser::set_faces([embedded[0].2, embedded[1].2, embedded[2].2]);
    let mut ok = true;
    for (id, name, bytes) in embedded {
        ok &= engine.load_font_static(id, name, bytes).is_ok();
    }
    if ok {
        loaded.regular = true;
        loaded.medium = true;
        loaded.bold = true;
        let mut files = Vec::new();
        for dir in font_dirs() {
            collect(&dir, 0, &mut files);
        }
        if let Some(path) = pick(&files, MONO_FAMILIES, false, false) {
            loaded.mono = load(engine, MONO, &path);
        }
        if !loaded.mono {
            loaded.mono = engine
                .load_font_static(MONO, "GoogleSans-Regular", embedded[0].2)
                .is_ok();
        }
        return loaded;
    }
    let mut files = Vec::new();
    for dir in font_dirs() {
        collect(&dir, 0, &mut files);
    }
    let regular = pick(&files, SANS, false, false);
    if let Some(path) = &regular {
        loaded.regular = load(engine, REGULAR, path);
    }
    let medium = pick(&files, SANS, false, true)
        .or_else(|| regular.clone())
        .filter(|_| loaded.regular);
    if let Some(path) = &medium {
        loaded.medium = load(engine, MEDIUM, path);
    }
    let bold = pick(&files, SANS, true, false)
        .or_else(|| regular.clone())
        .filter(|_| loaded.regular);
    if let Some(path) = &bold {
        loaded.bold = load(engine, BOLD, path);
    }
    let mono = pick(&files, MONO_FAMILIES, false, false).or_else(|| regular.clone());
    if let Some(path) = &mono {
        loaded.mono = load(engine, MONO, path);
    }
    loaded
}

#[cfg(test)]
mod tests {

    #[test]
    fn regular_beats_thin_and_light_cuts() {
        let files: Vec<PathBuf> = ["NotoSansMono-Thin.ttf", "NotoSansMono-Light.ttf", "NotoSansMono-Black.ttf", "NotoSansMono-Regular.ttf", "NotoSansMono-Bold.ttf"]
            .iter()
            .map(|f| PathBuf::from(format!("/usr/share/fonts/noto/{f}")))
            .collect();
        let got = pick(&files, &["notosansmono"], false, false).unwrap();
        assert!(got.ends_with("NotoSansMono-Regular.ttf"), "{got:?}");
    }

    use super::*;

    #[test]
    fn font_dirs_include_system_paths() {
        let dirs = font_dirs();
        assert!(dirs.iter().any(|d| d == Path::new("/usr/share/fonts")));
    }

    #[test]
    fn scoring_prefers_the_right_style() {
        let bold = score("interbold.ttf", SANS, true, false).unwrap();
        let regular = score("interregular.ttf", SANS, true, false).unwrap();
        assert!(bold > regular);
        let italic = score("interitalic.ttf", SANS, false, false).unwrap();
        let plain = score("interregular.ttf", SANS, false, false).unwrap();
        assert!(plain > italic);
    }

    #[test]
    fn unknown_family_is_rejected() {
        assert!(score("wingdings.ttf", SANS, false, false).is_none());
    }

    #[test]
    fn loads_something_on_a_normal_system() {
        let mut engine = TextEngine::new(512);
        let loaded = load_defaults(&mut engine);
        // A container may have no fonts at all; in that case nothing loads.
        if loaded.regular {
            assert!(engine.has_font(REGULAR));
            assert!(engine.measure("Leafy", REGULAR, 16.0) > 0.0);
        }
    }
}
