//! Lazy icon cache.
//!
//! Desktop entries name icons (`Icon=firefox`, or an absolute path). Themes
//! live under `$XDG_DATA_DIRS/icons/<theme>/…` and `/usr/share/pixmaps`;
//! hicolor is searched first, then the active theme, then common sizes.
//!
//! Resolving one name is expensive (hundreds to thousands of `stat` calls on a
//! miss) and SVG icons need an `rsvg-convert` run, so none of that may happen
//! on the compositor thread between two frames. Lookups are therefore
//! memoised **by name** (negative results too) and, in production, performed
//! by a background thread: `get` returns `None` while an icon is still being
//! loaded (the caller draws the themed glyph tile) and `poll` reports when
//! something arrived so the shell can repaint. Decoded images are shared as
//! `Arc<Image>`, so painting a frame never copies pixel data.

use leafy_render::png::{decode_png, Image};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// How app icons look: Glitter's icon pack and its recolouring
/// (`recolor_icons.py`), done once per icon on the loader thread.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Look {
    /// `custom:<pack>`, `theme:<icon theme>`, or empty (system theme).
    pub pack: String,
    pub tint: leafy_core::config::IconTint,
    pub accent: [u8; 3],
    /// The theme's dark tone (remap turns white into it).
    pub base: [u8; 3],
    /// The theme's text colour (mono's highlights).
    pub text: [u8; 3],
}

static OURS: std::sync::Mutex<Option<Look>> = std::sync::Mutex::new(None);

/// The look every cache of a program takes with `follow`.
pub fn share_look(look: Look) {
    if let Ok(mut l) = OURS.lock() {
        *l = Some(look);
    }
}

pub struct IconCache {
    look: Look,
    theme: String,
    dirs: Vec<PathBuf>,
    cache: HashMap<String, Option<Arc<Image>>>,
    order: VecDeque<String>,
    /// Background loader. `None` = load synchronously (tests, previews).
    worker: Option<Worker>,
}

struct Worker {
    tx: Sender<String>,
    rx: Receiver<(String, Option<Arc<Image>>)>,
    pending: HashSet<String>,
}

const MAX_ENTRIES: usize = 192;

/// After an icon's name: a sharp one for a large tile (console screen).
/// Dropped with `forget_big` once those tiles are gone.
pub const BIG: &str = "@big";
/// Before the path of a JPEG cover: cut to a tile (upright ones to a square,
/// wide ones to 3:2) and kept as a small PNG.
pub const COVER: &str = "cover:";

/// Before the path of a JPEG that fills the screen; one is kept at a time.
pub const HERO: &str = "hero:";

fn cover(path: &Path, hero: bool) -> Option<PathBuf> {
    let dir = icon_cache_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("{:016x}-{}.png", path_hash(path), if hero { "hero" } else { "cover" }));
    if !out.exists() {
        let cut = if hero {
            "crop='min(iw,ih*1.6)':ih,scale=960:-2:flags=area"
        } else {
            "crop='if(gt(iw,ih),min(iw,ih*1.5),iw)':'if(gt(iw,ih),ih,min(iw,ih))':(iw-ow)/2:(ih-oh)*0.35,scale=320:-2:flags=area"
        };
        let part = out.with_extension("part");
        let done = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-i"])
            .arg(path)
            .args(["-vf", cut, "-frames:v", "1", "-f", "image2", "-c:v", "png"])
            .arg(&part)
            .stdin(std::process::Stdio::null())
            .status()
            .ok()?;
        if !done.success() || std::fs::rename(&part, &out).is_err() {
            let _ = std::fs::remove_file(&part);
            return None;
        }
    }
    Some(out)
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new("hicolor")
    }
}

impl IconCache {
    pub fn new(theme: &str) -> Self {
        let mut cache = Self::with_dirs(theme, default_dirs());
        // Previews and screenshots must contain the icons on the first frame.
        let sync = std::env::var_os("LEAFY_ICONS_SYNC").is_some()
            || std::env::var_os("LEAFY_PREVIEW_START").is_some();
        if !sync {
            cache.start_worker();
        }
        cache
    }

    /// Override the search dirs (tests, hermetic fixtures). Loads
    /// synchronously so callers see results immediately.
    pub fn with_dirs(theme: &str, dirs: Vec<PathBuf>) -> Self {
        Self {
            look: Look::default(),
            theme: theme.to_string(),
            dirs,
            cache: HashMap::new(),
            order: VecDeque::new(),
            worker: None,
        }
    }

