//! Carries out the automations (`leafy_core::automation`), and keeps the list
//! of open apps so the next session can open them again.

use leafy_core::automation::{time_of, Rule, Step};
use leafy_core::config::AutoConfig;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Apps that come up with the session do not count as opened, and the list
/// is written only once it has stood still this long.
const SETTLE: Duration = Duration::from_secs(8);
/// Two automations that set each other off must not spin.
const REST: Duration = Duration::from_secs(5);

/// What the triggers look at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub minute: u32,
    pub weekday: u32,
    pub on_battery: Option<bool>,
    pub battery: Option<u32>,
    pub open: Vec<String>,
    pub ssid: String,
    pub bt: String,
    pub music: bool,
    pub dnd: bool,
    pub locked: bool,
    pub tablet: bool,
    pub screens: usize,
}

#[derive(Debug, Default)]
pub struct Auto {
    since: Option<Instant>,
    was: Option<State>,
    changed: Option<Instant>,
    /// When each automation last ran.
    ran: HashMap<String, Instant>,
    /// Steps after a "wait".
    later: Vec<(Instant, Vec<Step>)>,
    /// Names of the network and the headphones, asked for on a thread.
    links: Option<std::sync::mpsc::Receiver<(String, String)>>,
    asked: Option<Instant>,
}

fn due(w: &Step, was: &State, is: &State, settled: bool) -> bool {
    // (now, before) of something that is on or off.
    let flip = |now: bool, before: bool| now != before && now == w.on();
    let has = |list: &[String]| list.iter().any(|a| a.to_lowercase().contains(&w.arg.to_lowercase()));
    let joined = |now: &str, before: &str| now != before && !now.is_empty() && now.to_lowercase().contains(&w.arg.to_lowercase());
    match w.kind {
        "time" => is.minute != was.minute && time_of(&w.arg).is_some_and(|(at, days)| at == is.minute && days >> (is.weekday % 7) & 1 == 1),
        "plug" => was.on_battery == Some(true) && is.on_battery == Some(false),
        "unplug" => was.on_battery == Some(false) && is.on_battery == Some(true),
        "below" => matches!((was.battery, is.battery), (Some(a), Some(b)) if a >= w.num() && b < w.num()),
        "above" => matches!((was.battery, is.battery), (Some(a), Some(b)) if a <= w.num() && b > w.num()),
        "app" => settled && has(&is.open) && !has(&was.open),
        "closed" => settled && has(&was.open) && !has(&is.open),
        "wifi" => settled && joined(&is.ssid, &was.ssid),
        "bt" => settled && joined(&is.bt, &was.bt),
        "music" => flip(is.music, was.music),
        "dnd" => flip(is.dnd, was.dnd),
        "locked" => flip(is.locked, was.locked),
        "tablet" => flip(is.tablet, was.tablet),
        "screen" => is.screens != was.screens && was.screens > 0 && (is.screens > was.screens) == w.on(),
        _ => false,
    }
}

