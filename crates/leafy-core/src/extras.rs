//! Apps that do not come with LeafyUI: the Store builds them from the
//! sources on GitHub (`leafy-app get NAME`) into a program of their own.
//! `leafy-app` hands over to it, or opens the Store when it is not there.

use std::path::PathBuf;
use std::sync::OnceLock;

/// (command = Cargo feature, name in the start menu, what it is)
pub const EXTRAS: &[(&str, &str, &str)] = &[
    ("ai", "AI", "Chats with ChatGPT, Claude, Gemini and others, and a mini chat"),
    ("draw", "Sketchbook", "Drawing with layers and brushes"),
    ("edit", "Picture editor", "Photo retouching, textures and Minecraft packs"),
    ("video", "Video", "Film downloads and a converter"),
    ("cut", "Film editor", "Cutting films, titles, green screen"),
    ("record", "Recorder", "Screen recording and streaming"),
    ("studio", "Beat Studio", "Making music: patterns, piano roll, mixer"),
    ("picker", "Colour picker", "Codes of a colour from the screen"),
    ("clicker", "Auto clicker", "Clicks by itself and plays macros back"),
    ("cookie", "Cookie clicker", "Baking cookies without end"),
    ("aim", "Aim trainer", "How fast and how well you hit"),
    ("write", "Writer", "Documents, also from Word, and PDF out of them"),
    ("pdf", "PDF", "Read, sign and highlight PDFs, put their pages in order"),
    ("show", "Slides", "Presentations, also from PowerPoint"),
    ("vector", "Vector", "Drawings of shapes and curves: logos, icons, posters"),
    ("sheet", "Sheets", "Tables, formulas and charts, also from Excel"),
    ("chess", "Chess", "Against the computer or the two of you"),
    ("dino", "Dino", "The dinosaur that runs and jumps"),
    ("sandbox", "Sandbox", "A throw-away desktop in a window, to try programs safely"),
    ("game", "Memory game", "Finding pairs"),
];

pub fn find(name: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    EXTRAS.iter().find(|e| e.0 == name)
}

/// Where the apps built from the Store live.
pub fn dir() -> PathBuf {
    crate::paths::data_dir().join("apps")
}

pub fn file(name: &str) -> PathBuf {
    dir().join(format!("leafy-{name}"))
}

/// The `leafy-app` beside this program, else the one in `PATH`.
pub fn app_exe() -> PathBuf {
    std::env::current_exe().ok().map(|p| p.with_file_name("leafy-app")).filter(|p| p.exists()).unwrap_or_else(|| "leafy-app".into())
}

/// Is it part of the installed `leafy-app` (`install.sh --all-apps`)?
pub fn built_in(name: &str) -> bool {
    static LIST: OnceLock<Option<String>> = OnceLock::new();
    // (Tests see every app, whatever this computer has.)
    if std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        return true;
    }
    let list = LIST.get_or_init(|| {
        let out = std::process::Command::new(app_exe()).arg("list").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    });
    // One that cannot say is from before there were extras: it has them all.
    list.as_ref().is_none_or(|l| l.lines().any(|l| l == name))
}

/// Can `name` be opened? Everything that is not an extra always can.
pub fn have(name: &str) -> bool {
    find(name).is_none() || file(name).exists() || built_in(name)
}

/// The commit it was built from.
pub fn version(name: &str) -> String {
    std::fs::read_to_string(dir().join(format!("leafy-{name}.version"))).unwrap_or_default().trim().to_string()
}
