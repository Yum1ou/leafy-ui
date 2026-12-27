//! The Chromium family. It has no style sheets of the user, so it gets two
//! unpacked extensions when it starts: a theme and the same page styles the
//! Firefox family has. It cannot be see-through either: its background has
//! one exact colour everywhere, which the compositor turns to glass
//! ([`glass_key`]).
//!
//! Google Chrome, Edge and Opera take no extensions from the command line;
//! those start with Chromium's own theme made from our colour.

use super::*;
use std::sync::Mutex;

/// These load no extensions from the command line.
const CLOSED: &[&str] = &["chrome", "microsoft-edge", "opera"];

/// The background of the Chromium that runs, as its files were written.
static KEY: Mutex<Option<Color>> = Mutex::new(None);

fn key_file() -> PathBuf {
    leafy_core::paths::cache_dir().join("chromium-key")
}

/// The colour that is to be glass in a window of this app.
pub fn glass_key(app_id: &str, c: &Choices) -> Option<Color> {
    // Asked on every frame: no text is made for the other apps.
    let name = app_id.as_bytes();
    let has = |p: &str| name.windows(p.len()).any(|w| w.eq_ignore_ascii_case(p.as_bytes()));
    if !["chromium", "brave", "vivaldi", "thorium", "helium", "chrome-"].iter().any(|p| has(p)) || !is_on(c, "glass") || !is_on(c, "look") {
        return None;
    }
    let mut key = KEY.lock().ok()?;
    if key.is_none() {
        // (Black: not one of ours, so nothing.)
        *key = Some(fs::read_to_string(key_file()).ok().and_then(|t| Color::from_hex(t.trim())).unwrap_or(Color::BLACK));
    }
    key.filter(|k| *k != Color::BLACK)
}

/// `@-moz-document` blocks: where they apply, and their rules.
fn blocks(css: &str) -> Vec<(Vec<String>, Vec<String>, String)> {
    let mut out = Vec::new();
    let mut rest = css;
    while let Some(at) = rest.find("@-moz-document ") {
        rest = &rest[at + 15..];
        let Some((head, body)) = rest.split_once(" {\n") else { break };
        let Some(end) = body.find("\n}") else { break };
        rest = &body[end + 2..];
        let (mut matches, mut globs) = (Vec::new(), Vec::new());
        for one in head.split("), ") {
            let Some((kind, what)) = one.trim_end_matches(')').split_once('(') else { continue };
            let what = what.trim_matches('"');
            match kind {
                "domain" => matches.extend([format!("*://{what}/*"), format!("*://*.{what}/*")]),
                "regexp" if what.contains("google") => {
                    matches.push("https://*/*".into());
                    globs.extend(["https://www.google.*".to_string(), "https://google.*".into()]);
                }
                "regexp" if what.starts_with("^http") || what.starts_with("^(http") => matches.extend(["http://*/*".into(), "https://*/*".into()]),
                _ => {}
            }
        }
        if !matches.is_empty() {
            out.push((matches, globs, body[..end].to_string() + "\n"));
        }
    }
    out
}

fn list(items: &[String]) -> String {
    items.iter().map(|m| format!("\"{m}\"")).collect::<Vec<_>>().join(",")
}

/// The page styles as an extension: (file, text).
fn pages(css: &str, theme: &Theme, colour: bool, youtube: Option<String>) -> Vec<(String, String)> {
    let mut parts = blocks(css);
    if colour {
        // Under everything: Chromium's own page is white.
        let s = &theme.roles.surface.to_hex()[..7];
        let scheme = if is_dark(theme) { "dark" } else { "light" };
        parts.push((vec!["http://*/*".into(), "https://*/*".into(), "file:///*".into()], Vec::new(), format!("html:root:root:root {{ background-color: {s} !important; color-scheme: {scheme}; }}\n")));
    }
    let faces: String = css.lines().filter(|l| l.starts_with("@font-face")).map(|l| format!("{}\n", l.replace("url(\"", "url(\"chrome-extension://__MSG_@@extension_id__/"))).collect();
    let mut files = Vec::new();
    let mut scripts = Vec::new();
    for (i, (matches, globs, body)) in parts.into_iter().enumerate() {
        let name = format!("{i}.css");
        let globs = if globs.is_empty() { String::new() } else { format!(",\"include_globs\":[{}]", list(&globs)) };
        scripts.push(format!("{{\"matches\":[{}]{globs},\"css\":[\"{name}\"],\"run_at\":\"document_start\",\"all_frames\":true,\"match_about_blank\":true}}", list(&matches)));
        files.push((name, if body.contains("\"Leafy UI\"") { faces.clone() + &body } else { body }));
    }
    if let Some(js) = youtube {
        scripts.push(format!("{{{YOUTUBE}}}"));
        files.push(("page.js".into(), js));
    }
    let open = "\"web_accessible_resources\":[{\"resources\":[\"*.ttf\"],\"matches\":[\"<all_urls>\"]}]";
    files.push(("manifest.json".into(), format!("{{\"manifest_version\":3,\"name\":\"Leafy\",\"version\":\"1\",{open},\"content_scripts\":[{}]}}\n", scripts.join(","))));
    files
}