impl Auto {
    /// The network and the Bluetooth device in use, when a trigger needs them.
    pub fn links(&mut self, now: Instant, cfg: &AutoConfig) -> (String, String) {
        let last = self.was.as_ref().map(|w| (w.ssid.clone(), w.bt.clone())).unwrap_or_default();
        if cfg!(test) || !cfg.rules.iter().any(|r| r.on && matches!(r.when.kind, "wifi" | "bt")) {
            return last;
        }
        if self.links.is_none() && self.asked.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(15)) {
            self.asked = Some(now);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || tx.send(crate::cc::link_names()));
            self.links = Some(rx);
        }
        match self.links.as_ref().and_then(|r| r.try_recv().ok()) {
            Some(new) => {
                self.links = None;
                new
            }
            None => last,
        }
    }

    /// Once a second. Returns what to do now.
    pub fn tick(&mut self, now: Instant, mut is: State, cfg: &AutoConfig) -> Vec<Step> {
        let first = self.since.is_none();
        let settled = now.duration_since(*self.since.get_or_insert(now)) >= SETTLE;
        let was = self.was.take().unwrap_or_else(|| is.clone());
        // Not known for a moment is not a change.
        is.on_battery = is.on_battery.or(was.on_battery);
        is.battery = is.battery.or(was.battery);
        if is.open != was.open || first {
            self.changed = Some(now);
        }
        // An empty list is a session ending, not one to come back to.
        if cfg.restore && !is.open.is_empty() && self.changed.is_some_and(|c| now.duration_since(c) >= SETTLE) {
            self.changed = None;
            if !cfg!(test) {
                let _ = leafy_core::fsio::save(&session_file(), is.open.join("\n").as_bytes());
            }
        }
        let mut out = Vec::new();
        for r in cfg.rules.iter().filter(|r| r.on) {
            if !(first && r.when.kind == "start" || due(&r.when, &was, &is, settled)) {
                continue;
            }
            let key = r.to_string();
            if self.ran.get(&key).is_some_and(|t| now.duration_since(*t) < REST) {
                continue;
            }
            self.ran.insert(key, now);
            out.extend(self.start(r, now));
        }
        let (ready, later) = std::mem::take(&mut self.later).into_iter().partition(|(at, _)| *at <= now);
        self.later = later;
        for (_, steps) in ready {
            out.extend(self.queue(steps, now));
        }
        self.was = Some(is);
        out
    }

    /// Run `r`: its steps up to the first wait; the rest come later.
    pub fn start(&mut self, r: &Rule, now: Instant) -> Vec<Step> {
        self.queue(r.acts.clone(), now)
    }

    fn queue(&mut self, mut steps: Vec<Step>, now: Instant) -> Vec<Step> {
        if let Some(i) = steps.iter().position(|s| s.kind == "wait") {
            let rest = steps.split_off(i);
            let at = now + Duration::from_secs(rest[0].num() as u64);
            self.later.push((at, rest[1..].to_vec()));
        }
        steps
    }
}

fn session_file() -> std::path::PathBuf {
    leafy_core::paths::cache_dir().join("last-session")
}

/// App ids of the last session.
pub fn last_session() -> Vec<String> {
    std::fs::read_to_string(session_file()).unwrap_or_default().lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automations_run_once_when_their_moment_comes() {
        let rules = ["time 22:30 > run a", "time 22:30 0 > run sunday", "plug > run b", "unplug > run c", "app fire > run d", "closed fire > run e", "below 20 > run f", "off plug > run never", "start > run g ⇒ wait 3 ⇒ run h", "dnd off > run i"];
        let cfg = AutoConfig { rules: rules.iter().map(|l| Rule::parse(l).unwrap()).collect(), restore: true };
        let (mut a, t0) = (Auto::default(), Instant::now());
        let mut s = State { minute: 1350, weekday: 3, on_battery: Some(true), battery: Some(30), open: vec!["Firefox".into()], dnd: true, ..State::default() };
        let mut run = |sec: u64, s: &State| a.tick(t0 + Duration::from_secs(sec), s.clone(), &cfg).into_iter().map(|s| s.arg).collect::<Vec<_>>();
        assert_eq!(run(0, &s), ["g"], "started in that minute, with the app already there");
        (s.minute, s.open) = (1349, vec![]);
        assert_eq!(run(2, &s), [""; 0], "too early for apps");
        assert_eq!(run(4, &s), ["h"]);
        (s.minute, s.on_battery) = (1350, Some(false));
        assert_eq!(run(10, &s), ["a", "b"]);
        (s.on_battery, s.open, s.battery) = (None, vec!["org.Firefox".into()], Some(19));
        assert_eq!(run(11, &s), ["d", "f"]);
        (s.on_battery, s.open, s.dnd) = (Some(true), vec![], false);
        assert_eq!(run(12, &s), ["c", "e", "i"]);
        s.dnd = true;
        run(13, &s);
        s.dnd = false;
        assert_eq!(run(14, &s), [""; 0], "resting");
    }
}