    /// Switch to background loading.
    pub fn start_worker(&mut self) {
        let (tx, job_rx) = channel::<String>();
        let (done_tx, rx) = channel::<(String, Option<Arc<Image>>)>();
        let dirs = self.dirs.clone();
        let theme = self.theme.clone();
        let look = self.look.clone();
        let spawned = std::thread::Builder::new()
            .name("leafy-icons".into())
            .spawn(move || {
                while let Ok(name) = job_rx.recv() {
                    let image = load_icon(&dirs, &theme, &look, &name).map(Arc::new);
                    if done_tx.send((name, image)).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_ok() {
            self.worker = Some(Worker {
                tx,
                rx,
                pending: HashSet::new(),
            });
        }
    }

    /// Use another pack or colouring: every icon is loaded again.
    pub fn set_look(&mut self, look: Look) {
        if self.look == look {
            return;
        }
        self.look = look;
        self.cache.clear();
        self.order.clear();
        if self.worker.take().is_some() {
            self.start_worker();
        }
    }

    /// The shared look (`share_look`).
    pub fn follow(&mut self) {
        if let Some(look) = OURS.lock().ok().and_then(|l| l.clone()) {
            self.set_look(look);
        }
    }

    pub fn look(&self) -> &Look {
        &self.look
    }

    /// Collect icons finished by the background loader. Returns `true` when
    /// something new arrived (the shell must repaint).
    pub fn poll(&mut self) -> bool {
        let mut done = Vec::new();
        if let Some(worker) = self.worker.as_mut() {
            while let Ok((name, image)) = worker.rx.try_recv() {
                worker.pending.remove(&name);
                done.push((name, image));
            }
        }
        let arrived = !done.is_empty();
        for (name, image) in done {
            self.insert(name, image);
        }
        arrived
    }

    /// True while the background loader still owes results.
    pub fn loading(&self) -> bool {
        self.worker.as_ref().map_or(false, |w| !w.pending.is_empty())
    }

    fn insert(&mut self, name: String, image: Option<Arc<Image>>) {
        if self.cache.insert(name.clone(), image).is_none() {
            self.order.push_back(name);
        }
        while self.order.len() > MAX_ENTRIES {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            }
        }
    }

    /// Resolve an icon name/path to a file on disk, if one exists.
    pub fn resolve(&self, icon: &str) -> Option<PathBuf> {
        let theme = self.look.pack.strip_prefix("theme:").unwrap_or(&self.theme);
        pack_icon(&self.look.pack, icon).or_else(|| resolve_in(&self.dirs, theme, icon))
    }

    /// Decoded icon for a name/path, cached. `None` → caller draws the glyph
    /// (also while the background loader is still working on it).
    pub fn get(&mut self, icon: &str) -> Option<Arc<Image>> {
        if icon.is_empty() {
            return None;
        }
        if icon.starts_with(HERO) && !self.cache.contains_key(icon) {
            self.cache.retain(|k, _| !k.starts_with(HERO));
            self.order.retain(|k| !k.starts_with(HERO));
        }
        if let Some(hit) = self.cache.get(icon) {
            return hit.clone();
        }
        if let Some(worker) = self.worker.as_mut() {
            if worker.pending.contains(icon) {
                return None;
            }
            if worker.tx.send(icon.to_string()).is_ok() {
                worker.pending.insert(icon.to_string());
                return None;
            }
            // Loader died: load on this thread from now on.
            self.worker = None;
        }
        let image = load_icon(&self.dirs, &self.theme, &self.look, icon).map(Arc::new);
        self.insert(icon.to_string(), image.clone());
        image
    }

    /// The `BIG` version of an icon, the usual one until it is ready.
    pub fn get_big(&mut self, icon: &str) -> Option<Arc<Image>> {
        if icon.is_empty() {
            return None;
        }
        let big = self.get(&format!("{icon}{BIG}"));
        if big.is_some() || icon.starts_with(COVER) { big } else { self.get(icon) }
    }

    pub fn forget_plain(&mut self) {
        self.cache.retain(|k, _| !k.starts_with(PLAIN));
        self.order.retain(|k| !k.starts_with(PLAIN));
    }

    pub fn forget_big(&mut self) {
        let big = |k: &str| k.ends_with(BIG) || k.starts_with(HERO);
        self.cache.retain(|k, _| !big(k));
        self.order.retain(|k| !big(k));
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.order.clear();
        if let Some(worker) = self.worker.as_mut() {
            // Results still in flight are dropped and re-requested on demand.
            worker.pending.clear();
            while worker.rx.try_recv().is_ok() {}
        }
    }

    pub fn heap_bytes(&self) -> usize {
        self.cache
            .values()
            .filter_map(|o| o.as_ref())
            .map(|i| i.rgba.len() + 64)
            .sum()
    }
}

fn default_dirs() -> Vec<PathBuf> {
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
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').filter(|s| !s.is_empty()) {
        push(Path::new(dir).join("icons"));
    }
    push(PathBuf::from("/usr/share/pixmaps"));
    dirs
}

/// Load one icon completely: resolve, rasterise SVG, decode PNG.
/// Where icon packs live: LeafyUI's own, then Glitter's.
fn pack_roots() -> Vec<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| leafy_core::paths::home().join(".local/share"));
    vec![data.join("leafyui/iconpacks"), data.join("glitter/iconpacks")]
}

