//! Gallery as a window (Glitter's glitter-gallery): photos and films from
//! the user's Pictures and Videos, newest first and grouped by month, and a
//! viewer that zooms, pans and swipes. Films play in mpv.
//!
//! Pictures are read by ImageMagick on two threads. The grid keeps square
//! 360 px thumbnails (cached on disk) of what is near the screen only; the
//! viewer keeps the open photo and its neighbours at screen size, and reads
//! the full picture when it is zoomed past that.

use leafy_core::spring::ease_out_cubic as ease;
use crate::app::{self, sym, App, Cursor, Cx, Ev, Key, Ui, BTN_LEFT};
use crate::ui::{self, glyph, BOLD, REGULAR};
use leafy_core::i18n::{counted, t};
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::png::{self, Image};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

const PHOTOS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "jxl"];
const FILMS: &[&str] = &["mp4", "mkv", "webm", "mov", "avi", "m4v"];
const MAX_ITEMS: usize = 10_000;
const THUMB: u32 = 360;
/// Longest side of a photo in the viewer, and of one that is zoomed into.
const SCREEN: u32 = 2560;
const LARGE: u32 = 8000;
const MAX_ZOOM: f32 = 10.0;
/// The viewer's buttons go away after this long without a pointer.
const CHROME_FOR: Duration = Duration::from_millis(2600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Photo,
    Film,
    /// A wallpaper's card of this size: a file, a film or an address.
    Card(u32, u32),
}

fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_lowercase();
    if PHOTOS.contains(&ext.as_str()) {
        Some(Kind::Photo)
    } else if FILMS.contains(&ext.as_str()) {
        Some(Kind::Film)
    } else {
        None
    }
}

#[derive(Clone, Debug)]
struct Item {
    path: PathBuf,
    kind: Kind,
    time: SystemTime,
}

/// Everything under `dirs` to show, newest first. A link to a folder
/// already seen is not listed twice.
fn scan(dirs: &[PathBuf], deep: bool) -> Vec<Item> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut todo: Vec<(PathBuf, usize)> = dirs.iter().rev().map(|d| (d.clone(), 0)).collect();
    while let Some((dir, depth)) = todo.pop() {
        if !std::fs::canonicalize(&dir).is_ok_and(|real| seen.insert(real)) {
            continue;
        }
        let Ok(read) = std::fs::read_dir(&dir) else { continue };
        for entry in read.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if meta.is_dir() {
                if deep && depth < 8 {
                    todo.push((path, depth + 1));
                }
            } else if let (true, Some(kind)) = (meta.is_file(), kind_of(&path)) {
                out.push(Item { kind, time: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), path });
            }
        }
    }
    out.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| a.path.cmp(&b.path)));
    out.truncate(MAX_ITEMS);
    out
}

// ---- reading pictures ----

/// A photo for the viewer.
pub(crate) struct Photo {
    image: Option<Arc<Image>>,
    /// The picture's own size, turned the right way up.
    size: (u32, u32),
    camera: String,
    side: u32,
}

pub(crate) enum Loaded {
    Thumb(PathBuf, Option<Arc<Image>>),
    Photo(PathBuf, Photo),
}

#[derive(Default)]
struct Queue {
    photos: Vec<(PathBuf, u32)>,
    thumbs: Vec<(PathBuf, Kind)>,
    /// Being read right now.
    busy: HashSet<PathBuf>,
}

/// Two reading threads. What to read is replaced on every frame, so
/// scrolling past a thousand photos does not queue a thousand.
pub(crate) struct Loader {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    pub(crate) rx: Receiver<Loaded>,
}

impl Loader {
    pub(crate) fn new() -> Loader {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Default::default();
        let (tx, rx) = channel();
        if !cfg!(test) {
            for _ in 0..2 {
                let (queue, tx) = (queue.clone(), tx.clone());
                std::thread::spawn(move || work(&queue, &tx));
            }
        }
        Loader { queue, rx }
    }

    /// Read these next, in place of what was still waiting.
    pub(crate) fn want(&self, photos: Vec<(PathBuf, u32)>, thumbs: Vec<(PathBuf, Kind)>) {
        let (lock, bell) = &*self.queue;
        let Ok(mut q) = lock.lock() else { return };
        let ring = !photos.is_empty() || !thumbs.is_empty();
        q.photos = photos;
        q.thumbs = thumbs;
        drop(q);
        if ring {
            bell.notify_all();
        }
    }

    pub(crate) fn working(&self) -> bool {
        self.queue.0.lock().is_ok_and(|q| !q.photos.is_empty() || !q.thumbs.is_empty() || !q.busy.is_empty())
    }
}

fn work(queue: &(Mutex<Queue>, Condvar), tx: &Sender<Loaded>) {
    let (lock, bell) = queue;
    loop {
        let Ok(mut q) = lock.lock() else { return };
        enum Next {
            Photo(PathBuf, u32),
            Thumb(PathBuf, Kind),
        }
        let next = loop {
            let q_ref = &mut *q;
            let busy = &q_ref.busy;
            q_ref.photos.retain(|(p, _)| !busy.contains(p));
            q_ref.thumbs.retain(|(p, _)| !busy.contains(p));
            if !q_ref.photos.is_empty() {
                let (p, side) = q_ref.photos.remove(0);
                break Next::Photo(p, side);
            }
            if !q_ref.thumbs.is_empty() {
                let (p, k) = q_ref.thumbs.remove(0);
                break Next::Thumb(p, k);
            }
            match bell.wait(q) {
                Ok(guard) => q = guard,
                Err(_) => return,
            }
        };
        let path = match &next {
            Next::Photo(p, _) | Next::Thumb(p, _) => p.clone(),
        };
        q.busy.insert(path.clone());
        drop(q);
        let done = match next {
            Next::Photo(p, side) => {
                let photo = read_photo(&p, side);
                Loaded::Photo(p, photo)
            }
            Next::Thumb(p, kind) => {
                let image = thumb(&p, kind).map(Arc::new);
                Loaded::Thumb(p, image)
            }
        };
        if tx.send(done).is_err() {
            return;
        }
        if let Ok(mut q) = lock.lock() {
            q.busy.remove(&path);
        }
    }
}

/// `magick` reading the file from its input: no file name can be taken for
/// an option, a format prefix or a pattern.
fn magick(path: &Path) -> Option<Command> {
    let file = std::fs::File::open(path).ok()?;
    let mut cmd = Command::new("magick");
    cmd.stdin(file).stderr(Stdio::null()).env("MAGICK_THREAD_LIMIT", "2");
    Some(cmd)
}

fn cache_file(path: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let meta = std::fs::metadata(path).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (path, meta.len(), meta.modified().ok()).hash(&mut h);
    Some(leafy_core::paths::cache_dir().join("gallery-2").join(format!("{:016x}.png", h.finish())))
}

/// Where the tiny picture of an address is kept.
pub fn web_card(url: &Path) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let url = url.to_str().filter(|p| p.starts_with("https://"))?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    Some(leafy_core::paths::cache_dir().join("walls").join(format!("{:016x}.png", h.finish())))
}

