//! Which emoji the desktop and the programs show: the system's, one of a few
//! free sets fetched when chosen, or a font file of the user's own (Apple's
//! may not be given out by us, but a file one has works). It is a font in the
//! user's own folder and a rule for fontconfig; nothing of the system changes.

use leafy_core::i18n::t;
use leafy_render::emoji::{chosen_font, EmojiFont};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};

/// (id, name, address, megabytes)
pub const SETS: &[(&str, &str, &str, u32)] = &[
    ("noto3d", "Android 17 (3D)", "https://media.githubusercontent.com/media/googlefonts/noto-emoji/main/3D/fonts/Noto-3D-watch.ttf", 36),
    ("noto", "Android (flat)", "https://github.com/googlefonts/noto-emoji/raw/main/2D/fonts/NotoColorEmoji.ttf", 11),
    ("twemoji", "Discord (Twemoji)", "https://github.com/JoeBlakeB/ttf-twemoji/releases/download/17.0.3/Twemoji-17.0.3.ttf", 4),
    ("fluent", "Windows 11 (Fluent)", "https://github.com/Magisk-Modules-Alt-Repo/FluentEmojiMagisk/raw/HEAD/system/fonts/fluent.ttf", 25),
];

const IDLE: u8 = 0;
const BUSY: u8 = 1;
const FAILED: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(IDLE);
static TURN: AtomicU32 = AtomicU32::new(0);

/// Goes up when something changed that is to be drawn.
pub fn turn() -> u32 {
    TURN.load(Ordering::Relaxed)
}

fn state(s: u8) {
    STATE.store(s, Ordering::Relaxed);
    TURN.fetch_add(1, Ordering::Relaxed);
}

fn note() -> PathBuf {
    leafy_core::paths::data_dir().join("emoji")
}

fn rule_file() -> PathBuf {
    leafy_core::paths::config_file().parent().and_then(Path::parent).unwrap_or(Path::new("")).join("fontconfig/conf.d/75-leafy-emoji.conf")
}

/// The set in use: "" the system's, an id, or "file".
pub fn now() -> String {
    if !chosen_font().is_file() {
        return String::new();
    }
    std::fs::read_to_string(note()).map(|s| s.trim().to_string()).unwrap_or_else(|_| "file".into())
}

pub fn label() -> String {
    match STATE.load(Ordering::Relaxed) {
        BUSY => t("Downloading…").into(),
        FAILED => t("Did not work").into(),
        _ => name(&now()),
    }
}

fn name(id: &str) -> String {
    match id {
        "" => t("The system's").into(),
        "file" => t("Own file").into(),
        id => SETS.iter().find(|s| s.0 == id).map_or_else(|| id.to_string(), |s| s.1.to_string()),
    }
}

/// (id, what it is called); "pick" asks for a file.
pub fn list() -> Vec<(String, String)> {
    let mut out = vec![(String::new(), name(""))];
    out.extend(SETS.iter().map(|s| (s.0.to_string(), format!("{}  ·  {} MB", s.1, s.3))));
    if now() == "file" {
        out.push(("file".into(), name("file")));
    }
    out.push(("pick".into(), t("From a file (iOS and others)…").into()));
    out
}

/// What fontconfig is told: this one stands for every other colour emoji font.
fn rule(family: &str) -> String {
    let family = family.replace('&', "&amp;").replace('<', "&lt;");
    let mut out = String::from("<?xml version=\"1.0\"?>\n<!DOCTYPE fontconfig SYSTEM \"fonts.dtd\">\n<!-- LeafyUI: the emoji chosen in its settings. -->\n<fontconfig>\n  <selectfont><rejectfont>\n    <glob>/usr/share/fonts/*NotoColorEmoji*</glob>\n    <glob>/usr/share/fonts/*Noto-COLRv1*</glob>\n    <glob>/usr/share/fonts/*Twemoji*</glob>\n  </rejectfont></selectfont>\n");
    for other in ["emoji", "Noto Color Emoji", "Apple Color Emoji", "Segoe UI Emoji", "Twemoji", "Twemoji Mozilla"] {
        if other != family {
            out += &format!("  <match target=\"pattern\"><test name=\"family\"><string>{other}</string></test><edit name=\"family\" mode=\"assign\" binding=\"same\"><string>{family}</string></edit></match>\n");
        }
    }
    out + "</fontconfig>\n"
}

fn refresh() {
    let _ = Command::new("fc-cache").arg(chosen_font().parent().unwrap_or(Path::new("/nonexistent"))).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// A font that can be read and has the common ones is put in place.
fn put(part: &Path, id: &str) -> Option<()> {
    let mut font = EmojiFont::open(part)?;
    if !['😀', '🔥', '🎉'].iter().all(|c| font.picture(*c).is_some()) {
        return None;
    }
    let family = EmojiFont::family(part)?;
    for f in [note(), rule_file()] {
        std::fs::create_dir_all(f.parent()?).ok()?;
    }
    leafy_core::fsio::save(&note(), id.as_bytes()).ok()?;
    leafy_core::fsio::save(&rule_file(), rule(&family).as_bytes()).ok()?;
    std::fs::rename(part, chosen_font()).ok()?;
    refresh();
    Some(())
}

/// Back to the system's. Also when LeafyUI is taken out.
pub fn system() {
    let was = chosen_font().is_file() || rule_file().is_file();
    for f in [chosen_font(), rule_file(), note()] {
        let _ = std::fs::remove_file(f);
    }
    if was {
        refresh();
    }
}

fn work(id: String, fetch: impl FnOnce(&Path) -> bool + Send + 'static) {
    if STATE.swap(BUSY, Ordering::Relaxed) == BUSY {
        return;
    }
    TURN.fetch_add(1, Ordering::Relaxed);
    let _ = std::thread::Builder::new().name("leafy-emoji".into()).spawn(move || {
        let part = chosen_font().with_extension("part");
        let _ = std::fs::create_dir_all(part.parent().unwrap_or(Path::new("")));
        let done = fetch(&part) && put(&part, &id).is_some();
        let _ = std::fs::remove_file(&part);
        state(if done { IDLE } else { FAILED });
    });
}

pub fn choose(id: &str) {
    if id == now() && STATE.load(Ordering::Relaxed) != FAILED {
        return;
    }
    if id.is_empty() {
        system();
        state(IDLE);
    } else if let Some(s) = SETS.iter().find(|s| s.0 == id) {
        let url = s.2;
        work(id.into(), move |part| {
            Command::new("curl").args(["-sfL", "--proto", "=https", "--max-time", "600", "--max-filesize", "120000000", "-o"]).arg(part).arg("--").arg(url).stdin(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
        });
    }
}

/// A font file of the user's own.
pub fn from_file(path: PathBuf) {
    work("file".into(), move |part| std::fs::copy(&path, part).is_ok());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_names_the_font_and_sends_the_others_to_it() {
        let r = rule("Twemoji");
        assert_eq!(r.matches("<match").count(), 5);
        assert_eq!(r.matches("<match").count(), r.matches("</match>").count());
        assert!(rule("A & B").contains("A &amp; B"));
        assert!(SETS.iter().all(|s| s.2.starts_with("https://")));
    }
}
