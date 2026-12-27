//! Running side of the addons (`leafy_core::addons`): what their bar elements
//! and tiles show now. A command runs only while something shows its answer.

use leafy_core::addons::Item;
use leafy_core::config::Config;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::iconfont::glyph as g;

#[derive(Default)]
struct Out {
    text: String,
    on: bool,
    at: Option<Instant>,
    answer: Option<Receiver<(bool, String)>>,
}

#[derive(Default)]
struct Live {
    ids: Vec<String>,
    bar: Vec<Item>,
    tiles: Vec<Item>,
    /// Ids of tiles by number; a number keeps its meaning.
    slots: Vec<&'static str>,
    outs: HashMap<&'static str, Out>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

fn live<T>(f: impl FnOnce(&mut Live) -> T) -> T {
    f(LIVE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Live::default))
}

/// As many tiles as addons may have at once.
pub const TILES: usize = 16;

/// Follows the settings. The tiles of addons turned on since the last look.
pub fn refresh(config: &Config, again: bool) -> Vec<u8> {
    if !again && live(|l| l.ids.iter().eq(config.addons.keys())) {
        return Vec::new();
    }
    let active = leafy_core::addons::active(config);
    live(|l| {
        let was = std::mem::replace(&mut l.ids, config.addons.keys().cloned().collect());
        l.bar = active.iter().flat_map(|a| a.bar.clone()).collect();
        l.tiles = active.iter().flat_map(|a| a.tiles.clone()).take(TILES).collect();
        l.outs.retain(|id, _| l.bar.iter().chain(&l.tiles).any(|i| i.id == *id));
        for o in l.outs.values_mut() {
            o.at = None;
        }
        for t in &l.tiles {
            if !l.slots.contains(&t.id) && l.slots.len() < 255 {
                l.slots.push(t.id);
            }
        }
        let new = |t: &Item| t.id.split('/').nth(1).is_some_and(|a| !was.iter().any(|w| w == a));
        l.tiles.iter().filter(|t| new(t)).filter_map(|t| l.slots.iter().position(|s| *s == t.id)).map(|i| i as u8).collect()
    })
}

pub fn item(id: &str) -> Option<Item> {
    live(|l| l.bar.iter().find(|i| i.id == id).cloned())
}

/// Bar elements the addons bring: kind and name.
pub fn elements() -> Vec<(&'static str, &'static str)> {
    live(|l| l.bar.iter().map(|i| (i.id, i.label)).collect())
}

pub fn text(id: &str) -> String {
    live(|l| l.outs.get(id).map(|o| o.text.clone()).unwrap_or_default())
}

/// All that is shown: the bar is laid out again when it changes.
pub fn texts() -> String {
    live(|l| l.bar.iter().filter_map(|i| l.outs.get(i.id)).map(|o| o.text.as_str()).collect::<Vec<_>>().join("\n"))
}

pub fn tile_slots() -> Vec<u8> {
    live(|l| l.tiles.iter().filter_map(|t| l.slots.iter().position(|s| *s == t.id)).map(|i| i as u8).collect())
}

pub fn slot_of(id: &str) -> Option<u8> {
    live(|l| l.slots.iter().position(|s| *s == id).map(|i| i as u8))
}

pub fn slot_id(slot: u8) -> &'static str {
    live(|l| l.slots.get(slot as usize).copied().unwrap_or(""))
}

pub fn tile(slot: u8) -> Option<Item> {
    live(|l| {
        let id = *l.slots.get(slot as usize)?;
        l.tiles.iter().find(|i| i.id == id).cloned()
    })
}

pub fn tile_on(slot: u8) -> bool {
    live(|l| l.slots.get(slot as usize).and_then(|id| l.outs.get(id)).is_some_and(|o| o.on))
}

/// Tapped: it looks changed at once and is asked again soon.
pub fn tapped(slot: u8) {
    live(|l| {
        let Some(t) = l.slots.get(slot as usize).and_then(|id| l.tiles.iter().find(|t| t.id == *id)).filter(|t| !t.state.is_empty()) else { return };
        let o = l.outs.entry(t.id).or_default();
        o.on = !o.on;
        o.answer = None;
        o.at = Some(Instant::now() - TILE_EVERY + Duration::from_millis(600));
    });
}

const TILE_EVERY: Duration = Duration::from_secs(4);

