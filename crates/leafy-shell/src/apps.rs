//! Lazy desktop-entry index.
//!
//! Scanning `/usr/share/applications` is the single most allocation-heavy thing
//! the launcher does, so it happens on first open, results are kept sorted by
//! name, and `clear()` drops everything when the launcher closes (the shell
//! calls it after a short idle, like every other module).

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    /// Desktop file name without `.desktop`, used as the stable id.
    pub id: String,
    pub name: String,
    pub exec: String,
    pub icon: String,
    pub terminal: bool,
    pub categories: Vec<String>,
    /// Taken out of every list by the user (Settings brings it back).
    pub hidden: bool,
}

/// Start-menu category, mirroring Glitter's `UI.groupOf` priority. Every app
/// lands in exactly one folder, so the grid is stable between opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppCategory {
    Internet,
    Media,
    Games,
    Graphics,
    Office,
    Development,
    Utilities,
    System,
    Settings,
    Other,
}

impl AppCategory {
    /// Glitter `groupOrder`: the order the 4×3 grid fills.
    pub const ALL: [AppCategory; 10] = [
        AppCategory::Internet,
        AppCategory::Media,
        AppCategory::Games,
        AppCategory::Graphics,
        AppCategory::Office,
        AppCategory::Development,
        AppCategory::Utilities,
        AppCategory::System,
        AppCategory::Settings,
        AppCategory::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AppCategory::Internet => "Internet",
            AppCategory::Media => "Media",
            AppCategory::Games => "Games",
            AppCategory::Graphics => "Graphics",
            AppCategory::Office => "Office",
            AppCategory::Development => "Development",
            AppCategory::Utilities => "Utilities",
            AppCategory::System => "System",
            AppCategory::Settings => "Settings",
            AppCategory::Other => "Other",
        }
    }

    /// First matching Glitter group wins. Anything unknown goes to Other so
    /// no application disappears from the menu.
    pub fn of(categories: &[String]) -> Self {
        let has = |name: &str| categories.iter().any(|c| c.eq_ignore_ascii_case(name));
        if has("Game") {
            AppCategory::Games
        } else if has("Development") {
            AppCategory::Development
        } else if has("Graphics") {
            AppCategory::Graphics
        } else if has("AudioVideo") || has("Audio") || has("Video") {
            AppCategory::Media
        } else if has("Network") {
            AppCategory::Internet
        } else if has("Office") {
            AppCategory::Office
        } else if has("Settings") {
            AppCategory::Settings
        } else if has("System") {
            AppCategory::System
        } else if has("Utility") {
            AppCategory::Utilities
        } else {
            AppCategory::Other
        }
    }
}

/// Drop `%f`, `%U`, … field codes and trim the resulting command line.
pub fn clean_exec(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.next() {
                Some('%') => out.push('%'),
                // Field codes: single letter, may be followed by more codes.
                Some(_) => {}
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The app a shortcut file is for.
pub fn from_file(path: &Path) -> Option<AppEntry> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_desktop(&text, &path.file_stem()?.to_string_lossy())
}

fn parse_desktop(text: &str, id: &str) -> Option<AppEntry> {
    let mut in_entry = false;
    let mut name = None;
    let mut exec = None;
    let mut icon = String::new();
    let mut terminal = false;
    let mut no_display = false;
    let mut hidden = false;
    let mut kind = None;
    let mut categories = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        // Ignore localised overrides (`Name[pl]`); English name is canonical
        // for search and the UI translates the interface, not app names.
        if key.contains('[') {
            continue;
        }
        match key {
            "Name" => name = Some(value.trim().to_string()),
            "Exec" => exec = Some(value.trim().to_string()),
            "Icon" => icon = value.trim().to_string(),
            "Terminal" => terminal = value.trim() == "true",
            "NoDisplay" => no_display = value.trim() == "true",
            "Hidden" => hidden = value.trim() == "true",
            "Type" => kind = Some(value.trim().to_string()),
            "Categories" => {
                categories = value
                    .split(';')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            }
            _ => {}
        }
    }
    if no_display || hidden {
        return None;
    }
    if kind.as_deref() != Some("Application") {
        return None;
    }
    let name = name?;
    let exec = clean_exec(&exec?);
    if name.is_empty() || exec.is_empty() {
        return None;
    }
    Some(AppEntry {
        id: id.to_string(),
        name,
        exec,
        icon,
        terminal,
        categories,
        hidden: false,
    })
}

