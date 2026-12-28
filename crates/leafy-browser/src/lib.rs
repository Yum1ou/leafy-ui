//! Browsers in the desktop's colours, by themselves: nothing to switch on in
//! the browser.
//!
//! The Firefox family (Firefox, LibreWolf, Zen, Floorp, Waterfox) gets
//! `userChrome.css` and `userContent.css` with the preferences that turn them
//! on; it reads them when it starts. No theme add-on: that is what Glitter
//! had and what had to be picked by hand. The Chromium family has no style
//! sheets, it is started with its own theme made from our colour ([`dress`]).
//!
//! The style sheets are Glitter's (`librewolf_theme.py`), `@name/alpha@`
//! standing for a colour.

use leafy_core::{fsio, theme::Theme, Color};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

mod chromium;
pub use chromium::glass_key;

const BEGIN: &str = "/* >>> LeafyUI (generated, do not edit) >>> */";
const END: &str = "/* <<< LeafyUI <<< */";
const CHROME: &str = include_str!("../assets/chrome.css");
const PAGES: &str = include_str!("../assets/pages.css");
const SAFARI: &str = include_str!("../assets/safari.css");
const SIDE: &str = include_str!("../assets/side.css");
const COMPACT: &str = include_str!("../assets/compact.css");
const TIDY: &str = include_str!("../assets/tidy.css");
const SITES: &str = include_str!("../assets/sites.css");
const CONTROLS: &str = include_str!("../assets/controls.css");
/// Under a page that is not to be seen through.
const OPAQUE: &str = "@-moz-document regexp(\"^(https?|file|about|view-source):.*\") {\n  html:root { background-color: @base@ !important; }\n}\n";

/// Key in `[browser]`, name in the settings, on by default.
pub const OPTIONS: &[(&str, &str, bool)] = &[
    ("look", "Browsers in the system's colours", true),
    ("pages", "Colour websites", true),
    ("glass", "See-through browser", true),
    ("text", "Text of websites in the system's colours", true),
    ("deep", "See-through backgrounds inside websites", true),
    ("sites", "Popular websites in Material 3 style", true),
    ("tracking", "Block trackers", false),
    ("https", "Only encrypted websites (HTTPS)", false),
    ("dnt", "Ask websites not to track", false),
    ("clear", "Clear history and cache when the browser closes", false),
    ("dns", "Encrypted DNS in the browser (Cloudflare)", false),
    ("webrtc", "Hide the local address in calls (WebRTC)", false),
    ("cookies", "Separate cookies for every website", false),
    ("fingerprint", "Resist fingerprinting", false),
    ("youtube", "Mobile YouTube in place of the full one (LibreWolf)", false),
    ("clearpages", "See-through websites", true),
    ("controls", "Buttons and fields of websites as in Leafy", true),
    ("shorturl", "Short address: only the website's name (LibreWolf)", false),
    ("copyurl", "Button that copies the address (LibreWolf)", false),
    ("h264", "YouTube in H.264: lighter, up to 1080p (LibreWolf, Chromium)", false),
    ("ytplay", "YouTube does not pause by itself (LibreWolf, Chromium)", false),
    ("noshorts", "YouTube without Shorts", false),
    ("noai", "Hide AI on YouTube, Google and DuckDuckGo", false),
    ("noends", "YouTube without cards over the film", false),
    ("noextras", "YouTube without mixes, games and promotions", false),
    ("nocomments", "YouTube without comments", false),
];

/// Where the tabs are: `[browser] layout` and its name. The first leaves the
/// browser's own setting alone.
pub const LAYOUTS: &[(&str, &str)] = &[
    ("own", "As set in the browser"),
    ("left", "Vertical, on the left"),
    ("right", "Vertical, on the right"),
    ("chrome", "Like Chrome"),
    ("safari", "Like Safari"),
    ("compact", "Compact, one bar"),
    ("side-left", "Everything on the left"),
    ("side-right", "Everything on the right"),
];

pub fn layout(c: &Choices) -> usize {
    c.get("layout").and_then(|l| LAYOUTS.iter().position(|o| o.0 == l)).unwrap_or(0)
}

pub fn set_layout(c: &mut Choices, i: usize) {
    match i % LAYOUTS.len() {
        0 => c.remove("layout"),
        i => c.insert("layout".into(), LAYOUTS[i].0.into()),
    };
}

/// What differs from the defaults, "on" or "off" (and the layout's name).
pub type Choices = BTreeMap<String, String>;

pub fn is_on(c: &Choices, key: &str) -> bool {
    match c.get(key) {
        Some(v) => matches!(v.as_str(), "on" | "true"),
        None => OPTIONS.iter().any(|o| o.0 == key && o.2),
    }
}

pub fn toggle(c: &mut Choices, key: &str) {
    let now = !is_on(c, key);
    if OPTIONS.iter().any(|o| o.0 == key && o.2 == now) {
        c.remove(key);
    } else {
        c.insert(key.into(), if now { "on" } else { "off" }.into());
    }
}

