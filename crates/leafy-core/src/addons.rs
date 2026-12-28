//! Addons: a folder with `addon.conf` in `data_dir()/addons`, in the format of
//! `leafy.conf`. One can set any setting (`[set.SECTION]`), add elements to
//! the bar (`[bar.NAME]`) and tiles to the Control Center (`[tile.NAME]`).
//! What a setting was is kept beside (`[addons]`), as with Ultra Leafy, so
//! turning an addon off brings it back. See `docs/ADDONS.md`.

use crate::config::{Config, Doc, Section, Value};
use crate::layout::{Align, WidgetSpec};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// An element of the bar or a tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// `addon/FOLDER/NAME`: the kind of the bar element, the id of the tile.
    pub id: &'static str,
    pub label: &'static str,
    pub icon: String,
    /// Its first line is the text shown.
    pub run: String,
    pub every: Duration,
    pub tap: String,
    /// A tile is on while this ends well.
    pub state: String,
    pub place: Option<Align>,
    pub dir: Option<PathBuf>,
    /// `[widget.NAME]`: `run` prints shapes to draw, all the time with `live`.
    pub draws: bool,
    pub live: bool,
    /// Its size in cells, and whether it has a card under it.
    pub size: (u8, u8),
    pub card: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Addon {
    pub id: String,
    pub name: String,
    pub about: String,
    pub sets: Vec<(String, String, Value)>,
    pub bar: Vec<Item>,
    pub tiles: Vec<Item>,
    pub widgets: Vec<Item>,
}

const BUILT_IN: [(&str, &str); 4] = [
    ("memory", include_str!("../../../assets/addons/memory.conf")),
    ("power", include_str!("../../../assets/addons/power.conf")),
    ("microphone", include_str!("../../../assets/addons/microphone.conf")),
    ("neon", include_str!("../../../assets/addons/neon.conf")),
];

/// What "Make your own" starts from.
const EXAMPLE: &str = include_str!("../../../assets/addons/example.conf");

pub fn folder() -> PathBuf {
    crate::paths::data_dir().join("addons")
}

fn plain(name: &str) -> bool {
    !name.is_empty() && name.len() <= 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Names live as long as the program; there are few.
fn intern(s: String) -> &'static str {
    static ALL: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut all = ALL.lock().unwrap();
    if let Some(x) = all.iter().find(|x| **x == s) {
        return x;
    }
    let x: &'static str = Box::leak(s.into_boxed_str());
    all.push(x);
    x
}

/// An id as `Item` has it, of an addon that may be off.
pub fn known(id: &str) -> Option<&'static str> {
    let mut p = id.split('/');
    let ok = p.next() == Some("addon") && p.next().is_some_and(plain) && p.next().is_some_and(plain) && p.next().is_none();
    ok.then(|| intern(id.into()))
}

pub fn parse(id: &str, text: &str, dir: Option<PathBuf>) -> Option<Addon> {
    let doc = Doc::parse(text).ok()?;
    let here = dir.as_ref().map_or(String::new(), |d| d.display().to_string());
    let get = |s: &Section, key: &str| s.get(key).and_then(|v| v.as_text()).unwrap_or_default();
    let item = |s: &Section, name: &str| -> Item {
        let label = get(s, "label");
        Item {
            id: intern(format!("addon/{id}/{name}")),
            label: intern(if label.is_empty() { name.into() } else { label }),
            icon: get(s, "icon"),
            run: get(s, "run"),
            every: Duration::from_secs(s.get("every").and_then(|v| v.as_f32()).filter(|v| v.is_finite()).map_or(30, |v| v.clamp(1.0, 86400.0) as u64)),
            tap: get(s, "tap"),
            state: get(s, "state"),
            place: match get(s, "place").as_str() {
                "start" => Some(Align::Start),
                "center" => Some(Align::Center),
                "end" => Some(Align::End),
                _ => None,
            },
            dir: dir.clone(),
            draws: false,
            live: s.get("live").and_then(|v| v.as_bool()).unwrap_or(false),
            size: get(s, "size").split_once('x').and_then(|(w, h)| Some((w.trim().parse::<u8>().ok()?.clamp(1, 8), h.trim().parse::<u8>().ok()?.clamp(1, 6)))).unwrap_or((2, 2)),
            card: s.get("card").and_then(|v| v.as_bool()).unwrap_or(true),
        }
    };
    let head = doc.section("addon")?;
    let name = get(head, "name");
    let mut out = Addon { id: id.into(), name: if name.is_empty() { id.into() } else { name }, about: get(head, "about"), sets: Vec::new(), bar: Vec::new(), tiles: Vec::new(), widgets: Vec::new() };
    for s in &doc.sections {
        if let Some(to) = s.name.strip_prefix("set.").filter(|t| *t != "addons") {
            for (k, v) in &s.keys {
                let v = match v {
                    Value::Str(x) => Value::Str(x.replace("%addon%", &here)),
                    v => v.clone(),
                };
                out.sets.push((to.into(), k.clone(), v));
            }
        } else if let Some(n) = s.name.strip_prefix("bar.").filter(|n| plain(n)) {
            out.bar.push(item(s, n));
        } else if let Some(n) = s.name.strip_prefix("tile.").filter(|n| plain(n)) {
            out.tiles.push(item(s, n));
        } else if let Some(n) = s.name.strip_prefix("widget.").filter(|n| plain(n)) {
            out.widgets.push(Item { draws: true, id: intern(format!("addon/{id}/widget-{n}")), ..item(s, n) });
        }
    }
    Some(out)
}

