//! Wallpapers: the ones that go with the theme first, those that come with
//! LeafyUI, then everything else. Wallhaven and collections on GitHub are only
//! listed and shown as tiny pictures; choosing one downloads that one file
//! and deletes the one downloaded before it.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT, BTN_RIGHT};
use crate::gallery::{Kind, Loaded, Loader};
use crate::kit::{self, Browse, Browsed, Hits, Line, Scroll, Task};
use crate::pick::{Picked, Picker};
use crate::ui::{self, glyph};
use leafy_core::config::Config;
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_render::png::Image;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

/// Collections on the web, by the theme they belong to (Glitter's list).
const SOURCES: [(&str, &str); 9] = [
    ("catppuccin", "zhichaoh/catppuccin-wallpapers"),
    ("rose", "rose-pine/wallpapers"),
    ("dracula", "dracula/wallpaper"),
    ("nord", "linuxdotexe/nordic-wallpapers"),
    ("gruvbox", "AngelJumbo/gruvbox-wallpapers"),
    ("everforest", "Apeiros-46B/everforest-walls"),
    ("one", "narmis-e/onedark-wallpapers"),
    ("macchiato", "zhichaoh/catppuccin-wallpapers"),
    ("frappe", "zhichaoh/catppuccin-wallpapers"),
];

/// The one for every theme.
const ANY: &str = "D3Ext/aesthetic-wallpapers";

/// Pictures of one section shown before "Show more".
const FIRST: usize = 12;

/// What can be chosen: a name, and what Wallhaven is asked for. The first of
/// each leaves it open.
type Filter = (&'static str, &'static [(&'static str, &'static str)]);
const WHERE: usize = 0;
const WHAT: usize = 1;
const COLOUR: usize = 2;
const SIZE: usize = 3;
const SHAPE: usize = 4;
const ORDER: usize = 5;
#[rustfmt::skip]
const FILTERS: [Filter; 6] = [
    ("From where", &[("Everywhere", ""), ("From LeafyUI", ""), ("Your wallpapers", ""), ("Wallhaven", ""), ("GitHub", "")]),
    ("What", &[("Anything", ""), ("Views", "landscape"), ("Nature", "nature"), ("Forest", "forest"), ("Mountains", "mountains"), ("Sea", "sea"), ("Sky", "sky"), ("Space", "space"), ("City", "cityscape"),
        ("Abstract", "abstract"), ("Minimalism", "minimalism"), ("Digital art", "digital art"), ("Pixel art", "pixel art"), ("Animals", "animals"), ("Flowers", "flowers"), ("Cars", "car"), ("Games", "video games"), ("Anime", "anime")]),
    ("Colour", &[("Any", ""), ("In your colours", "*"), ("Red", "cc0000"), ("Orange", "ff9900"), ("Yellow", "ffff00"), ("Green", "669900"), ("Teal", "66cccc"), ("Blue", "0066cc"), ("Purple", "663399"),
        ("Pink", "ea4c88"), ("Brown", "663300"), ("Black", "000000"), ("Grey", "999999"), ("White", "ffffff")]),
    ("Size", &[("Any", "1920x1080"), ("From 2K", "2560x1440"), ("From 4K", "3840x2160"), ("From 5K", "5120x2880")]),
    ("Shape", &[("Wide", "landscape"), ("Tall", "portrait")]),
    ("Order", &[("Most liked", "favorites"), ("Most viewed", "views"), ("Random", "random")]),
];

#[derive(Clone, PartialEq)]
enum Hit {
    Filter(usize),
    Clear,
    Picture(PathBuf),
    Remove(PathBuf),
    More(usize),
    Add,
    Fx,
}

pub struct Walls {
    config: Config,
    /// The theme's key and the word its collections go by.
    key: String,
    word: String,
    /// Wallhaven's name of the colour nearest to the accent.
    colour: &'static str,
    /// (title, pictures, all shown).
    sections: Vec<(String, Vec<PathBuf>, bool)>,
    scan: Option<Receiver<Vec<PathBuf>>>,
    found: Vec<PathBuf>,
    /// The ones that come with LeafyUI.
    built: Vec<PathBuf>,
    /// What to look for on Wallhaven, and what was looked for.
    line: Line,
    asked: String,
    /// The filters, by their place in `FILTERS`.
    look: [usize; 6],
    pick: Option<(usize, Picker)>,
    /// The wallpaper to go back to when a download fails: meanwhile its tiny
    /// picture is shown.
    before: Option<String>,
    thumbs: HashMap<PathBuf, Option<Arc<Image>>>,
    loader: Loader,
    /// Pictures of the web, by collection; `None`: not asked for.
    web: Vec<(String, Vec<PathBuf>, usize)>,
    listing: Option<Receiver<Vec<(String, Vec<PathBuf>, usize)>>>,
    /// The one being downloaded: from, to.
    fetch: Option<(Task, PathBuf, PathBuf)>,
    /// Chosen a moment ago; the settings are written when its colours are known.
    chosen: Option<String>,
    choosing: Option<Receiver<PathBuf>>,
    note: String,
    browse: Option<Browse>,
    stamp: Option<std::time::SystemTime>,
    hits: Hits<Hit>,
    scroll: Scroll,
}

fn own_dir() -> PathBuf {
    leafy_core::paths::data_dir().join("wallpapers")
}