/// A wallpaper for its card: a tiny copy is kept in the cache, and what the
/// window gets is exactly the card's size, so painting it is a plain copy.
fn card(path: &Path, w: u32, h: u32) -> Option<Image> {
    const SMALL: (u32, u32) = (480, 300);
    let web = path.to_str().filter(|p| p.starts_with("https://"));
    let cache = match web_card(path) {
        Some(file) => file,
        None => leafy_core::paths::cache_dir().join("walls").join(cache_file(path)?.file_name()?),
    };
    let image = match std::fs::read(&cache).ok().and_then(|b| png::decode_png(&b)) {
        Some(image) => image,
        None => {
            let image = match web {
                Some(url) => {
                    // A few kilobytes from a resizer, never the picture itself.
                    let haven = url.strip_prefix("https://w.wallhaven.cc/full/").and_then(|p| p.split_once("/wallhaven-")).and_then(|(dir, f)| Some(format!("https://th.wallhaven.cc/lg/{dir}/{}.jpg", f.rsplit_once('.')?.0)));
                    let small = haven.unwrap_or_else(|| format!("https://wsrv.nl/?url={}&w={}&h={}&fit=cover&output=jpg&q=80", url.trim_start_matches("https://"), SMALL.0, SMALL.1));
                    let got = Command::new("curl").args(["-sfL", "--proto", "=https", "--max-time", "20", "--max-filesize", "2000000", "--"]).arg(&small).stderr(Stdio::null()).output().ok()?;
                    let mut child = Command::new("magick").args(["jpg:-", "-type", "TrueColorAlpha", "-depth", "8", "pam:-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
                    let mut stdin = child.stdin.take()?;
                    let feed = std::thread::spawn(move || std::io::Write::write_all(&mut stdin, &got.stdout));
                    let out = child.wait_with_output().ok()?;
                    let _ = feed.join();
                    parse_pam(&out.stdout)?
                }
                None => png::load_cover(path, SMALL.0, SMALL.1)?,
            };
            std::fs::create_dir_all(cache.parent()?).ok()?;
            let _ = leafy_core::fsio::save(&cache, &png::encode_png(image.width, image.height, &image.rgba));
            image
        }
    };
    Some(if (image.width, image.height) == (w, h) { image } else { png::resize_cover(&image, w, h) })
}

fn thumb(path: &Path, kind: Kind) -> Option<Image> {
    if let Kind::Card(w, h) = kind {
        return card(path, w, h);
    }
    let cache = cache_file(path)?;
    if let Some(image) = std::fs::read(&cache).ok().and_then(|b| png::decode_png(&b)) {
        return Some(image);
    }
    std::fs::create_dir_all(cache.parent()?).ok()?;
    let side = format!("{THUMB}x{THUMB}");
    let image = match kind {
        Kind::Photo => {
            let out = magick(path)?
                .args(["-define", &format!("jpeg:size={0}x{0}", THUMB * 2), "-[0]", "-auto-orient", "-thumbnail", &format!("{side}^")])
                .args(["-background", "none", "-gravity", "center", "-extent", &side, "-colorspace", "sRGB", "-type", "TrueColorAlpha", "-depth", "8", "pam:-"])
                .output()
                .ok()?;
            parse_pam(&out.stdout)?
        }
        Kind::Film => {
            let shot = cache.with_extension(format!("{}.film.png", std::process::id()));
            let quiet = |c: &mut Command| c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            let done = quiet(Command::new("ffmpegthumbnailer").args(["-s", "640", "-q", "8", "-i"]).arg(path).arg("-o").arg(&shot))
                || quiet(Command::new("ffmpeg").args(["-v", "error", "-y", "-i"]).arg(path).args(["-frames:v", "1", "-vf", "scale=640:-2"]).arg(&shot));
            let image = done.then(|| png::load_image(&shot)).flatten();
            let _ = std::fs::remove_file(&shot);
            png::resize_cover(&image?, THUMB, THUMB)
        }
        Kind::Card(..) => return None,
    };
    let _ = leafy_core::fsio::save(&cache, &png::encode_png(image.width, image.height, &image.rgba));
    Some(image)
}

fn read_photo(path: &Path, side: u32) -> Photo {
    let info = magick(path)
        .and_then(|mut c| c.args(["identify", "-ping", "-format", "%w|%h|%[EXIF:Orientation]|%[EXIF:Model]\n", "-[0]"]).output().ok())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let (size, camera) = parse_info(&info);
    let image = magick(path)
        .and_then(|mut c| {
            c.args(["-[0]", "-auto-orient", "-resize", &format!("{side}x{side}>"), "-colorspace", "sRGB", "-type", "TrueColorAlpha", "-depth", "8", "pam:-"]).output().ok()
        })
        .and_then(|o| parse_pam(&o.stdout))
        .map(Arc::new);
    let size = if size.0 > 0 { size } else { image.as_ref().map_or((0, 0), |i| (i.width, i.height)) };
    Photo { image, size, camera, side }
}

/// "width|height|orientation|camera"; a photo on its side swaps the first two.
fn parse_info(line: &str) -> ((u32, u32), String) {
    let mut f = line.lines().next().unwrap_or("").splitn(4, '|');
    let mut num = || f.next().and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
    let (w, h, turn) = (num(), num(), num());
    let camera = f.next().unwrap_or("").trim().to_string();
    (if (5..=8).contains(&turn) { (h, w) } else { (w, h) }, camera)
}

/// Netpbm's PAM, as ImageMagick writes it: a text header, then raw bytes.
fn parse_pam(data: &[u8]) -> Option<Image> {
    let mark = b"ENDHDR\n";
    let end = data.windows(mark.len()).take(512).position(|w| w == mark)?;
    let head = std::str::from_utf8(&data[..end]).ok()?;
    let field = |k: &str| head.lines().find_map(|l| l.strip_prefix(k)?.trim().parse::<usize>().ok());
    if !head.starts_with("P7") || field("MAXVAL ")? != 255 {
        return None;
    }
    let (w, h, depth) = (field("WIDTH ")?, field("HEIGHT ")?, field("DEPTH ")?);
    let raw = &data[end + mark.len()..];
    if w == 0 || h == 0 || !(1..=4).contains(&depth) || raw.len() < w.checked_mul(h)?.checked_mul(depth)? {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for px in raw[..w * h * depth].chunks_exact(depth) {
        rgba.extend_from_slice(&match *px {
            [r, g, b, a] => [r, g, b, a],
            [r, g, b] => [r, g, b, 255],
            [v, a] => [v, v, v, a],
            _ => [px[0], px[0], px[0], 255],
        });
    }
    Some(Image { width: w as u32, height: h as u32, rgba })
}

// ---- the grid ----

enum Row {
    /// A month's name.
    Head(String),
    /// Cells `first..first + n` of the shown list.
    Cells(usize, usize),
}

struct Grid {
    /// What it was made for: width, scale, columns' size, list version.
    key: (u32, u32, u32, u64),
    rows: Vec<(f32, Row)>,
    cell: f32,
    height: f32,
}

fn month_of(time: SystemTime) -> (i32, u32, String) {
    let secs = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let d = leafy_shell::datetime::DateTime::from_unix(secs);
    let name = leafy_core::i18n::month(leafy_core::i18n::current(), d.month, false, true);
    (d.year, d.month, format!("{name} {}", d.year))
}

fn make_grid(items: &[&Item], width: f32, scale: f32, want: f32) -> (Vec<(f32, Row)>, f32, f32) {
    let gap = 6.0 * scale;
    let cols = ((width + gap) / (want * scale + gap)).round().max(2.0);
    let cell = (width - gap * (cols - 1.0)) / cols;
    let cols = cols as usize;
    let mut rows = Vec::new();
    let mut y = 0.0;
    let mut i = 0;
    while i < items.len() {
        let (year, month, name) = month_of(items[i].time);
        let end = (i..items.len()).find(|j| { let m = month_of(items[*j].time); (m.0, m.1) != (year, month) }).unwrap_or(items.len());
        if i > 0 {
            y += 10.0 * scale;
        }
        rows.push((y, Row::Head(name)));
        y += 40.0 * scale;
        while i < end {
            let n = cols.min(end - i);
            rows.push((y, Row::Cells(i, n)));
            y += cell + gap;
            i += n;
        }
    }
    (rows, cell, y)
}

// ---- the viewer ----

struct View {
    /// Index in the shown list.
    at: usize,
    zoom: f32,
    pan: (f32, f32),
    zoom_to: f32,
    pan_to: (f32, f32),
    /// 0 the cell in the grid … 1 open.
    open: f32,
    closing: bool,
    from: Rect,
    /// How far the strip of photos is pushed aside (a swipe, or the way to
    /// the next photo), and down (a swipe that closes).
    shift: f32,
    drop: f32,
    drag: Option<Drag>,
    info: bool,
    /// Buttons shown: when the pointer last moved, and the eased mix.
    touched: Instant,
    chrome: f32,
    last_tap: Option<(Instant, f32, f32)>,
}

#[derive(Clone, Copy)]
struct Drag {
    start: (f32, f32),
    pan: (f32, f32),
    moved: bool,
}

/// Where a photo of `size` lies in `area` when it fits; small ones are not
/// blown up past twice their size.
fn fitted(area: Rect, size: (u32, u32), scale: f32) -> Rect {
    if size.0 == 0 || size.1 == 0 {
        let s = area.w.min(area.h) * 0.5;
        return Rect::new(area.x + (area.w - s) * 0.5, area.y + (area.h - s) * 0.5, s, s);
    }
    let k = (area.w / size.0 as f32).min(area.h / size.1 as f32).min(2.0 * scale.max(1.0));
    let (w, h) = (size.0 as f32 * k, size.1 as f32 * k);
    Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h)
}

/// Pan kept so the photo covers the window, or stays centred in it.
fn clamp_pan(pan: (f32, f32), fit: Rect, zoom: f32, area: Rect) -> (f32, f32) {
    let mx = ((fit.w * zoom - area.w) * 0.5).max(0.0);
    let my = ((fit.h * zoom - area.h) * 0.5).max(0.0);
    (pan.0.clamp(-mx, mx), pan.1.clamp(-my, my))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Btn {
    Back,
    Prev,
    Next,
    ZoomOut,
    ZoomIn,
    Wallpaper,
    Pointer,
    Info,
    Folder,
    Trash,
    Play,
    Undo,
    Filter(usize),
}

pub struct Gallery {
    mine: leafy_core::appset::Mine,
    dirs: Vec<PathBuf>,
    /// Only this folder, not the ones inside (a photo was opened from it).
    flat: bool,
    items: Vec<Item>,
    shown: Vec<usize>,
    version: u64,
    filter: usize,
    scan: Option<Receiver<Vec<Item>>>,
    scanned: bool,
    /// Folder times when last listed (a screenshot appears by itself).
    stamp: Vec<Option<SystemTime>>,
    last_look: Instant,
    open_at_start: Option<PathBuf>,
    grid: Grid,
    /// Wished cell size (Ctrl + wheel).
    cell: f32,
    scroll: f32,
    scroll_to: f32,
    thumbs: HashMap<PathBuf, (Option<Arc<Image>>, Instant)>,
    photos: HashMap<PathBuf, Photo>,
    loader: Loader,
    cells: Vec<(Rect, usize)>,
    pressed: Option<(usize, f32, f32)>,
    selected: Option<usize>,
    view: Option<View>,
    buttons: Vec<(Rect, Btn)>,
    armed: Option<Btn>,
    /// A message, since when, and what "Undo" would bring back.
    note: Option<(String, Instant, Option<PathBuf>)>,
    area: Rect,
    scale: f32,
}

impl Gallery {
    pub fn new(start: Option<PathBuf>) -> Gallery {
        let mut dirs = match std::env::var_os("LEAFY_GALLERY_DIR") {
            Some(d) => vec![PathBuf::from(d)],
            None => vec![leafy_core::paths::user_dir("PICTURES", "Pictures"), leafy_core::paths::user_dir("VIDEOS", "Videos")],
        };
        let mut flat = false;
        let mut open_at_start = None;
        let mut items = Vec::new();
        if let Some(p) = start {
            if p.is_dir() {
                dirs = vec![p];
            } else if let (Some(kind), Some(dir)) = (kind_of(&p), p.parent()) {
                // Show it at once; its neighbours follow with the listing.
                dirs = vec![dir.to_path_buf()];
                flat = true;
                let time = std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
                items.push(Item { path: p.clone(), kind, time });
                open_at_start = Some(p);
            }
        }
        let mine = crate::kit::mine();
        let mut g = Gallery {
            dirs,
            flat,
            items,
            shown: Vec::new(),
            version: 0,
            filter: 0,
            scan: None,
            scanned: false,
            stamp: Vec::new(),
            last_look: Instant::now(),
            open_at_start,
            grid: Grid { key: (0, 0, 0, 0), rows: Vec::new(), cell: 1.0, height: 0.0 },
            cell: mine.num("gallery_cell"),
            mine,
            scroll: 0.0,
            scroll_to: 0.0,
            thumbs: HashMap::new(),
            photos: HashMap::new(),
            loader: Loader::new(),
            cells: Vec::new(),
            pressed: None,
            selected: None,
            view: None,
            buttons: Vec::new(),
            armed: None,
            note: None,
            area: Rect::default(),
            scale: 1.0,
        };
        g.refilter();
        if let Some(p) = g.open_at_start.clone() {
            if let Some(at) = g.index_of(&p) {
                g.show(at, None);
            }
        }
        g.start_scan();
        g
    }

    /// Play a film file straight away: no window needed.
    pub fn plays(path: &Path) -> bool {
        if kind_of(path) != Some(Kind::Film) {
            return false;
        }
        play(path);
        true
    }

    fn start_scan(&mut self) {
        self.stamp = self.dir_stamps();
        let (dirs, deep) = (self.dirs.clone(), !self.flat);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan(&dirs, deep));
        });
        self.scan = Some(rx);
    }

    fn dir_stamps(&self) -> Vec<Option<SystemTime>> {
        // The folders of the newest photos too: screenshots go to a subfolder.
        let mut dirs: Vec<&Path> = self.dirs.iter().map(|d| d.as_path()).collect();
        for item in self.items.iter().take(200) {
            if let Some(d) = item.path.parent() {
                if !dirs.contains(&d) {
                    dirs.push(d);
                }
            }
        }
        dirs.iter().map(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok()).collect()
    }

    fn item(&self, at: usize) -> Option<&Item> {
        self.shown.get(at).and_then(|i| self.items.get(*i))
    }

    fn index_of(&self, path: &Path) -> Option<usize> {
        self.shown.iter().position(|i| self.items[*i].path == path)
    }

    /// Rebuild the shown list; the open photo and the selection stay on
    /// their files.
    fn refilter(&mut self) {
        let keep = |g: &Gallery, at: Option<usize>| at.and_then(|a| g.item(a)).map(|i| i.path.clone());
        let open = keep(self, self.view.as_ref().map(|v| v.at));
        let selected = keep(self, self.selected);
        self.apply_filter();
        self.selected = selected.and_then(|p| self.index_of(&p));
        if let Some(p) = open {
            match self.index_of(&p) {
                Some(at) => self.view.as_mut().expect("open").at = at,
                None => self.view = None,
            }
        }
    }

    fn apply_filter(&mut self) {
        self.shown = (0..self.items.len())
            .filter(|i| match self.filter {
                1 => self.items[*i].kind == Kind::Photo,
                2 => self.items[*i].kind == Kind::Film,
                _ => true,
            })
            .collect();
        self.version += 1;
    }

    fn list(&mut self, items: Vec<Item>) {
        let open = self.view.as_ref().and_then(|v| self.item(v.at)).map(|i| i.path.clone());
        let selected = self.selected.and_then(|s| self.item(s)).map(|i| i.path.clone());
        self.items = items;
        self.scanned = true;
        self.apply_filter();
        self.selected = selected.and_then(|p| self.index_of(&p));
        if let Some(p) = open {
            match self.index_of(&p) {
                Some(at) => self.view.as_mut().expect("open").at = at,
                None => self.view = None,
            }
        }
    }

    // ---- actions ----

    fn activate(&mut self, at: usize, from: Option<Rect>) {
        self.selected = Some(at);
        match self.item(at).map(|i| (i.kind, i.path.clone())) {
            Some((Kind::Film, path)) => {
                play(&path);
                self.say(t("Playing in mpv").to_string(), None);
            }
            Some(_) => self.show(at, from),
            None => {}
        }
    }

    fn show(&mut self, at: usize, from: Option<Rect>) {
        self.view = Some(View {
            at,
            zoom: 1.0,
            pan: (0.0, 0.0),
            zoom_to: 1.0,
            pan_to: (0.0, 0.0),
            open: if from.is_some() { 0.0 } else { 1.0 },
            closing: false,
            from: from.unwrap_or_default(),
            shift: 0.0,
            drop: 0.0,
            drag: None,
            info: false,
            touched: Instant::now(),
            chrome: 0.0,
            last_tap: None,
        });
    }

    fn close_view(&mut self) {
        let Some(at) = self.view.as_ref().map(|v| v.at) else { return };
        self.selected = Some(at);
        self.reveal(at, true);
        let to = self.cell_rect(at);
        let v = self.view.as_mut().expect("open");
        v.closing = true;
        v.from = to.unwrap_or_else(|| Rect::new(self.area.x + self.area.w * 0.4, self.area.y + self.area.h * 0.4, self.area.w * 0.2, self.area.h * 0.2));
    }

    fn step(&mut self, by: i32) {
        let n = self.shown.len() as i32;
        let w = self.area.w;
        if let Some(v) = &mut self.view {
            let next = v.at as i32 + by;
            if next < 0 || next >= n {
                return;
            }
            v.at = next as usize;
            v.shift += by as f32 * w;
            (v.zoom, v.zoom_to, v.pan, v.pan_to) = (1.0, 1.0, (0.0, 0.0), (0.0, 0.0));
        }
    }

    fn photo_size(&self, at: usize) -> (u32, u32) {
        let Some(item) = self.item(at) else { return (0, 0) };
        if let Some(p) = self.photos.get(&item.path) {
            return p.size;
        }
        // The thumbnail is a square: a stand-in until the photo is read.
        (0, 0)
    }

    /// Zoom by `k` with what is under (`x`, `y`) staying there.
    fn zoom_at(&mut self, k: f32, x: f32, y: f32) {
        let area = self.area;
        let fit = self.view.as_ref().map(|v| fitted(area, self.photo_size(v.at), self.scale));
        let (Some(v), Some(fit)) = (&mut self.view, fit) else { return };
        let to = (v.zoom_to * k).clamp(1.0, MAX_ZOOM);
        let p = (x - (area.x + area.w * 0.5), y - (area.y + area.h * 0.5));
        let r = to / v.zoom_to;
        let pan = (p.0 - (p.0 - v.pan_to.0) * r, p.1 - (p.1 - v.pan_to.1) * r);
        v.zoom_to = to;
        v.pan_to = clamp_pan(pan, fit, to, area);
    }

    fn say(&mut self, text: String, undo: Option<PathBuf>) {
        self.note = Some((text, Instant::now(), undo));
    }

    fn trash_open(&mut self) {
        let Some((at, item)) = self.view.as_ref().map(|v| v.at).or(self.selected).and_then(|at| Some((at, self.item(at)?.clone()))) else { return };
        match leafy_core::fsio::trash(&item.path) {
            Ok(bin) => {
                self.say(t("Moved to Trash").to_string(), Some(bin));
                self.items.retain(|i| i.path != item.path);
                self.apply_filter();
                let last = self.shown.len().checked_sub(1);
                self.selected = last.map(|l| at.min(l));
                match (last, &mut self.view) {
                    (Some(l), Some(v)) => {
                        v.at = at.min(l);
                        (v.zoom, v.zoom_to, v.pan, v.pan_to) = (1.0, 1.0, (0.0, 0.0), (0.0, 0.0));
                    }
                    _ => self.view = None,
                }
            }
            Err(e) => self.say(format!("{}: {e}", t("Could not move to Trash")), None),
        }
    }

    fn set_config(&mut self, change: impl FnOnce(&mut leafy_core::config::Config, String), done: &str) {
        let Some(path) = self.view.as_ref().and_then(|v| self.item(v.at)).map(|i| i.path.to_string_lossy().into_owned()) else { return };
        let file = leafy_core::paths::config_file();
        // A config that cannot be read must not be replaced by the defaults.
        let saved = leafy_core::config::Config::load(&file).is_ok_and(|mut config| {
            change(&mut config, path);
            config.save(&file).is_ok()
        });
        if saved {
            app::session_request("reload");
            self.say(t(done).to_string(), None);
        } else {
            self.say(t("Could not change the settings").to_string(), None);
        }
    }

    fn run(&mut self, btn: Btn) {
        let mid = (self.area.x + self.area.w * 0.5, self.area.y + self.area.h * 0.5);
        match btn {
            Btn::Back => self.close_view(),
            Btn::Prev => self.step(-1),
            Btn::Next => self.step(1),
            Btn::ZoomIn => self.zoom_at(1.6, mid.0, mid.1),
            Btn::ZoomOut => self.zoom_at(1.0 / 1.6, mid.0, mid.1),
            Btn::Wallpaper => self.set_config(|c, p| c.wallpaper_image = p, "Wallpaper set"),
            Btn::Pointer => self.set_config(
                |c, p| {
                    c.cursor_image = p;
                    c.cursor_system = false;
                },
                "Pointer set",
            ),
            Btn::Info => {
                if let Some(v) = &mut self.view {
                    v.info = !v.info;
                }
            }
            Btn::Folder => {
                if let (Some(dir), Ok(exe)) = (self.view.as_ref().and_then(|v| self.item(v.at)).and_then(|i| i.path.parent()), std::env::current_exe()) {
                    app::spawn(&format!("{} files {}", quote(&exe), quote(dir)));
                }
            }
            Btn::Trash => self.trash_open(),
            Btn::Play => {
                if let Some(item) = self.view.as_ref().and_then(|v| self.item(v.at)) {
                    play(&item.path);
                }
            }
            Btn::Undo => {
                if let Some((_, _, Some(bin))) = self.note.take() {
                    match leafy_core::fsio::restore(&bin) {
                        Ok(_) => self.start_scan(),
                        Err(e) => self.say(format!("{}: {e}", t("Could not restore")), None),
                    }
                }
            }
            Btn::Filter(i) => {
                self.filter = i;
                self.refilter();
                (self.scroll, self.scroll_to) = (0.0, 0.0);
            }
        }
    }

    // ---- grid geometry ----

    fn grid_area(&self) -> Rect {
        let s = self.scale;
        let (pad, top) = (16.0 * s, 72.0 * s);
        Rect::new(self.area.x + pad, self.area.y + top, self.area.w - pad * 2.0 - 8.0 * s, self.area.h - top)
    }

    fn regrid(&mut self) {
        let area = self.grid_area();
        let key = (area.w.to_bits(), self.scale.to_bits(), self.cell.to_bits(), self.version);
        if self.grid.key == key {
            return;
        }
        let items: Vec<&Item> = self.shown.iter().map(|i| &self.items[*i]).collect();
        let (rows, cell, height) = make_grid(&items, area.w, self.scale, self.cell);
        self.grid = Grid { key, rows, cell, height };
        self.scroll_to = self.scroll_to.clamp(0.0, self.max_scroll());
        self.scroll = self.scroll.clamp(0.0, self.max_scroll());
    }

    fn max_scroll(&self) -> f32 {
        (self.grid.height + 12.0 * self.scale - self.grid_area().h).max(0.0)
    }

    fn cell_rect(&self, at: usize) -> Option<Rect> {
        let area = self.grid_area();
        self.grid.rows.iter().find_map(|(y, row)| match row {
            Row::Cells(first, n) if (*first..first + n).contains(&at) => {
                let c = self.grid.cell;
                Some(Rect::new(area.x + (at - first) as f32 * (c + 6.0 * self.scale), area.y + y - self.scroll, c, c))
            }
            _ => None,
        })
    }

    fn reveal(&mut self, at: usize, now: bool) {
        self.regrid();
        let area = self.grid_area();
        let Some(r) = self.cell_rect(at) else { return };
        let y = r.y - area.y + self.scroll;
        let pad = 44.0 * self.scale;
        if y - pad < self.scroll_to {
            self.scroll_to = y - pad;
        } else if y + r.h + pad * 0.4 > self.scroll_to + area.h {
            self.scroll_to = y + r.h + pad * 0.4 - area.h;
        }
        self.scroll_to = self.scroll_to.clamp(0.0, self.max_scroll());
        if now {
            self.scroll = self.scroll_to;
        }
    }

    /// Arrow keys: up and down keep the column across months.
    fn move_selected(&mut self, dx: i32, dy: i32) {
        if self.shown.is_empty() {
            return;
        }
        let Some(at) = self.selected else {
            self.selected = Some(0);
            self.reveal(0, false);
            return;
        };
        let mut next = (at as i32 + dx).clamp(0, self.shown.len() as i32 - 1) as usize;
        if dy != 0 {
            let rows: Vec<(usize, usize)> = self.grid.rows.iter().filter_map(|(_, r)| if let Row::Cells(f, n) = r { Some((*f, *n)) } else { None }).collect();
            if let Some(i) = rows.iter().position(|(f, n)| (*f..f + n).contains(&at)) {
                let j = (i as i32 + dy).clamp(0, rows.len() as i32 - 1) as usize;
                if j != i {
                    next = rows[j].0 + (at - rows[i].0).min(rows[j].1 - 1);
                }
            }
        }
        self.selected = Some(next);
        self.reveal(next, false);
    }

    // ---- painting ----

    fn paint_grid(&mut self, ui: &mut Ui, thumbs: &mut Vec<(PathBuf, Kind)>) {
        let s = ui.scale;
        let theme = ui.theme;
        let r = &theme.roles;
        self.regrid();
        let area = self.grid_area();
        self.cells.clear();
        let start = ui.scene.cmds.len();
        let view_from = self.view.as_ref().filter(|v| v.open < 0.999 || v.closing).map(|v| v.at);
        let mut kept: Vec<PathBuf> = Vec::new();
        let mut ahead: Vec<(PathBuf, Kind)> = Vec::new();
        for (y, row) in &self.grid.rows {
            let y = area.y + y - self.scroll;
            // A screen more on each side is read ahead.
            if y > area.bottom() + area.h || y + self.grid.cell.max(40.0 * s) < area.y - area.h {
                continue;
            }
            let on_screen = y < area.bottom() && y + self.grid.cell.max(40.0 * s) > area.y;
            match row {
                Row::Head(name) if on_screen => {
                    ui::label(ui, name, BOLD, 15.0, area.x + 4.0 * s, y + 22.0 * s, r.on_surface, area);
                }
                Row::Head(_) => {}
                Row::Cells(first, n) => {
                    for at in *first..first + n {
                        let item = &self.items[self.shown[at]];
                        kept.push(item.path.clone());
                        let got = self.thumbs.get(&item.path);
                        if got.is_none() {
                            let want = (item.path.clone(), item.kind);
                            if on_screen {
                                thumbs.push(want);
                            } else {
                                ahead.push(want);
                            }
                        }
                        if !on_screen {
                            continue;
                        }
                        let c = self.grid.cell;
                        let cell = Rect::new(area.x + (at - first) as f32 * (c + 6.0 * s), y, c, c);
                        self.cells.push((cell, at));
                        if view_from == Some(at) {
                            continue;
                        }
                        let hit = area.contains(ui.hover.map_or(-1.0, |h| h.0), ui.hover.map_or(-1.0, |h| h.1));
                        let id = format!("cell{at}");
                        let hov = if hit { ui.hover_mix(&id, cell) } else { ui.fx.mix(&id, 0.0) };
                        let held = ui.pressed && self.pressed.is_some_and(|p| p.0 == at);
                        let k = ui.fx.spring(&id, if held { 0.95 } else { 1.0 });
                        let d = ui::scaled(cell, k);
                        let radius = (20.0 - 7.0 * hov) * s;
                        if self.selected == Some(at) && self.view.is_none() {
                            let o = 3.0 * s;
                            ui.scene.push_solid(Rect::new(d.x - o, d.y - o, d.w + o * 2.0, d.h + o * 2.0), radius + o, r.primary);
                        }
                        // Under a loaded picture the card would only fringe its corners.
                        if !got.is_some_and(|(i, since)| i.is_some() && since.elapsed().as_secs_f32() > 0.18) {
                            ui.scene.push_solid(d, radius, r.container_low.with_alpha(0.6));
                        }
                        match got {
                            Some((Some(image), since)) => {
                                let from = ui.scene.cmds.len();
                                ui.scene.push_image(d, radius, image.clone());
                                ui.scene.fade_from(from, (since.elapsed().as_secs_f32() / 0.18).min(1.0));
                            }
                            Some((None, _)) => ui::icon(ui, d, if item.kind == Kind::Film { glyph::FILM_STRIP } else { glyph::IMAGE }, 30.0, r.on_surface_variant),
                            None => {}
                        }
                        if item.kind == Kind::Film {
                            let b = ui::scaled(Rect::new(d.x + d.w * 0.5 - 22.0 * s, d.y + d.h * 0.5 - 22.0 * s, 44.0 * s, 44.0 * s), 1.0 + 0.08 * hov);
                            leafy_shell::pane(ui.scene, ui.theme, b, leafy_render::Corners::uniform(b.h * 0.5), r.surface.with_alpha(0.72));
                            ui::icon(ui, b, glyph::PLAY, 18.0, r.on_surface);
                        }
                    }
                }
            }
        }
        ui.scene.clip_from(start, area);
        thumbs.append(&mut ahead);
        // Thumbnails far away go; 0.5 MB each.
        if self.thumbs.len() > kept.len() + 60 {
            let kept: HashSet<PathBuf> = kept.into_iter().collect();
            self.thumbs.retain(|p, _| kept.contains(p));
        }

        // Header: the filter, and how many there are.
        let bar = Rect::new(area.x, self.area.y + 14.0 * s, (420.0 * s).min(area.w), 44.0 * s);
        let labels = [(t("All"), glyph::SQUARES_FOUR), (t("Photos"), glyph::IMAGE), (t("Films"), glyph::FILM_STRIP)];
        for (i, seg) in ui::segmented(ui, "filter", bar, &labels, self.filter).into_iter().enumerate() {
            if self.view.is_none() {
                self.buttons.push((seg, Btn::Filter(i)));
            }
        }
        let count = counted(self.shown.len(), ["item", "items"], ["element", "elementy", "elementów"]);
        let w = ui.text.measure(&count, REGULAR, 13.0 * s);
        if bar.right() + w + 20.0 * s < area.right() && !self.shown.is_empty() {
            ui::label(ui, &count, REGULAR, 13.0, area.right() - w, bar.y + bar.h * 0.5, r.on_surface_variant, self.area);
        }

        if self.shown.is_empty() {
            let (title, hint) = if self.scanned {
                (t("Nothing here yet"), self.dirs.iter().map(|d| tilde(d)).collect::<Vec<_>>().join(", "))
            } else {
                (t("Looking for pictures…"), String::new())
            };
            let mid = area.y + area.h * 0.42;
            ui::icon(ui, Rect::new(area.x, mid - 80.0 * s, area.w, 60.0 * s), glyph::IMAGES, 48.0, r.on_surface_variant);
            ui::label_centered(ui, title, BOLD, 17.0, Rect::new(area.x, mid, area.w, 24.0 * s), r.on_surface);
            ui::label_centered(ui, &hint, REGULAR, 13.0, Rect::new(area.x, mid + 26.0 * s, area.w, 22.0 * s), r.on_surface_variant);
        }

        let max = self.max_scroll();
        if max > 0.0 {
            let track = Rect::new(self.area.right() - 9.0 * s, area.y, 4.0 * s, area.h - 14.0 * s);
            let h = (track.h * area.h / (area.h + max)).max(36.0 * s);
            let y = track.y + (track.h - h) * (self.scroll / max);
            ui.scene.push_solid(Rect::new(track.x, y, track.w, h), track.w * 0.5, r.on_surface_variant.with_alpha(0.45));
        }
    }

    fn paint_view(&mut self, ui: &mut Ui, wanted: &mut Vec<(PathBuf, u32)>) {
        let s = ui.scale;
        let r = &ui.theme.roles;
        let area = self.area;
        let Some(v) = &self.view else { return };
        let open = ease(v.open);
        let fall = (v.drop / area.h).clamp(0.0, 1.0);
        let base = if r.surface.g < 128 { Color::rgb(8, 8, 12) } else { r.surface };
        ui.scene.push_solid(area, 0.0, base.with_alpha(0.93 * open * (1.0 - fall)));

        let at = v.at;
        for k in [0i32, -1, 1] {
            let i = at as i32 + k;
            let shift = v.shift + k as f32 * area.w;
            if i < 0 || i as usize >= self.shown.len() {
                continue;
            }
            let item = &self.items[self.shown[i as usize]];
            let photo = self.photos.get(&item.path);
            // The photo itself first, then the neighbours a swipe shows next.
            if item.kind == Kind::Photo {
                let sharp = photo.and_then(|p| p.image.as_ref()).map_or(0, |i| i.width.max(i.height));
                let full = photo.map_or(0, |p| p.size.0.max(p.size.1));
                if photo.is_none() {
                    wanted.push((item.path.clone(), SCREEN));
                } else if k == 0 && v.zoom_to > 1.0 && sharp > 0 && sharp < full && photo.is_some_and(|p| p.side < LARGE) {
                    let fit = fitted(area, photo.map_or((0, 0), |p| p.size), s);
                    if fit.w.max(fit.h) * v.zoom_to > sharp as f32 * 1.05 {
                        wanted.push((item.path.clone(), LARGE));
                    }
                }
            }
            if shift.abs() >= area.w || (k != 0 && open < 0.999) {
                continue;
            }
            let size = photo.map_or((0, 0), |p| p.size);
            let mut d = fitted(area, size, s);
            if k == 0 {
                d = ui::scaled(d, v.zoom * (1.0 - 0.25 * fall));
                d.x += v.pan.0;
                d.y += v.pan.1 + v.drop;
            }
            d.x += shift;
            let image = photo.and_then(|p| p.image.clone()).or_else(|| self.thumbs.get(&item.path).and_then(|t| t.0.clone()));
            if k == 0 && open < 0.999 {
                d = mix_rect(v.from, d, open);
            }
            let radius = if k == 0 { 20.0 * s * (1.0 - open).max(fall.min(0.1) * 10.0) } else { 0.0 };
            match image {
                Some(image) => {
                    ui.scene.push_image(d, radius, image);
                }
                None if photo.is_some() => ui::icon(ui, d, glyph::IMAGE, 64.0, r.on_surface_variant),
                None => {}
            }
            if item.kind == Kind::Film {
                let b = Rect::new(d.x + d.w * 0.5 - 36.0 * s, d.y + d.h * 0.5 - 36.0 * s, 72.0 * s, 72.0 * s);
                let b = ui::pill_button(ui, "play-film", b, None, "", true);
                ui::icon(ui, b, glyph::PLAY, 28.0, r.on_primary);
                if k == 0 {
                    self.buttons.push((b, Btn::Play));
                }
            }
        }
        // Drop photos no longer near.
        let near: Vec<&Path> = (at.saturating_sub(1)..=at + 1).filter_map(|i| self.item(i)).map(|i| i.path.as_path()).collect();
        let gone: Vec<PathBuf> = self.photos.keys().filter(|p| !near.contains(&p.as_path())).cloned().collect();
        for p in gone {
            self.photos.remove(&p);
        }

        let Some(v) = &self.view else { return };
        let mix = v.chrome * open * (1.0 - fall * 4.0).max(0.0);
        if mix < 0.01 {
            return;
        }
        let Some(item) = self.item(at).cloned() else { return };
        let start = ui.scene.cmds.len();
        let mut buttons: Vec<(Rect, Btn)> = Vec::new();
        let film = item.kind == Kind::Film;
        let panel = r.container.with_alpha(0.88);
        let (pad, b, gap) = (16.0 * s, 44.0 * s, 6.0 * s);

        // Top: back, and the name.
        let back = Rect::new(area.x + pad, area.y + pad, b, b);
        ui::pane(ui.scene, ui.theme, back, leafy_render::Corners::uniform(b * 0.5), panel);
        ui::icon_button(ui, "back", back, glyph::ARROW_LEFT, false, true);
        buttons.push((back, Btn::Back));
        let name = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let place = format!("{} / {}", at + 1, self.shown.len());
        let pw = ui.text.measure(&place, REGULAR, 13.0 * s);
        let room = area.right() - pad - (back.right() + 10.0 * s) - 32.0 * s - 14.0 * s - pw;
        let name = ui::fit(ui, &name, BOLD, 14.0, room.min(420.0 * s));
        let nw = ui.text.measure(&name, BOLD, 14.0 * s);
        let pill = Rect::new(back.right() + 10.0 * s, back.y, nw + pw + 14.0 * s + 32.0 * s, b);
        ui::pane(ui.scene, ui.theme, pill, leafy_render::Corners::uniform(b * 0.5), panel);
        ui::label(ui, &name, BOLD, 14.0, pill.x + 16.0 * s, pill.y + b * 0.5, r.on_surface, pill);
        ui::label(ui, &place, REGULAR, 13.0, pill.x + 16.0 * s + nw + 14.0 * s, pill.y + b * 0.5, r.on_surface_variant, pill);

        // Sides: the neighbours.
        for (btn, on, x, ch) in [
            (Btn::Prev, at > 0, area.x + pad, glyph::CARET_LEFT),
            (Btn::Next, at + 1 < self.shown.len(), area.right() - pad - b, glyph::CARET_RIGHT),
        ] {
            if on {
                let q = Rect::new(x, area.y + (area.h - 64.0 * s) * 0.5, b, 64.0 * s);
                ui::pane(ui.scene, ui.theme, q, leafy_render::Corners::uniform(b * 0.5), panel);
                let lit = ui.hover_mix(&format!("{btn:?}"), q);
                ui.scene.push_solid(q, b * 0.5, r.on_surface.with_alpha(0.1 * lit));
                ui::icon(ui, q, ch, 20.0, r.on_surface);
                buttons.push((q, btn));
            }
        }

        // Bottom: a floating toolbar.
        let png = item.path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let mut tools: Vec<(Btn, char, bool)> = Vec::new();
        if !film {
            tools.push((Btn::ZoomOut, glyph::ZOOM_OUT, false));
            tools.push((Btn::ZoomIn, glyph::ZOOM_IN, false));
            tools.push((Btn::Info, glyph::INFO, v.info));
        }
        if png {
            tools.push((Btn::Pointer, glyph::CURSOR, false));
        }
        tools.push((Btn::Folder, glyph::FOLDER, false));
        tools.push((Btn::Trash, glyph::TRASH, false));
        let wall = t("Set as wallpaper");
        let full_w = ui.text.measure(wall, BOLD, 14.0 * s) + 62.0 * s;
        let tools_w = tools.len() as f32 * (b + gap) - gap;
        let roomy = !film && tools_w + full_w + gap + pad * 3.0 < area.w;
        let wall_w = if film { 0.0 } else if roomy { full_w + gap } else { b + gap };
        let w = tools_w + wall_w + 16.0 * s;
        let bar = Rect::new(area.x + (area.w - w) * 0.5, area.bottom() - pad - b - 16.0 * s, w, b + 16.0 * s);
        ui.scene.push_shadow_off(bar, 3.0 * s, bar.h * 0.5, Color::rgba(0, 0, 0, 90), 14.0 * s);
        ui::pane(ui.scene, ui.theme, bar, leafy_render::Corners::uniform(bar.h * 0.5), panel);
        let mut x = bar.x + 8.0 * s;
        if !film {
            let q = Rect::new(x, bar.y + 8.0 * s, wall_w - gap, b);
            if roomy {
                ui::pill_button(ui, "wall", q, Some(glyph::MONITOR), wall, true);
            } else {
                ui::icon_button(ui, "wall", q, glyph::MONITOR, false, true);
            }
            buttons.push((q, Btn::Wallpaper));
            x += wall_w;
        }
        for (btn, ch, on) in tools {
            let q = Rect::new(x, bar.y + 8.0 * s, b, b);
            ui::icon_button(ui, &format!("{btn:?}"), q, ch, on, true);
            buttons.push((q, btn));
            x += b + gap;
        }

        if v.info && !film {
            let photo = self.photos.get(&item.path);
            let meta = std::fs::metadata(&item.path).ok();
            let secs = item.time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
            let mut rows = Vec::new();
            if let Some(p) = photo.filter(|p| p.size.0 > 0) {
                rows.push((t("Size"), format!("{} × {}", p.size.0, p.size.1)));
            }
            if let Some(m) = meta {
                rows.push((t("File"), leafy_apps::files::fmt_size(m.len())));
            }
            rows.push((t("Modified"), leafy_shell::datetime::DateTime::from_unix(secs).format("%d.%m.%Y %H:%M")));
            if let Some(p) = photo.filter(|p| !p.camera.is_empty()) {
                rows.push((t("Camera"), p.camera.clone()));
            }
            rows.push((t("Folder"), item.path.parent().map(tilde).unwrap_or_default()));
            let (cw, rh) = ((340.0 * s).min(area.w - pad * 2.0), 46.0 * s);
            let ch = rows.len() as f32 * (rh + 2.0 * s) - 2.0 * s;
            let card = Rect::new(area.x + (area.w - cw) * 0.5, bar.y - 12.0 * s - ch, cw, ch);
            let n = rows.len();
            for (i, (k, val)) in rows.into_iter().enumerate() {
                let q = Rect::new(card.x, card.y + i as f32 * (rh + 2.0 * s), cw, rh);
                ui::pane(ui.scene, ui.theme, q, ui::row_corners(i, n, 18.0 * s, 5.0 * s), r.container.with_alpha(0.94));
                let kw = ui.text.measure(k, REGULAR, 13.0 * s);
                ui::label(ui, k, REGULAR, 13.0, q.x + 16.0 * s, q.y + rh * 0.5, r.on_surface_variant, q);
                let val = ui::fit(ui, &val, BOLD, 14.0, cw - kw - 48.0 * s);
                let vw = ui.text.measure(&val, BOLD, 14.0 * s);
                ui::label(ui, &val, BOLD, 14.0, q.right() - 16.0 * s - vw, q.y + rh * 0.5, r.on_surface, q);
            }
        }
        ui.scene.fade_from(start, mix);
        if mix > 0.5 {
            // Before the film's own play button: these lie on top of it.
            buttons.append(&mut self.buttons);
            self.buttons = buttons;
        }
    }

    fn paint_note(&mut self, ui: &mut Ui) {
        let Some((text, since, undo)) = self.note.clone() else { return };
        let s = ui.scale;
        let age = since.elapsed().as_secs_f32();
        let mix = ease((age / 0.2).min(1.0)) * ((NOTE_FOR - age) / 0.25).clamp(0.0, 1.0);
        let r = &ui.theme.roles;
        let label = t("Undo");
        let uw = if undo.is_some() { ui.text.measure(label, BOLD, 14.0 * s) + 32.0 * s } else { 0.0 };
        let text = ui::fit(ui, &text, REGULAR, 14.0, self.area.w - uw - 80.0 * s);
        let w = ui.text.measure(&text, REGULAR, 14.0 * s) + 36.0 * s + uw;
        let y = if self.view.is_some() { self.area.y + 76.0 * s } else { self.area.bottom() - 64.0 * s };
        let pill = Rect::new(self.area.x + (self.area.w - w) * 0.5, y + (1.0 - mix) * 12.0 * s, w, 44.0 * s);
        let start = ui.scene.cmds.len();
        ui.scene.push_shadow_off(pill, 2.0 * s, 22.0 * s, Color::rgba(0, 0, 0, 80), 12.0 * s);
        ui::pane(ui.scene, ui.theme, pill, leafy_render::Corners::uniform(22.0 * s), r.container_highest);
        ui::label(ui, &text, REGULAR, 14.0, pill.x + 18.0 * s, pill.y + pill.h * 0.5, r.on_surface, pill);
        if undo.is_some() {
            let q = Rect::new(pill.right() - uw - 4.0 * s, pill.y + 4.0 * s, uw, 36.0 * s);
            ui::pill_button(ui, "undo", q, None, label, true);
            self.buttons.insert(0, (q, Btn::Undo));
        }
        ui.scene.fade_from(start, mix);
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        let mid = (self.area.x + self.area.w * 0.5, self.area.y + self.area.h * 0.5);
        if self.view.as_ref().is_some_and(|v| !v.closing) {
            match k.sym {
                sym::ESCAPE | sym::BACKSPACE => self.close_view(),
                sym::LEFT => self.step(-1),
                sym::RIGHT => self.step(1),
                sym::DELETE => self.trash_open(),
                sym::RETURN | sym::KP_ENTER => self.run(Btn::Play),
                sym::HOME => {
                    let by = -(self.view.as_ref().map_or(0, |v| v.at as i32));
                    self.step(by);
                }
                _ => match k.text.as_str() {
                    " " => self.step(1),
                    "+" | "=" => self.zoom_at(1.6, mid.0, mid.1),
                    "-" => self.zoom_at(1.0 / 1.6, mid.0, mid.1),
                    "0" => self.zoom_at(0.0001, mid.0, mid.1),
                    "i" => self.run(Btn::Info),
                    _ => return,
                },
            }
            cx.redraw();
            return;
        }
        let page = (self.grid_area().h / (self.grid.cell + 6.0 * self.scale)).floor().max(1.0) as i32;
        match k.sym {
            sym::LEFT => self.move_selected(-1, 0),
            sym::RIGHT => self.move_selected(1, 0),
            sym::UP => self.move_selected(0, -1),
            sym::DOWN => self.move_selected(0, 1),
            sym::PAGE_UP => self.move_selected(0, -page),
            sym::PAGE_DOWN => self.move_selected(0, page),
            sym::HOME => self.move_selected(-(MAX_ITEMS as i32), 0),
            sym::END => self.move_selected(MAX_ITEMS as i32, 0),
            sym::DELETE => self.trash_open(),
            sym::ESCAPE => self.selected = None,
            sym::RETURN | sym::KP_ENTER => {
                if let Some(at) = self.selected {
                    let from = self.cell_rect(at);
                    self.activate(at, from);
                }
            }
            _ => return,
        }
        cx.redraw();
    }

    fn button_at(&self, x: f32, y: f32) -> Option<Btn> {
        self.buttons.iter().find(|(r, _)| r.contains(x, y)).map(|(_, b)| *b)
    }

    fn release_photo(&mut self, x: f32, y: f32) {
        let (area, s) = (self.area, self.scale);
        let Some(v) = &mut self.view else { return };
        let Some(drag) = v.drag.take() else { return };
        if drag.moved {
            if v.zoom_to <= 1.001 {
                let (dx, dy) = (x - drag.start.0, y - drag.start.1);
                if v.drop > 110.0 * s && dy > dx.abs() {
                    self.close_view();
                } else if dx.abs() > (area.w * 0.18).min(140.0 * s) {
                    self.step(if dx < 0.0 { 1 } else { -1 });
                }
            }
            return;
        }
        // A tap shows or hides the buttons, a second one zooms.
        let now = Instant::now();
        let double = v.last_tap.is_some_and(|(at, tx, ty)| now - at < Duration::from_millis(350) && (tx - x).hypot(ty - y) < 40.0 * s);
        if double {
            v.last_tap = None;
            let k = if v.zoom_to > 1.01 { 0.0001 } else { 2.5 };
            self.zoom_at(k, x, y);
        } else {
            v.last_tap = Some((now, x, y));
        }
    }
}