/// Sites that get the system's font: "reddit.com github.com", or "*".
pub fn font_sites(c: &Choices) -> Vec<String> {
    let host = |s: &str| {
        let s = s.trim().rsplit("://").next().unwrap_or("").split(['/', ':', '?']).next().unwrap_or("").trim_start_matches("www.").to_lowercase();
        (s == "*" || (s.contains('.') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-'))).then_some(s)
    };
    c.get("fonts").map(|l| l.split([' ', ',', ';']).filter_map(host).collect()).unwrap_or_default()
}

pub fn set_font_sites(c: &mut Choices, text: &str) {
    c.insert("fonts".into(), text.into());
    match font_sites(c).join(" ") {
        s if s.is_empty() => c.remove("fonts"),
        s => c.insert("fonts".into(), s),
    };
}

/// Our own face in regular, medium and bold, from the shell.
static FACES: std::sync::OnceLock<[&'static [u8]; 3]> = std::sync::OnceLock::new();
const FACE_FILES: [(&str, u16); 3] = [("leafy-regular.ttf", 400), ("leafy-medium.ttf", 500), ("leafy-bold.ttf", 700)];

pub fn set_faces(faces: [&'static [u8]; 3]) {
    let _ = FACES.set(faces);
}

/// Code and fonts made of icons keep theirs.
fn font_sheet(theme: &Theme, sites: &[String]) -> String {
    if sites.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    let mut family = format!("\"{}\"", theme.font_family.replace(['"', '\\'], ""));
    if FACES.get().is_some() && theme.font_family == leafy_core::theme::DEFAULT_FONT {
        family = "\"Leafy UI\"".into();
        for (file, weight) in FACE_FILES {
            out += &format!("@font-face {{ font-family: \"Leafy UI\"; font-weight: {weight}; src: url(\"{file}\"); }}\n");
        }
    }
    let rules = if sites.iter().any(|s| s == "*") { vec!["regexp(\"^https?:.*\")".to_string()] } else { sites.iter().map(|s| format!("domain(\"{s}\")")).collect() };
    out + &format!("@-moz-document {} {{\n  :not(i, pre, code, kbd, samp, textarea.code, pre *, code *, svg *, math *, [class*=\"icon\" i], [class*=\"symbol\" i], [class*=\"fa-\"], [class*=\"glyph\" i], [class*=\"code\" i], [class*=\"mono\" i]) {{ font-family: {family}, system-ui, sans-serif !important; }}\n}}\n", rules.join(", "))
}

/// The corners of the system on pages and in the browser. Round things stay
/// round.
fn smooth_sheet(smoothing: f32) -> String {
    let k = 1.0 + 0.55 * smoothing.clamp(0.0, 1.0);
    format!("*, *::before, *::after {{ corner-shape: superellipse({k:.2}) !important; }}\n:is(button, a[role=\"button\"], [role=\"button\"], [role=\"switch\"], [role=\"radio\"], input, toolbarbutton, .toolbarbutton-1, #urlbar-background, [class*=\"avatar\" i], [class*=\"icon\" i], [class*=\"chip\" i], [class*=\"pill\" i], [class*=\"badge\" i], [class*=\"circle\" i], [class*=\"button\" i], [class*=\"btn\" i], [class*=\"spinner\" i], [class*=\"dot\" i], [class*=\"toggle\" i]), :is([class*=\"avatar\" i], [class*=\"icon\" i], [class*=\"button\" i]) * {{ corner-shape: round !important; }}\n")
}

/// A session in a window belongs to another desktop, and the browser with it.
static OURS: AtomicBool = AtomicBool::new(false);

pub fn allow() {
    OURS.store(true, Ordering::Relaxed);
}

fn allowed() -> bool {
    OURS.load(Ordering::Relaxed) || std::env::var_os("LEAFY_BROWSER_SYNC").is_some()
}

// ---- style sheets ----------------------------------------------------------

fn hsl(c: Color) -> String {
    let [r, g, b] = [c.r, c.g, c.b].map(|v| v as f32 / 255.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let (l, d) = ((hi + lo) * 0.5, hi - lo);
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let h = match () {
        _ if d == 0.0 => 0.0,
        _ if hi == r => ((g - b) / d).rem_euclid(6.0),
        _ if hi == g => (b - r) / d + 2.0,
        _ => (r - g) / d + 4.0,
    };
    format!("{:.0} {:.0}% {:.0}%", h * 60.0, s * 100.0, l * 100.0)
}

fn is_dark(theme: &Theme) -> bool {
    theme.roles.surface.luminance() < 0.5
}

/// Takes out `/*[name*/ … /*]*/` when `name` is off.
fn without(css: &str, name: &str) -> String {
    let Some((before, rest)) = css.split_once(&format!("/*[{name}*/")) else { return css.into() };
    let after = rest.split_once("/*]*/").map_or("", |p| p.1);
    format!("{before}{after}")
}

/// As the panels' rim: light from above on the edge, fainter around.
fn rim(theme: &Theme) -> String {
    let b = theme.fx.border.clamp(0.0, 4.0);
    if b <= 0.0 {
        return "0 0 transparent".into();
    }
    let w = b.clamp(1.0, 1.5);
    let k = (b / 1.5).clamp(0.4, 1.0);
    format!("inset 0 {w:.1}px {w:.1}px -{:.1}px rgba(255,255,255,{:.2}), inset 0 -{w:.1}px {w:.1}px -{w:.1}px rgba(255,255,255,{:.2}), inset 0 0 0 {:.1}px rgba(255,255,255,{:.2})", w * 0.5, 0.55 * k, 0.3 * k, w * 0.6, 0.1 * k)
}

fn fill(css: &str, theme: &Theme, see_through: bool) -> String {
    let r = &theme.roles;
    let glass = if see_through { theme.glass_coverage().clamp(0.45, 1.0) } else { 1.0 };
    let color = |name: &str| {
        Some(match name {
            "base" => r.container,
            "mantle" => r.surface,
            "surface0" => r.container_high,
            "surface1" => r.container_highest,
            "surface2" => r.container_highest.mix(r.on_surface, 0.14),
            "text" => r.on_surface,
            "subtext" => r.on_surface_variant,
            "accent" => r.primary,
            "onAccent" => r.on_primary,
            "red" => r.error,
            _ => return None,
        })
    };
    let one = |token: &str| -> Option<String> {
        match token {
            "scheme" => return Some(if is_dark(theme) { "dark" } else { "light" }.into()),
            // Black pictures of text on a dark theme.
            "flip" => return Some(if is_dark(theme) { "invert(1) hue-rotate(180deg)" } else { "none" }.into()),
            "font" => return Some("system-ui".into()),
            // The rim of the system's glass, or none when it is off there.
            "rim" => return Some(rim(theme)),
            "edge" => return Some(if theme.fx.border > 0.0 { format!("rgba({},{},{},0.12)", r.on_surface.r, r.on_surface.g, r.on_surface.b) } else { "transparent".into() }),
            _ => {}
        }
        let (name, alpha) = token.split_once('/').unwrap_or((token, ""));
        let c = color(name)?;
        let a = match alpha {
            "" => return Some(c.to_hex()[..7].into()),
            "hsl" => return Some(hsl(c)),
            "g" | "pa" => glass,
            "g1" => (glass + 0.1).min(1.0),
            "g2" => (glass + 0.25).min(1.0),
            n => n.parse().ok()?,
        };
        Some(format!("rgba({},{},{},{a:.2})", c.r, c.g, c.b))
    };
    // `@` also starts CSS's own rules; those stay as they are.
    let mut out = String::with_capacity(css.len() + 4096);
    let mut rest = css;
    while let Some(at) = rest.find('@') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.split_once('@').and_then(|(token, after)| Some((one(token)?, after))) {
            Some((text, after)) => {
                out.push_str(&text);
                rest = after;
            }
            None => out.push('@'),
        }
    }
    out + rest
}

/// What is to be hidden on websites: the parts of `tidy.css` turned on.
fn tidy(c: &Choices) -> String {
    let parts = TIDY.split("/* == ").filter_map(|p| p.split_once(" == */\n"));
    parts.filter(|p| is_on(c, p.0)).map(|p| p.1).collect()
}

/// The script for YouTube's pages, when one of its switches is on.
fn youtube_script(c: &Choices) -> Option<String> {
    let [h264, play] = ["h264", "ytplay"].map(|k| is_on(c, k));
    (h264 || play).then(|| include_str!("../assets/youtube/page.js").replace("@h264@", &h264.to_string()).replace("@ytplay@", &play.to_string()))
}

const YOUTUBE: &str = r#""matches":["*://*.youtube.com/*","*://*.youtube-nocookie.com/*"],"js":["page.js"],"run_at":"document_start","all_frames":true,"world":"MAIN""#;

/// The add-on of the Firefox family for YouTube.
fn youtube_addon(c: &Choices) -> Vec<(&'static str, String)> {
    let mobile = is_on(c, "youtube");
    let script = youtube_script(c);
    let mut files = Vec::new();
    let mut parts = String::new();
    if mobile {
        parts += "\n  \"permissions\": [\"webRequest\", \"webRequestBlocking\", \"*://*.youtube.com/*\"],\n  \"background\": { \"scripts\": [\"main.js\"] },";
        files.push(("main.js", include_str!("../assets/youtube/main.js").to_string()));
    }
    if let Some(js) = script {
        parts += &format!("\n  \"content_scripts\": [{{{YOUTUBE}}}],");
        files.push(("page.js", js));
    }
    if !files.is_empty() {
        // Another version whenever anything in it changes.
        let all: String = files.iter().map(|f| f.1.as_str()).collect();
        let version = format!("1.{}", crc32(all.as_bytes()) >> 8);
        files.insert(0, ("manifest.json", include_str!("../assets/youtube/manifest.json").replace("@parts@", &parts).replace("@version@", &version)));
    }
    files
}

fn sheets(theme: &Theme, c: &Choices, smoothing: f32) -> [String; 2] {
    let fonts = font_sheet(theme, &font_sites(c));
    let bars = match LAYOUTS[layout(c)].0 {
        "safari" => SAFARI.to_string(),
        "compact" => COMPACT.to_string(),
        side @ ("side-left" | "side-right") => SIDE.replace("@SIDE@", &side[5..]),
        _ => String::new(),
    };
    let tidy = tidy(c);
    if !is_on(c, "look") {
        return [bars, fonts + &tidy];
    }
    let glass = is_on(c, "glass");
    let mut pages = String::new();
    if is_on(c, "pages") {
        pages = PAGES.to_string();
        for part in ["text", "deep"] {
            if !is_on(c, part) {
                pages = without(&pages, part);
            }
        }
        if is_on(c, "sites") {
            pages += SITES;
        }
        if is_on(c, "controls") {
            pages += CONTROLS;
        }
        if !is_on(c, "clearpages") {
            pages += OPAQUE;
        }
    } else if is_on(c, "controls") {
        // Their own colours, our shapes.
        pages = CONTROLS.lines().filter(|l| l.starts_with('@') || !l.contains('@')).map(|l| format!("{l}\n")).collect();
    }
    let [mut chrome, mut pages] = [&format!("{CHROME}{bars}"), &pages].map(|css| fill(css, theme, glass));
    if smoothing > 0.05 {
        chrome += &smooth_sheet(smoothing);
        if !pages.is_empty() {
            pages += &format!("@-moz-document regexp(\"^(https?|about):.*\") {{\n{}}}\n", smooth_sheet(smoothing));
        }
    }
    [chrome, fonts + &pages + &tidy]
}

/// Pages stretch past their ends too (`[input] bounce`).
static BOUNCE: AtomicBool = AtomicBool::new(false);

pub fn set_bounce(on: bool) {
    BOUNCE.store(on, Ordering::Relaxed);
}

pub fn bounce() -> bool {
    BOUNCE.load(Ordering::Relaxed)
}

/// LibreWolf tells every website that the system is light, and gets white
/// boxes back. Everything else it hides stays hidden.
fn seen_dark(c: &Choices) -> Vec<(&'static str, &'static str)> {
    if is_on(c, "fingerprint") || !is_on(c, "look") {
        return Vec::new();
    }
    vec![
        ("privacy.resistFingerprinting", "false"),
        ("privacy.fingerprintingProtection", "true"),
        ("privacy.fingerprintingProtection.overrides", "\"+AllTargets,-CSSPrefersColorScheme\""),
    ]
}

fn prefs(theme: &Theme, c: &Choices) -> Vec<(&'static str, &'static str)> {
    let mut out = Vec::new();
    // Sheets there are even without our colours.
    let own = !font_sites(c).is_empty() || !tidy(c).is_empty();
    if bounce() {
        out.push(("apz.overscroll.enabled", "true"));
    }
    if is_on(c, "look") {
        let mode = if is_dark(theme) { "0" } else { "1" };
        out.extend([
            ("toolkit.legacyUserProfileCustomizations.stylesheets", "true"),
            ("svg.context-properties.content.enabled", "true"),
            ("browser.uidensity", "1"),
            ("layout.css.corner-shape.enabled", "true"),
            // The desktop's title bar, as on every other window.
            ("browser.tabs.inTitlebar", "0"),
            ("browser.theme.toolbar-theme", mode),
            ("browser.theme.content-theme", mode),
            ("layout.css.prefers-color-scheme.content-override", mode),
            ("browser.newtabpage.activity-stream.newtabWallpapers.enabled", "false"),
        ]);
        if is_on(c, "glass") {
            out.extend([("browser.tabs.allow_transparent_browser", "true"), ("widget.wayland.opaque-region.enabled", "false")]);
        }
    }
    if !is_on(c, "look") && own {
        out.push(("toolkit.legacyUserProfileCustomizations.stylesheets", "true"));
    }
    let vertical = match LAYOUTS[layout(c)].0 {
        "own" => None,
        "left" | "side-left" => Some(("true", "true")),
        "right" | "side-right" => Some(("true", "false")),
        _ => Some(("false", "true")),
    };
    if let Some((vertical, left)) = vertical {
        if vertical == "true" {
            out.push(("sidebar.revamp", "true"));
        }
        out.extend([("sidebar.verticalTabs", vertical), ("sidebar.position_start", left)]);
        if !is_on(c, "look") && !own {
            out.push(("toolkit.legacyUserProfileCustomizations.stylesheets", "true"));
        }
    }
    let private: &[(&str, &[(&str, &str)])] = &[
        ("youtube", ADDON_PREFS),
        ("h264", ADDON_PREFS),
        ("ytplay", ADDON_PREFS),
        ("shorturl", BAR_PREFS),
        ("copyurl", BAR_PREFS),
        ("tracking", &[
            ("privacy.trackingprotection.enabled", "true"),
            ("privacy.trackingprotection.socialtracking.enabled", "true"),
            ("privacy.trackingprotection.fingerprinting.enabled", "true"),
            ("privacy.trackingprotection.cryptomining.enabled", "true"),
        ]),
        ("https", &[("dom.security.https_only_mode", "true")]),
        ("dnt", &[("privacy.donottrackheader.enabled", "true"), ("privacy.globalprivacycontrol.enabled", "true")]),
        ("clear", &[
            ("privacy.sanitize.sanitizeOnShutdown", "true"),
            ("privacy.clearOnShutdown.cache", "true"),
            ("privacy.clearOnShutdown.cookies", "false"),
            ("privacy.clearOnShutdown.history", "true"),
            ("privacy.clearOnShutdown.downloads", "true"),
            ("privacy.clearOnShutdown_v2.cache", "true"),
            ("privacy.clearOnShutdown_v2.cookiesAndStorage", "false"),
            ("privacy.clearOnShutdown_v2.historyFormDataAndDownloads", "true"),
        ]),
        ("dns", &[("network.trr.mode", "2"), ("network.trr.uri", "\"https://mozilla.cloudflare-dns.com/dns-query\"")]),
        ("webrtc", &[("media.peerconnection.ice.default_address_only", "true")]),
        ("cookies", &[("network.cookie.cookieBehavior", "5")]),
        ("fingerprint", &[("privacy.resistFingerprinting", "true")]),
    ];
    for (_, list) in private.iter().filter(|p| is_on(c, p.0)) {
        for pref in list.iter() {
            if !out.contains(pref) {
                out.push(*pref);
            }
        }
    }
    out
}

/// An add-on put in the profile starts by itself.
const ADDON_PREFS: &[(&str, &str)] = &[
    ("extensions.autoDisableScopes", "0"),
    ("extensions.startupScanScopes", "1"),
    ("xpinstall.signatures.required", "false"),
];

const BAR_PREFS: &[(&str, &str)] = &[
    ("extensions.autoDisableScopes", "0"),
    ("extensions.startupScanScopes", "1"),
    ("xpinstall.signatures.required", "false"),
    ("extensions.experiments.enabled", "true"),
];

// ---- the add-ons -----------------------------------------------------------

const ADDON: &str = "extensions/leafy-youtube@leafyui.xpi";
const BAR: &str = "extensions/leafy-bar@leafyui.xpi";

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())))
}