/// Read every `*.desktop` file under `dirs` (first directory wins on a
/// duplicate id) and return the entries sorted by name.
fn scan_dirs(dirs: &[PathBuf]) -> Vec<AppEntry> {
    let mut entries: Vec<AppEntry> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for dir in dirs {
        let Ok(read) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if seen.contains(id) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            // (A hidden one hides the same one further down too.)
            seen.insert(id.to_string());
            if let Some(app) = parse_desktop(&text, id) {
                entries.push(app);
            }
        }
    }
    entries.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    entries
}

/// LeafyUI's own apps (Glitter's glitter-files, -notes, -calc, …) live in
/// the shell: they are in the start menu without any desktop file. `leafy:`
/// commands go to the shell itself (`session::execute`), not to a process.
pub const BUILTINS: &[(&str, &str, &str, &str, &[&str])] = &[
    ("leafy-files", "Files", "leafy:files open", "system-file-manager", &["System", "FileManager"]),
    ("leafy-notes", "Notes", "leafy:notes open", "accessories-text-editor", &["Office"]),
    ("leafy-ai", "AI", "leafy:app ai", "applications-science", &["Network", "Chat"]),
    ("leafy-calc", "Calculator", "leafy:calc open", "accessories-calculator", &["Utility", "Calculator"]),
    ("leafy-clock", "Clock", "leafy:app clock", "preferences-system-time", &["Utility", "Clock"]),
    ("leafy-fx", "Sound effects", "leafy:app fx", "preferences-desktop-sound", &["AudioVideo", "Audio"]),
    ("leafy-gallery", "Gallery", "leafy:gallery open", "multimedia-photo-viewer", &["Graphics", "Viewer"]),
    ("leafy-music", "Music", "leafy:music open", "multimedia-audio-player", &["AudioVideo", "Audio"]),
    ("leafy-game", "Memory game", "leafy:game open", "applications-games", &["Game"]),
    ("leafy-draw", "Sketchbook", "leafy:app draw", "applications-graphics", &["Graphics"]),
    ("leafy-animate", "Animator", "leafy:app animate", "leafy-animate", &["Graphics", "AudioVideo"]),
    ("leafy-edit", "Picture editor", "leafy:app edit", "applications-graphics", &["Graphics"]),
    ("leafy-video", "Video", "leafy:app video", "applications-multimedia", &["AudioVideo", "Video"]),
    ("leafy-store", "Store", "leafy:app store", "system-software-install", &["System"]),
    ("leafy-monitor", "Task manager", "leafy:app monitor", "utilities-system-monitor", &["System", "Monitor"]),
    ("leafy-picker", "Colour picker", "leafy:app picker", "color-picker", &["Graphics"]),
    ("leafy-clicker", "Auto clicker", "leafy:app clicker", "input-mouse", &["Utility"]),
    ("leafy-studio", "Beat Studio", "leafy:app studio", "audio-midi", &["AudioVideo"]),
    ("leafy-record", "Recorder", "leafy:app record", "camera-video", &["AudioVideo", "Recorder"]),
    ("leafy-cut", "Film editor", "leafy:app cut", "applications-multimedia", &["AudioVideo"]),
    ("leafy-walls", "Wallpapers", "leafy:app walls", "preferences-desktop-wallpaper", &["Settings"]),
    ("leafy-sandbox", "Sandbox", "leafy:app sandbox", "leafy-sandbox", &["System", "Utility"]),
    ("leafy-cookie", "Cookie clicker", "leafy:app cookie", "applications-games", &["Game"]),
    ("leafy-aim", "Aim trainer", "leafy:app aim", "applications-games", &["Game"]),
    ("leafy-write", "Writer", "leafy:app write", "leafy-write", &["Office"]),
    ("leafy-pdf", "PDF", "leafy:app pdf", "leafy-pdf", &["Office"]),
    ("leafy-show", "Slides", "leafy:app show", "leafy-show", &["Office"]),
    ("leafy-craft", "Block launcher", "leafy:app craft", "leafy-craft", &["Game"]),
    ("leafy-vector", "Vector", "leafy:app vector", "leafy-vector", &["Graphics"]),
    ("leafy-sheet", "Sheets", "leafy:app sheet", "leafy-sheet", &["Office"]),
    ("leafy-chess", "Chess", "leafy:app chess", "leafy-chess", &["Game"]),
    ("leafy-dino", "Dino", "leafy:app dino", "leafy-dino", &["Game"]),
    ("leafy-settings", "Settings", "leafy:settings open", "preferences-system", &["Settings"]),
];