/// Where the one downloaded wallpaper lives.
fn web_dir() -> PathBuf {
    own_dir().join("online")
}

/// The file an address is kept in: its own name, made safe.
fn web_file(url: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let name = url.file_name().map(|n| n.to_string_lossy().replace("%20", "-")).unwrap_or_default();
    let name: String = name.chars().filter(|c| c.is_alphanumeric() || "-_.".contains(*c)).collect();
    web_dir().join(format!("{:08x}-{}", h.finish() as u32, name.trim_start_matches('.')))
}

fn list_file(repo: &str) -> PathBuf {
    leafy_core::paths::cache_dir().join("walls").join(format!("{}.txt", repo.replace('/', "-")))
}

/// A page of the web, as text.
fn page(url: &str) -> String {
    let got = std::process::Command::new("curl").args(["-sfL", "--proto", "=https", "--max-time", "20", "--max-filesize", "20000000", "--"]).arg(url).stderr(std::process::Stdio::null()).output();
    got.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// Lines kept for a week in `file`, else made by `ask`; old ones are better
/// than none.
fn kept(file: PathBuf, ask: impl FnOnce() -> Vec<String>) -> Vec<String> {
    let age = std::fs::metadata(&file).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_none_or(|a| a > Duration::from_secs(7 * 86_400)) {
        let new = ask();
        if !new.is_empty() {
            let _ = file.parent().map(std::fs::create_dir_all);
            let _ = leafy_core::fsio::save(&file, new.join("\n").as_bytes());
            return new;
        }
    }
    std::fs::read_to_string(&file).unwrap_or_default().lines().map(str::to_string).collect()
}

/// The colours Wallhaven can look for.
const HAVEN: [&str; 29] = [
    "660000", "990000", "cc0000", "cc3333", "ea4c88", "993399", "663399", "333399", "0066cc", "0099cc", "66cccc", "77cc33", "669900", "336600", "666600", "999900", "cccc33", "ffff00", "ffcc33", "ff9900",
    "ff6600", "cc6633", "996633", "663300", "000000", "999999", "cccccc", "ffffff", "424153",
];

/// The one nearest to `c` in its hue (greys only for a grey).
fn haven_colour(c: leafy_core::Color) -> &'static str {
    let hue = |c: leafy_core::Color| {
        let h = leafy_core::hct::Hct::of(c);
        (h.hue, h.chroma)
    };
    let of = |s: &str| leafy_core::Color::from_hex(s).unwrap_or(leafy_core::Color::WHITE);
    let (h, chroma) = hue(c);
    if chroma < 6.0 {
        return "999999";
    }
    let far = |s: &&&str| {
        let (a, k) = hue(of(s));
        let d = (a - h).abs();
        if k < 12.0 { f32::MAX } else { d.min(360.0 - d) as f32 }
    };
    HAVEN.iter().min_by(|a, b| far(a).total_cmp(&far(b))).copied().unwrap_or("663399")
}

