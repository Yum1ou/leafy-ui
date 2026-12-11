//! Lazy PNG icon cache.
//!
//! Desktop entries name icons (`Icon=firefox`, or an absolute path). Themes
//! live under `$XDG_DATA_DIRS/icons/<theme>/…` and `/usr/share/pixmaps`;
//! hicolor is searched first, then the active theme, then common sizes.
//! Decoded images are cached by resolved path (bounded: 128 entries, cleared
//! with the app index), so a repaint never touches the filesystem. SVG icons
//! (no rasteriser in LeafyUI by design) and missing files fall back to the
//! themed glyph tile — the caller draws that.

use leafy_render::png::{decode_png, Image};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct IconCache {
    theme: String,
    dirs: Vec<PathBuf>,
    cache: HashMap<PathBuf, Option<Image>>,
    order: Vec<PathBuf>,
}

const MAX_ENTRIES: usize = 128;

impl Default for IconCache {
    fn default() -> Self {
        Self::new("hicolor")
    }
}

impl IconCache {
    pub fn new(theme: &str) -> Self {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut push = |p: PathBuf| {
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        };
        if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
            push(PathBuf::from(&data_home).join("icons"));
        } else if let Some(home) = std::env::var_os("HOME") {
            push(PathBuf::from(home).join(".local/share/icons"));
        }
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
        for dir in data_dirs.split(':').filter(|s| !s.is_empty()) {
            push(Path::new(dir).join("icons"));
        }
        push(PathBuf::from("/usr/share/pixmaps"));
        Self {
            theme: theme.to_string(),
            dirs,
            cache: HashMap::new(),
            order: Vec::new(),
        }
    }

    /// Override the search dirs (tests, hermetic fixtures).
    pub fn with_dirs(theme: &str, dirs: Vec<PathBuf>) -> Self {
        let mut c = Self::new(theme);
        c.dirs = dirs;
        c.theme = theme.to_string();
        c
    }

    /// Resolve an icon name/path to a file on disk, if one exists.
    pub fn resolve(&self, icon: &str) -> Option<PathBuf> {
        if icon.is_empty() {
            return None;
        }
        let p = Path::new(icon);
        if p.is_absolute() {
            return p.exists().then(|| p.to_path_buf());
        }
        if icon.contains('/') {
            // Relative path with directories: check as-is, then under themes.
            if p.exists() {
                return Some(p.to_path_buf());
            }
        }
        let name = icon.strip_suffix(".png").unwrap_or(icon);
        let name = name.strip_suffix(".svg").unwrap_or(name);
        let sizes = ["256x256", "128x128", "96x96", "64x64", "48x48", "32x32"];
        // Glitter shipped its own icon pack; on a normal install the closest
        // match is Papirus/Breeze/Adwaita. They are mostly SVG, which is why
        // the old PNG-only lookup fell back to letters for every app.
        let themes = [
            "hicolor",
            self.theme.as_str(),
            "Papirus",
            "Papirus-Dark",
            "breeze",
            "breeze-dark",
            "Adwaita",
        ];
        for theme in themes {
            for size in sizes {
                for sub in ["apps", "places", "devices", "categories", "mimetypes", "status", "actions"] {
                    for ext in ["png", "svg"] {
                        let cand = self
                            .dirs
                            .iter()
                            .map(|d| d.join(theme).join(size).join(sub).join(format!("{name}.{ext}")))
                            .find(|c| c.exists());
                        if let Some(c) = cand {
                            return Some(c);
                        }
                    }
                }
            }
            // Scalable dirs (hicolor, Papirus) hold the same names as SVG.
            for sub in ["apps", "places", "devices", "status", "actions"] {
                for ext in ["svg", "png"] {
                    let cand = self
                        .dirs
                        .iter()
                        .map(|d| d.join(theme).join("scalable").join(sub).join(format!("{name}.{ext}")))
                        .find(|c| c.exists());
                    if let Some(c) = cand {
                        return Some(c);
                    }
                }
            }
        }
        // /usr/share/pixmaps/<name>.png
        for d in &self.dirs {
            let cand = d.join(format!("{name}.png"));
            if cand.exists() && cand.parent().and_then(|p| p.file_name()).map_or(false, |n| n == "pixmaps") {
                return Some(cand);
            }
        }
        // Flat theme layout: <dir>/<theme>/<name>.png and <dir>/<name>.png
        for d in &self.dirs {
            let cand = d.join(format!("{name}.png"));
            if cand.exists() {
                return Some(cand);
            }
        }
        None
    }

    /// Decoded icon for a name/path, cached. `None` → caller draws the glyph.
    pub fn get(&mut self, icon: &str) -> Option<Image> {
        let path = self.resolve(icon)?;
        if let Some(hit) = self.cache.get(&path) {
            return hit.clone();
        }
        // SVG icons are rasterised once with `rsvg-convert` into a cache
        // directory, then decoded like any PNG. Without this every Papirus
        // app (the default on most desktops) showed a letter tile.
        let path = if path.extension().and_then(|e| e.to_str()) == Some("svg") {
            match rasterize_svg(&path) {
                Some(png) => png,
                None => {
                    self.cache.insert(path.clone(), None);
                    self.order.push(path);
                    return None;
                }
            }
        } else {
            path
        };
        if let Some(hit) = self.cache.get(&path) {
            return hit.clone();
        }
        let img = std::fs::read(&path).ok().and_then(|b| decode_png(&b));
        self.cache.insert(path.clone(), img.clone());
        self.order.push(path);
        if self.order.len() > MAX_ENTRIES {
            let old = self.order.remove(0);
            self.cache.remove(&old);
        }
        img
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.order.clear();
    }

    pub fn heap_bytes(&self) -> usize {
        self.cache
            .values()
            .filter_map(|o| o.as_ref())
            .map(|i| i.rgba.len() + 64)
            .sum()
    }
}