/// The icon packs found, as `custom:<name>`, sorted.
pub fn packs() -> Vec<String> {
    let mut out: Vec<String> = pack_roots()
        .iter()
        .filter_map(|r| std::fs::read_dir(r).ok())
        .flat_map(|d| d.flatten())
        .filter(|e| e.path().is_dir())
        .map(|e| format!("custom:{}", e.file_name().to_string_lossy()))
        .chain([leafy_core::config::DEFAULT_ICON_PACK.to_string()])
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The filled set, built in: a line of icon names, a tab, their SVG. It is
/// Glitter's own pack (`gen_iconpacks.py`) with Leafy's apps added.
const FILLED: &str = include_str!("../assets/filled-icons.tsv");

/// The built-in picture for `icon`, as a file `rsvg-convert` can read.
fn filled_icon(icon: &str) -> Option<PathBuf> {
    let (_, svg) = FILLED.lines().filter_map(|l| l.split_once('\t')).find(|(names, _)| names.split(' ').any(|n| n == icon))?;
    let file = icon_cache_dir()?.join(format!("filled-{:016x}.svg", path_hash(Path::new(svg))));
    if !file.exists() {
        leafy_core::fsio::save(&file, svg.as_bytes()).ok()?;
    }
    Some(file)
}

/// A pack's own picture for `icon` (Glitter: the icon name, `/` as `_`).
fn pack_icon(pack: &str, icon: &str) -> Option<PathBuf> {
    let name = pack.strip_prefix("custom:")?;
    let file = icon.replace('/', "_");
    for root in pack_roots() {
        for ext in ["png", "svg"] {
            let f = root.join(name).join(format!("{file}.{ext}"));
            if f.exists() {
                return Some(f);
            }
        }
    }
    if pack == leafy_core::config::DEFAULT_ICON_PACK { filled_icon(icon) } else { None }
}

/// Before a name: from the chosen icon pack or theme, or nothing.
pub const PACK: &str = "pack:";

/// A PNG file as it is, in its own colours.
pub const PLAIN: &str = "plain:";

fn load_icon(dirs: &[PathBuf], theme: &str, look: &Look, icon: &str) -> Option<Image> {
    let theme = look.pack.strip_prefix("theme:").unwrap_or(theme);
    if let Some(file) = icon.strip_prefix(PLAIN) {
        return std::fs::read(file).ok().and_then(|b| decode_png(&b));
    }
    // A game's cover, as Steam keeps it.
    if let Some(file) = icon.strip_suffix(BIG).unwrap_or(icon).strip_prefix(COVER) {
        return std::fs::read(cover(Path::new(file), false)?).ok().and_then(|b| decode_png(&b));
    }
    if let Some(file) = icon.strip_prefix(HERO) {
        return std::fs::read(cover(Path::new(file), true)?).ok().and_then(|b| decode_png(&b));
    }
    let (icon, size) = icon.strip_suffix(BIG).map_or((icon, 96), |i| (i, 256));
    let path = match icon.strip_prefix(PACK) {
        Some(icon) if look.pack.starts_with("custom:") => pack_icon(&look.pack, icon)?,
        Some(icon) => resolve_in(dirs, theme, icon)?,
        None => pack_icon(&look.pack, icon).or_else(|| resolve_in(dirs, theme, icon))?,
    };
    // SVG icons are rasterised once with `rsvg-convert` into a cache
    // directory, then decoded like any PNG.
    let path = if path.extension().and_then(|e| e.to_str()) == Some("svg") {
        rasterize_svg(&path, size)?
    } else {
        path
    };
    let mut image = std::fs::read(&path).ok().and_then(|b| decode_png(&b))?;
    recolor(&mut image, look);
    Some(image)
}

/// Glitter's `recolor_icons.py` modes, on RGBA pixels.
pub fn recolor(image: &mut Image, look: &Look) {
    use leafy_core::config::IconTint;
    let acc = look.accent.map(|c| c as f32);
    match look.tint {
        IconTint::Off => {}
        IconTint::Tint => {
            for p in image.rgba.chunks_exact_mut(4) {
                for i in 0..3 {
                    p[i] = (p[i] as f32 * 0.7 + acc[i] * 0.3).round() as u8;
                }
            }
        }
        IconTint::Mono => {
            // Brightness, stretched (autocontrast, 2 % cut), then
            // dark accent → accent (at 140) → the text colour.
            let lum = |p: &[u8]| (p[0] as f32 * 0.299 + p[1] as f32 * 0.587 + p[2] as f32 * 0.114).round() as usize;
            let mut hist = [0u32; 256];
            let mut n = 0u32;
            for p in image.rgba.chunks_exact(4) {
                if p[3] > 0 {
                    hist[lum(p).min(255)] += 1;
                    n += 1;
                }
            }
            let cut = (n as f32 * 0.02) as u32;
            let (mut lo, mut hi, mut acc_n) = (0usize, 255usize, 0u32);
            for (i, c) in hist.iter().enumerate() {
                acc_n += c;
                if acc_n > cut {
                    lo = i;
                    break;
                }
            }
            acc_n = 0;
            for i in (0..256).rev() {
                acc_n += hist[i];
                if acc_n > cut {
                    hi = i;
                    break;
                }
            }
            let span = (hi.max(lo + 1) - lo) as f32;
            let dark = acc.map(|c| c * 0.55);
            let light = look.text.map(|c| c as f32);
            for p in image.rgba.chunks_exact_mut(4) {
                let g = ((lum(p) as f32 - lo as f32) / span * 255.0).clamp(0.0, 255.0);
                let (a, b, t) = if g <= 140.0 { (dark, acc, g / 140.0) } else { (acc, light, (g - 140.0) / 115.0) };
                for i in 0..3 {
                    p[i] = (a[i] + (b[i] - a[i]) * t).round() as u8;
                }
            }
        }
        IconTint::One => {
            // How light a sign is does not matter, unless it is a picture:
            // then it would be a blob.
            let lum = |p: &[u8]| (p[0] as f32 * 0.299 + p[1] as f32 * 0.587 + p[2] as f32 * 0.114) / 255.0;
            let (mut n, mut sum, mut sq) = (0.0f32, 0.0f32, 0.0f32);
            for p in image.rgba.chunks_exact(4).filter(|p| p[3] > 128) {
                let l = lum(p);
                (n, sum, sq) = (n + 1.0, sum + l, sq + l * l);
            }
            let mean = sum / n.max(1.0);
            let flat = (sq / n.max(1.0) - mean * mean).max(0.0).sqrt() < 0.09;
            for p in image.rgba.chunks_exact_mut(4) {
                let k = if flat { 1.0 } else { (0.5 + (lum(p) - mean) * 1.4 + 0.25).clamp(0.3, 1.0) };
                for i in 0..3 {
                    p[i] = (acc[i] * k).round() as u8;
                }
            }
        }
        IconTint::Remap => {
            let (ah, as_, av) = rgb_to_hsv(look.accent);
            for p in image.rgba.chunks_exact_mut(4) {
                let (_, s, v) = rgb_to_hsv([p[0], p[1], p[2]]);
                let out = if s < 45.0 && v > 205.0 {
                    look.base
                } else if s > 70.0 {
                    hsv_to_rgb(ah, (s * 0.35 + as_ * 0.65).min(255.0), (v * 0.55 + av * 0.45 + 20.0).min(255.0))
                } else {
                    [p[0], p[1], p[2]]
                };
                p[..3].copy_from_slice(&out);
            }
        }
    }
}

/// PIL's HSV: every channel 0..255.
fn rgb_to_hsv(c: [u8; 3]) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|v| v as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h * 255.0, s * 255.0, max * 255.0)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let (h, s, v) = (h / 255.0 * 6.0, s / 255.0, v / 255.0);
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match i as i32 % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    [r, g, b].map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8)
}