/// Wallpapers of Wallhaven for words and filters; `mine`: the user's colour.
fn haven(words: &str, look: [usize; 6], mine: &str) -> Vec<PathBuf> {
    let of = |f: usize| FILTERS[f].1.get(look[f]).map_or("", |o| o.1);
    let what = of(WHAT);
    let q = match (words.is_empty(), what) {
        // What it suggests by itself: views and shapes, no people.
        (true, "") => "-women -model -girl".to_string(),
        (_, "anime") => words.to_string(),
        _ => format!("{words} {what}").trim().to_string(),
    };
    let kind = if what == "anime" { "010" } else if words.is_empty() { "100" } else { "110" };
    let colour = if of(COLOUR) == "*" { mine } else { of(COLOUR) };
    let q: String = q.bytes().map(|b| if b.is_ascii_alphanumeric() || b == b'-' { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    let ask = format!("categories={kind}&purity=100&sorting={}&atleast={}&ratios={}&q={q}&colors={colour}", of(ORDER), of(SIZE), of(SHAPE));
    let ask = if of(SHAPE) == "portrait" { ask.replace(&format!("atleast={}", of(SIZE)), &format!("atleast={}", of(SIZE).split_once('x').map_or(String::new(), |(w, h)| format!("{h}x{w}")))) } else { ask };
    let pages = || {
        let mut out = Vec::new();
        for n in 1..=4 {
            let (mut found, more) = haven_of(&page(&format!("https://wallhaven.cc/api/v1/search?{ask}&page={n}")));
            out.append(&mut found);
            if !more || out.len() > 60 {
                break;
            }
        }
        out
    };
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ask.hash(&mut h);
    let list = if of(ORDER) == "random" { pages() } else { kept(list_file(&format!("wallhaven-{:016x}", h.finish())), pages) };
    list.into_iter().map(PathBuf::from).collect()
}

/// The pictures in an answer of Wallhaven, and whether there are more pages.
/// Only those added before the summer of 2022, when pictures painted by AI
/// began to come: the site has no way to leave them out.
fn haven_of(json: &str) -> (Vec<String>, bool) {
    let Some(root) = leafy_core::json::parse(json) else { return (Vec::new(), false) };
    let text = |e: &leafy_core::json::J, k: &str| e.get(k).and_then(|v| v.str().map(str::to_string)).unwrap_or_default();
    let data = root.get("data").and_then(|d| d.arr()).map_or(&[][..], |v| v);
    let list = data.iter().filter(|e| text(e, "purity") == "sfw" && matches!(text(e, "created_at").as_str(), d if !d.is_empty() && d < "2022-07")).map(|e| text(e, "path")).filter(|p| p.starts_with("https://w.wallhaven.cc/")).collect();
    let num = |k: &str| root.get("meta").and_then(|m| m.get(k)).and_then(|v| v.num()).unwrap_or(0.0);
    (list, num("current_page") < num("last_page"))
}

/// The wallpapers that come with LeafyUI.
fn built_in() -> Vec<PathBuf> {
    let Some(dir) = leafy_core::wallpaper::bundled().and_then(|p| p.parent().map(Path::to_path_buf)) else { return Vec::new() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jpg" || x == "png")).collect();
    // The first one is what a new desktop shows.
    v.sort_by_key(|p| (!p.ends_with("default.png"), p.clone()));
    v
}

/// The pictures of `repo` on GitHub.
fn web_list(repo: &str) -> Vec<PathBuf> {
    let list = kept(list_file(repo), || pictures_of(&page(&format!("https://api.github.com/repos/{repo}/git/trees/HEAD?recursive=1"))));
    let mut v: Vec<PathBuf> = list.iter().map(|l| PathBuf::from(format!("https://raw.githubusercontent.com/{repo}/HEAD/{l}"))).collect();
    v.sort_by_key(|p| natural(&p.to_string_lossy()));
    v
}

/// The wallpapers in GitHub's list of a repository's files, as addresses.
fn pictures_of(json: &str) -> Vec<String> {
    let Some(root) = leafy_core::json::parse(json) else { return Vec::new() };
    let Some(tree) = root.get("tree").and_then(|t| t.arr()) else { return Vec::new() };
    tree.iter()
        .filter(|e| e.get("size").and_then(|s| s.num()).is_some_and(|s| (60_000.0..40_000_000.0).contains(&s)))
        .filter_map(|e| e.get("path")?.str().map(str::to_string))
        .filter(|p| Path::new(p).extension().is_some_and(|x| ["png", "jpg", "jpeg", "webp"].contains(&x.to_string_lossy().to_lowercase().as_str())))
        .map(|p| {
            let mut out = String::new();
            for b in p.bytes() {
                if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
                    out.push(b as char);
                } else {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            out
        })
        .collect()
}

fn scan() -> Vec<PathBuf> {
    let home = leafy_core::paths::home();
    let share = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".local/share"));
    let mut dirs = vec![own_dir(), leafy_core::paths::user_dir("PICTURES", "Pictures").join("Wallpapers"), home.join("Pictures/Wallpapers"), share.join("qs-desktop/wallpapers")];
    dirs.dedup();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut depth: Vec<(PathBuf, u32)> = dirs.into_iter().map(|d| (d, 0)).collect();
    while let Some((dir, d)) = depth.pop() {
        if !seen.insert(dir.canonicalize().unwrap_or_else(|_| dir.clone())) {
            continue;
        }
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (path, name) = (e.path(), e.file_name());
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            // Links are not followed into other folders.
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if d < 5 {
                    depth.push((path, d + 1));
                }
            } else if path.extension().is_some_and(|x| kinds().contains(&x.to_string_lossy().to_lowercase().as_str())) {
                out.push(path);
            }
        }
    }
    // Pictures of a repository's readme are not wallpapers.
    let flags = own_dir().join("pride");
    out.retain(|p| p.starts_with(&flags) || std::fs::metadata(p).is_ok_and(|m| m.len() > 40_000));
    out.sort_by_key(|p| natural(&p.to_string_lossy()));
    out
}

/// Every kind of file a wallpaper can be.
fn kinds() -> Vec<&'static str> {
    use leafy_core::wallpaper::{FILMS, PICTURES};
    PICTURES.iter().chain(FILMS).copied().collect()
}

/// "wall-2" before "wall-10".
fn natural(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    let mut digits = String::new();
    for ch in s.to_lowercase().chars().chain(['\0']) {
        if ch.is_ascii_digit() {
            digits.push(ch);
            continue;
        }
        if !digits.is_empty() {
            out.push_str(&format!("{digits:0>8}"));
            digits.clear();
        }
        out.push(ch);
    }
    out
}

/// Whether `path` goes with theme `key`: the generated ones are named after
/// it (`nord-07.jpg`), collections have its family's word in their path.
fn goes_with(path: &Path, key: &str, word: &str) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let full = path.to_string_lossy().to_lowercase();
    if full.contains("/generated/") {
        return !key.is_empty() && name.rsplit_once('-').is_some_and(|(k, _)| k == key);
    }
    let folder = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Two of Glitter's collections have folders with no telling name.
    let folder_of = |f: &str, w: &str| folder == f && full.contains("/qs-desktop/") && word == w;
    (word.len() >= 3 && full.contains(word)) || folder_of("wallpapers", "rose") || folder_of("wallpaper", "dracula")
}