fn add_builtins(entries: &mut Vec<AppEntry>) {
    let before = entries.len();
    for (id, name, exec, icon, categories) in BUILTINS {
        if entries.iter().any(|e| e.id == *id) || !leafy_core::extras::have(&id["leafy-".len()..]) {
            continue;
        }
        entries.push(AppEntry {
            id: id.to_string(),
            name: leafy_core::i18n::t(name).to_string(),
            exec: exec.to_string(),
            icon: icon.to_string(),
            terminal: false,
            categories: categories.iter().map(|c| c.to_string()).collect(),
            hidden: false,
        });
    }
    if entries.len() != before {
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    }
}

/// Scans a fixed list of directories. XDG data dirs are passed in by the
/// caller so this stays testable and free of hidden global state.
///
/// A cold scan reads hundreds of files, which is far too slow to do between
/// two frames (it was a visible hitch exactly when the start menu began to
/// animate), so the shell calls [`AppIndex::warm`] at startup: a worker thread
/// scans while the desktop comes up and [`AppIndex::poll`] installs the
/// result. `ensure_scanned` stays as the synchronous fallback — it waits for a
/// scan already in flight instead of starting another.
#[derive(Default)]
pub struct AppIndex {
    pub entries: Vec<AppEntry>,
    pub dirs: Vec<PathBuf>,
    scanned: bool,
    /// Scratch buffer for search results, reused between keystrokes.
    scores: Vec<(i32, u32)>,
    /// Background scan in flight.
    pending: Option<std::sync::mpsc::Receiver<Vec<AppEntry>>>,
    /// Bumped whenever `entries` is replaced: indices into it (dock tiles,
    /// launcher results) are only valid for the generation they came from.
    generation: u64,
    /// When the current entries were read from disk.
    scanned_at: Option<std::time::Instant>,
    /// The user's choice: hidden apps and names of their own, by id.
    hide: Vec<String>,
    names: Vec<(String, String)>,
    /// The language the names are in.
    lang: leafy_core::i18n::Lang,
    /// The real names of the entries that have another one.
    renamed: Vec<(String, String)>,
    /// Add LeafyUI's own apps (`BUILTINS`) to every scan.
    builtins: bool,
}

