//! Every game there is besides the menu's entries: Steam, Lutris, Heroic and
//! Epic (Legendary, Rare), and ROMs with the emulator that plays them.
//!
//! All of it is read from the launchers' own files, on a thread, when the
//! console screen opens; nothing runs in the background and nothing goes to
//! the network. What was found last time shows at once.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Game {
    pub name: String,
    /// Where it is from: "Steam", or the console it was made for.
    pub from: String,
    /// Empty: an emulator for it is missing.
    pub run: String,
    pub steam: Option<u32>,
    pub rom: bool,
    /// When it was last played, seconds since 1970.
    pub played: u64,
    /// Upright (or square) and wide covers, and one for the whole screen.
    pub cover: Option<PathBuf>,
    pub wide: Option<PathBuf>,
    pub hero: Option<PathBuf>,
}

#[derive(Default)]
pub struct Library {
    pub games: Vec<Game>,
    rx: Option<mpsc::Receiver<Vec<Game>>>,
}

impl Library {
    /// Look again. `roms`: the user's own folder, or empty for the usual ones.
    pub fn scan(&mut self, roms: &str) {
        if cfg!(test) || self.rx.is_some() {
            return;
        }
        let roms = roms.to_string();
        // Previews and screenshots need them on the first frame.
        if std::env::var_os("LEAFY_ICONS_SYNC").is_some() {
            self.games = all(&roms);
            return;
        }
        let (tx, rx) = mpsc::channel();
        let run = move || {
            let _ = tx.send(all(&roms));
        };
        if std::thread::Builder::new().name("leafy-games".into()).spawn(run).is_ok() {
            self.rx = Some(rx);
        }
    }

    /// True when the list is a new one.
    pub fn poll(&mut self) -> bool {
        match self.rx.as_ref().map(|r| r.try_recv()) {
            Some(Ok(games)) => {
                self.rx = None;
                let new = games != self.games;
                self.games = games;
                new
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.rx = None;
                false
            }
            _ => false,
        }
    }

    pub fn is_scanning(&self) -> bool {
        self.rx.is_some()
    }
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

fn all(roms: &str) -> Vec<Game> {
    let home = home();
    let mut out = steam(&home);
    out.extend(lutris(&home));
    out.extend(epic(&home));
    let folders: Vec<PathBuf> = if roms.is_empty() {
        ["ROMs", "Roms", "roms", "Games/ROMs", "Games/roms", "Emulation/roms", "retrodeck/roms", "ES-DE/ROMs"].iter().map(|p| home.join(p)).collect()
    } else {
        vec![roms.strip_prefix("~/").map_or_else(|| PathBuf::from(roms), |p| home.join(p))]
    };
    let found = Found::look(&home);
    let mut seen = std::collections::HashSet::new();
    for dir in folders.iter().filter(|d| d.canonicalize().is_ok_and(|d| seen.insert(d))) {
        out.extend(roms_in(dir, &home, &found));
    }
    out
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    v.sort();
    v
}

// ---- Steam -----------------------------------------------------------------

/// Every `"key"  "value"` of a VDF file, whatever block it is in.
fn pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| {
        let mut q = l.split('"').skip(1).step_by(2);
        Some((q.next()?, q.next()?))
    })
}

fn manifest(text: &str) -> Option<Game> {
    let get = |k: &str| pairs(text).find(|p| p.0.eq_ignore_ascii_case(k)).map(|p| p.1);
    let name = get("name")?.to_string();
    // What games run on is installed the same way.
    let tool = ["Proton", "Steam Linux Runtime", "Steamworks Common"].iter().any(|t| name.starts_with(t));
    let ready = get("StateFlags")?.parse::<u32>().ok()? & 4 != 0;
    (ready && !tool && !name.is_empty()).then_some(())?;
    let id: u32 = get("appid")?.parse().ok()?;
    let played = get("LastPlayed").and_then(|v| v.parse().ok()).unwrap_or(0);
    Some(Game { name, from: "Steam".into(), run: format!("steam steam://rungameid/{id}"), steam: Some(id), played, ..Default::default() })
}

/// Newer Steam keeps a picture one folder further down.
fn picture(dir: &Path, name: &str) -> Option<PathBuf> {
    let here = dir.join(name);
    if here.is_file() {
        return Some(here);
    }
    files(dir).into_iter().map(|p| p.join(name)).find(|p| p.is_file())
}