impl Walls {
    pub fn new() -> Walls {
        let mut w = Walls {
            config: Config::default(),
            key: String::new(),
            word: String::new(),
            colour: "",
            sections: Vec::new(),
            scan: Some(kit::background(scan)),
            found: Vec::new(),
            built: built_in(),
            line: Line::new("", "Search wallpapers", leafy_shell::iconfont::glyph::MAGNIFYING_GLASS),
            asked: String::new(),
            look: [0; 6],
            pick: None,
            before: None,
            thumbs: HashMap::new(),
            loader: Loader::new(),
            web: Vec::new(),
            listing: None,
            fetch: None,
            chosen: None,
            choosing: None,
            note: String::new(),
            browse: None,
            stamp: None,
            hits: Hits::new(),
            scroll: Scroll::default(),
        };
        w.reload();
        w.look_online();
        w
    }

    /// Read the config again when it changed (the theme may have too).
    fn reload(&mut self) -> bool {
        let file = leafy_core::paths::config_file();
        let stamp = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        if stamp == self.stamp && !self.key.is_empty() {
            return false;
        }
        self.stamp = stamp;
        self.config = Config::load(&file).unwrap_or_default();
        let named = leafy_shell::accent::palette(&self.config);
        let accent = match &named {
            Some(p) => p.accent(0),
            None => leafy_shell::shell::theme_for(&self.config, leafy_shell::shell::auto_light_now()).roles.primary,
        };
        let color = haven_colour(accent);
        let before = self.word.clone();
        self.colour = color;
        self.key = named.as_ref().map_or("accent".into(), |p| p.key.replace(':', "-"));
        let first = named.as_ref().map(|p| p.name.split(' ').next().unwrap_or("").to_lowercase()).unwrap_or_default();
        self.word = if first.len() >= 4 { first } else { named.map(|p| p.key).unwrap_or_default() };
        // (New colours alone do not change the list under the hand.)
        if before != self.word && !before.is_empty() {
            self.look_online();
        }
        self.group();
        true
    }

    /// What the web has for this theme (lists are kept for a week).
    fn look_online(&mut self) {
        let repos: Vec<&'static str> = self.source().into_iter().chain([ANY]).collect();
        let (asked, colour, look, narrow) = (self.asked.clone(), self.colour, self.look, self.narrow());
        self.listing = Some(kit::background(move || {
            let mut out = Vec::new();
            let mut mine = [0; 6];
            mine[COLOUR] = 1;
            let sets = if narrow { vec![(t("Found").to_string(), look)] } else { vec![(t("In your colours").to_string(), mine), (t("Most liked").to_string(), [0; 6])] };
            for (name, look) in sets {
                out.push((format!("Wallhaven · {name}"), haven(&asked, look, colour), 3));
            }
            out.extend(repos.into_iter().map(|r| (r.split('/').next_back().unwrap_or(r).replace('-', " "), web_list(r), 4)));
            out.retain(|(_, l, _)| !l.is_empty());
            out
        }));
    }

    /// Something is looked for, by words or by filters.
    fn narrow(&self) -> bool {
        !self.asked.is_empty() || self.look[WHAT..] != [0; 5]
    }

    fn ask(&mut self) {
        self.asked = self.line.text().trim().to_string();
        self.scroll.at = 0.0;
        self.note = t("Searching…").into();
        self.group();
        self.look_online();
    }

    fn group(&mut self) {
        let open = |title: &str, old: &[(String, Vec<PathBuf>, bool)]| old.iter().any(|s| s.0 == title && s.2);
        let hidden = &self.config.wall.hidden;
        let (yes, other): (Vec<PathBuf>, Vec<PathBuf>) =
            self.found.iter().filter(|p| !hidden.iter().any(|h| Path::new(h) == p.as_path())).cloned().partition(|p| goes_with(p, &self.key, &self.word));
        // Generated for other themes: noise here.
        let other: Vec<PathBuf> = other.into_iter().filter(|p| !p.to_string_lossy().contains("/generated/")).collect();
        let mut v = Vec::new();
        // Files have names to look in, but nothing is known of their colours.
        let words: Vec<String> = self.asked.to_lowercase().split_whitespace().map(str::to_string).collect();
        let filtered = self.look[WHAT..] != [0; 5];
        let named = |list: &[PathBuf]| -> Vec<PathBuf> {
            let of = |p: &Path| p.to_string_lossy().to_lowercase();
            list.iter().filter(|p| !filtered && words.iter().all(|w| of(p).contains(w.as_str()))).cloned().collect()
        };
        let from = self.look[WHERE];
        let ours = |k: usize| from == 0 || from == k;
        for (title, list, k) in [("For this theme", yes, 2), ("From LeafyUI", self.built.clone(), 1), ("Your wallpapers", other, 2)] {
            let list = named(&list);
            if !list.is_empty() && ours(k) {
                let shown = open(title, &self.sections);
                v.push((title.to_string(), list, shown));
            }
        }
        // What was looked for comes first.
        for (name, list, k) in &self.web {
            let list = if *k == 4 { named(list) } else { list.clone() };
            if list.is_empty() || !ours(*k) {
                continue;
            }
            let title = format!("@{name}");
            let shown = open(&title, &self.sections);
            let at = if *k == 3 && self.narrow() { 0 } else { v.len() };
            v.insert(at, (title, list, shown));
        }
        self.sections = v;
    }

    fn save(&mut self, change: impl FnOnce(&mut Config)) {
        let file = leafy_core::paths::config_file();
        // A config that cannot be read must not be replaced by the defaults.
        let saved = Config::load(&file).is_ok_and(|mut c| {
            change(&mut c);
            c.save(&file).is_ok()
        });
        if saved {
            crate::app::session_request("reload");
        } else {
            self.note = t("Could not change the settings").into();
        }
        self.stamp = None;
        self.reload();
    }