/// Asks what is due; `true` when something shown changed. `used` = kinds of
/// elements on the screen now.
pub fn poll(now: Instant, used: &[&str], tiles: bool) -> bool {
    live(|l| {
        let mut changed = false;
        let bar = l.bar.iter().filter(|i| !i.run.is_empty() && used.contains(&i.id)).map(|i| (i, &i.run, i.every));
        let sw = l.tiles.iter().filter(|i| tiles && !i.state.is_empty()).map(|i| (i, &i.state, TILE_EVERY));
        for (i, command, every) in bar.chain(sw) {
            let o = l.outs.entry(i.id).or_default();
            match o.answer.as_ref().map(|r| r.try_recv()) {
                Some(Ok((on, text))) => {
                    changed |= o.on != on || o.text != text;
                    (o.on, o.text, o.answer) = (on, text, None);
                }
                Some(Err(TryRecvError::Empty)) => continue,
                Some(Err(_)) => o.answer = None,
                None => {}
            }
            if !cfg!(test) && o.at.is_none_or(|t| now.saturating_duration_since(t) >= every) {
                o.at = Some(now);
                o.answer = Some(ask(command.clone(), i.dir.clone()));
            }
        }
        changed
    })
}

/// Runs for ten seconds at most, its first line is the answer.
fn ask(command: String, dir: Option<std::path::PathBuf>) -> Receiver<(bool, String)> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut c = Command::new("timeout");
        c.args(["10", "sh", "-c", &command]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if let Some(d) = dir {
            c.current_dir(d);
        }
        let Ok(mut child) = c.spawn() else { return };
        let mut said = Vec::new();
        if let Some(out) = child.stdout.take() {
            let _ = out.take(4096).read_to_end(&mut said);
        }
        let on = child.wait().is_ok_and(|s| s.success());
        let _ = tx.send((on, first_line(&said)));
    });
    rx
}

fn first_line(said: &[u8]) -> String {
    String::from_utf8_lossy(said).lines().next().unwrap_or("").trim().chars().filter(|c| !c.is_control()).take(60).collect()
}

/// The command of a tap, run in the addon's folder.
pub fn command(i: &Item) -> String {
    let q = leafy_core::proc::quote;
    let go = i.dir.as_ref().map_or(String::new(), |d| format!("cd {} && ", q(&d.to_string_lossy())));
    format!("sh -c {}", q(&(go + &i.tap)))
}

/// Icons an addon can name.
pub const ICONS: &[(&str, char)] = &[
    ("bell", g::BELL), ("bluetooth", g::BLUETOOTH), ("camera", g::CAMERA), ("check", g::CHECK), ("clipboard", g::CLIPBOARD), ("coffee", g::COFFEE), ("contrast", g::CIRCLE_HALF),
    ("desktop", g::DESKTOP), ("folder", g::FOLDER), ("game", g::GAME_CONTROLLER), ("gear", g::GEAR), ("globe", g::GLOBE), ("heart", g::HEART), ("image", g::IMAGE), ("leaf", g::LEAF),
    ("lightning", g::LIGHTNING), ("lock", g::LOCK), ("memory", g::SLIDERS), ("microphone", g::MICROPHONE_STAGE), ("moon", g::MOON), ("music", g::MUSIC_NOTES), ("palette", g::PALETTE),
    ("pause", g::PAUSE), ("pencil", g::PENCIL), ("plane", g::AIRPLANE), ("play", g::PLAY), ("power", g::POWER), ("refresh", g::ARROW_CLOCKWISE), ("search", g::MAGNIFYING_GLASS),
    ("sliders", g::SLIDERS), ("sound", g::SPEAKER_HIGH), ("sparkle", g::SPARKLE), ("squares", g::SQUARES), ("sun", g::SUN), ("terminal", g::TERMINAL), ("trophy", g::TROPHY), ("wave", g::WAVEFORM), ("wifi", g::WIFI_HIGH),
];

/// None = no icon of that name (none was asked for).
pub fn glyph(name: &str) -> Option<char> {
    ICONS.iter().find(|i| i.0 == name).map(|i| i.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_answers_with_one_short_line() {
        assert_eq!(first_line(b"  3.1 GB \nmore"), "3.1 GB");
        assert_eq!(first_line(&[b'x'; 4096]).len(), 60);
        let (on, text) = ask("printf 'hi\\nthere'; exit 3".into(), None).recv().unwrap();
        assert!(!on && text == "hi");
    }

    #[test]
    fn our_addons_name_icons_that_exist() {
        for a in leafy_core::addons::list().iter() {
            for i in a.bar.iter().chain(&a.tiles) {
                assert!(glyph(&i.icon).is_some(), "{} {}", i.id, i.icon);
            }
        }
    }
}
