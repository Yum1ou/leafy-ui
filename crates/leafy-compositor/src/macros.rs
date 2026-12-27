//! The auto clicker and macros (Glitter's Clicker, there done with ydotool
//! and libinput): clicks at an interval, and recording and playing back the
//! pointer, buttons and keys. Super+F6 clicks, Super+F8 records, Super+F9
//! plays; `leafy-app clicker` sets it up over the control socket.
//!
//! Recording happens only between an explicit start and stop, nothing is
//! recorded or played while the session is locked or a password is asked
//! for, and what was recorded leaves memory only by "save".

use leafy_core::json::{self, J};
use smithay::backend::input::KeyState;
use smithay::input::keyboard::{FilterResult, Keycode};
use smithay::utils::SERIAL_COUNTER;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::App;

/// Longest recording kept.
const MAX_EVENTS: usize = 200_000;
/// Overdue events handled in one pass (a stall must not freeze the desktop).
const BURST: usize = 64;
/// Keys that belong to the shortcuts, not to the macro: Super, F6, F8, F9.
const OURS: [u32; 5] = [125, 126, 64, 66, 67];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum What {
    Move(f64, f64),
    Button(u32, bool),
    Key(u32, bool),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Event {
    /// Milliseconds since the start.
    t: u32,
    what: What,
}

/// `macro set MS BUTTON DOUBLE COUNT [X Y]`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Clicker {
    every: Duration,
    button: u32,
    double: bool,
    /// 0: until stopped.
    count: u32,
    at: Option<(f64, f64)>,
}

struct Play {
    since: Instant,
    next: usize,
    /// Rounds left after this one; `None`: for ever.
    more: Option<u32>,
    speed: f64,
    held: Vec<What>,
}

pub(crate) struct Macros {
    clicker: Clicker,
    /// Next click, clicks left.
    clicking: Option<(Instant, u32)>,
    recording: Option<Instant>,
    events: Vec<Event>,
    playing: Option<Play>,
    /// The speed and rounds the shortcut plays with.
    speed: f64,
    rounds: u32,
    /// Our own events are being sent: not to be recorded.
    faking: bool,
}

impl Default for Macros {
    fn default() -> Self {
        Macros {
            clicker: Clicker { every: Duration::from_millis(100), button: 0x110, double: false, count: 0, at: None },
            clicking: None,
            recording: None,
            events: Vec::new(),
            playing: None,
            speed: 1.0,
            rounds: 1,
            faking: false,
        }
    }
}

fn folder() -> PathBuf {
    leafy_core::paths::data_dir().join("macros")
}

/// A saved macro's file; names that lead elsewhere have none.
fn file_of(name: &str) -> Option<PathBuf> {
    (!name.is_empty() && !name.starts_with('.') && !name.contains('/')).then(|| folder().join(format!("{name}.json")))
}

fn to_json(events: &[Event]) -> String {
    let n = |v: f64| J::Num(v);
    J::Arr(
        events
            .iter()
            .map(|e| {
                J::Arr(match e.what {
                    What::Move(x, y) => vec![n(e.t as f64), J::s("m"), n(x.round()), n(y.round())],
                    What::Button(b, d) => vec![n(e.t as f64), J::s("b"), n(b as f64), J::Bool(d)],
                    What::Key(k, d) => vec![n(e.t as f64), J::s("k"), n(k as f64), J::Bool(d)],
                })
            })
            .collect(),
    )
    .to_json()
}

fn from_json(text: &str) -> Option<Vec<Event>> {
    let mut last = 0;
    json::parse(text)?
        .arr()?
        .iter()
        .take(MAX_EVENTS)
        .map(|e| {
            let e = e.arr()?;
            let t = (e.first()?.num()? as u32).max(last);
            last = t;
            let a = e.get(2)?.num()?;
            let what = match e.get(1)?.str()? {
                "m" => What::Move(a, e.get(3)?.num()?),
                "b" => What::Button(a as u32, e.get(3)?.bool()?),
                // Codes a keyboard has: anything else would panic xkb.
                "k" if a >= 0.0 && a < 248.0 => What::Key(a as u32, e.get(3)?.bool()?),
                _ => return None,
            };
            Some(Event { t, what })
        })
        .collect()
}

impl Macros {
    /// Something a person did (called for every input event).
    pub(crate) fn note(&mut self, what: What) {
        let Some(since) = self.recording else { return };
        if self.faking || self.events.len() >= MAX_EVENTS {
            return;
        }
        let t = since.elapsed().as_millis() as u32;
        match what {
            What::Key(k, _) if OURS.contains(&k) => return,
            // Fifty positions a second are plenty.
            What::Move(..) if self.events.last().is_some_and(|e| matches!(e.what, What::Move(..)) && t < e.t + 20) => return,
            _ => {}
        }
        self.events.push(Event { t, what });
    }