    /// Use `path`. Its colours are read first, on a thread: the theme needs
    /// them at once, and then neither this window nor the desktop waits.
    fn set(&mut self, path: &Path) {
        self.chosen = Some(path.to_string_lossy().into_owned());
        let (path, mut config) = (path.to_path_buf(), self.config.clone());
        config.wallpaper_image = path.to_string_lossy().into_owned();
        self.choosing = Some(kit::background(move || {
            leafy_shell::accent::wallpaper_colors(&config);
            path
        }));
    }

    /// Until the file is here: its tiny picture, and at once its colours.
    fn stand_in(&mut self, web: &Path) {
        let Some(small) = crate::gallery::web_card(web).filter(|f| f.is_file()) else { return };
        if self.before.is_none() {
            self.before = Some(self.config.wallpaper_image.clone());
        }
        let small = small.to_string_lossy().into_owned();
        self.save(|c| c.wallpaper_image = small);
    }

    /// The download did not work out.
    fn go_back(&mut self) {
        if let Some(old) = self.before.take() {
            self.save(|c| c.wallpaper_image = old);
        }
    }

    fn done_choosing(&mut self, path: &Path) {
        let text = path.to_string_lossy().into_owned();
        self.save(|c| c.wallpaper_image = text);
        self.chosen = None;
        // One downloaded wallpaper at a time: the last one goes.
        if path.starts_with(web_dir()) {
            for e in std::fs::read_dir(web_dir()).into_iter().flatten().flatten() {
                if e.path() != path {
                    let _ = std::fs::remove_file(e.path());
                }
            }
            self.found.retain(|p| !p.starts_with(web_dir()) || p == path);
            self.group();
        }
    }

    fn source(&self) -> Option<&'static str> {
        SOURCES.iter().find(|(w, _)| *w == self.word || *w == self.key).map(|(_, r)| *r)
    }

    fn act(&mut self, h: Hit) {
        match h {
            Hit::Picture(p) if p.starts_with("https:") => {
                let to = web_file(&p);
                // Another choice stops the download before it.
                self.fetch = None;
                if to.is_file() {
                    return self.set(&to);
                }
                self.note = t("Downloading…").into();
                let script = r#"mkdir -p "$3" && rm -f "$3"/*.part && curl -sfL --proto =https --max-time 180 --max-filesize 60000000 -o "$2.part" -- "$1" && mv "$2.part" "$2""#;
                self.chosen = Some(p.to_string_lossy().into_owned());
                self.stand_in(&p);
                match Task::sh(script, &[&p.to_string_lossy(), &to.to_string_lossy(), &web_dir().to_string_lossy()]) {
                    Ok(task) => self.fetch = Some((task, p, to)),
                    Err(_) => self.note = t("Could not download").into(),
                }
            }
            Hit::Picture(p) => {
                self.fetch = None;
                self.before = None;
                self.note.clear();
                self.set(&p)
            }
            Hit::Remove(p) => {
                let p = p.to_string_lossy().into_owned();
                self.save(|c| c.wall.hidden.push(p));
            }
            Hit::More(i) => {
                if let Some(s) = self.sections.get_mut(i) {
                    s.2 = !s.2;
                }
            }
            Hit::Filter(f) => {
                let from = self.hits.rect(|x| *x == h).unwrap_or_default();
                let items = FILTERS[f].1.iter().enumerate().map(|(i, o)| {
                    let hex = if o.1 == "*" { self.colour } else { o.1 };
                    let dots = if f == COLOUR { leafy_core::Color::from_hex(hex).into_iter().collect() } else { Vec::new() };
                    leafy_shell::settings::Choice { label: t(o.0).into(), id: i.to_string(), find: o.0.into(), on: self.look[f] == i, dots }
                });
                self.pick = Some((f, Picker::new(from, items.collect())));
            }
            Hit::Clear => {
                self.look = [0; 6];
                self.line = Line::new("", "Search wallpapers", leafy_shell::iconfont::glyph::MAGNIFYING_GLASS);
                self.ask();
            }
            Hit::Add => self.browse = Some(Browse::open("Add a wallpaper", &leafy_core::paths::user_dir("PICTURES", "Pictures"), kinds())),
            Hit::Fx => {
                if let Ok(exe) = std::env::current_exe() {
                    crate::app::spawn(&format!("'{}' settings appearance", exe.display().to_string().replace('\'', "'\\''")));
                }
            }
        }
    }

    /// One picture's card; the picked one has the ring and the squarer corners.
    fn card(&mut self, ui: &mut Ui, r: Rect, list: Rect, image: Option<Arc<Image>>, picked: bool, hit: Hit, id: &str) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let k = ui.press_scale(id, r) * (1.0 + 0.02 * ui.hover_mix(id, r));
        let on = ui.fx.mix(&format!("{id}:on"), if picked { 1.0 } else { 0.0 });
        let d = ui::scaled(r, k);
        let radius = (24.0 - 8.0 * on) * s;
        if on > 0.01 {
            let o = 3.0 * s * on;
            ui.scene.push_solid(Rect::new(d.x - o, d.y - o, d.w + 2.0 * o, d.h + 2.0 * o), radius + o, c.primary);
        }
        match image {
            Some(i) => {
                // Whole pixels: then it is copied, not resampled.
                let d = if k == 1.0 { Rect::new(d.x.round(), d.y.round(), d.w.round(), d.h.round()) } else { d };
                ui.scene.push_image(d, radius, i);
            }
            None => leafy_shell::pane(ui.scene, ui.theme, d, leafy_render::Corners::uniform(radius), ui.theme.card()),
        }
        leafy_shell::rim(ui.scene, ui.theme, d, leafy_render::Corners::uniform(radius), 1.0);
        if picked {
            let b = Rect::new(d.right() - 38.0 * s, d.bottom() - 38.0 * s, 28.0 * s, 28.0 * s);
            ui.scene.push_solid(b, b.h * 0.3, c.primary);
            ui::icon(ui, b, glyph::CHECK, 16.0, c.on_primary);
        }
        self.hits.add_in(r, list, hit);
    }
}