fn steam(home: &Path) -> Vec<Game> {
    let roots = [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/.local/share/Steam"];
    let Some(root) = roots.iter().map(|p| home.join(p)).find(|p| p.join("steamapps").is_dir()) else { return Vec::new() };
    let mut libraries = vec![root.clone()];
    if let Ok(text) = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
        for (_, path) in pairs(&text).filter(|p| p.0 == "path") {
            let path = PathBuf::from(path);
            if !libraries.contains(&path) {
                libraries.push(path);
            }
        }
    }
    let mut out: Vec<Game> = Vec::new();
    for f in libraries.iter().flat_map(|l| files(&l.join("steamapps"))).filter(|p| p.extension().is_some_and(|e| e == "acf")) {
        let Some(mut g) = std::fs::read_to_string(&f).ok().and_then(|t| manifest(&t)) else { continue };
        if out.iter().any(|o| o.steam == g.steam) {
            continue;
        }
        let art = root.join("appcache/librarycache").join(g.steam.unwrap_or(0).to_string());
        g.cover = picture(&art, "library_600x900.jpg").or_else(|| picture(&art, "library_capsule.jpg"));
        g.wide = picture(&art, "header.jpg").or_else(|| picture(&art, "library_header.jpg"));
        g.hero = picture(&art, "library_hero.jpg");
        out.push(g);
    }
    out
}

/// The game a menu entry starts (`steam steam://rungameid/322170`).
pub fn steam_id(exec: &str) -> Option<u32> {
    let at = exec.split("steam://rungameid/").nth(1)?;
    at.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

// ---- Lutris, Heroic, Epic --------------------------------------------------

/// `some-game-1712345678.yml` → `some-game`.
fn slug_of(stem: &str) -> &str {
    match stem.rsplit_once('-') {
        Some((slug, n)) if n.len() >= 9 && n.bytes().all(|b| b.is_ascii_digit()) => slug,
        _ => stem,
    }
}

fn titled(slug: &str) -> String {
    let words = slug.split(['-', '_']).filter(|w| !w.is_empty()).map(|w| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    });
    words.collect::<Vec<_>>().join(" ")
}

fn lutris(home: &Path) -> Vec<Game> {
    let mut out: Vec<Game> = Vec::new();
    for root in [".local/share/lutris", ".config/lutris", ".var/app/net.lutris.Lutris/data/lutris"].map(|p| home.join(p)) {
        for f in files(&root.join("games")).iter().filter(|p| p.extension().is_some_and(|e| e == "yml")) {
            let Some(slug) = f.file_stem().and_then(|s| s.to_str()).map(slug_of) else { continue };
            let run = format!("lutris {}", leafy_core::proc::quote(&format!("lutris:rungame/{slug}")));
            if out.iter().any(|g| g.run == run) {
                continue;
            }
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let name = text.lines().find_map(|l| l.strip_prefix("name:")).map(|n| n.trim().trim_matches(['"', '\'']).to_string()).filter(|n| !n.is_empty());
            let art = |dir: &str| ["jpg", "png"].iter().map(|e| root.join(dir).join(format!("{slug}.{e}"))).find(|p| p.is_file());
            out.push(Game { name: name.unwrap_or_else(|| titled(slug)), from: "Lutris".into(), run, cover: art("coverart"), wide: art("banners"), ..Default::default() });
        }
    }
    out
}

/// Epic's games as Legendary keeps them, `{"Id": {"title": …}}`.
fn epic_list(text: &str, run: impl Fn(&str) -> String) -> Vec<Game> {
    let Some(json) = leafy_core::json::parse(text) else { return Vec::new() };
    let Some(list) = json.obj() else { return Vec::new() };
    list.iter()
        .filter(|(_, g)| !g.get("is_dlc").and_then(|v| v.bool()).unwrap_or(false))
        .filter_map(|(id, g)| Some(Game { name: g.get("title")?.str()?.into(), from: "Epic Games".into(), run: run(id), ..Default::default() }))
        .collect()
}