impl AppIndex {
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self {
            entries: Vec::new(),
            dirs,
            scanned: false,
            scores: Vec::new(),
            pending: None,
            generation: 0,
            scanned_at: None,
            hide: Vec::new(),
            names: Vec::new(),
            lang: Default::default(),
            renamed: Vec::new(),
            builtins: false,
        }
    }

    /// The real index: scans also list LeafyUI's own apps.
    pub fn with_builtins(mut self) -> Self {
        self.builtins = true;
        self
    }

    /// Changes every time `entries` is replaced.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Use this list instead of the scanned one (tests, previews).
    pub fn set_entries(&mut self, mut entries: Vec<AppEntry>) {
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        self.install(entries);
    }

    fn install(&mut self, entries: Vec<AppEntry>) {
        self.entries = entries;
        self.scanned = true;
        self.generation += 1;
        self.scanned_at = Some(std::time::Instant::now());
    }

    /// Hide and name the entries as the user wants them.
    fn dress(&mut self, entries: &mut [AppEntry]) {
        self.renamed.clear();
        self.lang = leafy_core::i18n::current();
        for e in entries.iter_mut() {
            e.hidden = self.hide.contains(&e.id);
            if let Some(b) = BUILTINS.iter().find(|b| self.builtins && b.0 == e.id) {
                e.name = leafy_core::i18n::t(b.1).to_string();
            }
            let own = self.names.iter().find(|n| n.0 == e.id).map(|n| n.1.clone()).or_else(|| usual_name(&e.id).filter(|_| self.builtins).map(str::to_string));
            if let Some(name) = own.filter(|n| *n != e.name) {
                self.renamed.push((e.id.clone(), std::mem::replace(&mut e.name, name)));
            }
        }
        if !self.renamed.is_empty() || self.builtins {
            entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        }
    }

    /// The user hid apps or gave them names (`(id, name)`); `true` when that
    /// changed the lists.
    pub fn choose(&mut self, hidden: &[(String, String)], names: &[(String, String)]) -> bool {
        if self.hide.iter().eq(hidden.iter().map(|h| &h.0)) && self.names == names && self.lang == leafy_core::i18n::current() {
            return false;
        }
        self.hide = hidden.iter().map(|h| h.0.clone()).collect();
        self.names = names.to_vec();
        if !self.scanned {
            return false;
        }
        let mut entries = std::mem::take(&mut self.entries);
        for (id, name) in std::mem::take(&mut self.renamed) {
            if let Some(e) = entries.iter_mut().find(|e| e.id == id) {
                e.name = name;
            }
        }
        entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        self.dress(&mut entries);
        self.entries = entries;
        self.generation += 1;
        true
    }

    /// The entries the lists show.
    pub fn shown(&self) -> impl Iterator<Item = (usize, &AppEntry)> {
        self.entries.iter().enumerate().filter(|(_, e)| !e.hidden)
    }

    /// A scan's result, with the built-in apps when this index has them.
    fn install_scan(&mut self, mut entries: Vec<AppEntry>) {
        if self.builtins {
            add_builtins(&mut entries);
        }
        self.dress(&mut entries);
        self.put(entries);
    }

    fn put(&mut self, entries: Vec<AppEntry>) {
        self.entries = entries;
        self.scanned = true;
        self.generation += 1;
        self.scanned_at = Some(std::time::Instant::now());
    }

    /// Re-read the application directories in the background when the
    /// current index is older than `max_age`, so apps installed or removed
    /// while the session runs show up in the launcher and the dock (the
    /// index used to be read once per session). `poll` installs the result.
    pub fn refresh_if_stale(&mut self, max_age: std::time::Duration) {
        if !self.scanned || self.pending.is_some() {
            return;
        }
        if self.scanned_at.is_some_and(|t| t.elapsed() < max_age) {
            return;
        }
        let dirs = self.dirs.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("leafy-apps".into())
            .spawn(move || {
                let _ = tx.send(scan_dirs(&dirs));
            });
        if spawned.is_ok() {
            self.pending = Some(rx);
        }
    }

    pub fn is_scanned(&self) -> bool {
        self.scanned
    }

    /// Start scanning on a worker thread (no-op when already scanned or
    /// scanning). Does not block.
    pub fn warm(&mut self) {
        if self.scanned || self.pending.is_some() {
            return;
        }
        let dirs = self.dirs.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("leafy-apps".into())
            .spawn(move || {
                let _ = tx.send(scan_dirs(&dirs));
            });
        if spawned.is_ok() {
            self.pending = Some(rx);
        }
    }

    /// Install a finished background scan. Returns `true` when entries
    /// arrived (the shell must repaint the dock and launcher).
    pub fn poll(&mut self) -> bool {
        let Some(rx) = self.pending.as_ref() else {
            return false;
        };
        match rx.try_recv() {
            Ok(mut entries) => {
                self.pending = None;
                if self.builtins {
                    add_builtins(&mut entries);
                }
                self.dress(&mut entries);
                // A rescan that found exactly the same apps changes nothing:
                // keep the generation so nothing downstream is rebuilt.
                if self.scanned && same_apps(&self.entries, &entries) {
                    self.scanned_at = Some(std::time::Instant::now());
                    return false;
                }
                self.put(entries);
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.pending = None;
                false
            }
        }
    }

    /// Make sure the index is populated, scanning synchronously if nothing
    /// has been started. Cheap to call every frame once scanned.
    pub fn ensure_scanned(&mut self) {
        if self.scanned {
            return;
        }
        if let Some(rx) = self.pending.take() {
            if let Ok(entries) = rx.recv() {
                self.install_scan(entries);
                return;
            }
        }
        let entries = scan_dirs(&self.dirs);
        self.install_scan(entries);
    }

    /// Drop the index and all its strings. Called when the launcher has been
    /// closed for a while, so the memory returns to the system.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.scores.clear();
        self.scores.shrink_to_fit();
        self.scanned = false;
        self.generation += 1;
        self.scanned_at = None;
    }

    pub fn heap_bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|e| {
                e.id.len()
                    + e.name.len()
                    + e.exec.len()
                    + e.icon.len()
                    + e.categories.iter().map(|c| c.len() + 8).sum::<usize>()
                    + std::mem::size_of::<AppEntry>()
            })
            .sum()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry, the ones started most first.
    pub fn by_use(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self.shown().map(|e| e.0).collect();
        with_uses(|uses| out.sort_by_key(|i| std::cmp::Reverse(uses.get(&self.entries[*i].id).copied().unwrap_or(0))));
        out
    }

    /// Rank matches into `out` (indices into `entries`).
    ///
    /// Scoring: exact name, prefix, word prefix, substring, subsequence. Ties
    /// go to the shorter name, then alphabetically — the order never jitters
    /// between keystrokes.
    pub fn search(&mut self, query: &str, limit: usize, out: &mut Vec<usize>) {
        out.clear();
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            // The usual ones first; the rest stay in their order.
            out.extend(self.shown().map(|e| e.0));
            with_uses(|uses| out.sort_by_key(|i| std::cmp::Reverse(uses.get(&self.entries[*i].id).copied().unwrap_or(0))));
            out.truncate(limit);
            return;
        }
        self.scores.clear();
        for (index, app) in self.entries.iter().enumerate().filter(|(_, e)| !e.hidden) {
            let name = app.name.to_lowercase();
            let score = if name == q {
                1000
            } else if name.starts_with(&q) {
                800 - name.len() as i32
            } else if name.split_whitespace().any(|w| w.starts_with(&q)) {
                600 - name.len() as i32
            } else if name.contains(&q) {
                400 - name.len() as i32
            } else if app.id.to_lowercase().contains(&q) {
                300
            } else if is_subsequence(&q, &name) {
                200 - name.len() as i32
            } else {
                continue;
            };
            self.scores.push((score, index as u32));
        }
        // Among equally good names the more used one, but never over a
        // better kind of match.
        with_uses(|uses| {
            for (score, i) in &mut self.scores {
                *score += uses.get(&self.entries[*i as usize].id).map_or(0, |n| (*n).min(50) as i32);
            }
        });
        self.scores
            .sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        out.extend(self.scores.iter().take(limit).map(|(_, i)| *i as usize));
    }
}