/// A zip file with nothing compressed, the same bytes every time.
fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let (mut out, mut index) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let at = out.len() as u32;
        // Version, flags, method, time, date (1 Jan 1980).
        let mut head = vec![10, 0, 0, 0, 0, 0, 0, 0, 0x21, 0];
        for v in [crc32(text.as_bytes()), text.len() as u32, text.len() as u32, name.len() as u32] {
            head.extend(v.to_le_bytes());
        }
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.bytes().chain(text.bytes()));
        index.extend(b"PK\x01\x02\x0a\0");
        index.extend(&head);
        index.extend([0; 10]);
        index.extend(at.to_le_bytes());
        index.extend(name.bytes());
    }
    let (at, n) = (out.len() as u32, files.len() as u8);
    out.extend(&index);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([n, 0, n, 0]);
    out.extend((index.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

/// Only builds that take unsigned add-ons (LibreWolf) load it.
fn put_addon(profile: &Path, name: &str, on: bool, files: &[(&str, &str)]) {
    let path = profile.join(name);
    if !on {
        let _ = fs::remove_file(path);
        return;
    }
    let bytes = zip(files);
    if fs::read(&path).ok().as_deref() != Some(&bytes) {
        let _ = path.parent().map(fs::create_dir_all);
        let _ = fsio::save(&path, &bytes);
    }
}

// ---- profiles --------------------------------------------------------------

/// The text outside our block.
fn outside(text: &str) -> String {
    match (text.find(BEGIN), text.rfind(END)) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &text[..a], text[b + END.len()..].trim_start_matches('\n')),
        _ => text.into(),
    }
}