/// Every addon there is: ours, then the user's by name. Read again every two
/// seconds at most.
pub fn list() -> Arc<Vec<Addon>> {
    static SEEN: Mutex<Option<(Instant, Arc<Vec<Addon>>)>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap();
    if let Some((at, l)) = &*seen {
        if at.elapsed() < Duration::from_secs(2) {
            return l.clone();
        }
    }
    let mut all: Vec<Addon> = BUILT_IN.iter().filter_map(|(id, text)| parse(id, text, None)).collect();
    if !cfg!(test) {
        let mut own: Vec<Addon> = std::fs::read_dir(folder())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_str()?.to_string();
                let at = e.path().join("addon.conf");
                if !plain(&id) || std::fs::metadata(&at).ok()?.len() > 256 * 1024 {
                    return None;
                }
                parse(&id, &std::fs::read_to_string(at).ok()?, Some(e.path()))
            })
            .collect();
        own.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        // A folder named as one of ours takes its place.
        all.retain(|a| !own.iter().any(|o| o.id == a.id));
        all.extend(own);
    }
    let all = Arc::new(all);
    *seen = Some((Instant::now(), all.clone()));
    all
}

pub fn active(config: &Config) -> Vec<Addon> {
    if config.addons.is_empty() {
        return Vec::new();
    }
    list().iter().filter(|a| config.addons.contains_key(&a.id)).cloned().collect()
}

/// Writes a small working addon to change; its folder.
pub fn write_example() -> std::io::Result<PathBuf> {
    let dir = (1..).map(|i| folder().join(if i == 1 { "my-addon".into() } else { format!("my-addon-{i}") })).find(|d| !d.exists()).unwrap();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("addon.conf"), EXAMPLE)?;
    Ok(dir)
}

const APART: &str = " ;; ";

fn one(section: &str, key: &str, value: Option<&Value>) -> String {
    match value {
        Some(v) => format!("{section}|{key}={}", crate::config::format_value(v)),
        None => format!("{section}|{key}"),
    }
}

/// The value kept for `section`, `key`: `Some(None)` = it was not written.
fn kept(was: &str, section: &str, key: &str) -> Option<Option<Value>> {
    let head = format!("{section}|{key}");
    was.split(APART).find_map(|p| match p.strip_prefix(&head)? {
        "" => Some(None),
        v => Some(Some(crate::config::parse_value(v.strip_prefix('=')?))),
    })
}

fn put(doc: &mut Doc, section: &str, key: &str, value: Option<Value>) {
    match value {
        Some(v) => doc.section_mut(section).set(key, v),
        None => doc.section_mut(section).keys.retain(|(k, _)| k != key),
    }
}

/// `bar.*` = every bar and dock.
fn targets(doc: &Doc, section: &str) -> Vec<String> {
    if section != "bar.*" {
        return vec![section.into()];
    }
    doc.sections.iter().map(|s| s.name.clone()).filter(|n| n.starts_with("bar.") && !n.contains(".widget.")).collect()
}