impl App for Walls {
    fn app_id(&self) -> &'static str {
        "leafy-walls"
    }
    fn title(&self) -> String {
        t("Wallpapers").into()
    }
    fn size(&self) -> (u32, u32) {
        (860, 640)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - pad);
        // Actions on the right; the note takes what is left.
        let mut x = a.right();
        let buttons = vec![(Hit::Fx, leafy_shell::iconfont::glyph::GEAR, t("Effects")), (Hit::Add, glyph::PLUS, t("Add"))];
        let bh = 40.0 * s;
        for (i, (hit, ch, text)) in buttons.into_iter().enumerate() {
            let w = kit::text_width(ui, text, ui::BOLD, 14.0) + 26.0 * s + 36.0 * s;
            let r = Rect::new(x - w, a.y, w, bh);
            ui::pill_button(ui, &format!("b{i}"), r, Some(ch), text, hit == Hit::Add);
            self.hits.add(r, hit);
            x = r.x - 6.0 * s;
        }
        let head = if self.note.is_empty() { leafy_shell::accent::palette(&self.config).map_or(t("Colours from the accent").to_string(), |p| t(&p.name).to_string()) } else { self.note.clone() };
        let head = ui::fit(ui, &head, ui::BOLD, 16.0, x - a.x - 12.0 * s);
        ui::label(ui, &head, ui::BOLD, 16.0, a.x + 4.0 * s, a.y + bh * 0.5, c.on_surface, a);

        self.line.paint(ui, "find", Rect::new(a.x, a.y + bh + 10.0 * s, a.w, 44.0 * s));
        // The filters, in as many rows as they need.
        let (mut fx, mut fy) = (a.x, a.y + bh + 62.0 * s);
        let clear = (self.narrow() || self.look[WHERE] > 0).then_some(FILTERS.len());
        for f in (0..FILTERS.len()).chain(clear) {
            let (on, text) = match FILTERS.get(f) {
                Some((name, _)) if self.look[f] == 0 => (false, t(name)),
                Some((_, options)) => (true, t(options[self.look[f]].0)),
                None => (false, t("Clear")),
            };
            // Room for the arrow (or the cross).
            let text = format!("{text}      ");
            let fw = kit::text_width(ui, &text, ui::BOLD, 13.0) + 24.0 * s;
            if fx > a.x && fx + fw > a.right() {
                (fx, fy) = (a.x, fy + 38.0 * s);
            }
            let r = kit::chip(ui, &format!("filter{f}"), fx, fy, &text, on);
            let ink = if on { c.on_primary } else { c.on_surface_variant };
            let last = f == FILTERS.len();
            ui::icon(ui, Rect::new(r.right() - 28.0 * s, r.y, 20.0 * s, r.h), if last { glyph::X } else { leafy_shell::iconfont::glyph::CARET_DOWN }, 12.0, ink);
            self.hits.add(r, if last { Hit::Clear } else { Hit::Filter(f) });
            fx = r.right() + 6.0 * s;
        }
        let head = fy + 42.0 * s - a.y;
        let list = Rect::new(area.x, a.y + head, area.w, area.bottom() - a.y - head);
        let gap = 12.0 * s;
        let cols = ((a.w + gap) / (196.0 * s + gap)).floor().max(2.0);
        let w = (a.w - gap * (cols - 1.0)) / cols;
        let h = (w * 0.625).round();
        let size = (w.round() as u32, h as u32);
        let mut near = std::collections::HashSet::new();
        let mut y = list.y - self.scroll.at + 4.0 * s;
        let top = y;
        let start = ui.scene.cmds.len();
        let mut want = Vec::new();
        let place = |i: usize, y: f32| Rect::new((a.x + (i as f32 % cols) * (w + gap)).round(), (y + (i as f32 / cols).floor() * (h + gap)).round(), w.round(), h);
        let rows = |n: usize| (n as f32 / cols).ceil() * (h + gap);
        let now = self.chosen.clone().unwrap_or_else(|| self.config.wallpaper_image.clone());
        let busy = self.fetch.as_ref().map(|f| f.1.clone());
        let sections = std::mem::take(&mut self.sections);
        for (n, (title, files, all)) in sections.iter().enumerate() {
            // Names of the web's collections are as they are.
            let title = title.strip_prefix('@').unwrap_or_else(|| t(title)).to_string();
            ui::label(ui, &title, ui::BOLD, 14.0, a.x + 4.0 * s, y + 14.0 * s, c.primary, list);
            if files.len() > FIRST {
                let text = if *all { t("Show less").to_string() } else { format!("{} ({})", t("Show all"), files.len()) };
                let tw = kit::text_width(ui, &text, ui::BOLD, 13.0) + 24.0 * s;
                let r = Rect::new(a.right() - tw, y - 2.0 * s, tw, 30.0 * s);
                let hov = ui.hover_mix(&format!("more{n}"), r);
                ui.scene.push_solid(r, r.h * 0.5, c.container_highest.with_alpha(0.8 * hov));
                ui::label_centered(ui, &text, ui::BOLD, 13.0, r, c.primary);
                self.hits.add_in(r, list, Hit::More(n));
            }
            y += 34.0 * s;
            // The picked one is always among the first.
            let mut shown: Vec<&PathBuf> = files.iter().take(if *all { usize::MAX } else { FIRST }).collect();
            if let Some(p) = files.iter().skip(shown.len()).find(|p| p.to_string_lossy() == now.as_str()) {
                *shown.last_mut().unwrap() = p;
            }
            for (i, p) in shown.iter().enumerate() {
                let r = place(i, y);
                if r.bottom() < list.y - h || r.y > list.bottom() + h {
                    continue;
                }
                near.insert((*p).clone());
                let image = self.thumbs.get(*p).cloned();
                // Asked for again when the cards change their size.
                if image.as_ref().is_none_or(|i| i.as_ref().is_some_and(|i| (i.width, i.height) != size)) {
                    want.push(((*p).clone(), Kind::Card(size.0, size.1)));
                }
                let empty = image.is_none();
                let id = p.to_string_lossy().into_owned();
                let web = p.starts_with("https:");
                let picked = id == now || (web && now == web_file(p).to_string_lossy());
                self.card(ui, r, list, image.flatten(), picked, Hit::Picture((*p).clone()), &id);
                if empty {
                    ui::icon(ui, r, glyph::IMAGE, 26.0, c.on_surface_variant.with_alpha(0.5));
                }
                let badge = if busy.as_ref() == Some(*p) {
                    Some(t("Downloading…").to_string())
                } else if leafy_core::wallpaper::is_film(p) {
                    p.extension().map(|e| if e == "gif" { "GIF".to_string() } else { t("Video").to_string() })
                } else {
                    None
                };
                if let Some(text) = badge {
                    let tw = kit::text_width(ui, &text, ui::BOLD, 12.0) + 20.0 * s;
                    let tag = Rect::new(r.x + 10.0 * s, r.y + 10.0 * s, tw, 24.0 * s);
                    ui.scene.push_solid(tag, tag.h * 0.5, c.container_high.with_alpha(0.92));
                    ui::label_centered(ui, &text, ui::BOLD, 12.0, tag, c.on_surface);
                }
                if !web && ui.hovered(r) && ui.hovered(list) {
                    let b = Rect::new(r.right() - 38.0 * s, r.y + 10.0 * s, 28.0 * s, 28.0 * s);
                    leafy_shell::pane(ui.scene, ui.theme, b, leafy_render::Corners::uniform(b.h * 0.5), c.container_high.with_alpha(0.92));
                    ui::icon(ui, b, glyph::X, 14.0, c.on_surface);
                    self.hits.add_in(b, list, Hit::Remove((*p).clone()));
                }
            }
            y += rows(shown.len()) + 10.0 * s;
        }
        self.sections = sections;
        crate::ui::clip_page(ui, start, list);
        self.scroll.fit(list, y - top + 10.0 * s);
        self.scroll.bar(ui);
        self.loader.want(Vec::new(), want);
        // Off screen: read again from the cache when needed.
        if self.thumbs.len() > near.len() + 24 {
            self.thumbs.retain(|p, _| near.contains(p));
        }
        if let Some((_, p)) = &mut self.pick {
            p.paint(ui, area);
        }
        if let Some(b) = &mut self.browse {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        if let Some((f, p)) = &mut self.pick {
            cx.redraw();
            match p.event(cx, area, ev) {
                Picked::No => {}
                Picked::Close => self.pick = None,
                Picked::Choice(c) => {
                    self.look[*f] = c.id.parse().unwrap_or(0);
                    self.pick = None;
                    self.ask();
                }
            }
            return;
        }
        if let Some(b) = &mut self.browse {
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    // Kept with the others, whatever happens to the original.
                    // (A film may be huge: a link to it.)
                    let to = own_dir().join(p.file_name().unwrap_or_default());
                    let _ = std::fs::create_dir_all(own_dir());
                    let kept = p.starts_with(own_dir())
                        || if leafy_core::wallpaper::is_film(&p) { std::os::unix::fs::symlink(&p, &to).is_ok() } else { !to.exists() && leafy_core::fsio::copy(&p, &to).is_ok() };
                    let to = if kept && to.is_file() { to } else { p };
                    if !self.found.contains(&to) {
                        self.found.push(to.clone());
                    }
                    self.group();
                    self.set(&to);
                }
            }
            return;
        }
        if self.scroll.event(cx, ev) {
            return;
        }
        cx.redraw();
        match ev {
            Ev::Down { x, y, button: BTN_LEFT } => {
                self.line.press(cx, *x, *y);
            }
            Ev::Up { x, y, button: BTN_LEFT, .. } if !self.scroll.dragged() => {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                }
            }
            Ev::Up { x, y, button: BTN_RIGHT, .. } => {
                if let Some(Hit::Picture(p)) = self.hits.at(*x, *y) {
                    self.act(Hit::Remove(p));
                }
            }
            Ev::Key(k) if k.sym == sym::ESCAPE && !self.line.focused => cx.close = true,
            Ev::Key(k) if k.sym == sym::RETURN && self.line.focused => {
                self.ask();
            }
            Ev::Key(k) => {
                self.line.key(cx, k);
            }
            _ => {}
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        let busy = self.scan.is_some() || self.fetch.is_some() || self.listing.is_some() || self.choosing.is_some() || self.loader.working();
        Some(Duration::from_millis(if busy { 40 } else { 1000 }))
    }

    fn animating(&self) -> bool {
        self.pick.as_ref().is_some_and(|p| p.1.animating())
    }

    fn closing(&mut self) {
        self.go_back();
    }

    fn poll(&mut self) -> bool {
        use std::sync::mpsc::TryRecvError::Disconnected;
        let mut new = self.reload();
        if let Some(rx) = &self.scan {
            if let Ok(found) = rx.try_recv() {
                self.found = found;
                self.scan = None;
                self.group();
                new = true;
            }
        }
        while let Ok(l) = self.loader.rx.try_recv() {
            if let Loaded::Thumb(p, image) = l {
                self.thumbs.insert(p, image);
                new = true;
            }
        }
        if let Some(rx) = &self.listing {
            match rx.try_recv() {
                Ok(web) => {
                    self.listing = None;
                    let none = web.iter().all(|w| w.2 != 3);
                    self.note = if web.is_empty() { t("Could not download").into() } else if none && self.narrow() { t("Nothing found").into() } else { String::new() };
                    self.web = web;
                    self.group();
                    new = true;
                }
                Err(Disconnected) => self.listing = None,
                Err(_) => {}
            }
        }
        if let Some(path) = self.choosing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.choosing = None;
            self.done_choosing(&path);
            new = true;
        }
        while let Some(out) = self.fetch.as_mut().and_then(|f| f.0.next()) {
            if let kit::Out::End(code) = out {
                let Some((_, _, to)) = self.fetch.take() else { break };
                if code == 0 && to.is_file() {
                    self.note.clear();
                    // The colours it already has.
                    if self.before.take().is_some() {
                        leafy_shell::accent::same_colours(Path::new(&self.config.wallpaper_image), &to);
                    }
                    self.set(&to);
                } else {
                    self.go_back();
                    self.chosen = None;
                    self.note = t("Could not download").into();
                }
                new = true;
            }
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallhaven_without_what_ai_painted() {
        let json = r#"{"data":[{"purity":"sfw","created_at":"2020-10-17 09:00:00","path":"https://w.wallhaven.cc/full/ym/wallhaven-ymz61d.jpg"},{"purity":"sfw","created_at":"2025-04-16 09:00:00","path":"https://w.wallhaven.cc/full/1q/wallhaven-1q83qg.jpg"},{"purity":"nsfw","created_at":"2019-01-01 09:00:00","path":"https://w.wallhaven.cc/full/aa/wallhaven-aa.jpg"}],"meta":{"current_page":1,"last_page":3}}"#;
        assert_eq!(haven_of(json), (vec!["https://w.wallhaven.cc/full/ym/wallhaven-ymz61d.jpg".to_string()], true));
        assert_eq!(haven_of("no"), (Vec::new(), false));
        for (_, options) in FILTERS {
            assert!(options.iter().filter(|o| o.1.len() == 6 && o.1.bytes().all(|b| b.is_ascii_hexdigit())).all(|o| HAVEN.contains(&o.1)));
        }
        assert_eq!(haven_colour(leafy_core::Color::rgb(0xcb, 0xa6, 0xf7)), "663399");
        assert!(built_in().len() > 5);
    }

    #[test]
    fn a_repository_lists_only_its_wallpapers() {
        let json = r#"{"tree":[{"path":"a","type":"tree"},{"path":"my walls/x 1.PNG","type":"blob","size":900000},{"path":"logo.png","type":"blob","size":900},{"path":"r.md","type":"blob","size":90000}]}"#;
        assert_eq!(pictures_of(json), ["my%20walls/x%201.PNG"]);
        assert!(pictures_of("no").is_empty());
        let f = web_file(Path::new("https://raw.githubusercontent.com/a/b/HEAD/my%20walls/x%201.PNG"));
        assert!(f.starts_with(web_dir()) && f.to_string_lossy().ends_with("-x-1.PNG"), "{f:?}");
    }

    #[test]
    fn pictures_find_their_theme() {
        let g = |p: &str, k: &str, w: &str| goes_with(Path::new(p), k, w);
        assert!(g("/s/qs-desktop/wallpapers/generated/nord-07.jpg", "nord", "nord"));
        assert!(!g("/s/qs-desktop/wallpapers/generated/nordlight-07.jpg", "nord", "nord"));
        assert!(g("/s/qs-desktop/wallpapers/nordic-wallpapers/a.png", "nord", "nord"));
        assert!(g("/s/qs-desktop/wallpapers/wallpaper/x.png", "dracula", "dracula"));
        assert!(!g("/home/a/b.png", "accent", ""));
        assert!(natural("wall-2.png") < natural("wall-10.png"));
    }
}
