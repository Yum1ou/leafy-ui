//! The store, as Glitter's: the distribution's packages (`pkgs`), the AUR, Flatpak, AppImages, Windows
//! programs, Android apps and web apps. Nothing happens by itself: every
//! change to the system is one click here and a password (`pkexec`, whose
//! dialog LeafyUI draws).

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Browse, Browsed, Hits, Line, Out, Scroll, Task};
use crate::ui::{self, glyph};
use crate::video::lines;
use leafy_core::i18n::{self, t};
use leafy_core::layout::Rect;
use leafy_core::pkgs::{self, Kind, Steps};
use leafy_core::Color;
use leafy_shell::iconcache::IconCache;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Src {
    Repo,
    Aur,
    Flatpak,
    /// One of our own, compiled from GitHub (`get.rs`).
    Leafy,
    /// Added here by hand: an AppImage, a Windows program, a web app.
    Local,
}

impl Src {
    fn name(self) -> &'static str {
        match self {
            Src::Repo => pkgs::kind().map_or("pacman", |k| k.name()),
            Src::Aur => "AUR",
            Src::Flatpak => "Flatpak",
            Src::Leafy => "LeafyUI",
            Src::Local => t("added by hand"),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
struct Pkg {
    src: Src,
    /// What the package manager calls it (a file for `Local`).
    id: String,
    title: String,
    version: String,
    about: String,
    icon: String,
}

const CATEGORIES: [(&str, &str); 9] = [("", "Popular"), ("leafy", "Leafy apps"), ("games", "Games"), ("emu", "Emulators"), ("art", "Creativity"), ("tools", "Tools"), ("net", "Internet"), ("media", "Media"), ("web", "Web apps")];

/// (category, package, name, what it is, icon when it is not the package,
/// popular, from the AUR)
const CATALOG: [(&str, &str, &str, &str, &str, bool, bool); 43] = [
    ("games", "steam", "Steam", "PC game shop and launcher", "", true, false),
    ("games", "lutris", "Lutris", "Windows, GOG and Epic games and emulators in one place", "", true, false),
    ("games", "heroic-games-launcher-bin", "Heroic", "Epic, GOG and Amazon games launcher", "heroic", false, true),
    ("games", "prismlauncher", "Prism Launcher", "Minecraft launcher with many instances", "", true, false),
    ("games", "supertuxkart", "SuperTuxKart", "Kart racing", "", false, false),
    ("games", "0ad", "0 A.D.", "Real-time strategy in the ancient world", "", false, false),
    ("games", "mangohud", "MangoHud", "Overlay with FPS and temperatures", "", false, false),
    ("games", "gamemode", "GameMode", "Speeds games up while they run", "", false, false),
    ("art", "krita", "Krita", "Digital painting with brushes", "", true, false),
    ("art", "gimp", "GIMP", "Photo and picture editor", "", false, false),
    ("art", "inkscape", "Inkscape", "Vector graphics", "", false, false),
    ("art", "blender", "Blender", "3D modelling, animation and rendering", "", true, false),
    ("art", "kdenlive", "Kdenlive", "Video editing", "", false, false),
    ("art", "obs-studio", "OBS Studio", "Screen recording and streaming", "com.obsproject.Studio", true, false),
    ("art", "audacity", "Audacity", "Sound recording and editing", "", false, false),
    ("art", "godot", "Godot", "2D and 3D game engine", "", false, false),
    ("art", "darktable", "darktable", "RAW photo developing", "", false, false),
    ("tools", "libreoffice-fresh", "LibreOffice", "Office: texts, sheets, presentations", "libreoffice-startcenter", true, false),
    ("tools", "keepassxc", "KeePassXC", "Offline password manager", "", false, false),
    ("tools", "qbittorrent", "qBittorrent", "Torrent client", "", false, false),
    ("tools", "gparted", "GParted", "Disk partitions", "", false, false),
    ("tools", "obsidian", "Obsidian", "Linked Markdown notes", "", false, false),
    ("tools", "filelight", "Filelight", "What takes up the disk", "", false, false),
    ("tools", "btop", "btop", "Resource monitor in the terminal", "", false, false),
    ("tools", "yt-dlp", "yt-dlp", "Film downloads for LeafyUI's Video app", "", false, false),
    ("emu", "retroarch", "RetroArch", "Every retro console in one app", "", true, false),
    ("emu", "dolphin-emu", "Dolphin", "GameCube and Wii emulator", "", true, false),
    ("emu", "pcsx2", "PCSX2", "PlayStation 2 emulator", "PCSX2", false, false),
    ("emu", "ppsspp", "PPSSPP", "PSP emulator", "", false, false),
    ("emu", "melonds", "melonDS", "Nintendo DS emulator", "", false, false),
    ("emu", "mgba-qt", "mGBA", "Game Boy Advance emulator", "io.mgba.mGBA", false, false),
    ("emu", "duckstation-git", "DuckStation", "PlayStation 1 emulator", "duckstation", false, true),
    ("emu", "rpcs3-bin", "RPCS3", "PlayStation 3 emulator", "rpcs3", false, true),
    ("net", "librewolf", "LibreWolf", "Private web browser, in LeafyUI's colours", "", true, false),
    ("net", "firefox", "Firefox", "Web browser", "", true, false),
    ("net", "thunderbird", "Thunderbird", "E-mail and calendar", "", false, false),
    ("net", "telegram-desktop", "Telegram", "Messenger", "", false, false),
    ("net", "discord", "Discord", "Voice and text chat", "", true, false),
    ("net", "signal-desktop", "Signal", "Private messenger", "", false, false),
    ("media", "vlc", "VLC", "Film and music player", "", true, false),
    ("media", "strawberry", "Strawberry", "Music player with a library", "", false, false),
    ("media", "spotify", "Spotify", "Music streaming", "", false, true),
    ("media", "handbrake", "HandBrake", "Video conversion", "fr.handbrake.ghb", false, false),
];
const WEB: [(&str, &str); 45] = [
    ("YouTube", "https://www.youtube.com/"),
    ("YouTube Music", "https://music.youtube.com/"),
    ("Netflix", "https://www.netflix.com/"),
    ("Disney+", "https://www.disneyplus.com/"),
    ("Twitch", "https://www.twitch.tv/"),
    ("Spotify", "https://open.spotify.com/"),
    ("SoundCloud", "https://soundcloud.com/"),
    ("Discord", "https://discord.com/app"),
    ("WhatsApp", "https://web.whatsapp.com/"),
    ("Messenger", "https://www.facebook.com/messages/"),
    ("Telegram", "https://web.telegram.org/"),
    ("Microsoft Teams", "https://teams.live.com/"),
    ("Google Meet", "https://meet.google.com/"),
    ("Instagram", "https://www.instagram.com/"),
    ("TikTok", "https://www.tiktok.com/"),
    ("Reddit", "https://www.reddit.com/"),
    ("Pinterest", "https://www.pinterest.com/"),
    ("Bluesky", "https://bsky.app/"),
    ("X", "https://x.com/"),
    ("Facebook", "https://www.facebook.com/"),
    ("LinkedIn", "https://www.linkedin.com/"),
    ("Gmail", "https://mail.google.com/"),
    ("Outlook", "https://outlook.live.com/mail/"),
    ("Proton Mail", "https://mail.proton.me/"),
    ("Google Drive", "https://drive.google.com/"),
    ("Google Docs", "https://docs.google.com/document/"),
    ("Google Calendar", "https://calendar.google.com/"),
    ("Google Keep", "https://keep.google.com/"),
    ("Google Photos", "https://photos.google.com/"),
    ("Google Maps", "https://www.google.com/maps"),
    ("DeepL", "https://www.deepl.com/translator"),
    ("Wikipedia", "https://www.wikipedia.org/"),
    ("Claude", "https://claude.ai/"),
    ("ChatGPT", "https://chatgpt.com/"),
    ("Gemini", "https://gemini.google.com/"),
    ("GitHub", "https://github.com/"),
    ("Notion", "https://www.notion.so/"),
    ("Figma", "https://www.figma.com/files"),
    ("Canva", "https://www.canva.com/"),
    ("Photopea", "https://www.photopea.com/"),
    ("Excalidraw", "https://excalidraw.com/"),
    ("Duolingo", "https://www.duolingo.com/"),
    ("Lichess", "https://lichess.org/"),
    ("GeForce NOW", "https://play.geforcenow.com/"),
    ("Xbox Cloud Gaming", "https://www.xbox.com/play"),
];

/// The same program elsewhere: other names it has in distributions (the first
/// one a distribution has counts), and on Flathub for where it is in none.
const ELSEWHERE: [(&str, &str, &str); 38] = [
    ("librewolf", "", "io.gitlab.librewolf-community"),
    ("steam", "", "com.valvesoftware.Steam"),
    ("lutris", "", "net.lutris.Lutris"),
    ("heroic-games-launcher-bin", "", "com.heroicgameslauncher.hgl"),
    ("prismlauncher", "", "org.prismlauncher.PrismLauncher"),
    ("supertuxkart", "", "net.supertuxkart.SuperTuxKart"),
    ("0ad", "", "com.play0ad.zeroad"),
    ("mangohud", "MangoHud", ""),
    ("krita", "", "org.kde.krita"),
    ("gimp", "", "org.gimp.GIMP"),
    ("inkscape", "", "org.inkscape.Inkscape"),
    ("blender", "", "org.blender.Blender"),
    ("kdenlive", "", "org.kde.kdenlive"),
    ("obs-studio", "obs", "com.obsproject.Studio"),
    ("audacity", "", "org.audacityteam.Audacity"),
    ("godot", "", "org.godotengine.Godot"),
    ("darktable", "", "org.darktable.Darktable"),
    ("libreoffice-fresh", "libreoffice", "org.libreoffice.LibreOffice"),
    ("keepassxc", "", "org.keepassxc.KeePassXC"),
    ("qbittorrent", "", "org.qbittorrent.qBittorrent"),
    ("obsidian", "", "md.obsidian.Obsidian"),
    ("filelight", "", "org.kde.filelight"),
    ("retroarch", "", "org.libretro.RetroArch"),
    ("dolphin-emu", "", "org.DolphinEmu.dolphin-emu"),
    ("pcsx2", "", "net.pcsx2.PCSX2"),
    ("ppsspp", "", "org.ppsspp.PPSSPP"),
    ("melonds", "melonDS", "net.kuribo64.melonDS"),
    ("mgba-qt", "mgba", "io.mgba.mGBA"),
    ("duckstation-git", "", "org.duckstation.DuckStation"),
    ("rpcs3-bin", "rpcs3", "net.rpcs3.RPCS3"),
    ("firefox", "MozillaFirefox", "org.mozilla.firefox"),
    ("thunderbird", "MozillaThunderbird", "org.mozilla.thunderbird"),
    ("telegram-desktop", "", "org.telegram.desktop"),
    ("discord", "", "com.discordapp.Discord"),
    ("signal-desktop", "", "org.signal.Signal"),
    ("vlc", "", "org.videolan.VLC"),
    ("strawberry", "", "org.strawberrymusicplayer.strawberry"),
    ("spotify", "", "com.spotify.Client"),
];

/// Where an entry of the catalogue comes from on this system; `all`: what the
/// distribution has. (HandBrake's package without a window is no use, so
/// there it is always the one from Flathub.)
fn place(id: &str, aur: bool, arch: bool, yay: bool, all: &HashSet<String>) -> Option<(Src, String)> {
    let known = ELSEWHERE.iter().find(|e| e.0 == id);
    if arch && (!aur || yay) {
        return Some((if aur { Src::Aur } else { Src::Repo }, id.into()));
    }
    let flathub = if id == "handbrake" { "fr.handbrake.ghb" } else { known.map_or("", |e| e.2) };
    if !arch && id != "handbrake" {
        if let Some(n) = [id, known.map_or("", |e| e.1)].into_iter().find(|n| all.contains(*n)) {
            return Some((Src::Repo, n.into()));
        }
    }
    (!flathub.is_empty()).then(|| (Src::Flatpak, flathub.into()))
}

/// (command that proves it is there, name, what it is, packages; `aur:` and
/// `flatpak:` where the distribution has none)
const TOOLS: [(&str, &str, &str, &[&str]); 7] = [
    ("yay", "yay", "Packages from the AUR", &["yay"]),
    ("flatpak", "Flatpak", "Apps from Flathub, in a sandbox", &["flatpak"]),
    ("wine", "Wine", "Runs Windows programs", &["wine", "wine-mono", "wine-gecko", "winetricks"]),
    ("umu-run", "Proton (umu)", "Runs Windows games outside Steam", &["umu-launcher"]),
    ("waydroid", "Waydroid", "Runs Android apps", &["waydroid"]),
    ("ruffle", "Ruffle", "Plays Flash games", &["flatpak:rs.ruffle.Ruffle"]),
    ("darling", "Darling", "Runs Mac programs: those for the terminal well, few with windows", &["aur:darling-bin"]),
];

fn tool_pkg(i: usize) -> Pkg {
    let (src, id) = match TOOLS[i].3[0].split_once(':') {
        Some(("aur", n)) => (Src::Aur, n),
        Some((_, n)) => (Src::Flatpak, n),
        None => (Src::Repo, TOOLS[i].3[0]),
    };
    Pkg { src, id: id.into(), title: TOOLS[i].1.into(), version: String::new(), about: t(TOOLS[i].2).into(), icon: TOOLS[i].0.into() }
}

fn tool_there(i: usize) -> bool {
    let p = tool_pkg(i);
    let flat = || [leafy_core::paths::home().join(".local/share/flatpak"), "/var/lib/flatpak".into()].iter().any(|d| d.join("app").join(&p.id).exists());
    kit::has(TOOLS[i].0) || (p.src == Src::Flatpak && flat())
}

/// Can this system get it?
fn tool_offered(i: usize, all: &HashSet<String>) -> bool {
    tool_there(i) || match tool_pkg(i).src {
        Src::Aur => arch() && kit::has("yay"),
        Src::Flatpak => true,
        _ => arch() || all.contains(TOOLS[i].3[0]),
    }
}

/// A Flash game, in Ruffle; it may read that one file.
fn flash_command(path: &str, quote: impl Fn(&str) -> String) -> String {
    if kit::has("ruffle") {
        return format!("ruffle {}", quote(path));
    }
    format!("flatpak run {} rs.ruffle.Ruffle {}", quote(&format!("--filesystem={path}:ro")), quote(path))
}

/// Mac programs in Darling's own disk, each with an entry in the start menu.
fn mac_entries() {
    let apps = leafy_core::paths::home().join(".darling/Applications");
    for app in std::fs::read_dir(apps).into_iter().flatten().flatten().map(|e| e.path()) {
        let name = app.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if app.extension().is_none_or(|e| e != "app") || applications().join(format!("leafy-mac-{}.desktop", slug(&name))).exists() {
            continue;
        }
        // The program is named as the bundle, or is the only one in it.
        let bin = app.join("Contents/MacOS");
        let exe = if bin.join(&name).is_file() { Some(name.clone()) } else { std::fs::read_dir(&bin).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).next() };
        if let Some(exe) = exe {
            let run = format!("darling exec {}", exec_quote(&format!("/Applications/{name}.app/Contents/MacOS/{exe}")));
            let _ = add_entry("mac", &name, &run, "application-x-executable", "Utility;", None, "");
        }
    }
}

/// Copies the programs of a disk image (`$1`) to Applications; a `.pkg` has
/// its own installer. Darling sees our files under SystemRoot.
const MAC_INSTALL: &str = r#"f="/Volumes/SystemRoot$1"; case $1 in *.[pP][kK][gG]) exec installer -pkg "$f" -target /;; esac
hdiutil attach "$f" || exit 1; n=0
for a in /Volumes/*/*.app; do case $a in /Volumes/SystemRoot/*|*'*'*) continue;; esac; cp -R "$a" /Applications/ && n=1; done
[ $n = 1 ]"#;

/// Our apps that do not come with the system.
fn extra((name, title, about): &(&str, &str, &str)) -> Pkg {
    Pkg { src: Src::Leafy, id: format!("leafy-{name}"), title: t(title).into(), version: String::new(), about: t(about).into(), icon: format!("leafy-{name}") }
}

/// The icon one of our apps has in the start menu.
fn builtin_icon(id: &str) -> &str {
    leafy_shell::apps::BUILTINS.iter().find(|b| b.0 == id).map_or("", |b| b.3)
}

/// Removing these breaks the desktop or the system.
fn vital(name: &str) -> bool {
    const NAMES: [&str; 26] = [
        "base", "systemd", "pacman", "sudo", "polkit", "glibc", "bash", "util-linux", "filesystem", "coreutils", "mesa", "pipewire", "pipewire-pulse", "wireplumber", "networkmanager", "bluez", "udisks2", "xdg-utils", "wl-clipboard", "playerctl", "brightnessctl", "xorg-xwayland", "libinput", "seatd", "leafyui", "leafyui-git",
    ];
    NAMES.contains(&name) || pkgs::kind().is_some_and(|k| k.vital().contains(&name)) || name == "linux" || name.starts_with("linux-")
}

fn arch() -> bool {
    pkgs::kind() == Some(Kind::Pacman)
}

fn applications() -> PathBuf {
    leafy_core::paths::data_dir().parent().map(|p| p.join("applications")).unwrap_or_default()
}

// ---------------------------------------------------------------- reading

fn text_of(cmd: &str, args: &[&str]) -> String {
    let out = Command::new(cmd).args(args).env("LC_ALL", "C").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn listed(found: Vec<pkgs::Found>, src: Src) -> Vec<Pkg> {
    found.into_iter().map(|f| Pkg { src, id: f.name.clone(), title: f.name.clone(), version: f.version, about: f.about, icon: f.name }).collect()
}

fn search(src: Src, q: &str) -> Vec<Pkg> {
    let mut found = match src {
        Src::Aur => listed(pkgs::parse_pacman(&text_of("yay", &["-Ss", "--aur", "--", q])), src),
        Src::Flatpak => text_of("flatpak", &["search", "--columns=application,name,description,version", "--", q])
            .lines()
            .filter_map(|l| {
                let p: Vec<&str> = l.split('\t').collect();
                (p.len() >= 3 && p[0].contains('.')).then(|| Pkg { src, id: p[0].into(), title: p[1].into(), version: p.get(3).unwrap_or(&"").to_string(), about: p[2].into(), icon: p[0].into() })
            })
            .collect(),
        _ => listed(pkgs::kind().map(|k| k.search(q)).unwrap_or_default(), Src::Repo),
    };
    // The name itself first, then names that begin with it.
    let q = q.to_lowercase();
    found.sort_by_key(|p| {
        let n = p.title.to_lowercase();
        if n == q { 0 } else if n.starts_with(&q) { 1 } else if n.contains(&q) { 2 } else { 3 }
    });
    found.truncate(100);
    found
}

#[derive(Default)]
struct Installed {
    /// Names of every package, for "installed" marks.
    names: HashSet<String>,
    /// What the user chose to install.
    list: Vec<Pkg>,
}

fn installed() -> Installed {
    let all = pkgs::kind().map(Kind::installed).unwrap_or_default();
    let chosen = pkgs::kind().map(Kind::chosen).unwrap_or_default();
    let mut names: HashSet<String> = all.iter().map(|p| p.0.clone()).collect();
    let foreign: HashSet<String> = if arch() { text_of("pacman", &["-Qmq"]).lines().map(str::to_string).collect() } else { HashSet::new() };
    let mut list: Vec<Pkg> = all
        .into_iter()
        .filter(|(n, _)| chosen.contains(n))
        .map(|(n, version)| Pkg { src: if foreign.contains(&n) { Src::Aur } else { Src::Repo }, id: n.clone(), title: n.clone(), version, about: String::new(), icon: n })
        .collect();
    if kit::has("flatpak") {
        for l in text_of("flatpak", &["list", "--app", "--columns=application,name,version"]).lines() {
            let p: Vec<&str> = l.split('\t').collect();
            if p.len() >= 2 {
                names.insert(p[0].into());
                list.push(Pkg { src: Src::Flatpak, id: p[0].into(), title: p[1].into(), version: p.get(2).unwrap_or(&"").to_string(), about: String::new(), icon: p[0].into() });
            }
        }
    }
    for e in std::fs::read_dir(applications()).into_iter().flatten().flatten() {
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        if text.contains("\nX-Leafy-Added=") {
            let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").to_string();
            list.push(Pkg { src: Src::Local, id: e.path().display().to_string(), title: get("Name="), version: String::new(), about: String::new(), icon: get("Icon=") });
        }
    }
    for p in leafy_core::extras::OWN.iter().chain(leafy_core::extras::EXTRAS).filter(|e| leafy_core::extras::have(e.0)).map(extra) {
        names.insert(p.id.clone());
        list.push(p);
    }
    list.sort_by_key(|p| p.title.to_lowercase());
    Installed { names, list }
}

/// Names with a newer version, without touching the system's own database.
/// LeafyUI itself, among the updates.
const LEAFY: &str = "leafyui";

fn updates() -> HashSet<String> {
    let first = |s: String| s.lines().filter_map(|l| l.split_whitespace().next().map(str::to_string)).collect::<Vec<_>>();
    let mut out = pkgs::kind().map(Kind::updates).unwrap_or_default();
    if kit::has("yay") {
        out.extend(first(text_of("yay", &["-Qua"])));
    }
    if kit::has("flatpak") {
        out.extend(first(text_of("flatpak", &["remote-ls", "--updates", "--app", "--columns=application"])));
    }
    if leafy_core::update::find().is_some() {
        out.insert(LEAFY.into());
    }
    let ours: Vec<String> = leafy_core::extras::EXTRAS.iter().map(|e| e.0).filter(|n| !leafy_core::extras::version(n).is_empty()).map(str::to_string).collect();
    if !ours.is_empty() {
        let new = crate::get::newest();
        out.extend(ours.iter().filter(|n| !new.is_empty() && leafy_core::extras::version(n) != new).map(|n| format!("leafy-{n}")));
    }
    out
}

/// Which package an app of the start menu came from.
fn owner(desktop: &str) -> Option<Pkg> {
    if let Some(e) = desktop.strip_prefix("leafy-").and_then(leafy_core::extras::info) {
        return Some(extra(e));
    }
    let make = |src, id: String, title: &str| Some(Pkg { src, id, title: title.into(), version: String::new(), about: String::new(), icon: desktop.into() });
    let file = format!("{desktop}.desktop");
    for dir in leafy_shell::apps::default_dirs() {
        let p = dir.join(&file);
        if !p.is_file() {
            continue;
        }
        if p.to_string_lossy().contains("flatpak") {
            return make(Src::Flatpak, desktop.into(), desktop);
        }
        if p.starts_with(leafy_core::paths::home()) {
            return make(Src::Local, p.display().to_string(), desktop);
        }
        if let Some(name) = pkgs::kind().and_then(|k| k.owner(&p)) {
            return make(Src::Repo, name.clone(), &name);
        }
    }
    None
}

// ---------------------------------------------------------------- changing

fn step(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

/// `leafy-app get|drop`, by its own full name.
fn ours(verb: &str, ids: &[&str]) -> Vec<String> {
    let exe = leafy_core::extras::app_exe().display().to_string();
    let names = ids.iter().map(|i| i.trim_start_matches("leafy-").to_string());
    [step(&["env", "LEAFY_KEEP_BUILD=1", &exe, verb]), names.collect()].concat()
}

fn install_steps(p: &Pkg) -> Steps {
    if p.src == Src::Leafy {
        let mut out = vec![ours("get", &[&p.id])];
        let there = leafy_core::extras::inside(p.id.trim_start_matches("leafy-"));
        if let Some(k) = pkgs::kind().filter(|_| !there && crate::get::missing_tools()) {
            out.insert(0, k.install(k.compiler()));
        }
        return out;
    }
    let mut out = if p.src == Src::Flatpak && !kit::has("flatpak") { tool_steps(1) } else { Vec::new() };
    out.push(match p.src {
        Src::Aur => step(&["yay", "-S", "--noconfirm", "--needed", "--sudo", "pkexec", "--", &p.id]),
        Src::Flatpak => step(&["flatpak", "install", "-y", "--noninteractive", "flathub", &p.id]),
        _ => own(|k| k.install(&[&p.id])),
    });
    out
}

/// A step of the distribution's manager.
fn own(f: impl Fn(Kind) -> Vec<String>) -> Vec<String> {
    pkgs::kind().map_or_else(|| step(&["false"]), f)
}

fn remove_steps(p: &Pkg) -> Steps {
    vec![match p.src {
        Src::Leafy => ours("drop", &[&p.id]),
        Src::Flatpak => step(&["flatpak", "uninstall", "-y", "--noninteractive", &p.id]),
        _ => own(|k| k.remove(&[&p.id])),
    }]
}

/// Everything at once: a rolling system can't take single packages.
fn update_steps(new: &HashSet<String>) -> Steps {
    let mine: Vec<&str> = new.iter().filter(|n| n.strip_prefix("leafy-").is_some_and(|n| leafy_core::extras::find(n).is_some())).map(String::as_str).collect();
    let leafy = new.contains(LEAFY);
    // (An update of LeafyUI brings its apps along.)
    let ours_too = if leafy { vec![ours("update", &[])] } else if !mine.is_empty() { vec![ours("get", &mine)] } else { Vec::new() };
    // Nothing else waits: leave the system alone.
    if !ours_too.is_empty() && mine.len() + leafy as usize == new.len() {
        return ours_too;
    }
    let mut out = pkgs::kind().map(Kind::upgrade).unwrap_or_default();
    if kit::has("yay") {
        out.push(step(&["yay", "-Sua", "--noconfirm", "--sudo", "pkexec"]));
    }
    if kit::has("flatpak") {
        out.push(step(&["flatpak", "update", "-y", "--noninteractive"]));
    }
    out.extend(ours_too);
    out
}

fn tool_steps(i: usize) -> Steps {
    let p = tool_pkg(i);
    if p.src != Src::Repo {
        return install_steps(&p);
    }
    // (Wine's extras are packages of their own only in Arch.)
    let names = if arch() || TOOLS[i].0 != "wine" { TOOLS[i].3 } else { &["wine"] };
    let mut out = vec![own(|k| k.install(names))];
    if TOOLS[i].0 == "flatpak" {
        out.push(step(&["flatpak", "remote-add", "--user", "--if-not-exists", "flathub", "https://dl.flathub.org/repo/flathub.flatpakrepo"]));
    }
    out
}

fn as_shell(steps: &Steps, sudo: bool) -> String {
    let quote = leafy_core::proc::quote;
    steps
        .iter()
        .map(|s| s.iter().filter(|w| !(sudo && w.as_str() == "--noconfirm")).map(|w| quote(if sudo && w == "pkexec" { "sudo" } else { w })).collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join(" && ")
}

/// `name` as a word for file names and window classes.
fn slug(name: &str) -> String {
    let s: String = name.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "app".into() } else { s }
}

/// One argument of an `Exec=` line.
fn exec_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '`' | '$' => out.extend(["\\\\", &c.to_string()]),
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out + "\""
}

/// A start menu entry of ours. `file`: removed together with it.
fn add_entry(kind: &str, name: &str, exec: &str, icon: &str, categories: &str, file: Option<&Path>, class: &str) -> std::io::Result<()> {
    let dir = applications();
    std::fs::create_dir_all(&dir)?;
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let mut text = format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nIcon={icon}\nCategories={categories}\nX-Leafy-Added=1\n");
    if !class.is_empty() {
        text += &format!("StartupWMClass={class}\n");
    }
    if let Some(f) = file {
        text += &format!("X-Leafy-File={}\n", f.display());
    }
    leafy_core::fsio::save(&dir.join(format!("leafy-{kind}-{}.desktop", slug(&name))), text.as_bytes())
}

/// Take away an entry added here, with its AppImage or web profile.
fn remove_entry(desktop: &Path) -> std::io::Result<()> {
    let text = std::fs::read_to_string(desktop)?;
    if let Some(f) = text.lines().find_map(|l| l.strip_prefix("X-Leafy-File=")).map(PathBuf::from) {
        // Only what we put there ourselves.
        let ours = f.starts_with(leafy_core::paths::home().join("Applications")) || f.starts_with(leafy_core::paths::data_dir().join("web"));
        if ours && !f.components().any(|c| c.as_os_str() == "..") && f.exists() {
            leafy_core::fsio::trash(&f)?;
        }
    }
    leafy_core::fsio::trash(desktop).map(|_| ())
}

const NO_BARS: &str = "#navigator-toolbox, #sidebar-main, #sidebar-box, #statuspanel { visibility: collapse !important; height: 0 !important; min-height: 0 !important; }\n#browser, #tabbrowser-tabbox, #tabbrowser-tabpanels { margin: 0 !important; border: 0 !important; }\n";
const WEB_PREFS: &str = r#"user_pref("toolkit.legacyUserProfileCustomizations.stylesheets", true);
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.page", 0);
user_pref("browser.tabs.warnOnClose", false);
user_pref("browser.tabs.inTitlebar", 0);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("browser.sessionstore.resume_from_crash", false);
user_pref("dom.ipc.processCount", 2);
user_pref("privacy.clearOnShutdown_v2.cookiesAndStorage", false);
user_pref("privacy.sanitize.sanitizeOnShutdown", false);
user_pref("extensions.autoDisableScopes", 0);
user_pref("extensions.startupScanScopes", 1);
"#;

/// The profile of a web app in the Firefox family, which has no app windows:
/// the browser's bars taken out, and its add-ons (after Glitter). What is
/// there stays, the shell adds its colours to the same files.
fn web_profile(dir: &Path) -> std::io::Result<()> {
    if dir.join("user.js").exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir.join("chrome"))?;
    std::fs::create_dir_all(dir.join("extensions"))?;
    let addons = leafy_browser::main_profile().and_then(|p| std::fs::read_dir(p.join("extensions")).ok());
    for e in addons.into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".xpi") && !name.contains("glitter") && !name.contains("leafy") {
            let _ = std::fs::copy(e.path(), dir.join("extensions").join(name));
        }
    }
    std::fs::write(dir.join("chrome/userChrome.css"), NO_BARS)?;
    std::fs::write(dir.join("user.js"), WEB_PREFS)
}

/// `leafy-app web NAME URL`: a web page in a window of its own, in the
/// default browser. The Chromium family uses the browser's own profile (the
/// same logins); Firefox and its kin can't, see `web_profile`.
pub fn run_web(name: &str, url: &str) -> std::io::Result<()> {
    use leafy_browser::Family;
    use std::os::unix::process::CommandExt;
    let class = format!("leafy-web-{}", slug(name));
    let dir = leafy_browser::web_dir().join(slug(name));
    let known = ["librewolf", "firefox", "zen-browser", "waterfox", "chromium", "google-chrome-stable", "brave", "vivaldi-stable"];
    let usual = || known.iter().find(|b| kit::has(b)).map(|b| b.to_string());
    let default = leafy_shell::syspage::default_browser().filter(|c| leafy_browser::family(c).is_some());
    let Some(cmd) = default.or_else(usual) else { return Err(std::io::Error::other("no browser found")) };
    let mut words = cmd.split_whitespace().map(|w| w.trim_matches('"'));
    let mut run = Command::new(words.next().unwrap_or_default());
    run.args(words);
    if leafy_browser::family(&cmd) == Some(Family::Chromium) {
        run.arg(format!("--app={url}")).arg(format!("--class={class}"));
        // Added when every web app had a profile: its logins are there.
        if dir.join("Local State").exists() {
            run.arg(format!("--user-data-dir={}", dir.display()));
        }
    } else {
        web_profile(&dir)?;
        run.args(["--no-remote", "--name", &class, "--class", &class, "--profile"]).arg(&dir).arg(url);
    }
    Err(run.exec())
}

// ------------------------------------------------------------------ window

struct Op {
    title: String,
    steps: Steps,
    at: usize,
    task: Option<Task>,
    log: Vec<String>,
    /// How it ended.
    ok: Option<bool>,
}

#[derive(PartialEq)]
enum Ask {
    Get(Pkg),
    Remove(Pkg),
    UpdateAll,
    /// LeafyUI itself: still asking, or what is new, if anything.
    Update(Option<Option<leafy_core::update::Version>>),
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(usize),
    Category(usize),
    Source(usize),
    Install(Pkg),
    Open(Pkg),
    Remove(Pkg),
    Web(usize),
    UpdateAll,
    OnlyUpdates,
    File,
    RunFile,
    AddFile,
    Runner(usize),
    AddWeb,
    Tool(usize),
    Yes,
    Hide,
    No,
    Terminal,
    Card,
}

pub struct Store {
    tab: usize,
    query: Line,
    filter: Line,
    category: usize,
    source: usize,
    results: Vec<Pkg>,
    /// The query being typed, searched for once it rests.
    typed: Option<std::time::Instant>,
    asked: String,
    searching: Option<Receiver<Vec<Pkg>>>,
    installed: Installed,
    reading: Option<Receiver<Installed>>,
    updates: HashSet<String>,
    looking: Option<Receiver<Option<leafy_core::update::Version>>>,
    /// All the distribution has (Arch has the whole catalogue: not asked).
    all: HashSet<String>,
    asking: Option<Receiver<HashSet<String>>>,
    checking: Option<Receiver<HashSet<String>>>,
    only_updates: bool,
    file: Option<PathBuf>,
    file_name: Line,
    runner: usize,
    web_name: Line,
    web_url: Line,
    op: Option<Op>,
    ask: Option<Ask>,
    /// Opened only to remove one app: closes when that is settled.
    single: bool,
    browse: Option<Browse>,
    icons: IconCache,
    note: String,
    hits: Hits<Hit>,
    scroll: Scroll,
    spin: f32,
    /// Something was compiled here.
    built: bool,
}

impl Store {
    /// `remove`: the desktop id to take off the system.
    pub fn new(file: Option<PathBuf>, remove: Option<&str>) -> Store {
        let mut s = Store {
            tab: if file.is_some() { 2 } else { 0 },
            query: Line::new("", "Search for apps", glyph::MAGNIFYING_GLASS),
            filter: Line::new("", "Search installed", glyph::MAGNIFYING_GLASS),
            category: 0,
            source: 0,
            results: Vec::new(),
            typed: None,
            asked: String::new(),
            searching: None,
            installed: Installed::default(),
            reading: Some(kit::background(installed)),
            updates: HashSet::new(),
            looking: None,
            all: HashSet::new(),
            asking: pkgs::kind().filter(|k| *k != Kind::Pacman).map(|k| kit::background(move || k.all())),
            checking: None,
            only_updates: false,
            file: None,
            file_name: Line::new("", "Name in the start menu", glyph::PENCIL),
            runner: 0,
            web_name: Line::new("", "Name", glyph::PENCIL),
            web_url: Line::new("", "https://…", '\u{e2e2}'),
            op: None,
            ask: None,
            single: false,
            browse: None,
            icons: IconCache::new("hicolor"),
            note: String::new(),
            hits: Hits::new(),
            scroll: Scroll::default(),
            spin: 0.0,
            built: false,
        };
        s.query.focused = true;
        if let Some(f) = file {
            s.take_file(f);
        }
        if let Some(id) = remove {
            s.single = true;
            s.ask = Some(owner(id).map_or(Ask::Unknown, Ask::Remove));
        } else {
            s.checking = Some(kit::background(updates));
        }
        s
    }

    /// Opened to look for a newer LeafyUI.
    pub fn updating() -> Store {
        let mut s = Store::new(None, None);
        s.query.focused = false;
        s.checking = None;
        s.ask = Some(Ask::Update(None));
        s.looking = Some(kit::background(leafy_core::update::find));
        s
    }

    /// Opened to offer one of our own apps.
    pub fn wanting(name: &str) -> Store {
        let mut s = Store::new(None, None);
        s.query.focused = false;
        s.category = CATEGORIES.iter().position(|c| c.0 == "leafy").unwrap_or(0);
        s.ask = leafy_core::extras::find(name).map(|e| Ask::Get(extra(e)));
        s
    }

    fn take_file(&mut self, f: PathBuf) {
        let stem = f.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.file_name.edit.set(stem.split(['-', '_']).next().unwrap_or(&stem));
        self.file = Some(f);
    }

    fn kind(&self) -> String {
        self.file.as_ref().and_then(|f| f.extension()).map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    fn sources() -> Vec<Src> {
        let mut out = vec![Src::Repo];
        if kit::has("yay") {
            out.push(Src::Aur);
        }
        if kit::has("flatpak") {
            out.push(Src::Flatpak);
        }
        out
    }

    fn has(&self, p: &Pkg) -> bool {
        p.src == Src::Local || self.installed.names.contains(&p.id)
    }

    fn run(&mut self, title: String, steps: Steps) {
        self.ask = None;
        self.built |= steps.iter().flatten().any(|w| w == "LEAFY_KEEP_BUILD=1");
        self.op = Some(Op { title, steps, at: 0, task: None, log: Vec::new(), ok: None });
        self.next_step();
    }

    fn next_step(&mut self) {
        let Some(op) = self.op.as_mut() else { return };
        match op.steps.get(op.at) {
            Some(s) => {
                op.log.push(format!("$ {}", s.join(" ")));
                match Task::start(Command::new(&s[0]).args(&s[1..])) {
                    Ok(task) => op.task = Some(task),
                    Err(e) => {
                        op.log.push(e.to_string());
                        op.ok = Some(false);
                    }
                }
            }
            None => op.ok = Some(true),
        }
        if op.ok.is_some() {
            op.task = None;
            mac_entries();
            self.reading = Some(kit::background(installed));
            self.checking = Some(kit::background(updates));
        }
    }

    fn open(&mut self, p: &Pkg) {
        self.note = format!("{}{}…", t("Opening "), p.title);
        let p = p.clone();
        std::thread::spawn(move || {
            let desktop = match p.src {
                Src::Flatpak => return crate::app::spawn(&format!("flatpak run {}", leafy_core::proc::quote(&p.id))),
                Src::Local => p.id.clone(),
                Src::Leafy => {
                    let name = p.id.trim_start_matches("leafy-");
                    if matches!(name, "files" | "notes" | "calc" | "gallery" | "music" | "game") {
                        crate::app::session_request(&format!("{name} open"));
                        return;
                    }
                    return crate::app::spawn(&format!("{} {name}", leafy_core::proc::quote(&leafy_core::extras::app_exe().to_string_lossy())));
                }
                _ => match pkgs::kind().map(|k| k.files(&p.id)).unwrap_or_default().into_iter().find(|l| l.starts_with("/usr/share/applications/") && l.ends_with(".desktop")) {
                    Some(d) => d,
                    None => return crate::app::spawn(&format!("{} {}", leafy_shell::apps::terminal_exec(), leafy_core::proc::quote(&p.id))),
                },
            };
            crate::app::spawn(&format!("gio launch {}", leafy_core::proc::quote(&desktop)));
        });
    }

    fn file_action(&mut self, add: bool) {
        let Some(f) = self.file.clone() else { return };
        let path = f.display().to_string();
        let name = match self.file_name.text() {
            "" => slug(&path),
            n => n.to_string(),
        };
        let proton = self.runner == 1;
        let done = |s: &mut Store, r: std::io::Result<()>| s.note = match r {
            Ok(()) => { s.reading = Some(kit::background(installed)); format!("{}{name}", t("Added to the start menu: ")) }
            Err(e) => e.to_string(),
        };
        match self.kind().as_str() {
            "exe" | "msi" => {
                let prefix = leafy_core::paths::data_dir().join("proton");
                let msi = path.to_lowercase().ends_with(".msi");
                let exec = if proton {
                    format!("env {} GAMEID=0 PROTONPATH=GE-Proton umu-run {}", exec_quote(&format!("WINEPREFIX={}", prefix.display())), exec_quote(&path))
                } else if msi {
                    format!("wine msiexec /i {}", exec_quote(&path))
                } else {
                    format!("wine {}", exec_quote(&path))
                };
                if add {
                    let r = add_entry("win", &name, &exec, "wine", "Game;", None, "");
                    return done(self, r);
                }
                let mut cmd = Command::new(if proton { "umu-run" } else { "wine" });
                if proton {
                    let _ = std::fs::create_dir_all(&prefix);
                    cmd.env("WINEPREFIX", &prefix).env("GAMEID", "0").env("PROTONPATH", "GE-Proton");
                } else if msi {
                    cmd.args(["msiexec", "/i"]);
                }
                cmd.arg(&f).current_dir(f.parent().unwrap_or(Path::new("/")));
                self.start(cmd);
            }
            "appimage" => {
                use std::os::unix::fs::PermissionsExt;
                let runnable = |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
                if add {
                    let dir = leafy_core::paths::home().join("Applications");
                    let put = || -> std::io::Result<()> {
                        std::fs::create_dir_all(&dir)?;
                        let to = if f.parent() == Some(&dir) { f.clone() } else { leafy_core::fsio::free_copy_path(&dir, &format!("{}.AppImage", slug(&name))) };
                        if to != f {
                            leafy_core::fsio::copy(&f, &to)?;
                        }
                        runnable(&to)?;
                        add_entry("appimage", &name, &exec_quote(&to.display().to_string()), "application-x-executable", "Utility;", Some(&to), "")
                    };
                    let r = put();
                    return done(self, r);
                }
                match runnable(&f) {
                    Ok(()) => self.start(Command::new(&f)),
                    Err(e) => self.note = e.to_string(),
                }
            }
            "swf" if add => {
                let r = add_entry("flash", &name, &flash_command(&path, exec_quote), "applications-games", "Game;", None, "");
                done(self, r);
            }
            "swf" => crate::app::spawn(&flash_command(&path, leafy_core::proc::quote)),
            "dmg" | "pkg" => self.run(format!("{}{name}", t("Installing ")), vec![step(&["darling", "shell", "sh", "-c", MAC_INSTALL, "sh", &path])]),
            "apk" => self.run(format!("{}{name}", t("Installing ")), vec![step(&["waydroid", "app", "install", &path])]),
            "flatpakref" => self.run(format!("{}{name}", t("Installing ")), vec![step(&["flatpak", "install", "-y", "--noninteractive", &path])]),
            "zst" | "xz" | "deb" | "rpm" => self.run(format!("{}{name}", t("Installing ")), vec![own(|k| k.install_file(&path))]),
            _ => {}
        }
    }

    fn start(&mut self, mut cmd: Command) {
        use std::os::unix::process::CommandExt;
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).process_group(0);
        self.note = match cmd.spawn() {
            Ok(mut c) => {
                std::thread::spawn(move || c.wait());
                t("Started").into()
            }
            Err(e) => e.to_string(),
        };
    }

    fn add_web(&mut self, name: &str, url: &str) {
        let url = if url.contains("://") { url.to_string() } else { format!("https://{url}") };
        if name.is_empty() || url.len() < 12 || url.contains(char::is_whitespace) || !(url.starts_with("https://") || url.starts_with("http://")) {
            self.note = t("Give a name and an address").into();
            return;
        }
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "leafy-app".into());
        let exec = format!("{} web {} {}", exec_quote(&exe), exec_quote(name), exec_quote(&url));
        let data = leafy_core::paths::data_dir().join("web").join(slug(name));
        self.note = match add_entry("web", name, &exec, &slug(name), "Network;", Some(&data), &format!("leafy-web-{}", slug(name))) {
            Ok(()) => {
                // Made now, so the shell colours it before it starts.
                if leafy_shell::syspage::default_browser().is_none_or(|b| leafy_browser::family(&b) == Some(leafy_browser::Family::Firefox)) {
                    let _ = web_profile(&data);
                }
                format!("{}{name}", t("Added to the start menu: "))
            }
            Err(e) => e.to_string(),
        };
        self.reading = Some(kit::background(installed));
    }

    fn act(&mut self, cx: &mut Cx, h: Hit) {
        match h {
            Hit::Tab(i) => {
                self.tab = i;
                self.scroll.at = 0.0;
                self.note.clear();
            }
            Hit::Category(i) => {
                self.category = i;
                self.scroll.at = 0.0;
            }
            Hit::Source(i) => {
                self.source = i;
                self.asked.clear();
                self.typed = Some(std::time::Instant::now());
            }
            Hit::Install(p) => self.run(format!("{}{}", t("Installing "), p.title), install_steps(&p)),
            Hit::Open(p) => self.open(&p),
            Hit::Remove(p) => self.ask = Some(Ask::Remove(p)),
            Hit::Web(i) => self.add_web(WEB[i].0, WEB[i].1),
            Hit::UpdateAll => self.ask = Some(Ask::UpdateAll),
            Hit::OnlyUpdates => self.only_updates = !self.only_updates,
            Hit::File => {
                let dir = leafy_core::paths::user_dir("DOWNLOAD", "Downloads");
                self.browse = Some(Browse::open("Choose a program", &dir, [&["exe", "msi", "appimage", "apk", "flatpakref", "swf", "dmg", "pkg"][..], pkgs::kind().map_or(&[][..], |k| k.file_kinds())].concat()));
            }
            Hit::RunFile => self.file_action(false),
            Hit::AddFile => self.file_action(true),
            Hit::Runner(i) => self.runner = i,
            Hit::AddWeb => {
                let (n, u) = (self.web_name.text().to_string(), self.web_url.text().to_string());
                self.add_web(&n, &u);
            }
            Hit::Tool(i) => {
                let there = tool_there(i);
                if there {
                    self.ask = Some(Ask::Remove(tool_pkg(i)));
                } else {
                    self.run(format!("{}{}", t("Installing "), TOOLS[i].1), tool_steps(i));
                }
            }
            Hit::Yes => match self.ask.take() {
                Some(Ask::Remove(p)) if p.src == Src::Local => {
                    self.note = match remove_entry(Path::new(&p.id)) {
                        Ok(()) => format!("{}{}", t("Removed: "), p.title),
                        Err(e) => e.to_string(),
                    };
                    self.reading = Some(kit::background(installed));
                    cx.close = self.single;
                }
                Some(Ask::Get(p)) => self.act(cx, Hit::Install(p)),
                Some(Ask::Remove(p)) => self.run(format!("{}{}", t("Removing "), p.title), remove_steps(&p)),
                Some(Ask::Update(_)) => self.run(format!("{}LeafyUI", t("Installing ")), vec![ours("update", &[])]),
                Some(Ask::UpdateAll) => self.run(t("Updating everything").into(), update_steps(&self.updates)),
                _ => {}
            },
            Hit::Hide => {
                // Out of the start menu, still installed.
                if let Some(Ask::Remove(p)) = self.ask.take() {
                    self.note = match hide(&p.icon) {
                        Ok(()) => format!("{}{}", t("Hidden: "), p.title),
                        Err(e) => e.to_string(),
                    };
                    cx.close = self.single;
                }
            }
            Hit::No => {
                self.ask = None;
                self.op = None;
                cx.close = self.single;
            }
            Hit::Terminal => {
                if let Some(op) = &self.op {
                    let script = format!("{}; echo; read -r _", as_shell(&op.steps, true));
                    crate::app::spawn(&format!("{} sh -c {}", leafy_shell::apps::terminal_exec(), leafy_core::proc::quote(&script)));
                    self.op = None;
                }
            }
            Hit::Card => {}
        }
        cx.redraw();
    }

    // ---- painting

    fn tile(&mut self, ui: &mut Ui, r: Rect, icon: &str, title: &str) {
        let c = ui.theme.roles.clone();
        ui.scene.push_solid(r, r.h * 0.34, c.primary.with_alpha(0.2));
        match self.icons.get(icon).or_else(|| self.icons.get(builtin_icon(icon))).or_else(|| self.icons.get(&title.to_lowercase())) {
            Some(img) => {
                let m = r.w * 0.14;
                ui.scene.push_image(Rect::new(r.x + m, r.y + m, r.w - 2.0 * m, r.h - 2.0 * m), 0.0, img);
            }
            None => {
                let first: String = title.chars().take(1).flat_map(char::to_uppercase).collect();
                ui::label_centered(ui, &first, ui::BOLD, r.h * 0.42 / ui.scale, r, c.primary);
            }
        }
    }

    /// Buttons from the right edge inwards; returns where they begin.
    fn buttons(&mut self, ui: &mut Ui, mut right: f32, y: f32, clip: Rect, all: Vec<(&'static str, Hit, bool)>) -> f32 {
        let s = ui.scale;
        for (label, hit, filled) in all {
            let w = kit::text_width(ui, label, ui::BOLD, 13.0) + 28.0 * s;
            let r = Rect::new(right - w, y, w, 34.0 * s);
            let id = match &hit {
                Hit::Install(p) | Hit::Open(p) | Hit::Remove(p) => format!("{label}{}", p.id),
                h => format!("{label}{h:?}"),
            };
            let (hov, k) = (ui.hover_mix(&id, r), ui.press_scale(&id, r));
            let c = &ui.theme.roles;
            let (bg, fg) = if filled { (c.primary, c.on_primary) } else { (c.container_highest, c.on_surface) };
            let d = ui::scaled(r, k);
            leafy_shell::pane(ui.scene, ui.theme, d, leafy_render::Corners::uniform(d.h * if filled { 0.3 } else { 0.5 }), bg.mix(fg, hov * 0.1));
            ui::label_centered(ui, label, ui::BOLD, 13.0, d, fg);
            self.hits.add_in(r, clip, hit);
            right -= w + 6.0 * s;
        }
        right
    }

    fn rows(&mut self, ui: &mut Ui, list: Rect, items: Vec<(Pkg, Vec<(&'static str, Hit, bool)>)>) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let row = 68.0 * s;
        self.scroll.fit(list, items.len() as f32 * (row + 4.0 * s));
        let start = ui.scene.cmds.len();
        let n = items.len();
        for (i, (p, acts)) in items.into_iter().enumerate() {
            let r = Rect::new(list.x, list.y + i as f32 * (row + 4.0 * s) - self.scroll.at, list.w, row);
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 22.0 * s, 8.0 * s), ui.theme.card());
            self.tile(ui, Rect::new(r.x + 14.0 * s, r.y + 12.0 * s, 44.0 * s, 44.0 * s), &p.icon, &p.title);
            let right = self.buttons(ui, r.right() - 14.0 * s, r.y + 17.0 * s, list, acts);
            let max = right - r.x - 80.0 * s;
            let new = if self.updates.contains(&p.id) { format!("  ·  {}", t("update available")) } else { String::new() };
            let title = ui::fit(ui, &format!("{}  {}{new}", p.title, p.version), ui::BOLD, 14.0, max);
            let sub = if p.about.is_empty() { p.src.name().to_string() } else { format!("{}  ·  {}", p.src.name(), p.about) };
            let sub = ui::fit(ui, &sub, ui::REGULAR, 12.0, max);
            ui::label(ui, &title, ui::BOLD, 14.0, r.x + 70.0 * s, r.y + 24.0 * s, c.on_surface, list);
            ui::label(ui, &sub, ui::REGULAR, 12.0, r.x + 70.0 * s, r.y + 45.0 * s, c.on_surface_variant, list);
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);
    }

    fn actions(&self, p: &Pkg) -> Vec<(&'static str, Hit, bool)> {
        if self.has(p) {
            vec![(t("Open"), Hit::Open(p.clone()), true), (t("Remove"), Hit::Remove(p.clone()), false)]
        } else {
            vec![(t("Install"), Hit::Install(p.clone()), true)]
        }
    }

    fn paint_shop(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        self.query.paint(ui, "query", Rect::new(area.x, area.y, area.w, 46.0 * s));
        let y = area.y + 58.0 * s;
        if self.query.text().chars().count() >= 2 {
            let sources = Self::sources();
            let names: Vec<&str> = sources.iter().map(|s| s.name()).collect();
            let y = if names.len() > 1 { kit::chips(ui, &mut self.hits, "src", area, y, "", &names, Some(self.source), Hit::Source) } else { y };
            let list = Rect::new(area.x, y, area.w, area.bottom() - y);
            if self.results.is_empty() {
                lines(ui, t(if self.searching.is_some() || self.typed.is_some() { "Searching…" } else { "Nothing found" }), list, 14.0);
            }
            let items = self.results.clone().into_iter().map(|p| { let a = self.actions(&p); (p, a) }).collect();
            return self.rows(ui, list, items);
        }
        let names: Vec<&str> = CATEGORIES.iter().map(|c| t(c.1)).collect();
        let y = kit::chips(ui, &mut self.hits, "cat", area, y, "", &names, Some(self.category), Hit::Category);
        let list = Rect::new(area.x, y, area.w, area.bottom() - y);
        let key = CATEGORIES[self.category].0;
        let mut cards: Vec<(Pkg, Vec<(&'static str, Hit, bool)>)> = Vec::new();
        if key == "web" {
            for (i, (name, url)) in WEB.iter().enumerate() {
                let p = Pkg { src: Src::Local, id: slug(name), title: name.to_string(), version: String::new(), about: url.to_string(), icon: slug(name) };
                let there = self.installed.list.iter().find(|i| i.src == Src::Local && i.title == *name).cloned();
                let button = there.map_or((t("Add"), Hit::Web(i), true), |p| (t("Open"), Hit::Open(p), false));
                cards.push((p, vec![button]));
            }
        } else if key == "leafy" {
            for e in leafy_core::extras::EXTRAS.iter().chain(leafy_core::extras::OWN) {
                let p = extra(e);
                let a = self.actions(&p);
                cards.push((p, a));
            }
        } else {
            let yay = kit::has("yay");
            for (cat, id, title, about, icon, popular, aur) in CATALOG {
                if (key.is_empty() && popular) || key == cat {
                    let Some((src, name)) = place(id, aur, arch(), yay, &self.all) else { continue };
                    let p = Pkg { src, id: name, title: title.into(), version: String::new(), about: t(about).into(), icon: if icon.is_empty() { id } else { icon }.into() };
                    let mut a = self.actions(&p);
                    a.truncate(1);
                    cards.push((p, a));
                }
            }
        }
        if cards.is_empty() || (self.asking.is_some() && key != "web" && key != "leafy") {
            lines(ui, t(if self.asking.is_some() { "Searching…" } else { "Nothing found" }), list, 14.0);
            return;
        }
        let gap = 10.0 * s;
        let cols = ((area.w + gap) / (270.0 * s)).floor().max(1.0);
        let (w, h) = ((area.w - gap * (cols - 1.0)) / cols, 158.0 * s);
        let rows = (cards.len() as f32 / cols).ceil();
        self.scroll.fit(list, rows * (h + gap));
        let start = ui.scene.cmds.len();
        for (i, (p, acts)) in cards.into_iter().enumerate() {
            let (col, row) = (i as f32 % cols, (i as f32 / cols).floor());
            let r = Rect::new(list.x + col * (w + gap), list.y + row * (h + gap) - self.scroll.at, w, h);
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
            self.tile(ui, Rect::new(r.x + 16.0 * s, r.y + 14.0 * s, 48.0 * s, 48.0 * s), &p.icon, &p.title);
            let title = ui::fit(ui, &p.title, ui::BOLD, 15.0, w - 90.0 * s);
            ui::label(ui, &title, ui::BOLD, 15.0, r.x + 76.0 * s, r.y + 30.0 * s, c.on_surface, list);
            let kind = if key == "web" { t("web page in its own window") } else { p.src.name() };
            let kind = ui::fit(ui, kind, ui::REGULAR, 12.0, w - 90.0 * s);
            ui::label(ui, &kind, ui::REGULAR, 12.0, r.x + 76.0 * s, r.y + 50.0 * s, c.on_surface_variant, list);
            for (k, l) in leafy_shell::notify::wrap_lines(ui.text, &p.about, ui::REGULAR, 12.0 * s, w - 32.0 * s, 2).iter().enumerate() {
                ui::label(ui, l, ui::REGULAR, 12.0, r.x + 16.0 * s, r.y + (80.0 + 17.0 * k as f32) * s, c.on_surface_variant, list);
            }
            self.buttons(ui, r.right() - 14.0 * s, r.bottom() - 46.0 * s, list, acts);
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);
    }

    fn paint_installed(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        self.filter.paint(ui, "filter", Rect::new(area.x, area.y, area.w, 46.0 * s));
        let mut y = area.y + 58.0 * s;
        let n = self.updates.len();
        if n > 0 {
            let label = i18n::counted(n, ["update", "updates"], ["aktualizacja", "aktualizacje", "aktualizacji"]);
            let r = kit::chip(ui, "only", area.x, y, &label, self.only_updates);
            self.hits.add(r, Hit::OnlyUpdates);
            let r = kit::chip(ui, "all", r.right() + 8.0 * s, y, t("Update everything"), true);
            self.hits.add(r, Hit::UpdateAll);
        } else {
            let text = t(if self.checking.is_some() { "Checking for updates…" } else { "Everything is up to date" });
            ui::label(ui, text, ui::REGULAR, 13.0, area.x + 4.0 * s, y + 16.0 * s, ui.theme.roles.on_surface_variant, area);
        }
        y += 44.0 * s;
        let q = self.filter.text().to_lowercase();
        // Updates may touch packages that came along with others.
        let mut list: Vec<Pkg> = self.installed.list.clone();
        if self.only_updates {
            let known: HashSet<&String> = self.installed.list.iter().map(|p| &p.id).collect();
            let mut more: Vec<Pkg> = self.updates.iter().filter(|u| !known.contains(u)).map(|u| Pkg { src: Src::Repo, id: u.clone(), title: if u == LEAFY { "LeafyUI".into() } else { u.clone() }, version: String::new(), about: String::new(), icon: u.clone() }).collect();
            more.sort_by(|a, b| a.id.cmp(&b.id));
            list.retain(|p| self.updates.contains(&p.id));
            list.extend(more);
        }
        let items = list
            .into_iter()
            .filter(|p| q.is_empty() || p.title.to_lowercase().contains(&q))
            .map(|p| { let a = self.actions(&p); (p, a) })
            .collect();
        self.rows(ui, Rect::new(area.x, y, area.w, area.bottom() - y), items);
    }

    fn paint_add(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let start = ui.scene.cmds.len();
        let mut y = area.y - self.scroll.at;
        let w = area.w;
        let kind = self.kind();
        let tall = if self.file.is_none() { 118.0 } else if matches!(kind.as_str(), "exe" | "msi") { 254.0 } else { 216.0 } * s;
        let card = Rect::new(area.x, y, w, tall);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
        let x = card.x + 18.0 * s;
        ui::label(ui, t("A program from a file"), ui::BOLD, 16.0, x, y + 26.0 * s, c.on_surface, area);
        let sub = match &self.file {
            Some(f) => f.display().to_string(),
            None => t(".exe and .msi (Wine or Proton), .AppImage, .apk (Waydroid), .flatpakref, .swf (Flash), .dmg (Mac)").to_string(),
        };
        let sub = ui::fit(ui, &sub, ui::REGULAR, 12.0, w - 36.0 * s);
        ui::label(ui, &sub, ui::REGULAR, 12.0, x, y + 48.0 * s, c.on_surface_variant, area);
        let r = kit::chip(ui, "file", x, y + 68.0 * s, t("Choose a file"), self.file.is_none());
        self.hits.add_in(r, area, Hit::File);
        if self.file.is_some() {
            let mut at = y + 110.0 * s;
            let menu = matches!(kind.as_str(), "exe" | "msi" | "appimage" | "swf");
            if menu {
                self.file_name.paint(ui, "fname", Rect::new(x, at, w - 36.0 * s, 42.0 * s));
                at += 50.0 * s;
            }
            if matches!(kind.as_str(), "exe" | "msi") {
                let mut cx = x;
                for (i, name) in ["Wine", "Proton"].iter().enumerate() {
                    let r = kit::chip(ui, name, cx, at, name, self.runner == i);
                    self.hits.add_in(r, area, Hit::Runner(i));
                    cx = r.right() + 6.0 * s;
                }
                at += 40.0 * s;
            }
            let need = match kind.as_str() {
                "exe" | "msi" if self.runner == 1 => Some("umu-run"),
                "exe" | "msi" => Some("wine"),
                "apk" => Some("waydroid"),
                "swf" => Some("ruffle"),
                "dmg" | "pkg" => Some("darling"),
                "flatpakref" => Some("flatpak"),
                _ => None,
            };
            match need.and_then(|n| TOOLS.iter().position(|t| t.0 == n)).filter(|i| !tool_there(*i)) {
                Some(i) => {
                    self.buttons(ui, card.right() - 18.0 * s, at, area, vec![(t("Install"), Hit::Tool(i), true)]);
                    ui::label(ui, &format!("{}{}", t("Needs "), TOOLS[i].1), ui::REGULAR, 13.0, x, at + 17.0 * s, c.on_surface_variant, area);
                }
                None if menu => {
                    self.buttons(ui, card.right() - 18.0 * s, at, area, vec![(t("Add to the start menu"), Hit::AddFile, true), (t("Run"), Hit::RunFile, false)]);
                }
                None => {
                    self.buttons(ui, card.right() - 18.0 * s, at, area, vec![(t("Install"), Hit::RunFile, true)]);
                }
            }
        }
        y += tall + 12.0 * s;
        let card = Rect::new(area.x, y, w, 218.0 * s);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
        ui::label(ui, t("A web app"), ui::BOLD, 16.0, x, y + 26.0 * s, c.on_surface, area);
        let sub = ui::fit(ui, t("A page in its own window, with its own profile and without the browser's bars"), ui::REGULAR, 12.0, w - 36.0 * s);
        ui::label(ui, &sub, ui::REGULAR, 12.0, x, y + 48.0 * s, c.on_surface_variant, area);
        self.web_name.paint(ui, "wname", Rect::new(x, y + 68.0 * s, w - 36.0 * s, 42.0 * s));
        self.web_url.paint(ui, "wurl", Rect::new(x, y + 118.0 * s, w - 36.0 * s, 42.0 * s));
        self.buttons(ui, card.right() - 18.0 * s, y + 170.0 * s, area, vec![(t("Add"), Hit::AddWeb, true)]);
        y += 230.0 * s;
        let height = y + self.scroll.at - area.y;
        ui.scene.clip_from(start, area);
        self.scroll.fit(area, height);
        self.scroll.bar(ui);
    }

    fn paint_tools(&mut self, ui: &mut Ui, area: Rect) {
        let items = TOOLS
            .iter()
            .enumerate()
            .filter(|(i, _)| tool_offered(*i, &self.all))
            .map(|(i, _)| {
                let there = tool_there(i);
                (tool_pkg(i), vec![if there { (t("Remove"), Hit::Tool(i), false) } else { (t("Install"), Hit::Tool(i), true) }])
            })
            .collect();
        self.rows(ui, area, items);
    }

    fn paint_dialog(&mut self, ui: &mut Ui, area: Rect) {
        if self.op.is_none() && self.ask.is_none() {
            return;
        }
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        self.hits.clear();
        if !self.single {
            ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.4));
        }
        self.hits.add(area, Hit::Card);
        let (w, h) = ((480.0 * s).min(area.w - 24.0 * s), if self.op.is_some() { 300.0 } else { 226.0 } * s);
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(28.0 * s), c.container_high);
        let x = card.x + 24.0 * s;
        let inner = Rect::new(x, card.y + 62.0 * s, w - 48.0 * s, h - 130.0 * s);
        let foot = card.bottom() - 54.0 * s;
        if let Some(op) = &self.op {
            let (title, color) = match op.ok {
                None => (op.title.clone(), c.on_surface),
                Some(true) => (t("Done").to_string(), c.primary),
                Some(false) => (t("It did not work").to_string(), c.error),
            };
            let title = ui::fit(ui, &title, ui::BOLD, 19.0, inner.w);
            ui::label(ui, &title, ui::BOLD, 19.0, x, card.y + 34.0 * s, color, card);
            ui.scene.push_solid(inner, 16.0 * s, c.container_lowest);
            if op.ok.is_none() {
                let bar = Rect::new(inner.x, inner.y - 8.0 * s, inner.w, 4.0 * s);
                let k = self.spin.fract();
                let seg = Rect::new(bar.x + (bar.w * 0.7) * (0.5 - 0.5 * (k * std::f32::consts::TAU).cos()), bar.y, bar.w * 0.3, bar.h);
                ui.scene.push_solid(bar, 2.0 * s, c.surface_variant);
                ui.scene.push_solid(seg, 2.0 * s, c.primary);
            }
            let fits = ((inner.h - 16.0 * s) / (17.0 * s)) as usize;
            let log: Vec<String> = op.log.iter().rev().take(fits).rev().cloned().collect();
            for (i, l) in log.iter().enumerate() {
                let l = ui::fit(ui, l, ui::REGULAR, 12.0, inner.w - 24.0 * s);
                ui::label(ui, &l, ui::REGULAR, 12.0, inner.x + 12.0 * s, inner.y + (16.0 + 17.0 * i as f32) * s, c.on_surface_variant, inner);
            }
            let acts = match op.ok {
                None => vec![(t("Stop"), Hit::No, false)],
                Some(true) => vec![(t("Close"), Hit::No, true)],
                Some(false) => vec![(t("Close"), Hit::No, true), (t("Try in a terminal"), Hit::Terminal, false)],
            };
            self.buttons(ui, card.right() - 24.0 * s, foot, card, acts);
            return;
        }
        let (title, text, acts) = match &self.ask {
            Some(Ask::Get(p)) => (
                format!("{} {}?", t("Install"), p.title),
                t("It is not a part of the system. Its sources are downloaded from GitHub and compiled here, which takes a few minutes.").to_string(),
                vec![(t("Install"), Hit::Yes, true), (t("Cancel"), Hit::No, false)],
            ),
            Some(Ask::Remove(p)) if p.src != Src::Flatpak && p.src != Src::Local && vital(&p.id) => (
                format!("{} {}", p.title, t("is needed")),
                t("The system or the desktop may stop working without it. You can take it out of the start menu instead.").to_string(),
                vec![(t("Cancel"), Hit::No, true), (t("Hide"), Hit::Hide, false), (t("Remove anyway"), Hit::Yes, false)],
            ),
            Some(Ask::Remove(p)) => (
                format!("{} {}?", t("Remove"), p.title),
                if p.src == Src::Leafy {
                    let note = if leafy_core::extras::inside(p.id.trim_start_matches("leafy-")) { format!(" {}", t("It is a part of LeafyUI, so it leaves the menus and frees no space.")) } else { String::new() };
                    t("Its settings and files stay. It can be installed again at any time.").to_string() + &note
                } else if p.src == Src::Local { t("The start menu entry and its file go to the trash.").to_string() } else { format!("{} ({}).", t("It goes with the packages only it needed"), p.id) },
                vec![(t("Remove"), Hit::Yes, true), (t("Cancel"), Hit::No, false)],
            ),
            Some(Ask::Update(None)) => (t("New version of LeafyUI").to_string(), t("Checking for updates…").to_string(), vec![(t("Cancel"), Hit::No, false)]),
            Some(Ask::Update(Some(None))) => (t("Everything is up to date").to_string(), if leafy_core::update::here().is_none() { t("This LeafyUI was not put here by its installer, so it cannot tell its version.").to_string() } else { format!("LeafyUI {}", env!("CARGO_PKG_VERSION")) }, vec![(t("Close"), Hit::No, true)]),
            Some(Ask::Update(Some(Some(v)))) => (
                t("New version of LeafyUI").to_string(),
                format!("{} ({}). {}", v.about, v.date.get(..10).unwrap_or(""), t("The sources are downloaded from GitHub and compiled here, which takes several minutes. Your settings stay.")),
                vec![(t("Update"), Hit::Yes, true), (t("Cancel"), Hit::No, false)],
            ),
            Some(Ask::UpdateAll) => (
                t("Update everything").to_string() + "?",
                t("The whole system is updated at once: on Arch single packages must not be. A restart may be needed after a new kernel.").to_string(),
                vec![(t("Update"), Hit::Yes, true), (t("Cancel"), Hit::No, false)],
            ),
            _ => (t("No package found").to_string(), t("This app came neither from the repositories, Flatpak nor this store, so it cannot be removed here.").to_string(), vec![(t("Close"), Hit::No, true)]),
        };
        let title = ui::fit(ui, &title, ui::BOLD, 19.0, inner.w);
        ui::label(ui, &title, ui::BOLD, 19.0, x, card.y + 34.0 * s, c.on_surface, card);
        lines(ui, &text, inner, 14.0);
        self.buttons(ui, card.right() - 24.0 * s, foot, card, acts);
    }

    fn fields(&mut self) -> Vec<&mut Line> {
        match self.tab {
            0 => vec![&mut self.query],
            1 => vec![&mut self.filter],
            2 => vec![&mut self.file_name, &mut self.web_name, &mut self.web_url],
            _ => vec![],
        }
    }
}

/// The user's own copy of the entry, marked not to be shown.
fn hide(desktop: &str) -> std::io::Result<()> {
    let file = format!("{desktop}.desktop");
    let from = leafy_shell::apps::default_dirs().into_iter().map(|d| d.join(&file)).find(|p| p.is_file()).ok_or(std::io::ErrorKind::NotFound)?;
    let text = std::fs::read_to_string(from)?;
    let mut out: Vec<&str> = text.lines().filter(|l| !l.starts_with("NoDisplay=")).collect();
    let at = out.iter().position(|l| l.trim() == "[Desktop Entry]").map_or(0, |i| i + 1);
    out.insert(at, "NoDisplay=true");
    std::fs::create_dir_all(applications())?;
    leafy_core::fsio::save(&applications().join(file), (out.join("\n") + "\n").as_bytes())
}

impl App for Store {
    fn app_id(&self) -> &'static str {
        "leafy-store"
    }
    fn title(&self) -> String {
        t(if self.single { "Remove an app" } else { "Store" }).into()
    }
    fn size(&self) -> (u32, u32) {
        if self.single { (520, 340) } else { (940, 700) }
    }

    fn paint(&mut self, ui: &mut Ui, mut area: Rect) {
        self.hits.clear();
        self.icons.follow();
        self.icons.poll();
        if self.single {
            return self.paint_dialog(ui, area);
        }
        let s = ui.scale;
        let pad = 16.0 * s;
        let names = [(t("Store"), '\u{e470}'), (t("Installed"), '\u{e184}'), (t("Add"), glyph::PLUS), (t("Tools"), '\u{e5d4}')];
        for (i, r) in ui::nav_bar(ui, &mut area, &names, self.tab).into_iter().enumerate() {
            self.hits.add(r, Hit::Tab(i));
        }
        let mut body = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - pad);
        if !self.note.is_empty() {
            body.h -= 26.0 * s;
            let note = ui::fit(ui, &self.note, ui::REGULAR, 13.0, body.w);
            ui::label(ui, &note, ui::REGULAR, 13.0, body.x, area.bottom() - 22.0 * s, ui.theme.roles.on_surface_variant, area);
        }
        match self.tab {
            0 => self.paint_shop(ui, body),
            1 => self.paint_installed(ui, body),
            2 => self.paint_add(ui, body),
            _ => self.paint_tools(ui, body),
        }
        if let Some(b) = self.browse.as_mut() {
            return b.paint(ui, area);
        }
        self.paint_dialog(ui, area);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if let Some(b) = self.browse.as_mut() {
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    self.take_file(p);
                }
            }
            return;
        }
        let modal = self.op.is_some() || self.ask.is_some();
        if !modal && self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT && !modal => {
                for l in self.fields() {
                    l.press(cx, *x, *y);
                }
            }
            Ev::Up { x, y, .. } if modal || !self.scroll.dragged() => {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(cx, h);
                }
            }
            Ev::Key(k) if modal => {
                // Return never removes anything by accident.
                if k.sym == sym::ESCAPE && self.op.as_ref().is_none_or(|o| o.ok.is_some()) {
                    self.act(cx, Hit::No);
                }
            }
            Ev::Key(k) => {
                let mut took = false;
                for l in self.fields() {
                    took |= l.key(cx, k);
                }
                if took && self.tab == 0 {
                    self.typed = Some(std::time::Instant::now());
                }
                if took {
                    self.scroll.at = 0.0;
                }
            }
            _ => {}
        }
        cx.redraw();
    }

    fn animating(&self) -> bool {
        self.op.as_ref().is_some_and(|o| o.ok.is_none())
    }
    fn tick(&mut self, dt: f32) {
        self.spin += dt * 0.6;
    }
    fn wakeup(&self) -> Option<Duration> {
        let busy = self.typed.is_some() || self.searching.is_some() || self.reading.is_some() || self.checking.is_some() || self.looking.is_some() || self.asking.is_some() || self.op.as_ref().is_some_and(|o| o.ok.is_none()) || self.icons.loading();
        busy.then(|| Duration::from_millis(120))
    }

    fn poll(&mut self) -> bool {
        let mut changed = self.icons.poll();
        if self.typed.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) && self.searching.is_none() {
            self.typed = None;
            let q = self.query.text().to_string();
            if q.chars().count() >= 2 && q != self.asked {
                self.asked = q.clone();
                self.results.clear();
                let src = Self::sources().get(self.source).copied().unwrap_or(Src::Repo);
                self.searching = Some(kit::background(move || search(src, &q)));
            }
            changed = true;
        }
        if let Some(r) = self.searching.as_ref().and_then(|r| r.try_recv().ok()) {
            self.searching = None;
            self.results = r;
            changed = true;
        }
        if let Some(i) = self.reading.as_ref().and_then(|r| r.try_recv().ok()) {
            self.reading = None;
            self.installed = i;
            changed = true;
        }
        if let Some(u) = self.checking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.checking = None;
            self.updates = u;
            changed = true;
        }
        if let Some(v) = self.looking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.looking = None;
            if self.ask == Some(Ask::Update(None)) {
                self.ask = Some(Ask::Update(Some(v)));
            }
            changed = true;
        }
        if let Some(all) = self.asking.as_ref().and_then(|r| r.try_recv().ok()) {
            self.asking = None;
            self.all = all;
            changed = true;
        }
        let mut ended = None;
        if let Some(op) = self.op.as_mut() {
            while let Some(o) = op.task.as_mut().and_then(Task::next) {
                changed = true;
                match o {
                    Out::Line(l) => {
                        op.log.push(plain(&l));
                        if op.log.len() > 400 {
                            op.log.drain(..200);
                        }
                    }
                    Out::End(code) => ended = Some(code),
                }
            }
        }
        match ended {
            Some(0) => {
                if let Some(op) = self.op.as_mut() {
                    op.at += 1;
                }
                self.next_step();
            }
            Some(_) => {
                if let Some(op) = self.op.as_mut() {
                    (op.ok, op.task) = (Some(false), None);
                }
                self.reading = Some(kit::background(installed));
            }
            None => {}
        }
        changed
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        // The next app compiles much faster with the leavings of the last one,
        // so they stay as long as the window.
        if self.built {
            crate::get::clean();
        }
    }
}

/// Without terminal colours.
fn plain(s: &str) -> String {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.next_if_eq(&'[').is_some() {
                while it.next().is_some_and(|c| !c.is_ascii_alphabetic()) {}
            }
        } else if c == '\t' {
            out.push(' ');
        } else if !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_output_is_read() {
        let p = listed(pkgs::parse_pacman("extra/krita 5.2.9-1 (kde) [installed]\n    Edit and paint images\naur/krita-git 5.r1-1 (+10 0.1)\n    Same, newer\n"), Src::Repo);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].id.as_str(), p[0].version.as_str(), p[0].about.as_str()), ("krita", "5.2.9-1", "Edit and paint images"));
        assert_eq!(p[1].id, "krita-git");
        assert_eq!(plain("\u{1b}[1;32mok\u{1b}[0m\tx"), "ok x");
    }

    #[test]
    fn every_system_gets_its_own_package() {
        let has = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<HashSet<_>>();
        let at = |id, aur, arch, yay, all: &[&str]| place(id, aur, arch, yay, &has(all)).map(|p| (p.0, p.1));
        assert_eq!(at("mangohud", false, false, false, &["MangoHud"]), Some((Src::Repo, "MangoHud".into())));
        assert_eq!(at("mangohud", false, false, false, &[]), None);
        assert_eq!(at("steam", false, false, false, &[]), Some((Src::Flatpak, "com.valvesoftware.Steam".into())));
        assert_eq!(at("spotify", true, true, true, &[]), Some((Src::Aur, "spotify".into())));
        assert_eq!(at("spotify", true, true, false, &[]), Some((Src::Flatpak, "com.spotify.Client".into())));
        assert!(ELSEWHERE.iter().all(|e| CATALOG.iter().any(|c| c.1 == e.0)));
    }

    #[test]
    fn nothing_can_pose_as_an_option_or_a_command() {
        let p = Pkg { src: Src::Repo, id: "a; rm -rf ~".into(), title: String::new(), version: String::new(), about: String::new(), icon: String::new() };
        for steps in [install_steps(&p), remove_steps(&p)] {
            assert_eq!(steps[0][steps[0].len() - 2..], ["--".to_string(), p.id.clone()]);
            assert!(as_shell(&steps, true).ends_with("'a; rm -rf ~'"));
        }
        assert!(as_shell(&install_steps(&p), true).starts_with("'sudo'"));
        assert_eq!(exec_quote("a \"b\" $c 100%"), "\"a \\\\\"b\\\\\" \\\\$c 100%%\"");
        assert_eq!((slug("My App! 2"), slug("../..")), ("my-app-2".into(), "app".into()));
        assert!(vital("linux-cachyos") && vital("systemd") && !vital("krita"));
    }

    #[test]
    fn the_catalogue_is_sound() {
        let mut ids: Vec<_> = CATALOG.iter().map(|c| c.1).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), CATALOG.len());
        assert!(CATALOG.iter().all(|c| CATEGORIES.iter().any(|k| k.0 == c.0)));
    }
}