fn look(theme: &Theme) -> String {
    let r = &theme.roles;
    let c = |c: Color| format!("[{},{},{}]", c.r, c.g, c.b);
    let (back, text, soft) = (c(r.surface), c(r.on_surface), c(r.on_surface_variant));
    let field = c(r.container_high);
    let colors = [
        ("frame", &back), ("frame_inactive", &back), ("frame_incognito", &back), ("frame_incognito_inactive", &back),
        ("toolbar", &back), ("ntp_background", &back), ("background_tab", &back), ("background_tab_inactive", &back),
        ("tab_text", &text), ("tab_background_text", &soft), ("tab_background_text_inactive", &soft), ("bookmark_text", &text),
        ("toolbar_text", &text), ("toolbar_button_icon", &text), ("ntp_text", &text), ("ntp_link", &soft),
        ("omnibox_background", &field), ("omnibox_text", &text), ("button_background", &back),
    ];
    let colors: Vec<String> = colors.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
    format!("{{\"manifest_version\":3,\"name\":\"Leafy\",\"version\":\"1\",\"theme\":{{\"colors\":{{{}}}}}}}\n", colors.join(","))
}

/// Is a browser of this command running? Its files must stay as they are.
fn runs(name: &str) -> bool {
    let Ok(all) = fs::read_dir("/proc") else { return false };
    all.flatten().any(|p| {
        let cmd = fs::read(p.path().join("cmdline")).unwrap_or_default();
        let has = |w: &[u8]| cmd.windows(w.len()).any(|x| x == w);
        has(b"--load-extension=") && has(name.as_bytes())
    })
}

/// Writes both extensions into `dir`.
fn write(dir: &Path, theme: &Theme, c: &Choices, smoothing: f32) {
    let put = |file: PathBuf, text: &[u8]| {
        if fs::read(&file).ok().as_deref() != Some(text) {
            let _ = file.parent().map(fs::create_dir_all);
            let _ = fsio::save(&file, text);
        }
    };
    put(dir.join("theme/manifest.json"), look(theme).as_bytes());
    let [_, css] = sheets(theme, c, smoothing);
    for (name, text) in pages(&css, theme, is_on(c, "pages"), youtube_script(c)) {
        put(dir.join("pages").join(name), text.as_bytes());
    }
    if let Some(faces) = FACES.get().filter(|_| css.contains("@font-face")) {
        for (bytes, (file, _)) in faces.iter().zip(FACE_FILES) {
            put(dir.join("pages").join(file), bytes);
        }
    }
}

pub(super) fn dress(cmd: &str, end: usize, name: &str, theme: &Theme, c: &Choices, smoothing: f32) -> String {
    if !is_on(c, "look") || !is_one_of(name, CHROMES) || cmd.contains("--install-autogenerated-theme") || cmd.contains("--load-extension") {
        return cmd.into();
    }
    let dark = if is_dark(theme) { " --force-dark-mode" } else { "" };
    let mut flags = String::new();
    // ("ungoogled_chromium" is none of the closed ones, "google-chrome" is.)
    if is_one_of(name, CLOSED) {
        let p = theme.roles.primary;
        flags = format!(" --install-autogenerated-theme={},{},{}", p.r, p.g, p.b);
    } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        // Flatpak shows an app only its own folder.
        let id = cmd[..end].rsplit(char::is_whitespace).next().unwrap_or("");
        let boxed = cmd.trim_start().starts_with("flatpak") || cmd.contains("/flatpak ");
        let dir = if boxed { home.join(".var/app").join(id).join("leafy") } else { leafy_core::paths::data_dir().join("chromium") };
        if !runs(name) {
            write(&dir, theme, c, smoothing);
            let back = theme.roles.surface;
            let _ = fsio::save(&key_file(), back.to_hex()[..7].as_bytes());
            if let Ok(mut k) = KEY.lock() {
                *k = Some(back);
            }
        }
        let d = dir.display().to_string();
        if !d.contains(['\'', ',']) {
            flags = format!(" '--load-extension={d}/theme,{d}/pages'");
        }
    }
    format!("{}{flags}{dark}{}", &cmd[..end], &cmd[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firefox_blocks_become_content_scripts() {
        let css = "@font-face { src: url(\"a.ttf\"); }\n@-moz-document domain(\"a.b\"), domain(\"c.d\") {\n  p { color: red; }\n}\n@-moz-document url-prefix(\"about:\") {\n  x {}\n}\n@-moz-document regexp(\"https?://(www\\\\.)?google\\\\.[a-z.]+/.*\") {\n  y {}\n}\n";
        let b = blocks(css);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].0, ["*://a.b/*", "*://*.a.b/*", "*://c.d/*", "*://*.c.d/*"]);
        assert_eq!((b[0].2.as_str(), b[1].1.len()), ("  p { color: red; }\n", 2));
    }

    #[test]
    fn every_block_of_the_real_sheets_is_whole() {
        for css in [PAGES, SITES, CONTROLS, TIDY] {
            for (m, _, body) in blocks(css) {
                assert!(!m.is_empty() && body.matches('{').count() == body.matches('}').count(), "{}", &body[..80.min(body.len())]);
            }
        }
    }
}