pub fn set(config: &mut Config, id: &str, on: bool) -> bool {
    if on == config.addons.contains_key(id) {
        return false;
    }
    let addon = list().iter().find(|a| a.id == id).cloned();
    let Some(a) = addon else {
        // Its folder is gone: nothing to put back but its elements.
        config.addons.remove(id);
        drop_elements(config, id);
        return true;
    };
    let mut addons = std::mem::take(&mut config.addons);
    if !a.sets.is_empty() {
        let mut doc = config.to_doc();
        let was = addons.get(id).cloned().unwrap_or_default();
        let mut keep = Vec::new();
        for (section, key, value) in &a.sets {
            for s in targets(&doc, section) {
                let now = doc.section(&s).and_then(|x| x.get(key)).cloned();
                if on {
                    keep.push(one(&s, key, now.as_ref()));
                    put(&mut doc, &s, key, Some(value.clone()));
                } else if let Some(old) = kept(&was, &s, key) {
                    if now.as_ref() == Some(value) {
                        put(&mut doc, &s, key, old);
                    } else if let Some(later) = addons.iter_mut().filter(|(o, _)| *o != id).map(|(_, w)| w).find(|w| kept(w, &s, key) == Some(Some(value.clone()))) {
                        // Another addon came on top and kept our value.
                        *later = later.replace(&one(&s, key, Some(value)), &one(&s, key, old.as_ref()));
                    }
                }
            }
        }
        *config = Config::from_doc(&doc);
        config.apply_widget_props();
        if on {
            addons.insert(id.into(), keep.join(APART));
        }
    }
    if on {
        addons.entry(id.into()).or_default();
        for i in &a.bar {
            let Some(place) = i.place else { continue };
            if let Some(bar) = config.bars.first_mut().filter(|b| !b.widgets().any(|w| w.kind == i.id)) {
                let zone = bar.zone_mut(place);
                zone.align = Some(place);
                let at = if place == Align::End { 0 } else { zone.widgets.len() };
                zone.widgets.insert(at, WidgetSpec::new(i.id));
            }
        }
    } else {
        addons.remove(id);
        drop_elements(config, id);
    }
    config.addons = addons;
    true
}

fn drop_elements(config: &mut Config, id: &str) {
    let head = format!("addon/{id}/");
    for bar in &mut config.bars {
        for zone in [Align::Start, Align::Center, Align::End] {
            bar.zone_mut(zone).widgets.retain(|w| !w.kind.starts_with(&head));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ours_and_the_example_read_well() {
        for (id, text) in BUILT_IN.iter().chain([("example", EXAMPLE)].iter()) {
            let a = parse(id, text, None).unwrap_or_else(|| panic!("{id}"));
            assert!(!a.about.is_empty() && a.sets.len() + a.bar.len() + a.tiles.len() + a.widgets.len() > 0, "{id}");
        }
        assert!(parse("x", "[bar.a]\nrun = \"true\"\n", None).is_none(), "no [addon]");
    }

    #[test]
    fn it_changes_the_look_and_brings_it_back() {
        let mut c = Config::default();
        c.decor.accent_border = 0.5;
        let before = c.to_doc().to_string();
        assert!(set(&mut c, "neon", true) && !set(&mut c, "neon", true));
        assert_eq!(c.decor.accent_border, 2.0);
        assert!(c.bars.iter().all(|b| b.accent_border && b.border_px == 1.5));
        // Through the file and back.
        c = Config::from_doc(&Doc::parse(&c.to_doc().to_string()).unwrap());
        assert!(c.addons.contains_key("neon"));
        set(&mut c, "neon", false);
        assert_eq!(c.to_doc().to_string(), before);
        // What was changed by hand meanwhile stays.
        set(&mut c, "neon", true);
        c.decor.accent_border = 5.0;
        set(&mut c, "neon", false);
        assert_eq!(c.decor.accent_border, 5.0);
    }

    #[test]
    fn its_element_comes_and_goes() {
        let mut c = Config::default();
        let has = |c: &Config| c.bars[0].widgets().any(|w| w.kind == "addon/memory/used");
        set(&mut c, "memory", true);
        assert!(has(&c));
        c = Config::from_doc(&Doc::parse(&c.to_doc().to_string()).unwrap());
        assert!(has(&c));
        set(&mut c, "memory", false);
        assert!(!has(&c) && c.addons.is_empty());
    }
}