/// Cache directory for rasterised SVG icons.
fn icon_cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("leafy").join("icons"))
}

fn path_hash(path: &Path) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Rasterise an SVG icon to a 96px PNG in the cache dir. Returns the PNG path.
fn rasterize_svg(path: &Path) -> Option<PathBuf> {
    let dir = icon_cache_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("{:016x}.png", path_hash(path)));
    if out.exists() {
        return Some(out);
    }
    let status = std::process::Command::new("rsvg-convert")
        .args(["-w", "96", "-h", "96", "-o"])
        .arg(&out)
        .arg(path)
        .status()
        .ok()?;
    if !status.success() {
        let _ = std::fs::remove_file(&out);
        return None;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn theme_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "leafy-icons-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let apps = dir.join("hicolor/48x48/apps");
        std::fs::create_dir_all(&apps).unwrap();
        // Copy the locally generated RGBA fixture if present; otherwise skip.
        if let Ok(bytes) = std::fs::read("/tmp/test-icon-rgba8.png") {
            std::fs::write(apps.join("firefox.png"), bytes).unwrap();
        }
        dir
    }

    #[test]
    fn resolves_theme_png_and_caches() {
        let dir = theme_dir();
        if !dir.join("hicolor/48x48/apps/firefox.png").exists() {
            return;
        }
        let mut cache = IconCache::with_dirs("hicolor", vec![dir.clone()]);
        let resolved = cache.resolve("firefox").expect("must resolve");
        assert!(resolved.ends_with("firefox.png"));
        let img = cache.get("firefox").expect("must decode");
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(&img.rgba[0..4], &[255, 255, 128, 255]);
        // Second get hits the cache (same bytes, no re-read).
        assert!(cache.get("firefox").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn absolute_path_and_missing() {
        let mut cache = IconCache::with_dirs("hicolor", vec![]);
        if let Ok(bytes) = std::fs::read("/tmp/test-icon-rgba8.png") {
            let p = std::env::temp_dir().join(format!("leafy-icon-abs-{}.png", std::process::id()));
            std::fs::write(&p, bytes).unwrap();
            let img = cache.get(p.to_str().unwrap()).expect("abs path decodes");
            assert_eq!(img.width, 8);
            let _ = std::fs::remove_file(&p);
        }
        assert!(cache.get("definitely-not-a-real-icon-xyz").is_none());
        assert!(cache.get("").is_none());
    }

    #[test]
    fn clear_drops_cache() {
        let dir = theme_dir();
        if !dir.join("hicolor/48x48/apps/firefox.png").exists() {
            return;
        }
        let mut cache = IconCache::with_dirs("hicolor", vec![dir.clone()]);
        assert!(cache.get("firefox").is_some());
        cache.clear();
        assert_eq!(cache.heap_bytes(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_helper_compiles() {
        // silence unused-import warning path in some configs
        let _ = std::io::stdout().write_all(b"");
    }
}
