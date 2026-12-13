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
    })
}

/// Scans a fixed list of directories. XDG data dirs are passed in by the
/// caller so this stays testable and free of hidden global state.
#[derive(Default)]
pub struct AppIndex {
    pub entries: Vec<AppEntry>,
    pub dirs: Vec<PathBuf>,
    scanned: bool,
    /// Scratch buffer for search results, reused between keystrokes.
    scores: Vec<(i32, u32)>,
}

impl AppIndex {
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self {
            entries: Vec::new(),
            dirs,
            scanned: false,
            scores: Vec::new(),
        }
    }

    pub fn is_scanned(&self) -> bool {
        self.scanned
    }

    /// Scan directories if not already indexed. Cheap to call every frame:
    /// only the first call touches the filesystem.
    pub fn ensure_scanned(&mut self) {
        if self.scanned {
            return;
        }
        self.scanned = true;
        let mut seen: Vec<String> = Vec::new();
        for dir in &self.dirs {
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
                if seen.iter().any(|s| s == id) {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                if let Some(app) = parse_desktop(&text, id) {
                    seen.push(id.to_string());
                    self.entries.push(app);
                }
            }
        }
        self.entries.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    /// Drop the index and all its strings. Called when the launcher has been
    /// closed for a while, so the memory returns to the system.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
        self.scores.clear();
        self.scores.shrink_to_fit();
        self.scanned = false;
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

    /// Rank matches into `out` (indices into `entries`).
    ///
    /// Scoring: exact name, prefix, word prefix, substring, subsequence. Ties
    /// go to the shorter name, then alphabetically — the order never jitters
    /// between keystrokes.
    pub fn search(&mut self, query: &str, limit: usize, out: &mut Vec<usize>) {
        out.clear();
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            out.extend((0..self.entries.len()).take(limit));
            return;
        }
        self.scores.clear();
        for (index, app) in self.entries.iter().enumerate() {
            let name = app.name.to_lowercase();
            let score = if name == q {
                1000
            } else if name.starts_with(&q) {
                800 - name.len() as i32
            } else if name.split_whitespace().any(|w| w.starts_with(&q)) {
                600 - name.len() as i32
            } else if name.contains(&q) {
                400 - name.len() as i32
            } else if is_subsequence(&q, &name) {
                200 - name.len() as i32
            } else if app.id.to_lowercase().contains(&q) {
                100
            } else {
                continue;
            };
            self.scores.push((score, index as u32));
        }
        self.scores
            .sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        out.extend(self.scores.iter().take(limit).map(|(_, i)| *i as usize));
    }
}

fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut chars = haystack.chars();
    needle.chars().all(|c| chars.any(|h| h == c))
}

/// Build the launch command for an entry. Terminal apps are wrapped in the
/// configured terminal emulator (default `foot`, `.desktop`'s `Terminal=true`).
pub fn launch_command(entry: &AppEntry, term: &str) -> String {
    if entry.terminal {
        format!("{term} -e {}", entry.exec)
    } else {
        entry.exec.clone()
    }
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
        };
        assert_eq!(launch_command(&entry, "foot"), "foot -e htop");
    }
}
