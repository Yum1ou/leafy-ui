//! Programs started with the session (the freedesktop autostart spec):
//! `.desktop` files in `~/.config/autostart` and `/etc/xdg/autostart`, the
//! user's hiding the system's of the same name.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// File name.
    pub id: String,
    pub name: String,
    pub exec: String,
    pub on: bool,
    pub path: PathBuf,
}

fn user_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map_or_else(|| crate::paths::home().join(".config"), PathBuf::from);
    base.join("autostart")
}

fn dirs() -> Vec<PathBuf> {
    let system = std::env::var("XDG_CONFIG_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or("/etc/xdg".into());
    std::iter::once(user_dir()).chain(system.split(':').map(|d| Path::new(d).join("autostart"))).collect()
}

/// `None`: not for this desktop, or not an entry.
fn parse(id: &str, text: &str, path: &Path, desktop: &str, lang: &str) -> Option<Entry> {
    let mut in_main = false;
    let get = |key: &str| {
        in_main = false;
        text.lines().find_map(|l| {
            let l = l.trim();
            if l.starts_with('[') {
                in_main = l == "[Desktop Entry]";
            }
            let (k, v) = l.split_once('=')?;
            (in_main && k.trim() == key).then(|| v.trim().to_string())
        })
    };
    let mut get = get;
    let listed = |v: Option<String>| v.map(|v| v.split(';').any(|d| d == desktop));
    if listed(get("OnlyShowIn")) == Some(false) || listed(get("NotShowIn")) == Some(true) {
        return None;
    }
    // The program it is for is not there.
    if let Some(t) = get("TryExec") {
        let there = if t.starts_with('/') { Path::new(&t).exists() } else { std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&t).is_file())) };
        if !there {
            return None;
        }
    }
    let off = get("Hidden").as_deref() == Some("true") || get("X-GNOME-Autostart-enabled").as_deref() == Some("false");
    let exec = get("Exec").unwrap_or_default();
    if exec.is_empty() && !off {
        return None;
    }
    let name = get(&format!("Name[{lang}]")).or_else(|| get("Name")).unwrap_or_else(|| id.trim_end_matches(".desktop").to_string());
    // Field codes mean nothing here.
    let exec = exec.split_whitespace().filter(|w| !(w.len() == 2 && w.starts_with('%'))).collect::<Vec<_>>().join(" ");
    Some(Entry { id: id.into(), name, exec, on: !off, path: path.into() })
}

pub fn entries() -> Vec<Entry> {
    let lang = crate::i18n::current().code();
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for dir in dirs() {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if !id.ends_with(".desktop") || seen.contains(&id) {
                continue;
            }
            seen.push(id.clone());
            let text = std::fs::read_to_string(e.path()).unwrap_or_default();
            out.extend(parse(&id, &text, &e.path(), "LeafyUI", lang));
        }
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Switch `id` on or off: in the user's folder, the system's files stay.
pub fn set(id: &str, on: bool) -> std::io::Result<()> {
    let Some(e) = entries().into_iter().find(|e| e.id == id) else { return Ok(()) };
    let mut text = with_state(&std::fs::read_to_string(&e.path)?, on);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    std::fs::create_dir_all(user_dir())?;
    crate::fsio::save(&user_dir().join(id), text.as_bytes()).map_err(|e| std::io::Error::other(e.to_string()))
}

fn with_state(text: &str, on: bool) -> String {
    let mut lines: Vec<String> = text.lines().filter(|l| !l.starts_with("Hidden=") && !l.starts_with("X-GNOME-Autostart-enabled=")).map(str::to_string).collect();
    let at = lines.iter().position(|l| l.trim() == "[Desktop Entry]").map_or(0, |i| i + 1);
    lines.insert(at, format!("Hidden={}", !on));
    lines.join("\n")
}

/// Start the app described by the `.desktop` file `path` with the session.
pub fn add(path: &Path) -> std::io::Result<()> {
    let Some(name) = path.file_name() else { return Ok(()) };
    let text = std::fs::read_to_string(path)?;
    std::fs::create_dir_all(user_dir())?;
    crate::fsio::save(&user_dir().join(name), with_state(&text, true).as_bytes()).map_err(|e| std::io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_read_and_switched() {
        let p = Path::new("/x/a.desktop");
        let text = "[Desktop Entry]\nName=App\nName[pl]=Apka\nExec=app --tray %U\n[Desktop Action x]\nName=Other\nHidden=true\n";
        let e = parse("a.desktop", text, p, "LeafyUI", "pl").unwrap();
        assert_eq!((e.name.as_str(), e.exec.as_str(), e.on), ("Apka", "app --tray", true));
        let off = with_state(text, false);
        assert!(!parse("a.desktop", &off, p, "LeafyUI", "pl").unwrap().on);
        assert!(parse("a.desktop", &with_state(&off, true), p, "LeafyUI", "pl").unwrap().on);
        assert!(parse("a", "[Desktop Entry]\nExec=x\nOnlyShowIn=KDE;\n", p, "LeafyUI", "en").is_none());
        assert!(parse("a", "[Desktop Entry]\nExec=x\nNotShowIn=LeafyUI;\n", p, "LeafyUI", "en").is_none());
        assert!(parse("a", "[Desktop Entry]\nExec=x\nTryExec=/no/such\n", p, "LeafyUI", "en").is_none());
    }
}