fn with_block(text: &str, block: &str) -> String {
    let mut out = outside(text);
    if !block.is_empty() {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out += &format!("{BEGIN}\n{block}{END}\n");
    }
    out
}

/// Writes only what changed.
fn put(path: &Path, block: &str) {
    let mut old = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        // Not text, or closed to us: not ours to replace.
        Err(_) => return,
    };
    let was = old.clone();
    // Glitter's sheet would show through ours. It is put aside, and Glitter
    // writes its own again when it runs.
    if !block.is_empty() && old.contains("GlitterUI") && path.extension().is_some_and(|e| e == "css") && !old.contains(BEGIN) {
        if fsio::save(&path.with_extension("css.glitter"), old.as_bytes()).is_err() {
            return;
        }
        old.clear();
    }
    let new = with_block(&old, block);
    if new != was {
        let _ = path.parent().map(fs::create_dir_all);
        if let Err(e) = fsio::save(path, new.as_bytes()) {
            eprintln!("leafyui: browser: {}: {e}", path.display());
        }
    }
}

/// `user_pref("name", value);` → name.
fn pref_name(line: &str) -> Option<&str> {
    line.strip_prefix("user_pref(\"")?.split('"').next()
}

/// The browser keeps `lock` as a link to "address:+pid" while it runs.
fn is_running(profile: &Path) -> bool {
    let Ok(to) = fs::read_link(profile.join("lock")) else { return false };
    let pid = to.to_string_lossy().rsplit('+').next().and_then(|p| p.parse::<u32>().ok());
    // In Flatpak's own numbering the pid says nothing.
    profile.components().any(|c| c.as_os_str() == ".var") || pid.is_some_and(|p| Path::new(&format!("/proc/{p}")).exists())
}