fn epic(home: &Path) -> Vec<Game> {
    let heroic = [".config/heroic", ".var/app/com.heroicgameslauncher.hgl/config/heroic"].map(|p| home.join(p));
    for root in &heroic {
        let list = ["legendaryConfig/legendary/installed.json", "legendary/installed.json"].iter().find_map(|p| std::fs::read_to_string(root.join(p)).ok());
        if let Some(text) = list {
            return epic_list(&text, |id| format!("xdg-open {}", leafy_core::proc::quote(&format!("heroic://launch/legendary/{id}"))));
        }
    }
    let Ok(text) = std::fs::read_to_string(home.join(".config/legendary/installed.json")) else { return Vec::new() };
    let tool = if on_path("legendary").is_some() { "legendary" } else { "rare" };
    epic_list(&text, |id| format!("{tool} launch {}", leafy_core::proc::quote(id)))
}

// ---- emulators -------------------------------------------------------------

struct System {
    name: &'static str,
    /// Names of folders, as Emulation Station and RetroArch call them.
    dirs: &'static [&'static str],
    /// Endings only this console has.
    own: &'static [&'static str],
    /// Endings that need the folder to tell.
    shared: &'static [&'static str],
    /// RetroArch cores, the best first.
    cores: &'static [&'static str],
    /// Programs and what goes before the file.
    programs: &'static [(&'static str, &'static str)],
}

const DISC: &[&str] = &["m3u", "cue", "chd", "iso", "bin", "img", "pbp", "ccd"];
const PACKED: &[&str] = &["zip", "7z"];