const NOTE_FOR: f32 = 5.0;

fn mix_rect(a: Rect, b: Rect, k: f32) -> Rect {
    let m = |a: f32, b: f32| a + (b - a) * k;
    Rect::new(m(a.x, b.x), m(a.y, b.y), m(a.w, b.w), m(a.h, b.h))
}

fn tilde(p: &Path) -> String {
    match p.strip_prefix(leafy_core::paths::home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => p.display().to_string(),
    }
}

fn quote(p: &Path) -> String {
    leafy_core::proc::quote(&p.display().to_string())
}

fn play(path: &Path) {
    app::spawn(&format!("mpv --force-window=yes --osc=yes --keep-open=no -- {}", quote(path)));
}

impl App for Gallery {
    fn app_id(&self) -> &'static str {
        "leafy-gallery"
    }

    fn title(&self) -> String {
        self.view
            .as_ref()
            .and_then(|v| self.item(v.at))
            .and_then(|i| i.path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| t("Gallery").to_string())
    }

    fn size(&self) -> (u32, u32) {
        (1100, 720)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.area = area;
        self.scale = ui.scale;
        self.buttons.clear();
        let (mut photos, mut thumbs) = (Vec::new(), Vec::new());
        // Covered whole by the open photo: no need to draw the grid.
        if self.view.as_ref().is_none_or(|v| v.open < 0.999 || v.drop > 0.0) {
            self.paint_grid(ui, &mut thumbs);
        }
        self.paint_view(ui, &mut photos);
        self.paint_note(ui);
        self.loader.want(photos, thumbs);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                self.armed = self.button_at(*x, *y);
                if let Some(v) = &mut self.view {
                    v.touched = Instant::now();
                    if self.armed.is_none() && !v.closing {
                        v.drag = Some(Drag { start: (*x, *y), pan: v.pan_to, moved: false });
                    }
                } else if self.armed.is_none() && self.grid_area().contains(*x, *y) {
                    self.pressed = self.cells.iter().find(|(r, _)| r.contains(*x, *y)).map(|(_, at)| (*at, *x, *y));
                }
                cx.redraw();
            }
            Ev::Move(x, y) => {
                let over = self.button_at(*x, *y).is_some();
                cx.cursor = if over { Cursor::Pointer } else { Cursor::Default };
                let (area, s) = (self.area, self.scale);
                let size = self.view.as_ref().map(|v| self.photo_size(v.at));
                let last = self.shown.len().saturating_sub(1);
                if let (Some(v), Some(size)) = (&mut self.view, size) {
                    v.touched = Instant::now();
                    if let Some(d) = &mut v.drag {
                        let (dx, dy) = (*x - d.start.0, *y - d.start.1);
                        d.moved |= dx.hypot(dy) > 6.0 * s;
                        if d.moved && v.zoom_to > 1.001 {
                            let fit = fitted(area, size, s);
                            v.pan_to = clamp_pan((d.pan.0 + dx, d.pan.1 + dy), fit, v.zoom_to, area);
                            v.pan = v.pan_to;
                        } else if d.moved {
                            // One way or the other, not both; no photo that
                            // way: the strip resists.
                            let end = (dx > 0.0 && v.at == 0) || (dx < 0.0 && v.at == last);
                            let sideways = dx.abs() > dy.abs();
                            v.shift = if sideways { dx * if end { 0.3 } else { 1.0 } } else { 0.0 };
                            v.drop = if sideways { 0.0 } else { dy.max(0.0) };
                        }
                        cx.cursor = Cursor::Grabbing;
                    }
                } else if !over && self.grid_area().contains(*x, *y) && self.cells.iter().any(|(r, _)| r.contains(*x, *y)) {
                    cx.cursor = Cursor::Pointer;
                }
                cx.redraw();
            }
            Ev::Up { x, y, button } if *button == BTN_LEFT => {
                if let Some(btn) = self.armed.take() {
                    if self.button_at(*x, *y) == Some(btn) {
                        self.run(btn);
                    }
                } else if self.view.is_some() {
                    self.release_photo(*x, *y);
                } else if let Some((at, x0, y0)) = self.pressed {
                    if (x0 - x).hypot(y0 - y) < 12.0 * self.scale {
                        let from = self.cell_rect(at);
                        self.activate(at, from);
                    }
                }
                self.pressed = None;
                cx.redraw();
            }
            Ev::Leave => {
                self.pressed = None;
                cx.redraw();
            }
            Ev::Scroll { x, y, dy, .. } => {
                if self.view.is_some() {
                    self.zoom_at(1.18f32.powf(-dy), *x, *y);
                } else if cx.ctrl {
                    self.cell = (self.cell * 1.12f32.powf(-dy)).clamp(90.0, 420.0);
                } else {
                    // 1:1 for a finger (48 px a notch); a wheel notch goes further.
                    let notch = if dy.abs() >= 0.99 { 110.0 } else { 48.0 };
                    self.scroll_to = (self.scroll_to + dy * notch * self.scale).clamp(0.0, self.max_scroll());
                    if dy.abs() < 0.99 {
                        self.scroll = self.scroll_to;
                    }
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
    }

    fn touch_drags(&self) -> bool {
        self.view.is_some()
    }

    fn animating(&self) -> bool {
        let fading = |since: &Instant| since.elapsed().as_secs_f32() < 0.2;
        let view = self.view.as_ref().is_some_and(|v| {
            v.closing
                || v.open < 1.0
                || (v.zoom - v.zoom_to).abs() > 0.0005 * v.zoom_to
                || (v.pan.0 - v.pan_to.0).abs() + (v.pan.1 - v.pan_to.1).abs() > 0.4
                || v.drag.is_none() && (v.shift != 0.0 || v.drop != 0.0)
                || v.chrome != if v.touched.elapsed() < CHROME_FOR || v.info { 1.0 } else { 0.0 }
        });
        let note = self.note.as_ref().is_some_and(|(_, at, _)| {
            let age = at.elapsed().as_secs_f32();
            age < 0.25 || age > NOTE_FOR - 0.3
        });
        view || note || (self.scroll - self.scroll_to).abs() > 0.4 || self.view.is_none() && self.thumbs.values().any(|(_, at)| fading(at))
    }

    fn tick(&mut self, dt: f32) {
        let k = |rate: f32| 1.0 - (-dt * rate).exp();
        self.scroll += (self.scroll_to - self.scroll) * k(18.0);
        if (self.scroll - self.scroll_to).abs() <= 0.4 {
            self.scroll = self.scroll_to;
        }
        if self.note.as_ref().is_some_and(|(_, at, _)| at.elapsed().as_secs_f32() > NOTE_FOR) {
            self.note = None;
        }
        let Some(v) = &mut self.view else { return };
        if v.closing {
            v.open -= dt / 0.22;
            if v.open <= 0.0 {
                self.view = None;
                self.photos.clear();
                leafy_core::mem::trim();
                return;
            }
        } else {
            v.open = (v.open + dt / 0.28).min(1.0);
        }
        v.zoom += (v.zoom_to - v.zoom) * k(20.0);
        v.pan.0 += (v.pan_to.0 - v.pan.0) * k(20.0);
        v.pan.1 += (v.pan_to.1 - v.pan.1) * k(20.0);
        if v.drag.is_none() {
            v.shift -= v.shift * k(14.0);
            if !v.closing {
                v.drop -= v.drop * k(16.0);
            }
            if v.shift.abs() < 0.5 {
                v.shift = 0.0;
            }
            if v.drop < 0.5 {
                v.drop = 0.0;
            }
        }
        let to = if v.touched.elapsed() < CHROME_FOR || v.info { 1.0 } else { 0.0 };
        v.chrome += (to - v.chrome) * k(12.0);
        if (v.chrome - to).abs() < 0.01 {
            v.chrome = to;
        }
    }

    fn closing(&mut self) {
        crate::kit::keep(&self.mine, &[("gallery_cell", leafy_core::appset::Change::Num(self.cell))]);
    }

    fn wakeup(&self) -> Option<Duration> {
        if self.scan.is_some() || self.loader.working() {
            Some(Duration::from_millis(30))
        } else if self.note.is_some() || self.view.as_ref().is_some_and(|v| v.chrome > 0.0) {
            Some(Duration::from_millis(200))
        } else {
            None
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(Ok(items)) = self.scan.as_ref().map(|rx| rx.try_recv()) {
            self.scan = None;
            self.list(items);
            self.stamp = self.dir_stamps();
            leafy_core::mem::trim();
            changed = true;
        }
        while let Ok(done) = self.loader.rx.try_recv() {
            changed = true;
            match done {
                Loaded::Thumb(path, image) => {
                    self.thumbs.insert(path, (image, Instant::now()));
                }
                Loaded::Photo(path, photo) => {
                    // A failed large read keeps the smaller picture.
                    match self.photos.get_mut(&path) {
                        Some(old) if photo.image.is_none() => old.side = photo.side,
                        _ => {
                            self.photos.insert(path, photo);
                        }
                    }
                }
            }
        }
        if self.scan.is_none() && self.last_look.elapsed() >= Duration::from_secs(2) {
            self.last_look = Instant::now();
            if self.dir_stamps() != self.stamp {
                self.start_scan();
            }
        }
        changed || self.animating()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(n: usize, days: u64) -> Vec<Item> {
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_760_000_000);
        (0..n).map(|i| Item { path: format!("/p/{i}.jpg").into(), kind: Kind::Photo, time: base - Duration::from_secs(i as u64 * days * 86_400) }).collect()
    }

    #[test]
    fn every_photo_has_one_cell_under_its_month() {
        let list = items(23, 6);
        let refs: Vec<&Item> = list.iter().collect();
        let (rows, cell, height) = make_grid(&refs, 900.0, 1.0, 168.0);
        let mut next = 0;
        let mut y0 = -1.0;
        for (y, row) in &rows {
            assert!(*y > y0 && y + 1.0 < height);
            y0 = *y;
            if let Row::Cells(first, n) = row {
                assert_eq!(*first, next);
                assert!(*n as f32 * cell <= 900.0);
                next += n;
            }
        }
        assert_eq!(next, 23);
        assert!(rows.iter().filter(|(_, r)| matches!(r, Row::Head(_))).count() >= 4);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_and_the_photo_in_the_window() {
        let mut g = Gallery::new(Some("/nowhere/a.jpg".into()));
        g.area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        g.photos.insert("/nowhere/a.jpg".into(), Photo { image: None, size: (2000, 1600), camera: String::new(), side: SCREEN });
        // The point 100 px left of the middle stays under the pointer.
        g.zoom_at(2.0, 400.0, 400.0);
        let v = g.view.as_ref().unwrap();
        assert_eq!(v.zoom_to, 2.0);
        assert!((v.pan_to.0 - 100.0).abs() < 0.01 && v.pan_to.1.abs() < 0.01);
        g.zoom_at(0.0001, 0.0, 0.0);
        let v = g.view.as_ref().unwrap();
        assert_eq!((v.zoom_to, v.pan_to), (1.0, (0.0, 0.0)));
        assert_eq!(clamp_pan((9999.0, 5.0), fitted(g.area, (2000, 500), 1.0), 2.0, g.area), (500.0, 0.0));
    }

    #[test]
    fn steps_stop_at_the_ends() {
        let mut g = Gallery::new(Some("/nowhere/a.jpg".into()));
        g.area = Rect::new(0.0, 0.0, 1000.0, 800.0);
        g.list(items(3, 1));
        g.show(0, None);
        g.step(-1);
        assert_eq!(g.view.as_ref().unwrap().at, 0);
        g.step(1);
        g.step(1);
        g.step(1);
        assert_eq!(g.view.as_ref().unwrap().at, 2);
        // The open photo stays open when a newer one appears before it.
        let mut more = items(3, 1);
        more.insert(0, Item { path: "/p/new.png".into(), kind: Kind::Photo, time: SystemTime::now() });
        g.list(more);
        assert_eq!(g.view.as_ref().unwrap().at, 3);
    }

    #[test]
    fn pam_and_info_are_read() {
        let mut data = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n".to_vec();
        data.extend([1, 2, 3, 4, 5, 6]);
        assert_eq!(parse_pam(&data).unwrap().rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        data.pop();
        assert!(parse_pam(&data).is_none(), "cut short");
        assert_eq!(parse_info("4000|3000|6|Pixel 9\n"), ((3000, 4000), "Pixel 9".into()));
        assert_eq!(parse_info("40|30||\n"), ((40, 30), String::new()));
        assert_eq!(kind_of(Path::new("a.JPG")), Some(Kind::Photo));
        assert_eq!(kind_of(Path::new("a.txt")), None);
    }
}