fn put_prefs(profile: &Path, list: &[(&str, &str)]) {
    let path = profile.join("user.js");
    let text = fs::read_to_string(&path).unwrap_or_default();
    let ours = text.split_once(BEGIN).and_then(|(_, r)| r.split_once(END)).map_or("", |p| p.0);
    let mut block: String = list.iter().map(|(k, v)| format!("user_pref(\"{k}\", {v});\n")).collect();
    // The browser copies user.js into prefs.js, so what is no longer wanted
    // has to go from both; prefs.js is the browser's while it runs.
    let gone: Vec<&str> = ours.lines().filter(|l| pref_name(l).is_some_and(|n| !list.iter().any(|p| p.0 == n))).collect();
    if !gone.is_empty() {
        let file = profile.join("prefs.js");
        let names: Vec<&str> = gone.iter().filter_map(|l| pref_name(l)).collect();
        let cleaned = !is_running(profile)
            && fs::read_to_string(&file).is_ok_and(|t| {
                let kept: String = t.split_inclusive('\n').filter(|l| !pref_name(l).is_some_and(|n| names.contains(&n))).collect();
                kept == t || fsio::save(&file, kept.as_bytes()).is_ok()
            });
        if !cleaned {
            // Next time.
            gone.iter().for_each(|l| block += &format!("{l}\n"));
        }
    }
    put(&path, &block);
}

/// Web apps run in the Firefox family in profiles of their own.
pub fn web_dir() -> PathBuf {
    leafy_core::paths::data_dir().join("web")
}

/// The browser's profile that was used last.
pub fn main_profile() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    profiles(&home, None).into_iter().max_by_key(|p| fs::metadata(p.join("prefs.js")).and_then(|m| m.modified()).ok())
}

fn profiles(home: &Path, web: Option<&Path>) -> Vec<PathBuf> {
    const ROOTS: &[&str] = &[
        ".mozilla/firefox",
        ".config/mozilla/firefox",
        ".librewolf",
        ".config/librewolf",
        ".config/librewolf/librewolf",
        ".zen",
        ".config/zen",
        ".floorp",
        ".config/floorp",
        ".waterfox",
        ".config/waterfox",
        ".var/app/org.mozilla.firefox/.mozilla/firefox",
        ".var/app/org.mozilla.firefox/config/mozilla/firefox",
        ".var/app/io.gitlab.librewolf-community/.librewolf",
        ".var/app/io.gitlab.librewolf-community/config/librewolf/librewolf",
        ".var/app/app.zen_browser.zen/.zen",
        ".var/app/one.ablaze.floorp/.floorp",
        ".var/app/net.waterfox.waterfox/.waterfox",
    ];
    let mut found: Vec<PathBuf> = ROOTS
        .iter()
        .filter_map(|r| fs::read_dir(home.join(r)).ok())
        .flat_map(|d| d.flatten().map(|e| e.path()))
        .filter(|p| p.join("prefs.js").is_file())
        .chain(web.and_then(|w| fs::read_dir(w).ok()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("user.js").is_file()))
        .collect();
    found.sort();
    found
}

/// Every profile gets the theme (or loses it, when it is switched off).
pub fn sync(theme: &Theme, choices: &Choices, smoothing: f32) {
    if let Some(home) = std::env::var_os("HOME").filter(|_| allowed()) {
        sync_in(Path::new(&home), Some(&web_dir()), theme, choices, smoothing);
    }
}

fn sync_in(home: &Path, web: Option<&Path>, theme: &Theme, choices: &Choices, smoothing: f32) {
    let found = profiles(home, web);
    if found.is_empty() {
        return;
    }
    let [chrome, pages] = sheets(theme, choices, smoothing);
    let prefs = prefs(theme, choices);
    for p in found {
        put(&p.join("chrome/userChrome.css"), &chrome);
        if let Some(faces) = FACES.get().filter(|_| pages.contains("@font-face")) {
            for (bytes, (file, _)) in faces.iter().zip(FACE_FILES) {
                let path = p.join("chrome").join(file);
                if fs::metadata(&path).map_or(true, |m| m.len() != bytes.len() as u64) {
                    let _ = path.parent().map(fs::create_dir_all);
                    let _ = fsio::save(&path, bytes);
                }
            }
        }
        put(&p.join("chrome/userContent.css"), &pages);
        put_prefs(&p, &[prefs.clone(), if p.to_string_lossy().contains("librewolf") { seen_dark(choices) } else { Vec::new() }].concat());
        let youtube = youtube_addon(choices);
        let files: Vec<(&str, &str)> = youtube.iter().map(|f| (f.0, f.1.as_str())).collect();
        put_addon(&p, ADDON, !files.is_empty(), &files);
        let (short, copy) = (is_on(choices, "shorturl"), is_on(choices, "copyurl"));
        let main = include_str!("../assets/bar/main.js").replace("SHORT", &short.to_string()).replace("COPY", &copy.to_string());
        put_addon(&p, BAR, short || copy, &[
            ("manifest.json", include_str!("../assets/bar/manifest.json")),
            ("schema.json", include_str!("../assets/bar/schema.json")),
            ("main.js", &main),
            ("api.js", include_str!("../assets/bar/api.js")),
        ]);
    }
}

/// LeafyUI goes away: every profile as it was without it. `false` (and
/// nothing done) while one of the browsers runs: its settings are its own then.
pub fn leave() -> bool {
    std::env::var_os("HOME").is_none_or(|home| leave_in(Path::new(&home), Some(&web_dir())))
}