/// Apps better known by what they are.
fn usual_name(id: &str) -> Option<&'static str> {
    (id == "kitty").then(|| leafy_core::i18n::t("Terminal"))
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = haystack.chars();
    needle.chars().all(|c| chars.any(|h| h == c))
}

fn same_apps(a: &[AppEntry], b: &[AppEntry]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| x.id == y.id && x.name == y.name && x.exec == y.exec && x.icon == y.icon)
}

/// How often each app was started from the shell (`cache/app-uses`): the
/// search puts the usual ones first, as Glitter's `sortByUsage`.
static USES: std::sync::Mutex<Option<std::collections::HashMap<String, u32>>> = std::sync::Mutex::new(None);

fn uses_file() -> PathBuf {
    leafy_core::paths::cache_dir().join("app-uses")
}

fn with_uses<T>(f: impl FnOnce(&mut std::collections::HashMap<String, u32>) -> T) -> T {
    let mut uses = USES.lock().unwrap_or_else(|e| e.into_inner());
    f(uses.get_or_insert_with(|| {
        let text = if cfg!(test) { String::new() } else { std::fs::read_to_string(uses_file()).unwrap_or_default() };
        text.lines().filter_map(|l| l.split_once('\t')).filter_map(|(id, n)| Some((id.to_string(), n.parse().ok()?))).collect()
    }))
}