fn resolve_in(dirs: &[PathBuf], theme: &str, icon: &str) -> Option<PathBuf> {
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
        theme,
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
                    let cand = dirs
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
                let cand = dirs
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
    for d in dirs {
        let cand = d.join(format!("{name}.png"));
        if cand.exists() && cand.parent().and_then(|p| p.file_name()).map_or(false, |n| n == "pixmaps") {
            return Some(cand);
        }
    }
    // Flat theme layout: <dir>/<theme>/<name>.png and <dir>/<name>.png
    for d in dirs {
        let cand = d.join(format!("{name}.png"));
        if cand.exists() {
            return Some(cand);
        }
    }
    None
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

/// Rasterise an SVG icon to a `size` px PNG in the cache dir. Returns the PNG path.
fn rasterize_svg(path: &Path, size: u32) -> Option<PathBuf> {
    let dir = icon_cache_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let tail = if size == 96 { String::new() } else { format!("-{size}") };
    let out = dir.join(format!("{:016x}{tail}.png", path_hash(path)));
    if out.exists() {
        return Some(out);
    }
    let status = std::process::Command::new("rsvg-convert")
        .args(["-w", &size.to_string(), "-h", &size.to_string(), "-o"])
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

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &d in data {
            a = (a + d as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let mut crc_in = kind.to_vec();
        crc_in.extend_from_slice(body);
        out.extend_from_slice(&crc_in);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }

    /// 8×8 RGBA PNG (stored deflate), every pixel (255, 255, 128, 255).
    fn tiny_png() -> Vec<u8> {
        let mut raw = Vec::new();
        for _ in 0..8 {
            raw.push(0u8); // filter: none
            for _ in 0..8 {
                raw.extend_from_slice(&[255, 255, 128, 255]);
            }
        }
        let mut z = vec![0x78, 0x01, 0x01];
        z.extend_from_slice(&(raw.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(raw.len() as u16)).to_le_bytes());
        z.extend_from_slice(&raw);
        z.extend_from_slice(&adler32(&raw).to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&8u32.to_be_bytes());
        ihdr.extend_from_slice(&8u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut out = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    fn theme_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "leafy-icons-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let apps = dir.join("hicolor/48x48/apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("firefox.png"), tiny_png()).unwrap();
        dir
    }

    #[test]
    fn fixture_png_decodes() {
        let img = decode_png(&tiny_png()).expect("fixture must decode");
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(&img.rgba[0..4], &[255, 255, 128, 255]);
    }

    #[test]
    fn resolves_theme_png_and_caches() {
        let dir = theme_dir();
        let mut cache = IconCache::with_dirs("hicolor", vec![dir.clone()]);
        let resolved = cache.resolve("firefox").expect("must resolve");
        assert!(resolved.ends_with("firefox.png"));
        let img = cache.get("firefox").expect("must decode");
        assert_eq!((img.width, img.height), (8, 8));
        assert_eq!(&img.rgba[0..4], &[255, 255, 128, 255]);
        // Second get hits the cache and hands out the same allocation.
        let again = cache.get("firefox").expect("cached");
        assert!(Arc::ptr_eq(&img, &again));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn absolute_path_and_missing() {
        let mut cache = IconCache::with_dirs("hicolor", vec![]);
        let p = std::env::temp_dir().join(format!("leafy-icon-abs-{}.png", std::process::id()));
        std::fs::write(&p, tiny_png()).unwrap();
        let img = cache.get(p.to_str().unwrap()).expect("abs path decodes");
        assert_eq!(img.width, 8);
        let _ = std::fs::remove_file(&p);
        assert!(cache.get("definitely-not-a-real-icon-xyz").is_none());
        assert!(cache.get("").is_none());
    }

    #[test]
    fn clear_drops_cache() {
        let dir = theme_dir();
        let mut cache = IconCache::with_dirs("hicolor", vec![dir.clone()]);
        assert!(cache.get("firefox").is_some());
        cache.clear();
        assert_eq!(cache.heap_bytes(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn background_loader_delivers_and_memoises() {
        let dir = theme_dir();
        let mut cache = IconCache::with_dirs("hicolor", vec![dir.clone()]);
        cache.start_worker();
        // First request only schedules the load.
        assert!(cache.get("firefox").is_none());
        assert!(cache.loading());
        let mut arrived = false;
        for _ in 0..400 {
            if cache.poll() {
                arrived = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(arrived, "worker must deliver");
        let a = cache.get("firefox").expect("decoded");
        let b = cache.get("firefox").expect("memoised");
        // The same allocation is handed out every frame — no pixel copies.
        assert!(Arc::ptr_eq(&a, &b));
        // Misses are remembered too, so they are not re-resolved per frame.
        assert!(cache.get("no-such-icon-zzz").is_none());
        for _ in 0..400 {
            if cache.poll() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!cache.loading());
        assert!(cache.get("no-such-icon-zzz").is_none());
        assert!(!cache.loading(), "negative result must be cached");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_is_bounded() {
        let mut cache = IconCache::with_dirs("hicolor", vec![]);
        for i in 0..(MAX_ENTRIES + 50) {
            let _ = cache.get(&format!("missing-{i}"));
        }
        assert!(cache.cache.len() <= MAX_ENTRIES);
        assert!(cache.order.len() <= MAX_ENTRIES);
    }
}