    fn click_toggle(&mut self, now: Instant, wait: u64) {
        self.clicking = match self.clicking {
            Some(_) => None,
            None => Some((now + Duration::from_millis(wait), self.clicker.count)),
        };
    }

    fn record_toggle(&mut self, now: Instant) {
        if self.recording.take().is_none() && self.playing.is_none() {
            self.events.clear();
            self.recording = Some(now);
        }
    }

    fn start_play(&mut self, now: Instant, wait: u64) {
        if self.recording.is_none() && !self.events.is_empty() {
            let more = if self.rounds == 0 { None } else { Some(self.rounds - 1) };
            self.playing = Some(Play { since: now + Duration::from_millis(wait), next: 0, more, speed: self.speed, held: Vec::new() });
        }
    }

    /// When the next event is due.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        let play = self.playing.as_ref().and_then(|p| Some(p.since + Duration::from_secs_f64(self.events.get(p.next)?.t as f64 / 1000.0 / p.speed)));
        [self.clicking.map(|c| c.0), play].into_iter().flatten().min()
    }

    fn state(&self) -> leafy_shell::shell::MacroState {
        leafy_shell::shell::MacroState { clicking: self.clicking.is_some(), recording: self.recording.is_some(), playing: self.playing.is_some(), events: self.events.len() }
    }

    /// A line of the control socket's `macro …`, or a shortcut.
    fn command(&mut self, line: &str, now: Instant) {
        let w: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| w.get(i).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
        match w.first().copied().unwrap_or("") {
            "set" => {
                self.clicker = Clicker {
                    every: Duration::from_millis(num(1).unwrap_or(100.0).clamp(1.0, 8.64e7) as u64),
                    button: 0x110 + num(2).unwrap_or(0.0).clamp(0.0, 2.0) as u32,
                    double: w.get(3) == Some(&"1"),
                    count: num(4).unwrap_or(0.0) as u32,
                    at: num(5).zip(num(6)),
                }
            }
            "speed" => (self.speed, self.rounds) = (num(1).unwrap_or(1.0).clamp(0.1, 20.0), num(2).unwrap_or(1.0) as u32),
            "click" => self.click_toggle(now, num(1).unwrap_or(0.0) as u64),
            "record" => self.record_toggle(now),
            "play" => match self.playing {
                Some(_) => self.stop_play(),
                None => self.start_play(now, num(1).unwrap_or(0.0) as u64),
            },
            "stop" => {
                self.clicking = None;
                self.recording = None;
                self.stop_play();
            }
            "save" => {
                if let Some(file) = file_of(&w[1..].join(" ")) {
                    let _ = std::fs::create_dir_all(folder());
                    if let Err(e) = leafy_core::fsio::save(&file, to_json(&self.events).as_bytes()) {
                        eprintln!("leafyui: macro not saved: {e}");
                    }
                }
            }
            "load" if self.recording.is_none() && self.playing.is_none() => {
                if let Some(events) = file_of(&w[1..].join(" ")).and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| from_json(&t)) {
                    self.events = events;
                }
            }
            _ => {}
        }
    }

    fn stop_play(&mut self) {
        // Held keys and buttons are let go by the next pass.
        if let Some(p) = self.playing.as_mut() {
            p.next = usize::MAX;
            p.more = Some(0);
        }
    }
}

impl App {
    pub(crate) fn macro_command(&mut self, line: &str) {
        self.macros.command(line, Instant::now());
        self.shell.macro_state = self.macros.state();
    }

    pub(crate) fn fake(&mut self, what: What, at: &mut (f64, f64)) {
        let time = self.start_time.elapsed().as_millis() as u32;
        self.macros.faking = true;
        match what {
            What::Move(x, y) => {
                *at = (x, y);
                self.pointer_motion(x, y, time);
                self.sync_keyboard_focus();
            }
            What::Button(b, pressed) => {
                if let Some(action) = self.pointer_button(at.0, at.1, b, pressed, time) {
                    self.shell.pending_actions.push(action);
                }
            }
            What::Key(k, pressed) => {
                // Straight to the app: a macro does not work the shell.
                self.sync_keyboard_focus();
                if let Some(keyboard) = self.seat.get_keyboard() {
                    let state = if pressed { KeyState::Pressed } else { KeyState::Released };
                    keyboard.input::<(), _>(self, Keycode::new(k + 8), state, SERIAL_COUNTER.next_serial(), time, |_, _, _| FilterResult::Forward);
                }
            }
        }
        self.macros.faking = false;
    }