fn note_use(id: &str) {
    let text = with_uses(|uses| {
        *uses.entry(id.to_string()).or_default() += 1;
        uses.iter().map(|(id, n)| format!("{id}\t{n}\n")).collect::<String>()
    });
    if !cfg!(test) {
        let _ = leafy_core::fsio::save(&uses_file(), text.as_bytes());
    }
}

/// Build the launch command for an entry. Terminal apps (`Terminal=true`)
/// are wrapped with `term`, the terminal plus its "run this" flag as
/// returned by [`terminal_exec`] (e.g. `foot -e`, `wezterm start --`).
pub fn launch_command(entry: &AppEntry, term: &str) -> String {
    note_use(&entry.id);
    if entry.terminal {
        format!("{term} {}", entry.exec)
    } else {
        entry.exec.clone()
    }
}

/// Terminals LeafyUI knows, in order of preference, with the arguments that
/// make each run a command. kitty takes the command directly; wezterm and
/// gnome-terminal want `--`.
const TERMINALS: &[(&str, &str)] = &[
    ("foot", "-e"),
    ("kitty", ""),
    ("alacritty", "-e"),
    ("ghostty", "-e"),
    ("wezterm", "start --"),
    ("konsole", "-e"),
    ("gnome-terminal", "--"),
    ("kgx", "--"),
    ("xfce4-terminal", "-x"),
    ("xterm", "-e"),
];

fn in_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|dir| {
            std::fs::metadata(dir.join(bin)).is_ok_and(|m| m.is_file())
        })
    })
}

fn detect_terminal() -> (String, String) {
    // `$TERMINAL` wins (the usual convention: a binary taking `-e`).
    if let Some(term) = std::env::var_os("TERMINAL").map(|t| t.to_string_lossy().trim().to_string()) {
        if !term.is_empty() {
            let bin = term.split_whitespace().next().unwrap_or("").to_string();
            let flag = TERMINALS.iter().find(|(b, _)| *b == bin).map_or("-e", |(_, f)| *f);
            return (term.clone(), format!("{term} {flag}").trim_end().to_string());
        }
    }
    for (bin, flag) in TERMINALS {
        if in_path(bin) {
            return (bin.to_string(), format!("{bin} {flag}").trim_end().to_string());
        }
    }
    ("foot".into(), "foot -e".into())
}

fn terminal_choice() -> &'static (String, String) {
    static CHOICE: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    CHOICE.get_or_init(detect_terminal)
}

/// The terminal to open with Super+Return: `$TERMINAL`, else the first one of
/// [`TERMINALS`] that is installed. It used to be `foot` unconditionally, so
/// on a machine with kitty or Konsole the shortcut silently did nothing.
/// Command for a `spawn:` key binding: `terminal` means [`terminal`], and a
/// terminal that is not installed (the old default `spawn:foot`) falls back
/// to the detected one instead of doing nothing.
pub fn bound_command(cmd: &str) -> String {
    let cmd = cmd.trim();
    let bin = cmd.split_whitespace().next().unwrap_or("");
    if cmd == "terminal" || (cmd == bin && TERMINALS.iter().any(|(b, _)| *b == bin) && !in_path(bin)) {
        return terminal().to_string();
    }
    cmd.to_string()
}

pub fn terminal() -> &'static str {
    &terminal_choice().0
}