fn leave_in(home: &Path, web: Option<&Path>) -> bool {
    let ours = |p: &PathBuf| ["user.js", "chrome/userChrome.css", "chrome/userContent.css"].iter().any(|f| fs::read_to_string(p.join(f)).is_ok_and(|t| t.contains(BEGIN)));
    let found: Vec<PathBuf> = profiles(home, web).into_iter().filter(ours).collect();
    if found.iter().any(|p| is_running(p)) {
        return false;
    }
    for p in found {
        for f in ["chrome/userChrome.css", "chrome/userContent.css"] {
            put(&p.join(f), "");
        }
        put_prefs(&p, &[]);
        for (file, _) in FACE_FILES {
            let _ = fs::remove_file(p.join("chrome").join(file));
        }
        put_addon(&p, ADDON, false, &[]);
        put_addon(&p, BAR, false, &[]);
        // Files with nothing else in them were made here.
        for f in ["user.js", "chrome/userChrome.css", "chrome/userContent.css"] {
            if fs::read_to_string(p.join(f)).is_ok_and(|t| t.trim().is_empty()) {
                let _ = fs::remove_file(p.join(f));
            }
        }
        let _ = fs::remove_dir(p.join("chrome"));
    }
    true
}

// ---- starting --------------------------------------------------------------

const FOXES: &[&str] = &["firefox", "librewolf", "zen", "floorp", "waterfox"];
const CHROMES: &[&str] = &["chromium", "chrome", "brave", "vivaldi", "microsoft-edge", "helium", "thorium", "opera"];

/// The program's place in the command and its name; Flatpak's is the app's id.
fn program(cmd: &str) -> Option<(usize, String)> {
    let mut words = cmd.split_whitespace().map(|w| (w.as_ptr() as usize - cmd.as_ptr() as usize + w.len(), w));
    let base = |w: &str| w.trim_matches(['"', '\'']).rsplit('/').next().unwrap_or("").to_lowercase();
    let (end, first) = words.next()?;
    let first = base(first);
    if first != "flatpak" {
        return Some((end, first));
    }
    words.find(|(_, w)| !w.starts_with('-') && *w != "run").map(|(end, w)| (end, base(w)))
}