    /// Send what is due. `pointer`: where it is; the new place when a macro
    /// moved it.
    pub(crate) fn run_macros(&mut self, pointer: (f64, f64)) -> Option<(f64, f64)> {
        match self.run_pad(pointer) {
            Some(at) => Some(self.run_queue(at).unwrap_or(at)),
            None => self.run_queue(pointer),
        }
    }

    fn run_queue(&mut self, pointer: (f64, f64)) -> Option<(f64, f64)> {
        if self.shell.lock.open || self.shell.auth.open {
            if self.shell.macro_state != Default::default() {
                self.macros.command("stop", Instant::now());
                self.macros.playing = None;
                self.shell.macro_state = self.macros.state();
            }
            return None;
        }
        let now = Instant::now();
        let mut at = pointer;
        if self.shell.config.access.mouse_keys || !self.mouse_keys.down.is_empty() {
            if let Some((dx, dy)) = self.mouse_keys.step(now) {
                let s = self.shell.screen;
                let to = (
                    (at.0 + dx).clamp(s.x as f64, (s.right() - 1.0).max(s.x) as f64),
                    (at.1 + dy).clamp(s.y as f64, (s.bottom() - 1.0).max(s.y) as f64),
                );
                self.fake(What::Move(to.0, to.1), &mut at);
            }
        }
        for _ in 0..BURST {
            let Some((due, left)) = self.macros.clicking.filter(|c| now >= c.0) else { break };
            let c = self.macros.clicker;
            if let Some((x, y)) = c.at {
                self.fake(What::Move(x, y), &mut at);
            }
            for _ in 0..if c.double { 2 } else { 1 } {
                self.fake(What::Button(c.button, true), &mut at);
                self.fake(What::Button(c.button, false), &mut at);
            }
            // The click may have stopped it (or locked the screen).
            if self.macros.clicking.is_some() {
                self.macros.clicking = if left == 1 { None } else { Some((due.max(now - c.every * 4) + c.every, left.saturating_sub(1))) };
            }
        }
        for _ in 0..BURST {
            let Some(p) = self.macros.playing.as_mut() else { break };
            let Some(e) = self.macros.events.get(p.next).copied() else {
                let held = std::mem::take(&mut p.held);
                match p.more {
                    Some(0) => self.macros.playing = None,
                    more => (p.next, p.since, p.more) = (0, now, more.map(|m| m - 1)),
                }
                for w in held {
                    self.fake(w, &mut at);
                }
                break;
            };
            if now < p.since + Duration::from_secs_f64(e.t as f64 / 1000.0 / p.speed) {
                break;
            }
            p.next += 1;
            // Remember how to let go of what is pressed.
            match e.what {
                What::Button(b, true) => p.held.push(What::Button(b, false)),
                What::Key(k, true) => p.held.push(What::Key(k, false)),
                up => p.held.retain(|h| *h != up),
            }
            self.fake(e.what, &mut at);
        }
        self.shell.macro_state = self.macros.state();
        (at != pointer).then_some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macro_survives_the_file() {
        let events = vec![
            Event { t: 0, what: What::Move(10.0, 20.0) },
            Event { t: 30, what: What::Button(0x110, true) },
            Event { t: 90, what: What::Button(0x110, false) },
            Event { t: 120, what: What::Key(30, true) },
        ];
        assert_eq!(from_json(&to_json(&events)), Some(events));
        assert_eq!(from_json("[[1,\"k\",9999,true]]"), None, "no keyboard has this key");
        assert!(file_of("../x").is_none() && file_of("").is_none() && file_of("mój klik").is_some());
    }

    #[test]
    fn recording_leaves_out_the_shortcuts() {
        let mut m = Macros::default();
        let now = Instant::now();
        m.note(What::Key(30, true));
        assert!(m.events.is_empty(), "nothing is kept unless asked");
        m.command("record", now);
        for w in [What::Key(125, true), What::Key(66, true), What::Key(30, true), What::Move(1.0, 1.0), What::Move(2.0, 2.0)] {
            m.note(w);
        }
        assert_eq!(m.events.len(), 2);
        m.faking = true;
        m.note(What::Button(0x110, true));
        assert_eq!(m.events.len(), 2);
        m.command("record", now);
        assert!(m.recording.is_none());
        m.command("speed 2 0", now);
        m.command("play", now);
        assert!(m.playing.is_some() && m.deadline().is_some());
        m.command("set 50 1 1 3 7 8", now);
        assert_eq!(m.clicker, Clicker { every: Duration::from_millis(50), button: 0x111, double: true, count: 3, at: Some((7.0, 8.0)) });
    }
}