#[rustfmt::skip]
const SYSTEMS: &[System] = &[
    System { name: "NES", dirs: &["nes", "famicom", "fc"], own: &["nes", "fds", "unf"], shared: PACKED, cores: &["mesen", "nestopia", "fceumm", "quicknes"], programs: &[("mesen", ""), ("nestopia", "-f"), ("fceux", ""), ("ca._0ldsk00l.Nestopia", "")] },
    System { name: "SNES", dirs: &["snes", "sfc", "superfamicom"], own: &["sfc", "smc"], shared: PACKED, cores: &["snes9x", "bsnes", "mesen-s"], programs: &[("snes9x-gtk", ""), ("com.snes9x.Snes9x", ""), ("bsnes", "--fullscreen")] },
    System { name: "Game Boy", dirs: &["gb", "gbc", "gameboy"], own: &["gb", "gbc"], shared: PACKED, cores: &["gambatte", "sameboy", "mgba"], programs: &[("mgba-qt", "-f"), ("mgba", "-f"), ("io.mgba.mGBA", "-f"), ("sameboy", "")] },
    System { name: "Game Boy Advance", dirs: &["gba"], own: &["gba"], shared: PACKED, cores: &["mgba", "vba_next"], programs: &[("mgba-qt", "-f"), ("mgba", "-f"), ("io.mgba.mGBA", "-f")] },
    System { name: "Nintendo DS", dirs: &["nds", "ds"], own: &["nds"], shared: PACKED, cores: &["melondsds", "melonds", "desmume"], programs: &[("melonDS", "-f"), ("net.kuribo64.melonDS", "-f"), ("desmume", "")] },
    System { name: "Nintendo 3DS", dirs: &["n3ds", "3ds"], own: &["3ds", "cci", "cxi"], shared: &[], cores: &["azahar", "citra"], programs: &[("azahar", "-f"), ("org.azahar_emu.Azahar", "-f"), ("lime3ds", "-f"), ("citra-qt", "-f")] },
    System { name: "Nintendo 64", dirs: &["n64"], own: &["z64", "n64", "v64"], shared: PACKED, cores: &["mupen64plus_next", "parallel_n64"], programs: &[("RMG", "-f -n"), ("com.github.Rosalie241.RMG", "-f -n"), ("simple64-gui", ""), ("mupen64plus", "--fullscreen")] },
    System { name: "GameCube", dirs: &["gc", "gamecube", "ngc"], own: &["gcm", "gcz", "rvz"], shared: &["iso"], cores: &["dolphin"], programs: &[("dolphin-emu", "-b -e"), ("org.DolphinEmu.dolphin-emu", "-b -e")] },
    System { name: "Wii", dirs: &["wii"], own: &["wbfs"], shared: &["iso", "rvz", "wad"], cores: &["dolphin"], programs: &[("dolphin-emu", "-b -e"), ("org.DolphinEmu.dolphin-emu", "-b -e")] },
    System { name: "Wii U", dirs: &["wiiu"], own: &["wua", "wux", "wud"], shared: &["rpx"], cores: &[], programs: &[("cemu", "-f -g"), ("info.cemu.Cemu", "-f -g")] },
    System { name: "Nintendo Switch", dirs: &["switch"], own: &["nsp", "xci", "nro"], shared: &[], cores: &[], programs: &[("ryujinx", "--fullscreen"), ("Ryujinx", "--fullscreen"), ("io.github.ryubing.Ryujinx", "--fullscreen"), ("eden", "-f -g"), ("citron", "-f -g")] },
    System { name: "PlayStation", dirs: &["psx", "ps1", "playstation"], own: &[], shared: DISC, cores: &["swanstation", "mednafen_psx_hw", "pcsx_rearmed"], programs: &[("duckstation-qt", "-batch -fullscreen --"), ("duckstation", "-batch -fullscreen --"), ("org.duckstation.DuckStation", "-batch -fullscreen --")] },
    System { name: "PlayStation 2", dirs: &["ps2"], own: &[], shared: &["iso", "chd", "cso", "gz", "bin"], cores: &["pcsx2"], programs: &[("pcsx2-qt", "-batch -fullscreen --"), ("net.pcsx2.PCSX2", "-batch -fullscreen --")] },
    System { name: "PSP", dirs: &["psp"], own: &["cso"], shared: &["iso", "chd", "pbp"], cores: &["ppsspp"], programs: &[("PPSSPPSDL", "--fullscreen"), ("PPSSPPQt", "--fullscreen"), ("ppsspp", "--fullscreen"), ("org.ppsspp.PPSSPP", "--fullscreen")] },
    System { name: "Mega Drive", dirs: &["megadrive", "genesis", "md"], own: &["md", "smd", "gen"], shared: &["bin", "zip", "7z"], cores: &["genesis_plus_gx", "picodrive", "blastem"], programs: &[("blastem", "-f")] },
    System { name: "Master System", dirs: &["mastersystem", "sms"], own: &["sms"], shared: PACKED, cores: &["genesis_plus_gx", "gearsystem", "picodrive"], programs: &[] },
    System { name: "Game Gear", dirs: &["gamegear", "gg"], own: &["gg"], shared: PACKED, cores: &["genesis_plus_gx", "gearsystem"], programs: &[] },
    System { name: "Saturn", dirs: &["saturn"], own: &[], shared: DISC, cores: &["mednafen_saturn", "yabasanshiro", "kronos"], programs: &[("mednafen", "")] },
    System { name: "Dreamcast", dirs: &["dreamcast", "dc"], own: &["gdi", "cdi"], shared: &["chd", "m3u"], cores: &["flycast"], programs: &[("flycast", ""), ("org.flycast.Flycast", "")] },
    System { name: "PC Engine", dirs: &["pcengine", "tg16", "pce"], own: &["pce"], shared: &["zip", "7z", "cue", "chd"], cores: &["mednafen_pce", "mednafen_pce_fast"], programs: &[("mednafen", "")] },
    System { name: "Atari 2600", dirs: &["atari2600"], own: &["a26"], shared: PACKED, cores: &["stella"], programs: &[("stella", "-fullscreen 1")] },
    System { name: "Arcade", dirs: &["arcade", "mame", "fbneo", "fba", "neogeo", "cps1", "cps2"], own: &[], shared: PACKED, cores: &["fbneo", "mame"], programs: &[("mame", "")] },
];

/// Where a program is: on the path, or as an exported Flatpak.
fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let more = [PathBuf::from("/var/lib/flatpak/exports/bin"), home().join(".local/share/flatpak/exports/bin")];
    std::env::split_paths(&path).chain(more).map(|d| d.join(name)).find(|p| p.is_file())
}

/// RetroArch and its cores, looked up once.
#[derive(Default)]
struct Found {
    retroarch: Option<String>,
    cores: Vec<PathBuf>,
}

impl Found {
    fn look(home: &Path) -> Self {
        let native = on_path("retroarch").map(|p| p.display().to_string());
        let retroarch = native.or_else(|| on_path("org.libretro.RetroArch").map(|p| p.display().to_string()));
        if retroarch.is_none() {
            return Self::default();
        }
        let dirs = [home.join(".config/retroarch/cores"), home.join(".var/app/org.libretro.RetroArch/config/retroarch/cores"), "/usr/lib/libretro".into(), "/usr/lib64/libretro".into()];
        Self { retroarch, cores: dirs.iter().flat_map(|d| files(d)).filter(|p| p.extension().is_some_and(|e| e == "so")).collect() }
    }