fn is_one_of(name: &str, list: &[&str]) -> bool {
    // "google-chrome-stable", "com.brave.Browser", "Helium.AppImage"
    name.split(['.', '-', '_']).any(|part| list.contains(&part)) || list.iter().any(|l| name.starts_with(l) && l.contains('-'))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Family {
    Firefox,
    Chromium,
}

/// Which family the browser of a command is.
pub fn family(cmd: &str) -> Option<Family> {
    let (_, name) = program(cmd)?;
    if is_one_of(&name, FOXES) {
        return Some(Family::Firefox);
    }
    is_one_of(&name, CHROMES).then_some(Family::Chromium)
}

/// Where a browser of the Firefox family is installed, as it sees it itself.
fn program_dir(name: &str, flatpak: Option<&str>, cmd: &str) -> Option<String> {
    let short = if name.contains("librewolf") { "librewolf" } else { "firefox" };
    let is = |d: &Path| d.join("application.ini").is_file();
    if let Some(id) = flatpak {
        let mine = leafy_core::paths::home().join(".local/share/flatpak");
        return [mine, "/var/lib/flatpak".into()].iter().find_map(|r| {
            let lib = r.join("app").join(id).join("current/active/files");
            ["lib", "lib64", ""].iter().map(|l| Path::new(l).join(short)).find(|d| is(&lib.join(d))).map(|d| format!("/app/{}", d.display()))
        });
    }
    // The command is the program, a link to it or a script that starts it.
    let first = cmd.split_whitespace().next()?.trim_matches(['"', '\'']);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let file = std::env::split_paths(&path).map(|d| d.join(first)).find(|p| p.is_file()).unwrap_or(first.into());
    let real = fs::canonicalize(&file).ok()?;
    let beside = real.parent().map(Path::to_path_buf);
    let text = fs::read(&real).ok().filter(|b| b.starts_with(b"#!")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let named = text.split([' ', '"', '\'', '\n']).filter(|w| w.starts_with('/')).filter_map(|w| Path::new(w).parent().map(Path::to_path_buf));
    let usual = ["/usr/lib", "/usr/lib64", "/opt", "/usr/local/lib"].iter().map(|d| Path::new(d).join(short));
    beside.into_iter().chain(named).chain(usual).find(|d| is(d)).map(|d| d.display().to_string())
}

/// A browser that never ran has no profile to dress, and would look like a
/// stranger until its second start: it gets one, as it would make itself.
fn first_profile(home: &Path, name: &str, cmd: &str) {
    let (dir, new) = match () {
        _ if name.contains("librewolf") => (".librewolf", ".config/librewolf/librewolf"),
        _ if is_one_of(name, &["firefox"]) => (".mozilla/firefox", ".config/mozilla/firefox"),
        _ => return,
    };
    let flatpak = cmd.trim_start().starts_with("flatpak") || cmd.contains("/flatpak ");
    let id = cmd.split_whitespace().find(|w| w.to_lowercase() == name).unwrap_or(name);
    let home = if flatpak { home.join(".var/app").join(id) } else { home.to_path_buf() };
    let config = std::env::var_os("XDG_CONFIG_HOME").map(|c| PathBuf::from(c).join(new.trim_start_matches(".config/")));
    let known = [home.join(dir), home.join(new), home.join(new.replacen(".config", "config", 1))];
    if known.iter().chain(config.as_ref().filter(|_| !flatpak)).any(|d| d.join("profiles.ini").exists()) {
        return;
    }
    // It takes a profile for its own when this says it used it before.
    let Some(program) = program_dir(name, flatpak.then_some(id), cmd) else { return };
    let root = home.join(dir);
    let profile = root.join("leafy.default-release");
    let used = format!("[Compatibility]\nLastVersion=1.0_0/0\nLastOSABI=Linux_x86_64-gcc3\nLastPlatformDir={program}\nLastAppDir={program}/browser\n");
    if fs::create_dir_all(&profile).is_ok() && fs::write(profile.join("prefs.js"), "").is_ok() && fs::write(profile.join("compatibility.ini"), used).is_ok() {
        let _ = fsio::save(&root.join("profiles.ini"), b"[Profile0]\nName=default-release\nIsRelative=1\nPath=leafy.default-release\nDefault=1\n\n[General]\nStartWithLastProfile=1\nVersion=2\n");
    }
}

/// A browser about to start: the Firefox family gets fresh style sheets,
/// the Chromium family a theme from our colour.
pub fn dress(cmd: &str, theme: &Theme, choices: &Choices, smoothing: f32) -> String {
    let Some((end, name)) = program(cmd) else { return cmd.into() };
    if !allowed() {
        return cmd.into();
    }
    // `leafy-app web`, a web app.
    if is_one_of(&name, FOXES) || (name == "leafy-app" && ["web ", "ai "].iter().any(|w| cmd[end..].trim_start_matches('"').trim_start().starts_with(w))) {
        if let Some(home) = std::env::var_os("HOME") {
            first_profile(Path::new(&home), &name, cmd);
        }
        sync(theme, choices, smoothing);
        return cmd.into();
    }
    chromium::dress(cmd, end, &name, theme, choices, smoothing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use leafy_core::color::{Mode, Variant};

    fn theme(mode: Mode) -> Theme {
        Theme::from_seed(Color::from_hex("#1a73e8").unwrap(), mode, Variant::TonalSpot)
    }

    #[test]
    fn the_sheets_have_no_holes() {
        let mut c = Choices::new();
        for all in [true, false] {
            if !all {
                toggle(&mut c, "text");
                toggle(&mut c, "deep");
                toggle(&mut c, "controls");
            }
            for css in sheets(&theme(Mode::Dark), &c, 0.8) {
                for word in css.split('@').skip(1) {
                    assert!(word.starts_with("-moz-document") || word.starts_with("keyframes "), "unknown colour: {}", &word[..word.len().min(20)]);
                }
                assert_eq!(css.matches('{').count(), css.matches('}').count());
                assert!(css.contains(&theme(Mode::Dark).roles.primary.to_hex()[..7]));
            }
        }
        let small = &sheets(&theme(Mode::Light), &c, 0.8)[1];
        assert!(!small.contains("h1, h2, h3, h4") && small.contains("color-scheme: light"));
        toggle(&mut c, "controls");
        toggle(&mut c, "clearpages");
        assert!(sheets(&theme(Mode::Dark), &c, 0.8)[1].contains("html:root { background-color: #"));
        toggle(&mut c, "clearpages");
        toggle(&mut c, "pages");
        let shapes = &sheets(&theme(Mode::Dark), &c, 0.0)[1];
        assert!(shapes.contains("border-radius: 999px") && !shapes.contains(&theme(Mode::Dark).roles.primary.to_hex()[..7]));
        toggle(&mut c, "pages");
        toggle(&mut c, "look");
        assert!(sheets(&theme(Mode::Dark), &c, 0.8).iter().all(|s| s.is_empty()));
        toggle(&mut c, "look");
        assert!(!c.contains_key("look"), "only what differs is kept");
    }

    #[test]
    fn leaving_gives_the_profile_back() {
        let home = std::env::temp_dir().join(format!("leafy-leave-{}", std::process::id()));
        let p = home.join(".librewolf/a.default");
        fs::create_dir_all(p.join("chrome")).unwrap();
        let (css, prefs) = ("#mine { color: red }\n", "user_pref(\"my.own\", 1);\n");
        fs::write(p.join("chrome/userChrome.css"), css).unwrap();
        fs::write(p.join("prefs.js"), prefs).unwrap();
        let mut c = Choices::new();
        toggle(&mut c, "h264");
        sync_in(&home, None, &theme(Mode::Dark), &c, 0.8);
        // As the browser does when it starts.
        let user = fs::read_to_string(p.join("user.js")).unwrap();
        fs::write(p.join("prefs.js"), format!("{prefs}{}", user.lines().filter(|l| l.starts_with("user_pref")).map(|l| format!("{l}\n")).collect::<String>())).unwrap();
        std::os::unix::fs::symlink(format!("127.0.0.1:+{}", std::process::id()), p.join("lock")).unwrap();
        assert!(!leave_in(&home, None) && p.join(ADDON).exists());
        fs::remove_file(p.join("lock")).unwrap();
        assert!(leave_in(&home, None));
        assert_eq!(fs::read_to_string(p.join("chrome/userChrome.css")).unwrap(), css);
        assert_eq!(fs::read_to_string(p.join("prefs.js")).unwrap(), prefs);
        assert!(!p.join("user.js").exists() && !p.join("chrome/userContent.css").exists() && !p.join(ADDON).exists());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn the_add_on_comes_and_goes() {
        let p = std::env::temp_dir().join(format!("leafy-addon-{}", std::process::id()));
        put_addon(&p, ADDON, true, &[("main.js", "x")]);
        let bytes = fs::read(p.join(ADDON)).unwrap();
        assert!(bytes.starts_with(b"PK\x03\x04") && crc32(b"123456789") == 0xcbf4_3926);
        assert_eq!(bytes, { put_addon(&p, ADDON, true, &[("main.js", "x")]); fs::read(p.join(ADDON)).unwrap() });
        put_addon(&p, ADDON, false, &[]);
        assert!(!p.join(ADDON).exists());
        let _ = fs::remove_dir_all(&p);
    }

    #[test]
    fn youtube_is_tidied_only_as_asked() {
        let mut c = Choices::default();
        assert!(youtube_addon(&c).is_empty() && tidy(&c).is_empty());
        c.insert("noshorts".into(), "on".into());
        c.insert("h264".into(), "on".into());
        assert!(tidy(&c).contains("is-shorts") && !tidy(&c).contains("ytd-comments"));
        let files = youtube_addon(&c);
        assert_eq!(files.iter().map(|f| f.0).collect::<Vec<_>>(), ["manifest.json", "page.js"]);
        assert!(files[0].1.contains("content_scripts") && !files[0].1.contains("webRequest"));
        assert!(files[1].1.contains("h264 = true, play = false"));
        c.insert("youtube".into(), "on".into());
        let more = youtube_addon(&c);
        assert!(more.len() == 3 && more[0].1.contains("webRequest"));
        for key in TIDY.lines().filter_map(|l| l.strip_prefix("/* == ")?.strip_suffix(" == */")) {
            assert!(OPTIONS.iter().any(|o| o.0 == key), "{key}");
        }
    }

    #[test]
    fn chosen_sites_get_the_systems_font() {
        let mut c = Choices::new();
        set_font_sites(&mut c, "https://www.Reddit.com/r/linux, github.com;nonsense x\"{}.com");
        assert_eq!(font_sites(&c), ["reddit.com", "github.com"]);
        assert!(sheets(&theme(Mode::Dark), &c, 0.0)[1].contains("domain(\"reddit.com\"), domain(\"github.com\")"));
        set_font_sites(&mut c, "*");
        assert!(font_sheet(&theme(Mode::Dark), &font_sites(&c)).contains("regexp"));
        set_font_sites(&mut c, "");
        assert!(c.is_empty());
        assert_eq!((family("flatpak run com.brave.Browser"), family("/usr/bin/librewolf"), family("vlc")), (Some(Family::Chromium), Some(Family::Firefox), None));
    }

    #[test]
    fn the_layouts_go_round() {
        let mut c = Choices::new();
        assert!(prefs(&theme(Mode::Dark), &c).iter().all(|p| !p.0.starts_with("sidebar")));
        for i in 1..LAYOUTS.len() {
            set_layout(&mut c, i);
            assert_eq!(layout(&c), i);
            let has = |k: &str, v: &str| prefs(&theme(Mode::Dark), &c).contains(&(k, v)) as u8;
            assert_eq!(has("sidebar.verticalTabs", "true"), (i < 3 || LAYOUTS[i].0.starts_with("side-")) as u8);
            assert_eq!(sheets(&theme(Mode::Dark), &c, 0.8)[0].contains("max-width: 620px"), i == 4);
        }
        set_layout(&mut c, LAYOUTS.len());
        assert!(c.is_empty());
    }

    #[test]
    fn a_profile_is_dressed_and_undressed() {
        let home = std::env::temp_dir().join(format!("leafy-browser-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let p = home.join(".config/librewolf/librewolf/abc.default");
        fs::create_dir_all(p.join("chrome")).unwrap();
        fs::write(p.join("prefs.js"), "user_pref(\"mine\", 1);\n").unwrap();
        fs::write(p.join("user.js"), "user_pref(\"own\", 2);\n").unwrap();
        fs::write(p.join("chrome/userChrome.css"), "/* mine */\n").unwrap();
        fs::write(p.join("chrome/userContent.css"), "/* GlitterUI: old */\n").unwrap();
        let read = |f: &str| fs::read_to_string(p.join(f)).unwrap();
        let mut c = Choices::new();
        toggle(&mut c, "https");
        for mode in [Mode::Dark, Mode::Light] {
            sync_in(&home, None, &theme(mode), &c, 0.8);
        }
        assert!(read("chrome/userChrome.css").starts_with("/* mine */\n"));
        assert_eq!(read("chrome/userChrome.css").matches(BEGIN).count(), 1);
        assert!(!read("chrome/userContent.css").contains("GlitterUI"));
        assert_eq!(read("chrome/userContent.css.glitter"), "/* GlitterUI: old */\n");
        assert!(read("user.js").contains("https_only_mode") && read("user.js").contains("toolbar-theme\", 1"));

        // As the browser does; it is running, so its file is left alone.
        fs::write(p.join("prefs.js"), read("prefs.js") + &read("user.js")).unwrap();
        let link = p.join("lock");
        std::os::unix::fs::symlink(format!("127.0.1.1:+{}", std::process::id()), &link).unwrap();
        toggle(&mut c, "https");
        let before = read("prefs.js");
        sync_in(&home, None, &theme(Mode::Dark), &c, 0.8);
        assert_eq!(read("prefs.js"), before);
        assert!(read("user.js").contains("https_only_mode"));
        fs::remove_file(link).unwrap();
        toggle(&mut c, "look");
        sync_in(&home, None, &theme(Mode::Dark), &c, 0.8);
        assert_eq!(read("user.js"), "user_pref(\"own\", 2);\n");
        assert!(read("prefs.js").contains("mine") && !read("prefs.js").contains("https_only"));
        assert_eq!(read("chrome/userChrome.css"), "/* mine */\n");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_new_browser_gets_a_profile_once() {
        let home = std::env::temp_dir().join(format!("leafy-first-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let app = home.join("opt");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("application.ini"), "").unwrap();
        fs::write(app.join("firefox"), "").unwrap();
        let cmd = app.join("firefox").display().to_string();
        std::os::unix::fs::symlink(&cmd, home.join("firefox")).unwrap();
        fs::write(home.join("script"), format!("#!/bin/sh\nexec {cmd} \"$@\"\n")).unwrap();
        for c in ["firefox", "script"] {
            assert_eq!(program_dir("firefox", None, &home.join(c).display().to_string()), Some(app.display().to_string()));
        }
        // (A known profile anywhere, also in the tester's own home, is enough.)
        let old = home.join(".config/mozilla/firefox");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("profiles.ini"), "").unwrap();
        first_profile(&home, "firefox", &cmd);
        assert!(!home.join(".mozilla").exists());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn chromium_starts_in_our_colour() {
        let t = theme(Mode::Dark);
        let p = t.roles.primary;
        let flag = format!("--install-autogenerated-theme={},{},{} --force-dark-mode", p.r, p.g, p.b);
        let run = |cmd: &str| {
            let (end, name) = program(cmd).unwrap();
            chromium::dress(cmd, end, &name, &t, &Choices::new(), 0.8)
        };
        assert_eq!(run("/usr/bin/google-chrome-stable --new-window"), format!("/usr/bin/google-chrome-stable {flag} --new-window"));
        assert_eq!(run("flatpak run --branch=stable com.google.Chrome x"), format!("flatpak run --branch=stable com.google.Chrome {flag} x"));
        for other in ["kitty", "flatpak run org.gimp.GIMP", "/opt/chrome/tool", "librewolf"] {
            assert_eq!(run(other), other);
        }
        assert!(is_one_of("zen-browser", FOXES) && is_one_of("org.mozilla.firefox", FOXES) && !is_one_of("zenity", FOXES));
    }
}