/// [`terminal`] plus the arguments that make it run a command.
pub fn terminal_exec() -> &'static str {
    &terminal_choice().1
}

/// Standard XDG application directories plus user-local ones.
pub fn default_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        dirs.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for dir in data_dirs.split(':').filter(|s| !s.is_empty()) {
        dirs.push(Path::new(dir).join("applications"));
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_real_index_lists_leafys_own_apps_once() {
        let dir = std::env::temp_dir().join(format!("leafy-apps-builtin-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("leafy-calc.desktop"), "[Desktop Entry]\nType=Application\nName=Calculator\nExec=leafy-calc\n").unwrap();
        let mut index = AppIndex::new(vec![dir.clone()]).with_builtins();
        index.ensure_scanned();
        let files = index.entries.iter().find(|e| e.id == "leafy-files").expect("Files is in the start menu");
        assert_eq!(files.exec, "leafy:files open");
        assert_eq!(index.entries.iter().filter(|e| e.id == "leafy-calc").count(), 1, "an installed desktop file wins");
        let mut plain = AppIndex::new(vec![dir.clone()]);
        plain.ensure_scanned();
        assert!(plain.entries.iter().all(|e| !e.exec.starts_with("leafy:")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fixture_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "leafy-apps-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_desktop(dir: &Path, name: &str, body: &str) {
        let mut f = std::fs::File::create(dir.join(name)).unwrap();
        f.write_all(body.as_bytes()).unwrap();
    }

    #[test]
    fn background_scan_is_installed_by_poll_without_blocking() {
        let dir = fixture_dir();
        write_desktop(&dir, "a.desktop", "[Desktop Entry]\nType=Application\nName=Alpha\nExec=alpha\n");
        write_desktop(&dir, "b.desktop", "[Desktop Entry]\nType=Application\nName=Beta\nExec=beta\n");
        let mut index = AppIndex::new(vec![dir.clone()]);
        assert!(!index.is_scanned());
        index.warm();
        // `poll` never waits: it either has the result or returns false.
        let mut installed = false;
        for _ in 0..400 {
            if index.poll() {
                installed = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(installed, "worker must deliver");
        assert!(index.is_scanned());
        assert_eq!(index.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Alpha", "Beta"]);
        // Once installed, a further poll or ensure is a no-op.
        assert!(!index.poll());
        index.ensure_scanned();
        assert_eq!(index.entries.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_scanned_waits_for_a_scan_in_flight() {
        let dir = fixture_dir();
        write_desktop(&dir, "a.desktop", "[Desktop Entry]\nType=Application\nName=Alpha\nExec=alpha\n");
        let mut index = AppIndex::new(vec![dir.clone()]);
        index.warm();
        // No poll in between: the synchronous path must pick up the result.
        index.ensure_scanned();
        assert!(index.is_scanned());
        assert_eq!(index.entries.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_a_desktop_entry() {
        let entry = parse_desktop(
            "[Desktop Entry]\nType=Application\nName=Files\nExec=nautilus %U\nIcon=system-file-manager\nTerminal=false\nCategories=System;FileManager;\n",
            "org.gnome.Nautilus",
        )
        .unwrap();
        assert_eq!(entry.name, "Files");
        assert_eq!(entry.exec, "nautilus");
        assert_eq!(entry.categories, vec!["System", "FileManager"]);
    }

    #[test]
    fn hides_no_display_and_wrong_type() {
        assert!(parse_desktop(
            "[Desktop Entry]\nType=Application\nName=X\nExec=x\nNoDisplay=true\n",
            "x"
        )
        .is_none());
        assert!(parse_desktop("[Desktop Entry]\nType=Link\nName=X\nExec=x\n", "x").is_none());
        assert!(parse_desktop("[Desktop Entry]\nType=Application\nName=X\n", "x").is_none());
    }

    #[test]
    fn cleans_field_codes() {
        assert_eq!(
            clean_exec("firefox --new-window %u %%"),
            "firefox --new-window %"
        );
        assert_eq!(clean_exec("  foo   %F bar "), "foo bar");
        assert_eq!(clean_exec("x %"), "x");
    }

    #[test]
    fn scans_directories_once() {
        let dir = fixture_dir();
        write_desktop(
            &dir,
            "one.desktop",
            "[Desktop Entry]\nType=Application\nName=Alpha\nExec=alpha %f\n",
        );
        write_desktop(
            &dir,
            "two.desktop",
            "[Desktop Entry]\nType=Application\nName=Beta\nExec=beta\nTerminal=true\n",
        );
        write_desktop(
            &dir,
            "hidden.desktop",
            "[Desktop Entry]\nType=Application\nName=Hidden\nExec=h\nHidden=true\n",
        );
        let mut index = AppIndex::new(vec![dir.clone()]);
        index.ensure_scanned();
        assert_eq!(index.len(), 2);
        assert!(index.entries.iter().any(|e| e.terminal));
        // Second scan is a no-op.
        index.ensure_scanned();
        assert_eq!(index.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn searches_with_sensible_ranking() {
        let dir = fixture_dir();
        for (file, name) in [
            ("a.desktop", "Firefox"),
            ("b.desktop", "File Manager"),
            ("c.desktop", "Terminal"),
            ("d.desktop", "Text Editor"),
        ] {
            write_desktop(
                &dir,
                file,
                &format!("[Desktop Entry]\nType=Application\nName={name}\nExec=x\n"),
            );
        }
        let mut index = AppIndex::new(vec![dir.clone()]);
        index.ensure_scanned();
        let mut out = Vec::new();
        index.search("fir", 5, &mut out);
        assert_eq!(index.entries[out[0]].name, "Firefox");
        index.search("term", 5, &mut out);
        assert_eq!(index.entries[out[0]].name, "Terminal");
        index.search("zzz", 5, &mut out);
        assert!(out.is_empty());
        index.search("", 3, &mut out);
        assert_eq!(out.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn categories_follow_glitter_priority() {
        let net = vec!["Network".to_string(), "WebBrowser".to_string()];
        assert_eq!(AppCategory::of(&net), AppCategory::Internet);
        let media = vec!["AudioVideo".to_string(), "Player".to_string()];
        assert_eq!(AppCategory::of(&media), AppCategory::Media);
        let office = vec!["Office".to_string(), "Spreadsheet".to_string()];
        assert_eq!(AppCategory::of(&office), AppCategory::Office);
        let system = vec!["System".to_string(), "FileManager".to_string()];
        assert_eq!(AppCategory::of(&system), AppCategory::System);
        let mixed = vec!["Game".to_string(), "AudioVideo".to_string()];
        assert_eq!(AppCategory::of(&mixed), AppCategory::Games);
        assert_eq!(AppCategory::of(&[]), AppCategory::Other);
        assert_eq!(AppCategory::ALL.len(), 10);
    }

    #[test]
    fn subsequence_match_works() {
        assert!(is_subsequence("ffx", "firefox"));
        assert!(!is_subsequence("fxx", "firefox"));
    }

    #[test]
    fn clear_releases_and_allows_rescan() {
        let dir = fixture_dir();
        write_desktop(
            &dir,
            "x.desktop",
            "[Desktop Entry]\nType=Application\nName=X\nExec=x\n",
        );
        let mut index = AppIndex::new(vec![dir.clone()]);
        index.ensure_scanned();
        assert!(index.heap_bytes() > 0);
        index.clear();
        assert!(index.is_empty());
        assert!(!index.is_scanned());
        index.ensure_scanned();
        assert_eq!(index.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminal_apps_get_wrapped() {
        let entry = AppEntry {
            id: "htop".into(),
            name: "Htop".into(),
            exec: "htop".into(),
            icon: String::new(),
            terminal: true,
            categories: Vec::new(),
            hidden: false,
        };
        assert_eq!(launch_command(&entry, "foot -e"), "foot -e htop");
        assert_eq!(launch_command(&entry, "wezterm start --"), "wezterm start -- htop");
    }
}