    /// The command that plays `rom`: the console's own emulator, else a core.
    fn command(&self, system: &System, rom: &Path, has: &dyn Fn(&str) -> bool) -> String {
        let rom = leafy_core::proc::quote(&rom.display().to_string());
        if let Some((program, args)) = system.programs.iter().find(|p| has(p.0)) {
            // An exported Flatpak is not on everybody's path.
            let program = if program.contains('.') { format!("flatpak run {program}") } else { program.to_string() };
            return [program.as_str(), args, &rom].iter().filter(|p| !p.is_empty()).copied().collect::<Vec<_>>().join(" ");
        }
        let core = system.cores.iter().find_map(|c| self.cores.iter().find(|p| p.file_name().is_some_and(|n| *n == *format!("{c}_libretro.so"))));
        match (&self.retroarch, core) {
            (Some(r), Some(core)) => format!("{} -f -L {} {rom}", leafy_core::proc::quote(r), leafy_core::proc::quote(&core.display().to_string())),
            _ => String::new(),
        }
    }
}

/// "Super_Game (Europe) (Rev 1) [!]" → "Super Game".
fn clean(stem: &str) -> String {
    let mut out = String::new();
    let mut deep = 0;
    for c in stem.chars() {
        match c {
            '(' | '[' => deep += 1,
            ')' | ']' => deep = (deep - 1i32).max(0),
            _ if deep == 0 => out.push(if c == '_' { ' ' } else { c }),
            _ => {}
        }
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    if out.is_empty() { stem.into() } else { out }
}

fn ending(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase()
}

fn system_of(folder: Option<&'static System>, ext: &str) -> Option<&'static System> {
    match folder {
        Some(s) => (s.own.contains(&ext) || s.shared.contains(&ext)).then_some(s),
        None => SYSTEMS.iter().find(|s| s.own.contains(&ext)),
    }
}

/// A picture with the ROM's name: beside it, in a folder of pictures, or
/// where ES-DE and RetroArch download them.
fn rom_art(rom: &Path, folder: &Path, home: &Path) -> Option<PathBuf> {
    let stem = rom.file_stem()?.to_str()?;
    let mut dirs: Vec<PathBuf> = rom.parent().into_iter().map(Path::to_path_buf).collect();
    for sub in ["covers", "images", "boxart", "media/covers", "media/box2dfront", "media/images"] {
        dirs.push(folder.join(sub));
    }
    if let Some(name) = folder.file_name() {
        for root in ["ES-DE/downloaded_media", ".emulationstation/downloaded_media", ".emulationstation/downloaded_images"] {
            dirs.push(home.join(root).join(name).join("covers"));
        }
    }
    dirs.iter().flat_map(|d| ["png", "jpg", "jpeg"].iter().map(move |e| d.join(format!("{stem}.{e}")))).find(|p| p.is_file())
}

/// So a folder that is not about games (or a loop of links) ends too.
const MOST: usize = 3000;

fn roms_in(root: &Path, home: &Path, found: &Found) -> Vec<Game> {
    let mut known = std::collections::HashMap::new();
    for s in SYSTEMS {
        for (program, _) in s.programs {
            known.entry(*program).or_insert_with(|| on_path(program).is_some());
        }
    }
    rom_list(root, home, found, &|p| known.get(p).copied().unwrap_or(false))
}

fn rom_list(root: &Path, home: &Path, found: &Found, has: &dyn Fn(&str) -> bool) -> Vec<Game> {
    let mut out: Vec<Game> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut todo = vec![(root.to_path_buf(), root.to_path_buf(), None::<&'static System>, 0)];
    while let Some((dir, folder, system, depth)) = todo.pop() {
        let all = files(&dir);
        // A list of discs or a cue sheet stands for the files it names.
        let sheets: Vec<String> = all.iter().filter(|p| matches!(ending(p).as_str(), "m3u" | "cue" | "gdi")).filter_map(|p| std::fs::read_to_string(p).ok()).collect();
        for p in &all {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') || out.len() >= MOST {
                continue;
            }
            if p.is_dir() {
                let low = name.to_lowercase();
                if depth < 3 && !["covers", "images", "boxart", "media", "saves", "states", "bios", "system"].contains(&low.as_str()) {
                    let own = SYSTEMS.iter().find(|s| s.dirs.contains(&low.as_str()));
                    todo.push((p.clone(), if own.is_some() { p.clone() } else { folder.clone() }, own.or(system), depth + 1));
                }
                continue;
            }
            let Some(system) = system_of(system, &ending(p)) else { continue };
            if sheets.iter().any(|s| s.contains(name)) {
                continue;
            }
            let title = clean(p.file_stem().and_then(|s| s.to_str()).unwrap_or(name));
            if seen.insert((system.name, title.clone())) {
                out.push(Game { name: title, from: system.name.into(), run: found.command(system, p, has), rom: true, cover: rom_art(p, &folder, home), ..Default::default() });
            }
        }
    }
    out.sort_by(|a, b| a.from.cmp(&b.from).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steams_manifests_are_read_and_tools_left_out() {
        let file = |name: &str, flags: &str| format!("\"AppState\"\n{{\n\t\"appid\"\t\t\"105600\"\n\t\"name\"\t\t\"{name}\"\n\t\"StateFlags\"\t\t\"{flags}\"\n\t\"LastPlayed\"\t\t\"7\"\n}}\n");
        let g = manifest(&file("Terraria", "4")).unwrap();
        assert_eq!((g.steam, g.name.as_str(), g.played, g.run.as_str()), (Some(105600), "Terraria", 7, "steam steam://rungameid/105600"));
        assert!(manifest(&file("Proton 9.0", "4")).is_none());
        assert!(manifest(&file("Terraria", "1026")).is_none(), "still downloading");
        assert_eq!(steam_id("steam steam://rungameid/322170"), Some(322170));
        assert_eq!(steam_id("steam %U"), None);
    }

    #[test]
    fn other_launchers() {
        assert_eq!(slug_of("half-life-2-1712345678"), "half-life-2");
        assert_eq!(slug_of("half-life-2"), "half-life-2");
        assert_eq!(titled("half-life-2"), "Half Life 2");
        let list = epic_list(r#"{"Ab": {"title": "A Game", "is_dlc": false}, "Cd": {"title": "Extra", "is_dlc": true}}"#, |id| format!("run {id}"));
        assert_eq!(list.len(), 1);
        assert_eq!((list[0].name.as_str(), list[0].run.as_str()), ("A Game", "run Ab"));
    }

    #[test]
    fn roms_find_their_console_and_emulator() {
        let root = std::env::temp_dir().join(format!("leafy-roms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (file, text) in [
            ("snes/Some_Game (Europe) [!].sfc", ""),
            ("snes/covers/Some_Game (Europe) [!].png", ""),
            ("psx/It's a Disc.cue", "FILE \"It's a Disc.bin\" BINARY"),
            ("psx/It's a Disc.bin", ""),
            ("ps2/Other.iso", ""),
            ("loose.gba", ""),
            ("notes.txt", ""),
            ("wild.iso", ""),
        ] {
            let p = root.join(file);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let found = Found { retroarch: Some("/usr/bin/retroarch".into()), cores: vec!["/c/snes9x_libretro.so".into()] };
        let list = rom_list(&root, Path::new("/nowhere"), &found, &|p| p == "duckstation-qt" || p == "io.mgba.mGBA");
        let _ = std::fs::remove_dir_all(&root);
        let names: Vec<_> = list.iter().map(|g| (g.from.as_str(), g.name.as_str())).collect();
        assert_eq!(names, [("Game Boy Advance", "loose"), ("PlayStation", "It's a Disc"), ("PlayStation 2", "Other"), ("SNES", "Some Game")]);
        let r = root.display();
        assert_eq!(list[0].run, format!("flatpak run io.mgba.mGBA -f '{r}/loose.gba'"));
        assert_eq!(list[1].run, format!("duckstation-qt -batch -fullscreen -- '{r}/psx/It'\\''s a Disc.cue'"));
        assert_eq!(list[2].run, "", "no emulator for it");
        assert_eq!(list[3].run, format!("'/usr/bin/retroarch' -f -L '/c/snes9x_libretro.so' '{r}/snes/Some_Game (Europe) [!].sfc'"));
        assert!(list[3].cover.is_some() && list[0].cover.is_none());
    }
}
