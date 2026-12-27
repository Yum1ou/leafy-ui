//! The engine of Beat Studio: the song (channels, patterns of notes, a
//! playlist of patterns, a mixer), its file, the instruments and the mixing.
//! The same code plays live and exports.
//!
//! Instruments are played note by note as they sound (nothing is prepared
//! or kept in memory); drums and own sounds are waves.

use crate::kit::Rng;
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::path::PathBuf;
use std::sync::Arc;

pub const SR: u32 = 48_000;
const FS: f32 = SR as f32;
/// Ticks in a step (a sixteenth); 12 can be halved, cut in three or four.
pub const STEP: u32 = 12;
pub const BAR: u32 = STEP * 16;
/// The pitch a drum or an own sound has as it is.
pub const MIDDLE: u8 = 60;
pub const INSERTS: usize = 9;
pub const LANES: u8 = 12;

pub const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
pub const SCALES: [(&str, &[u8]); 7] = [
    ("Major", &[0, 2, 4, 5, 7, 9, 11]),
    ("Minor", &[0, 2, 3, 5, 7, 8, 10]),
    ("Major pentatonic", &[0, 2, 4, 7, 9]),
    ("Minor pentatonic", &[0, 3, 5, 7, 10]),
    ("Blues", &[0, 3, 5, 6, 7, 10]),
    ("Dorian", &[0, 2, 3, 5, 7, 9, 10]),
    ("Every note", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
];
pub const DRUMS: [(&str, &str); 12] = [
    ("kick", "Kick"),
    ("snare", "Snare"),
    ("clap", "Clap"),
    ("hatc", "Hi-hat"),
    ("hato", "Open hi-hat"),
    ("tom", "Tom"),
    ("rim", "Rimshot"),
    ("crash", "Cymbal"),
    ("deep", "Deep kick"),
    ("shaker", "Shaker"),
    ("bell", "Cowbell"),
    ("conga", "Conga"),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Shape {
    Saw,
    Square,
    Sine,
    /// Partials that die away one after another.
    Strings,
    /// One sine shakes another: (ratio, depth, how fast the shaking stops).
    Fm(f32, f32, f32),
    Organ,
}

#[derive(Clone, Copy, Debug)]
pub struct Patch {
    pub id: &'static str,
    pub name: &'static str,
    /// Where the computer's keyboard starts.
    pub low: u8,
    shape: Shape,
    /// How many voices at once, and how far apart, cents.
    unison: usize,
    detune: f32,
    /// Attack, decay, sustain level, release: seconds.
    env: [f32; 4],
    /// Filter: Hz, resonance 0..1, octaves it opens with the attack.
    cut: f32,
    res: f32,
    open: f32,
    vibrato: f32,
    gain: f32,
}

#[rustfmt::skip]
pub const SYNTHS: [Patch; 12] = [
    Patch { id: "bass",   name: "Bass",        low: 36, shape: Shape::Saw,    unison: 1, detune: 0.0,  env: [0.004, 0.35, 0.5, 0.08], cut: 380.0,  res: 0.35, open: 2.2, vibrato: 0.0, gain: 0.75 },
    Patch { id: "keys",   name: "Keys",        low: 48, shape: Shape::Strings, unison: 1, detune: 0.0, env: [0.002, 1.4, 0.0, 0.18],  cut: 9000.0, res: 0.0,  open: 0.0, vibrato: 0.0, gain: 0.5 },
    Patch { id: "lead",   name: "Lead",        low: 60, shape: Shape::Square, unison: 2, detune: 7.0,  env: [0.006, 0.2, 0.7, 0.12],  cut: 3200.0, res: 0.25, open: 0.8, vibrato: 0.12, gain: 0.34 },
    Patch { id: "pad",    name: "Pad",         low: 48, shape: Shape::Saw,    unison: 5, detune: 14.0, env: [0.35, 0.6, 0.85, 0.7],   cut: 1400.0, res: 0.1,  open: 0.5, vibrato: 0.05, gain: 0.42 },
    Patch { id: "pluck",  name: "Pluck",       low: 60, shape: Shape::Saw,    unison: 2, detune: 5.0,  env: [0.002, 0.45, 0.0, 0.2],  cut: 500.0,  res: 0.3,  open: 4.0, vibrato: 0.0, gain: 0.6 },
    Patch { id: "sub",    name: "Deep bass",   low: 36, shape: Shape::Sine,   unison: 1, detune: 0.0,  env: [0.004, 1.6, 0.25, 0.15], cut: 6000.0, res: 0.0,  open: 0.0, vibrato: 0.0, gain: 0.9 },
    Patch { id: "epiano", name: "Electric piano", low: 48, shape: Shape::Fm(1.0, 1.7, 3.5), unison: 1, detune: 0.0, env: [0.002, 1.8, 0.05, 0.25], cut: 7000.0, res: 0.0, open: 0.0, vibrato: 0.0, gain: 0.5 },
    Patch { id: "bells",  name: "Bells",       low: 72, shape: Shape::Fm(3.5, 2.4, 1.4), unison: 1, detune: 0.0, env: [0.001, 2.2, 0.0, 0.9], cut: 12000.0, res: 0.0, open: 0.0, vibrato: 0.0, gain: 0.38 },
    Patch { id: "organ",  name: "Organ",       low: 48, shape: Shape::Organ,  unison: 1, detune: 0.0,  env: [0.008, 0.1, 0.95, 0.06], cut: 6000.0, res: 0.0,  open: 0.0, vibrato: 0.08, gain: 0.34 },
    Patch { id: "super",  name: "Wide saw",    low: 60, shape: Shape::Saw,    unison: 7, detune: 22.0, env: [0.006, 0.3, 0.8, 0.25],  cut: 6500.0, res: 0.1,  open: 0.6, vibrato: 0.0, gain: 0.4 },
    Patch { id: "string", name: "Strings",     low: 48, shape: Shape::Saw,    unison: 4, detune: 10.0, env: [0.14, 0.4, 0.8, 0.35],   cut: 2600.0, res: 0.0,  open: 0.3, vibrato: 0.12, gain: 0.4 },
    Patch { id: "chip",   name: "Console",     low: 60, shape: Shape::Square, unison: 1, detune: 0.0,  env: [0.001, 0.15, 0.6, 0.03], cut: 16000.0, res: 0.0, open: 0.0, vibrato: 0.0, gain: 0.26 },
];

// -------------------------------------------------------------------- song

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Note {
    pub at: u32,
    pub len: u32,
    pub key: u8,
    /// How hard, 1..=127.
    pub vel: u8,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Drum(u8),
    Synth(u8),
    File,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub kind: Kind,
    pub name: String,
    pub file: PathBuf,
    pub vol: f32,
    /// -1 left .. 1 right.
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    /// Strip of the mixer (0 = straight to the master).
    pub insert: usize,
    /// Darker .. brighter, softer start, longer end: 0.5, 0, 0.5 as made.
    pub tone: f32,
    pub attack: f32,
    pub release: f32,
}

impl Channel {
    pub fn new(kind: Kind) -> Channel {
        Channel { kind, name: String::new(), file: PathBuf::new(), vol: 0.8, pan: 0.0, mute: false, solo: false, insert: 0, tone: 0.5, attack: 0.0, release: 0.5 }
    }

    /// Its own name, or that of its instrument.
    pub fn label(&self) -> String {
        let name = match self.kind {
            _ if !self.name.is_empty() => return self.name.clone(),
            Kind::Drum(d) => DRUMS[d as usize % DRUMS.len()].1,
            Kind::Synth(i) => SYNTHS[i as usize % SYNTHS.len()].name,
            Kind::File => "Own sound",
        };
        t(name).to_string()
    }

    /// The wave it plays, if it plays one.
    fn sound(&self) -> Option<Sound> {
        match self.kind {
            Kind::Drum(d) => Some(Sound::Drum(d)),
            Kind::File => Some(Sound::File(self.file.clone())),
            Kind::Synth(_) => None,
        }
    }

    pub fn low(&self) -> u8 {
        if let Kind::Synth(i) = self.kind { SYNTHS[i as usize % SYNTHS.len()].low } else { MIDDLE }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub name: String,
    /// Ticks.
    pub len: u32,
    /// By channel.
    pub notes: Vec<Vec<Note>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clip {
    pub pattern: usize,
    pub lane: u8,
    pub at: u32,
    pub len: u32,
}

/// A strip of the mixer; the first one is the master.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Insert {
    pub vol: f32,
    pub pan: f32,
    pub mute: bool,
    /// Low, middle, high: -1 .. 1 (15 dB either way).
    pub eq: [f32; 3],
    pub drive: f32,
    pub squeeze: f32,
    pub chorus: f32,
    pub delay: f32,
    pub reverb: f32,
}

impl Default for Insert {
    fn default() -> Self {
        Insert { vol: 0.8, pan: 0.0, mute: false, eq: [0.0; 3], drive: 0.0, squeeze: 0.0, chorus: 0.0, delay: 0.0, reverb: 0.0 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Song {
    pub bpm: u32,
    pub swing: f32,
    pub root: u8,
    pub scale: usize,
    pub channels: Vec<Channel>,
    pub patterns: Vec<Pattern>,
    pub clips: Vec<Clip>,
    pub inserts: [Insert; INSERTS],
    /// The echo: steps between repeats, how long it goes on; the room.
    pub echo: u32,
    pub feedback: f32,
    pub room: f32,
}

impl Song {
    pub fn empty() -> Song {
        let mut s = Song {
            bpm: 120,
            swing: 0.0,
            root: 0,
            scale: 1,
            channels: Vec::new(),
            patterns: vec![Pattern { name: String::new(), len: BAR, notes: Vec::new() }],
            clips: Vec::new(),
            inserts: [Insert::default(); INSERTS],
            echo: 3,
            feedback: 0.4,
            room: 0.5,
        };
        for k in [Kind::Drum(0), Kind::Drum(2), Kind::Drum(3), Kind::Drum(1)] {
            s.add_channel(Channel::new(k));
        }
        s
    }

    /// The song one meets at first: a beat, a bass and a tune in a playlist.
    pub fn first() -> Song {
        let mut s = Song::empty();
        s.bpm = 112;
        s.add_channel(Channel { insert: 2, ..Channel::new(Kind::Synth(0)) });
        s.add_channel(Channel { insert: 3, vol: 0.7, ..Channel::new(Kind::Synth(6)) });
        s.add_channel(Channel { insert: 4, vol: 0.55, ..Channel::new(Kind::Synth(4)) });
        s.inserts[3].reverb = 0.3;
        s.inserts[3].chorus = 0.3;
        s.inserts[4].reverb = 0.25;
        s.inserts[4].delay = 0.35;
        let hit = |step: u32| Note { at: step * STEP, len: STEP, key: MIDDLE, vel: 100 };
        let p = &mut s.patterns[0];
        p.len = 2 * BAR;
        p.notes[0] = [0, 8, 14, 16, 24].map(hit).to_vec();
        p.notes[1] = [4, 12, 20, 28].map(hit).to_vec();
        p.notes[2] = (0..16).map(|i| Note { vel: if i % 2 == 0 { 70 } else { 100 }, ..hit(i * 2) }).collect();
        p.notes[4] = [(0, 45), (6, 45), (8, 48), (16, 41), (22, 41), (24, 43)].map(|(s, k)| Note { len: 4 * STEP, key: k, ..hit(s) }).to_vec();
        p.notes[5] = [(0, [57, 60, 64]), (16, [53, 57, 60])].iter().flat_map(|(s, c)| c.map(|k| Note { len: 14 * STEP, key: k, vel: 80, ..hit(*s) })).collect();
        s.patterns.push(Pattern { name: String::new(), len: 2 * BAR, notes: vec![Vec::new(); s.channels.len()] });
        s.patterns[1].notes[6] = [(0, 76), (3, 74), (6, 72), (10, 69), (16, 72), (19, 74), (22, 76), (28, 79)].map(|(s, k)| Note { len: 2 * STEP, key: k, ..hit(s) }).to_vec();
        s.clips = vec![Clip { pattern: 0, lane: 0, at: 0, len: 8 * BAR }, Clip { pattern: 1, lane: 1, at: 4 * BAR, len: 4 * BAR }];
        s
    }

    pub fn add_channel(&mut self, c: Channel) {
        self.channels.push(c);
        for p in &mut self.patterns {
            p.notes.push(Vec::new());
        }
    }

    pub fn remove_channel(&mut self, i: usize) {
        self.channels.remove(i);
        for p in &mut self.patterns {
            p.notes.remove(i);
        }
    }

    pub fn remove_pattern(&mut self, i: usize) {
        self.patterns.remove(i);
        self.clips.retain(|c| c.pattern != i);
        for c in &mut self.clips {
            c.pattern -= (c.pattern > i) as usize;
        }
    }

    pub fn pattern_name(&self, i: usize) -> String {
        match self.patterns.get(i) {
            Some(p) if !p.name.is_empty() => p.name.clone(),
            _ => format!("{} {}", t("Pattern"), i + 1),
        }
    }

    pub fn heard(&self, c: &Channel) -> bool {
        if self.channels.iter().any(|c| c.solo) { c.solo } else { !c.mute }
    }

    pub fn in_scale(&self, key: u8) -> bool {
        SCALES[self.scale].1.contains(&((key + 12 - self.root) % 12))
    }

    /// The nearest key of the scale.
    pub fn snap(&self, key: u8) -> u8 {
        (0..12u8).flat_map(|d| [key.saturating_sub(d), (key + d).min(127)]).find(|k| self.in_scale(*k)).unwrap_or(key)
    }

    /// Where the last clip ends, whole bars.
    pub fn end(&self) -> u32 {
        self.clips.iter().map(|c| c.at + c.len).max().unwrap_or(0).div_ceil(BAR) * BAR
    }

    pub fn sounds(&self) -> Vec<Sound> {
        let mut v: Vec<Sound> = Vec::new();
        for s in self.channels.iter().filter_map(Channel::sound) {
            if !v.contains(&s) {
                v.push(s);
            }
        }
        v
    }

    pub fn to_json(&self) -> String {
        let n = |v: f64| J::Num((v * 1000.0).round() / 1000.0);
        let f = |v: f32| n(v as f64);
        let channels = self.channels.iter().map(|c| {
            let (kind, id) = match c.kind {
                Kind::Drum(d) => ("drum", DRUMS[d as usize].0),
                Kind::Synth(i) => ("synth", SYNTHS[i as usize].id),
                Kind::File => ("file", ""),
            };
            J::obj_from([
                ("kind", J::s(kind)),
                ("id", J::s(id)),
                ("name", J::s(c.name.clone())),
                ("file", J::s(c.file.to_string_lossy())),
                ("vol", f(c.vol)),
                ("pan", f(c.pan)),
                ("mute", J::Bool(c.mute)),
                ("solo", J::Bool(c.solo)),
                ("insert", n(c.insert as f64)),
                ("tone", f(c.tone)),
                ("attack", f(c.attack)),
                ("release", f(c.release)),
            ])
        });
        let patterns = self.patterns.iter().map(|p| {
            let notes = p.notes.iter().map(|l| J::Arr(l.iter().map(|x| J::Arr(vec![n(x.at as f64), n(x.len as f64), n(x.key as f64), n(x.vel as f64)])).collect()));
            J::obj_from([("name", J::s(p.name.clone())), ("len", n(p.len as f64)), ("notes", J::Arr(notes.collect()))])
        });
        let clips = self.clips.iter().map(|c| J::Arr(vec![n(c.pattern as f64), n(c.lane as f64), n(c.at as f64), n(c.len as f64)]));
        let inserts = self.inserts.iter().map(|i| {
            J::obj_from([
                ("vol", f(i.vol)),
                ("pan", f(i.pan)),
                ("mute", J::Bool(i.mute)),
                ("eq", J::Arr(i.eq.iter().map(|v| f(*v)).collect())),
                ("drive", f(i.drive)),
                ("squeeze", f(i.squeeze)),
                ("chorus", f(i.chorus)),
                ("delay", f(i.delay)),
                ("reverb", f(i.reverb)),
            ])
        });
        J::obj_from([
            ("v", n(2.0)),
            ("bpm", n(self.bpm as f64)),
            ("swing", f(self.swing)),
            ("root", n(self.root as f64)),
            ("scale", n(self.scale as f64)),
            ("echo", n(self.echo as f64)),
            ("feedback", f(self.feedback)),
            ("room", f(self.room)),
            ("channels", J::Arr(channels.collect())),
            ("patterns", J::Arr(patterns.collect())),
            ("clips", J::Arr(clips.collect())),
            ("inserts", J::Arr(inserts.collect())),
        ])
        .to_json()
    }

    pub fn from_json(text: &str) -> Option<Song> {
        let j = json::parse(text)?;
        if j.get("tracks").is_some() {
            return from_glitter(&j);
        }
        let n = |j: &J, k: &str, d: f32, lo: f32, hi: f32| j.get(k).and_then(J::num).filter(|v| v.is_finite()).map_or(d, |v| v as f32).clamp(lo, hi);
        let on = |j: &J, k: &str| j.get(k).and_then(J::bool).unwrap_or(false);
        let text = |j: &J, k: &str| j.get(k).and_then(J::str).unwrap_or("").to_string();
        let list = |j: &J, k: &str| j.get(k).and_then(J::arr).into_iter().flatten().cloned().collect::<Vec<J>>();
        let whole = |v: &J| v.num().filter(|v| (0.0..1e7).contains(v)).map(|v| v as u32);
        let mut s = Song { channels: Vec::new(), patterns: Vec::new(), ..Song::empty() };
        s.bpm = n(&j, "bpm", 120.0, 40.0, 260.0) as u32;
        s.swing = n(&j, "swing", 0.0, 0.0, 0.6);
        s.root = n(&j, "root", 0.0, 0.0, 11.0) as u8;
        s.scale = n(&j, "scale", 1.0, 0.0, SCALES.len() as f32 - 1.0) as usize;
        s.echo = n(&j, "echo", 3.0, 1.0, 16.0) as u32;
        s.feedback = n(&j, "feedback", 0.4, 0.0, 0.9);
        s.room = n(&j, "room", 0.5, 0.0, 1.0);
        for c in list(&j, "channels").iter().take(64) {
            let id = text(c, "id");
            let kind = match c.get("kind")?.str()? {
                "drum" => Kind::Drum(DRUMS.iter().position(|d| d.0 == id)? as u8),
                "synth" => Kind::Synth(SYNTHS.iter().position(|d| d.id == id)? as u8),
                _ => Kind::File,
            };
            s.channels.push(Channel {
                kind,
                name: text(c, "name"),
                file: text(c, "file").into(),
                vol: n(c, "vol", 0.8, 0.0, 1.0),
                pan: n(c, "pan", 0.0, -1.0, 1.0),
                mute: on(c, "mute"),
                solo: on(c, "solo"),
                insert: n(c, "insert", 0.0, 0.0, INSERTS as f32 - 1.0) as usize,
                tone: n(c, "tone", 0.5, 0.0, 1.0),
                attack: n(c, "attack", 0.0, 0.0, 1.0),
                release: n(c, "release", 0.5, 0.0, 1.0),
            });
        }
        for p in list(&j, "patterns").iter().take(256) {
            let mut notes: Vec<Vec<Note>> = list(p, "notes")
                .iter()
                .map(|l| {
                    let four = |x: &J| {
                        let v: Vec<u32> = x.arr()?.iter().filter_map(whole).collect();
                        (v.len() == 4).then(|| Note { at: v[0], len: v[1].max(1), key: v[2].min(127) as u8, vel: v[3].clamp(1, 127) as u8 })
                    };
                    l.arr().into_iter().flatten().filter_map(four).collect()
                })
                .collect();
            notes.resize(s.channels.len(), Vec::new());
            s.patterns.push(Pattern { name: text(p, "name"), len: (n(p, "len", BAR as f32, STEP as f32, 64.0 * BAR as f32) as u32).div_ceil(STEP) * STEP, notes });
        }
        for c in list(&j, "clips").iter().take(4096) {
            let v: Vec<u32> = c.arr()?.iter().filter_map(whole).collect();
            if v.len() == 4 && (v[0] as usize) < s.patterns.len() && v[1] < LANES as u32 && v[3] > 0 {
                s.clips.push(Clip { pattern: v[0] as usize, lane: v[1] as u8, at: v[2], len: v[3] });
            }
        }
        for (to, i) in s.inserts.iter_mut().zip(list(&j, "inserts")) {
            let eq = list(&i, "eq");
            let band = |b: usize| eq.get(b).and_then(J::num).map_or(0.0, |v| (v as f32).clamp(-1.0, 1.0));
            *to = Insert {
                vol: n(&i, "vol", 0.8, 0.0, 1.0),
                pan: n(&i, "pan", 0.0, -1.0, 1.0),
                mute: on(&i, "mute"),
                eq: [band(0), band(1), band(2)],
                drive: n(&i, "drive", 0.0, 0.0, 1.0),
                squeeze: n(&i, "squeeze", 0.0, 0.0, 1.0),
                chorus: n(&i, "chorus", 0.0, 0.0, 1.0),
                delay: n(&i, "delay", 0.0, 0.0, 1.0),
                reverb: n(&i, "reverb", 0.0, 0.0, 1.0),
            };
        }
        (!s.channels.is_empty() && !s.patterns.is_empty()).then_some(s)
    }
}

/// Glitter's project (and those of the first Beat Studio here): tracks of
/// cells on a grid become channels and one pattern.
fn from_glitter(j: &J) -> Option<Song> {
    let n = |j: &J, k: &str, d: f64| j.get(k).and_then(J::num).filter(|v| v.is_finite()).unwrap_or(d);
    let mut s = Song { channels: Vec::new(), ..Song::empty() };
    s.patterns[0].notes.clear();
    s.bpm = n(j, "bpm", 110.0).clamp(40.0, 260.0) as u32;
    s.swing = n(j, "swing", 0.0).clamp(0.0, 0.6) as f32;
    s.root = n(j, "root", 0.0).clamp(0.0, 11.0) as u8;
    s.scale = n(j, "scale", 2.0).clamp(0.0, 5.0) as usize;
    s.patterns[0].len = (n(j, "steps", 32.0).clamp(1.0, 64.0) as u32).div_ceil(16) * BAR;
    for tr in j.get("tracks")?.arr()?.iter().take(32) {
        let on = |k: &str| tr.get(k).and_then(J::bool).unwrap_or(false);
        let cells: Vec<(u32, u32)> = tr.get("notes").and_then(J::arr).into_iter().flatten().filter_map(J::pair).filter(|(r, s)| (0.0..32.0).contains(r) && (0.0..64.0).contains(s)).map(|(r, s)| (r as u32, s as u32)).collect();
        let kind = tr.get("kind")?.str()?;
        let set = |c: Channel| Channel { vol: n(tr, "vol", 0.8).clamp(0.0, 1.0) as f32, mute: on("mute"), solo: on("solo"), ..c };
        let hit = |at: u32, len: u32, key: u8| Note { at: at * STEP, len: len * STEP, key, vel: 100 };
        match kind {
            "drum" => {
                for d in 0..8 {
                    let notes: Vec<Note> = cells.iter().filter(|c| c.0 == d).map(|c| hit(c.1, 1, MIDDLE)).collect();
                    if !notes.is_empty() {
                        s.add_channel(set(Channel::new(Kind::Drum(d as u8))));
                        *s.patterns[0].notes.last_mut()? = notes;
                    }
                }
            }
            "sampler" => {
                for (i, f) in tr.get("files").and_then(J::arr).into_iter().flatten().take(16).enumerate() {
                    s.add_channel(set(Channel { name: f.get("name")?.str()?.into(), file: f.get("src")?.str()?.into(), ..Channel::new(Kind::File) }));
                    *s.patterns[0].notes.last_mut()? = cells.iter().filter(|c| c.0 == i as u32).map(|c| hit(c.1, 1, MIDDLE)).collect();
                }
            }
            _ => {
                let inst = tr.get("inst").and_then(J::str).unwrap_or("");
                let i = SYNTHS.iter().position(|p| p.id == inst)?;
                let sc = SCALES[s.scale].1;
                s.add_channel(set(Channel::new(Kind::Synth(i as u8))));
                let key = |row: u32| SYNTHS[i].low + s.root + sc[row as usize % sc.len()] + 12 * (row / sc.len() as u32) as u8;
                *s.patterns[0].notes.last_mut()? = cells.iter().map(|c| hit(c.1, 3, key(c.0))).collect();
            }
        }
    }
    s.clips = vec![Clip { pattern: 0, lane: 0, at: 0, len: s.patterns[0].len * 2 }];
    (!s.channels.is_empty()).then_some(s)
}

// ------------------------------------------------------------------- waves

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum Sound {
    Drum(u8),
    File(PathBuf),
}

/// Left and right, one after another.
pub type Wave = Arc<Vec<i16>>;

fn drum(d: u8) -> Vec<f32> {
    let mut rng = Rng::new();
    let len = |s: f32| (FS * s) as usize;
    let at = |i: usize| i as f32 / FS;
    // Noise with the lows taken out: hats, claps, cymbals.
    let mut last = 0.0;
    let mut hiss = move || {
        let n = rng.next() * 2.0 - 1.0;
        let v = (n - last) * 0.6;
        last = n;
        v
    };
    let mut ph = 0.0f32;
    let mut drop = |from: f32, to: f32, k: f32, t: f32| {
        ph += TAU * (to + (from - to) * (-t * k).exp()) / FS;
        ph.sin()
    };
    match DRUMS[d as usize % DRUMS.len()].0 {
        "kick" => (0..len(0.45)).map(at).map(|t| (drop(165.0, 48.0, 30.0, t) * (-t * 8.0).exp() + 0.5 * hiss() * (-t * 400.0).exp()) * 0.95 * ((0.45 - t) / 0.03).min(1.0)).collect(),
        "deep" => (0..len(1.1)).map(at).map(|t| ((drop(140.0, 42.0, 22.0, t) * 1.6).tanh() * (-t * 3.2).exp() + 0.3 * hiss() * (-t * 500.0).exp()) * 0.95 * ((1.1 - t) / 0.05).min(1.0)).collect(),
        "snare" => (0..len(0.32)).map(at).map(|t| hiss() * (-t * 16.0).exp() * 0.9 + (TAU * 190.0 * t).sin() * (-t * 24.0).exp() * 0.5).collect(),
        "clap" => (0..len(0.4))
            .map(at)
            .map(|t| {
                let e: f32 = [0.0, 0.012, 0.024].iter().filter(|b| t >= **b).map(|b| (-(t - b) * 90.0).exp()).sum();
                hiss() * (e * 0.5 + (-t * 14.0).exp() * 0.35)
            })
            .collect(),
        "hatc" => (0..len(0.14)).map(at).map(|t| hiss() * (-t * 55.0).exp() * 0.7).collect(),
        "hato" => (0..len(0.45)).map(at).map(|t| hiss() * (-t * 11.0).exp() * 0.7).collect(),
        "shaker" => (0..len(0.16)).map(at).map(|t| hiss() * (t / 0.03).min(1.0) * (-t * 26.0).exp() * 0.6).collect(),
        "crash" => (0..len(1.5)).map(at).map(|t| hiss() * (-t * 2.6).exp() * ((1.5 - t) / 0.2).min(1.0) * 0.7).collect(),
        "tom" => (0..len(0.45)).map(at).map(|t| drop(190.0, 90.0, 14.0, t) * (-t * 7.0).exp() * 0.9 * ((0.45 - t) / 0.03).min(1.0)).collect(),
        "conga" => (0..len(0.3)).map(at).map(|t| (drop(320.0, 235.0, 40.0, t) * (-t * 13.0).exp() + hiss() * (-t * 200.0).exp() * 0.4) * 0.85).collect(),
        "bell" => (0..len(0.4))
            .map(at)
            .map(|t| {
                let sq = |f: f32| if (f * t).fract() < 0.5 { 1.0 } else { -1.0 };
                (sq(540.0) + sq(800.0)) * 0.22 * (-t * 11.0).exp()
            })
            .collect(),
        _ => (0..len(0.12)).map(at).map(|t| ((TAU * 900.0 * t).sin() * 0.5 + hiss() * 0.5) * (-t * 70.0).exp()).collect(),
    }
}

/// The wave of a drum or of a file (any format, two minutes at most).
pub fn make(sound: &Sound) -> Wave {
    Arc::new(match sound {
        Sound::Drum(d) => drum(*d).iter().flat_map(|v| [(v.clamp(-1.0, 1.0) * 32767.0) as i16; 2]).collect(),
        Sound::File(p) => std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(p)
            .args(["-t", "120", "-ac", "2", "-ar", &SR.to_string(), "-f", "s16le", "-"])
            .stdin(std::process::Stdio::null())
            .output()
            .map(|o| o.stdout.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
            .unwrap_or_default(),
    })
}

// ------------------------------------------------------------------ voices

/// Samples mixed at a time.
const BLOCK: usize = 64;

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Attack,
    Decay,
    Release,
}

struct Synth {
    patch: Patch,
    freq: f32,
    ph: [f32; 7],
    /// The first voices of a unison start apart, or they click together.
    age: usize,
    cut: f32,
    attack: f32,
    release: f32,
    low: [[f32; 2]; 2],
}

enum Source {
    Wave { wave: Wave, pos: f64, rate: f64 },
    Synth(Box<Synth>),
}

struct Voice {
    source: Source,
    channel: usize,
    insert: usize,
    key: u8,
    gain: [f32; 2],
    env: f32,
    stage: Stage,
    /// Ticks until it is let go; `None`: held, or it plays to its end.
    left: Option<u32>,
}

/// A saw or square step softened so that it does not whistle.
fn blep(ph: f32, inc: f32) -> f32 {
    if ph < inc {
        let t = ph / inc;
        t + t - t * t - 1.0
    } else if ph > 1.0 - inc {
        let t = (ph - 1.0) / inc;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

impl Voice {
    /// Add `n` frames to `out`; `false` once it is over.
    fn mix(&mut self, out: &mut [[f32; 2]], n: usize) -> bool {
        match &mut self.source {
            Source::Wave { wave, pos, rate } => {
                let frames = wave.len() / 2;
                for o in &mut out[..n] {
                    let i = *pos as usize;
                    if i + 1 >= frames {
                        return false;
                    }
                    if self.stage == Stage::Release {
                        self.env *= 0.9985;
                    }
                    let f = (*pos - i as f64) as f32;
                    for c in 0..2 {
                        let (a, b) = (wave[i * 2 + c] as f32, wave[i * 2 + 2 + c] as f32);
                        o[c] += (a + (b - a) * f) / 32768.0 * self.gain[c] * self.env;
                    }
                    *pos += *rate;
                }
                self.env > 0.001
            }
            Source::Synth(s) => {
                let p = s.patch;
                let [_, d, sus, _] = p.env;
                let up = 1.0 / (s.attack * FS).max(1.0);
                let down = 1.0 - (-3.0 / (d * FS)).exp();
                let off = (-5.0 / (s.release * FS)).exp();
                let un = p.unison.clamp(1, 7);
                let spread = |i: usize| if un == 1 { 0.0 } else { i as f32 / (un - 1) as f32 * 2.0 - 1.0 };
                let mut inc = [0.0f32; 7];
                let mut a = [0.0f32; 3];
                let mut k = 2.0;
                for (at, o) in out[..n].iter_mut().enumerate() {
                    let time = s.age as f32 / FS;
                    if at % 16 == 0 {
                        // Slow things now and then: vibrato, the filter.
                        let vib = p.vibrato * (TAU * 5.3 * time).sin() * ((time - 0.15) / 0.3).clamp(0.0, 1.0);
                        for (i, v) in inc.iter_mut().enumerate().take(un) {
                            *v = (s.freq * 2f32.powf((p.detune * spread(i) + vib * 100.0) / 1200.0) / FS).min(0.45);
                        }
                        let open = p.open * (-time * 7.0).exp();
                        let hz = (s.cut * 2f32.powf(open)).clamp(40.0, FS * 0.42);
                        let g = (PI * hz / FS).tan();
                        k = 2.0 - 1.9 * p.res;
                        a[0] = 1.0 / (1.0 + g * (g + k));
                        a[1] = g * a[0];
                        a[2] = g * a[1];
                    }
                    let _ = k;
                    match self.stage {
                        Stage::Attack => {
                            self.env += up;
                            if self.env >= 1.0 {
                                (self.env, self.stage) = (1.0, Stage::Decay);
                            }
                        }
                        Stage::Decay => self.env += (sus - self.env) * down,
                        Stage::Release => self.env *= off,
                    }
                    let mut x = [0.0f32; 2];
                    for i in 0..un {
                        let ph = s.ph[i];
                        let v = match p.shape {
                            Shape::Saw => 2.0 * ph - 1.0 - blep(ph, inc[i]),
                            Shape::Square => {
                                let q = (ph + 0.5).fract();
                                (if ph < 0.5 { 1.0 } else { -1.0 }) + blep(ph, inc[i]) - blep(q, inc[i])
                            }
                            Shape::Sine => {
                                let v = (TAU * ph).sin();
                                (v * 1.3).tanh()
                            }
                            Shape::Organ => (TAU * ph).sin() + 0.6 * (TAU * 2.0 * ph).sin() + 0.35 * (TAU * 3.0 * ph).sin() + 0.2 * (TAU * 4.0 * ph).sin(),
                            Shape::Strings => {
                                let part = |k: f32, a: f32, d: f32| a * (TAU * k * ph).sin() * (-d * time).exp();
                                part(1.0, 1.0, 0.4) + part(2.0, 0.45, 1.6) + part(3.0, 0.22, 2.6) + part(4.0, 0.12, 3.8) + part(7.0, 0.14, 20.0)
                            }
                            Shape::Fm(ratio, depth, stop) => {
                                // Its own whole turns, so the ratio may be any.
                                let m = (TAU * s.ph[6]).sin() * depth * (-stop * time).exp();
                                s.ph[6] = (s.ph[6] + inc[i] * ratio).fract();
                                (TAU * ph + m).sin()
                            }
                        };
                        s.ph[i] = (ph + inc[i]).fract();
                        let side = spread(i) * 0.7;
                        x[0] += v * (1.0 - side.max(0.0));
                        x[1] += v * (1.0 + side.min(0.0));
                    }
                    let g = p.gain / (un as f32).sqrt() * self.env;
                    for c in 0..2 {
                        let [i1, i2] = s.low[c];
                        let v3 = x[c] - i2;
                        let v1 = a[0] * i1 + a[1] * v3;
                        let v2 = i2 + a[1] * i1 + a[2] * v3;
                        s.low[c] = [2.0 * v1 - i1, 2.0 * v2 - i2];
                        o[c] += v2 * g * self.gain[c];
                    }
                    s.age += 1;
                }
                self.env > 0.0006 || self.stage == Stage::Attack
            }
        }
    }
}

// ----------------------------------------------------------------- effects

/// What a strip of the mixer remembers between blocks.
struct Strip {
    low: [f32; 2],
    high: [f32; 2],
    level: f32,
    line: Vec<[f32; 2]>,
    at: usize,
    turn: f32,
}

impl Strip {
    fn new() -> Strip {
        Strip { low: [0.0; 2], high: [0.0; 2], level: 0.0, line: Vec::new(), at: 0, turn: 0.0 }
    }

    fn run(&mut self, buf: &mut [[f32; 2]], i: &Insert) {
        if i.eq.iter().any(|v| v.abs() > 0.005) {
            let g = i.eq.map(|v| 10f32.powf(v * 15.0 / 20.0));
            let (kl, kh) = (1.0 - (-TAU * 240.0 / FS).exp(), 1.0 - (-TAU * 3400.0 / FS).exp());
            for f in buf.iter_mut() {
                for c in 0..2 {
                    self.low[c] += (f[c] - self.low[c]) * kl;
                    self.high[c] += (f[c] - self.high[c]) * kh;
                    let (l, h) = (self.low[c], f[c] - self.high[c]);
                    f[c] = l * g[0] + (f[c] - l - h) * g[1] + h * g[2];
                }
            }
        }
        if i.drive > 0.005 {
            let k = 1.0 + i.drive * i.drive * 24.0;
            let back = 1.0 / k.tanh().max(0.3) / (1.0 + i.drive * 1.2);
            for f in buf.iter_mut() {
                *f = f.map(|v| (v * k).tanh() * back);
            }
        }
        if i.squeeze > 0.005 {
            let top = 10f32.powf(-26.0 * i.squeeze / 20.0);
            let make_up = top.powf(-0.55);
            let (fast, slow) = (1.0 - (-1.0 / (0.004 * FS)).exp(), 1.0 - (-1.0 / (0.12 * FS)).exp());
            for f in buf.iter_mut() {
                let v = f[0].abs().max(f[1].abs());
                self.level += (v - self.level) * if v > self.level { fast } else { slow };
                let g = if self.level > top { (top / self.level).powf(0.75) } else { 1.0 };
                *f = f.map(|v| v * g * make_up);
            }
        }
        if i.chorus > 0.005 {
            let size = (0.05 * FS) as usize;
            self.line.resize(size, [0.0; 2]);
            for f in buf.iter_mut() {
                self.line[self.at] = *f;
                self.turn = (self.turn + 0.7 / FS).fract();
                for c in 0..2 {
                    let back = FS * (0.016 + 0.006 * (TAU * (self.turn + c as f32 * 0.25)).sin());
                    let p = (self.at as f32 + size as f32 - back) % size as f32;
                    let (a, b) = (self.line[p as usize % size][c], self.line[(p as usize + 1) % size][c]);
                    f[c] = f[c] * (1.0 - 0.25 * i.chorus) + (a + (b - a) * p.fract()) * 0.75 * i.chorus;
                }
                self.at = (self.at + 1) % size;
            }
        } else if !self.line.is_empty() {
            (self.line, self.at) = (Vec::new(), 0);
        }
    }
}

/// The echo and the room all strips share.
#[derive(Default)]
struct Space {
    echo: Vec<[f32; 2]>,
    at: usize,
    dull: [f32; 2],
    combs: Vec<(Vec<f32>, usize, f32)>,
    passes: Vec<(Vec<f32>, usize)>,
    /// Blocks until both are surely silent; then they cost nothing.
    left: usize,
}

const COMBS: [usize; 6] = [1214, 1293, 1390, 1476, 1548, 1623];
const PASSES: [usize; 3] = [605, 480, 371];

impl Space {
    fn run(&mut self, echo: &[[f32; 2]], room: &[[f32; 2]], out: &mut [[f32; 2]], song: &Song) {
        let loud = |b: &[[f32; 2]]| b.iter().any(|f| f[0].abs().max(f[1].abs()) > 1e-5);
        if loud(echo) || loud(room) {
            self.left = 14 * SR as usize / BLOCK;
        }
        if self.left == 0 {
            if !self.echo.is_empty() {
                *self = Space::default();
            }
            return;
        }
        self.left -= 1;
        if self.echo.is_empty() {
            self.echo = vec![[0.0; 2]; SR as usize * 4 + 1];
            for side in 0..2 {
                self.combs.extend(COMBS.iter().map(|n| (vec![0.0; n + side * 25], 0, 0.0)));
                self.passes.extend(PASSES.iter().map(|n| (vec![0.0; n + side * 25], 0)));
            }
        }
        let size = self.echo.len();
        let gap = ((FS * 60.0 / song.bpm as f32 / 4.0 * song.echo as f32) as usize).clamp(1, size - 1);
        let keep = 0.72 + 0.255 * song.room;
        for (i, o) in out.iter_mut().enumerate() {
            // Repeats go left, right, left and get duller.
            let back = self.echo[(self.at + size - gap) % size];
            for c in 0..2 {
                self.dull[c] += (back[c] - self.dull[c]) * 0.45;
            }
            let mono = (echo[i][0] + echo[i][1]) * 0.5;
            self.echo[self.at] = [mono + self.dull[1] * song.feedback, self.dull[0]];
            self.at = (self.at + 1) % size;
            let feed = (room[i][0] + room[i][1]) * 0.03 + (back[0] + back[1]) * 0.004;
            for c in 0..2 {
                let mut v = 0.0;
                for (line, at, dull) in &mut self.combs[c * COMBS.len()..(c + 1) * COMBS.len()] {
                    let x = line[*at];
                    *dull += (x - *dull) * 0.7;
                    line[*at] = feed + *dull * keep;
                    *at = (*at + 1) % line.len();
                    v += x;
                }
                for (line, at) in &mut self.passes[c * PASSES.len()..(c + 1) * PASSES.len()] {
                    let x = line[*at];
                    line[*at] = v + x * 0.5;
                    *at = (*at + 1) % line.len();
                    v = x - v;
                }
                o[c] += back[c] + v * 1.6;
            }
        }
    }
}

// ------------------------------------------------------------------ player

pub struct Player {
    pub song: Option<Arc<Song>>,
    pub waves: HashMap<Sound, Wave>,
    voices: Vec<Voice>,
    pub playing: bool,
    /// The playlist, not one pattern over and over.
    pub whole: bool,
    pub pattern: usize,
    /// Tick that sounds (`u32::MAX`: before the first), samples to the next.
    pub tick: u32,
    pub until: f64,
    pub click: bool,
    /// Times it started over.
    pub rounds: u32,
    pub quit: bool,
    strips: Vec<Strip>,
    space: Space,
    limit: f32,
    /// How loud each strip is now (falls slowly).
    pub peaks: [f32; INSERTS],
    /// Blocks since anything was heard.
    quiet: usize,
    /// Drawn once per ring of the metronome.
    tock: f32,
    tock_at: usize,
}

impl Default for Player {
    fn default() -> Self {
        Player {
            song: None,
            waves: HashMap::new(),
            voices: Vec::new(),
            playing: false,
            whole: false,
            pattern: 0,
            tick: u32::MAX,
            until: 0.0,
            click: false,
            rounds: 0,
            quit: false,
            strips: (0..INSERTS).map(|_| Strip::new()).collect(),
            space: Space::default(),
            limit: 1.0,
            peaks: [0.0; INSERTS],
            quiet: usize::MAX / 2,
            tock: 0.0,
            tock_at: 0,
        }
    }
}

/// Samples in a tick; `odd`: in the second step of a pair, which swing
/// makes shorter.
fn tick_len(song: &Song, tick: u32) -> f64 {
    let base = SR as f64 * 60.0 / song.bpm as f64 / 4.0 / STEP as f64;
    let swing = song.swing as f64 * 0.5;
    base * if (tick / STEP) % 2 == 0 { 1.0 + swing } else { 1.0 - swing }
}

impl Player {
    pub fn start(&mut self, from: u32) {
        self.stop();
        (self.playing, self.tick, self.until, self.rounds) = (true, from.wrapping_sub(1), 0.0, 0);
    }

    pub fn stop(&mut self) {
        self.playing = false;
        self.voices.iter_mut().for_each(|v| v.stage = Stage::Release);
    }

    pub fn sounding(&self) -> bool {
        self.playing || !self.voices.is_empty() || self.quiet < SR as usize / BLOCK / 4
    }

    /// Start a note; `left` ticks long, or held until `let_go`.
    pub fn press(&mut self, channel: usize, key: u8, vel: u8, left: Option<u32>) {
        let Some(song) = self.song.clone() else { return };
        let Some(c) = song.channels.get(channel) else { return };
        let v = (vel as f32 / 127.0).powf(1.4) * c.vol * c.vol * 1.25;
        // Equally loud from left to right.
        let turn = (c.pan + 1.0) * PI / 4.0;
        let gain = [v * turn.cos() * 1.414, v * turn.sin() * 1.414];
        let source = match c.sound() {
            Some(s) => {
                let Some(wave) = self.waves.get(&s).cloned() else { return };
                Source::Wave { wave, pos: 0.0, rate: 2f64.powf((key as f64 - MIDDLE as f64) / 12.0) }
            }
            None => {
                let Kind::Synth(i) = c.kind else { return };
                let patch = SYNTHS[i as usize % SYNTHS.len()];
                let mut ph = [0.0; 7];
                if patch.unison > 1 {
                    ph = [0.0, 0.37, 0.71, 0.13, 0.53, 0.89, 0.29];
                }
                Source::Synth(Box::new(Synth {
                    patch,
                    freq: 440.0 * 2f32.powf((key as f32 - 69.0) / 12.0),
                    ph,
                    age: 0,
                    cut: patch.cut * 2f32.powf((c.tone - 0.5) * 6.0),
                    attack: patch.env[0] + c.attack * c.attack * 1.5,
                    release: patch.env[3] * 2f32.powf((c.release - 0.5) * 6.0),
                    low: [[0.0; 2]; 2],
                }))
            }
        };
        let wave = matches!(source, Source::Wave { .. });
        // A drum plays to its end; an own sound stops with its note when the
        // note is longer than a step (short ones are just taps).
        let left = if matches!(c.kind, Kind::Drum(_)) || c.kind == Kind::File && left.is_some_and(|l| l <= STEP) { None } else { left };
        if self.voices.len() >= 64 {
            // A crowd of tails is not heard; the faintest goes.
            let i = (0..self.voices.len()).min_by(|a, b| self.voices[*a].env.total_cmp(&self.voices[*b].env)).unwrap_or(0);
            self.voices.swap_remove(i);
        }
        self.voices.push(Voice { source, channel, insert: c.insert.min(INSERTS - 1), key, gain, env: wave as u8 as f32, stage: if wave { Stage::Decay } else { Stage::Attack }, left });
    }

    pub fn let_go(&mut self, channel: usize, key: u8) {
        for v in self.voices.iter_mut().filter(|v| v.channel == channel && v.key == key && v.left.is_none() && matches!(v.source, Source::Synth(_))) {
            v.stage = Stage::Release;
        }
    }

    fn next_tick(&mut self) {
        let Some(song) = self.song.clone() else { return };
        for v in &mut self.voices {
            if let Some(l) = &mut v.left {
                *l = l.saturating_sub(1);
                if *l == 0 {
                    (v.stage, v.left) = (Stage::Release, None);
                }
            }
        }
        let len = if self.whole { song.end() } else { song.patterns.get(self.pattern).map_or(BAR, |p| p.len) }.max(STEP);
        let mut next = self.tick.wrapping_add(1);
        if next >= len {
            next = 0;
            self.rounds += 1;
        }
        self.tick = next;
        self.until += tick_len(&song, next);
        if self.click && next % (STEP * 4) == 0 {
            (self.tock, self.tock_at) = (if next % BAR == 0 { 1760.0 } else { 1100.0 }, 0);
        }
        let (whole, pattern) = (self.whole, self.pattern);
        let mut go = |p: &Pattern, at: u32, room: u32| {
            for (c, notes) in p.notes.iter().enumerate() {
                if song.channels.get(c).is_some_and(|ch| song.heard(ch)) {
                    for n in notes.iter().filter(|n| n.at == at) {
                        self.press(c, n.key, n.vel, Some(n.len.min(room)));
                    }
                }
            }
        };
        if whole {
            for c in song.clips.iter().filter(|c| c.at <= next && next < c.at + c.len) {
                if let Some(p) = song.patterns.get(c.pattern) {
                    go(p, (next - c.at) % p.len.max(1), c.at + c.len - next);
                }
            }
        } else if let Some(p) = song.patterns.get(pattern) {
            go(p, next, u32::MAX);
        }
    }

    /// Mix the next frames into `out` (any length).
    pub fn fill(&mut self, out: &mut [[f32; 2]]) {
        let mut at = 0;
        while at < out.len() {
            while self.playing && self.song.is_some() && self.until < 1.0 {
                self.next_tick();
            }
            let mut n = BLOCK.min(out.len() - at);
            if self.playing && self.song.is_some() {
                n = n.min(self.until as usize).max(1);
                self.until -= n as f64;
            }
            self.block(&mut out[at..at + n]);
            at += n;
        }
    }

    fn block(&mut self, out: &mut [[f32; 2]]) {
        let n = out.len();
        out.fill([0.0; 2]);
        let Some(song) = self.song.clone() else { return };
        let mut bus = [[[0.0f32; 2]; BLOCK]; INSERTS];
        let mut used = [false; INSERTS];
        self.voices.retain_mut(|v| {
            used[v.insert] = true;
            v.mix(&mut bus[v.insert], n)
        });
        let (mut echo, mut room) = ([[0.0f32; 2]; BLOCK], [[0.0f32; 2]; BLOCK]);
        for i in (0..INSERTS).rev() {
            let set = song.inserts[i];
            if i == 0 {
                // The master hears everything, and the echo and room of it.
                self.space.run(&echo[..n], &room[..n], &mut bus[0][..n], &song);
            }
            let quiet = !used[i] && i > 0 && self.peaks[i] < 1e-5;
            if quiet {
                self.peaks[i] = 0.0;
                continue;
            }
            self.strips[i].run(&mut bus[i][..n], &set);
            let g = if set.mute { 0.0 } else { set.vol * set.vol * 1.5625 };
            let side = [g * (1.0 - set.pan.max(0.0)), g * (1.0 + set.pan.min(0.0))];
            let mut peak = 0.0f32;
            for f in 0..n {
                let v = [bus[i][f][0] * side[0], bus[i][f][1] * side[1]];
                peak = peak.max(v[0].abs()).max(v[1].abs());
                if i == 0 {
                    out[f] = v;
                    continue;
                }
                for c in 0..2 {
                    bus[0][f][c] += v[c];
                    echo[f][c] += v[c] * set.delay;
                    room[f][c] += v[c] * set.reverb;
                }
            }
            self.peaks[i] = peak.max(self.peaks[i] * (1.0 - 0.0016 * n as f32 / 8.0));
        }
        if self.tock > 0.0 {
            for f in out.iter_mut() {
                let time = self.tock_at as f32 / FS;
                let v = (TAU * self.tock * time).sin() * (-time * 90.0).exp() * 0.3;
                *f = f.map(|x| x + v);
                self.tock_at += 1;
            }
            if self.tock_at > SR as usize / 10 {
                self.tock = 0.0;
            }
        }
        // Never over the top: turned down at once, back up slowly.
        let mut top = 0.0f32;
        for f in out.iter_mut() {
            let v = f[0].abs().max(f[1].abs());
            top = top.max(v);
            if v * self.limit > 0.96 {
                self.limit = 0.96 / v;
            } else {
                self.limit += (1.0 - self.limit) * 0.00015;
            }
            *f = f.map(|x| x * self.limit);
        }
        self.quiet = if top > 1e-4 { 0 } else { self.quiet.saturating_add(1) };
    }
}

pub fn to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// Everything at once: the playlist, or (`pattern`) one pattern twice; with
/// the tail.
pub fn render(song: Song, waves: HashMap<Sound, Wave>, pattern: Option<usize>) -> Vec<[f32; 2]> {
    let mut p = Player { waves, whole: pattern.is_none(), pattern: pattern.unwrap_or(0), ..Default::default() };
    let len = if p.whole { song.end() } else { song.patterns[p.pattern].len * 2 };
    p.song = Some(Arc::new(song));
    p.start(0);
    let mut all = Vec::new();
    let mut ticks = 0;
    let mut out = [[0.0; 2]; BLOCK];
    // Tick by tick, so that not a sample of a next round is in it.
    while ticks < len {
        p.next_tick();
        ticks += 1;
        while p.until >= 1.0 {
            let n = (p.until as usize).min(BLOCK);
            p.until -= n as f64;
            p.block(&mut out[..n]);
            all.extend_from_slice(&out[..n]);
        }
    }
    p.stop();
    let most = all.len() + 12 * SR as usize;
    while p.sounding() && all.len() < most {
        p.block(&mut out);
        all.extend_from_slice(&out);
    }
    all
}

pub fn wav(sound: &[[f32; 2]]) -> Vec<u8> {
    let size = (sound.len() * 4) as u32;
    let mut w = Vec::with_capacity(size as usize + 44);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + size).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&[1, 0, 2, 0]);
    w.extend_from_slice(&SR.to_le_bytes());
    w.extend_from_slice(&(SR * 4).to_le_bytes());
    w.extend_from_slice(&[4, 0, 16, 0]);
    w.extend_from_slice(b"data");
    w.extend_from_slice(&size.to_le_bytes());
    w.extend(sound.iter().flat_map(|f| f.map(|v| to_i16(v).to_le_bytes())).flatten());
    w
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waves(song: &Song) -> HashMap<Sound, Wave> {
        song.sounds().into_iter().map(|s| (s.clone(), make(&s))).collect()
    }
    fn peak(v: &[[f32; 2]]) -> f32 {
        v.iter().fold(0.0, |m, f| m.max(f[0].abs()).max(f[1].abs()))
    }

    #[test]
    fn a_project_survives_the_file() {
        let mut s = Song::first();
        s.channels[1].mute = true;
        s.channels[2].pan = -0.25;
        s.inserts[3].eq = [0.5, -0.25, 0.125];
        s.patterns[1].name = "Tune".into();
        assert_eq!(Song::from_json(&s.to_json()), Some(s));
        assert!(Song::from_json("{\"channels\":[]}").is_none());
        assert!(Song::from_json("nonsense").is_none());
    }

    #[test]
    fn a_glitter_project_opens() {
        let j = r#"{"v":1,"bpm":110,"steps":32,"swing":0.1,"root":0,"scale":2,"tracks":[
            {"name":"D","kind":"drum","inst":"drums","vol":0.8,"mute":false,"solo":false,"files":[],"notes":[[0,0],[0,8],[3,4]]},
            {"name":"B","kind":"synth","inst":"bass","vol":0.5,"mute":true,"solo":false,"files":[],"notes":[[0,0],[5,16]]}]}"#;
        let s = Song::from_json(j).unwrap();
        assert_eq!(s.channels.iter().map(|c| c.kind).collect::<Vec<_>>(), [Kind::Drum(0), Kind::Drum(3), Kind::Synth(0)]);
        assert_eq!(s.patterns[0].len, 2 * BAR);
        assert_eq!(s.patterns[0].notes[0].len(), 2);
        // Row 5 of a five-note scale is the first note an octave up.
        assert_eq!(s.patterns[0].notes[2].iter().map(|n| n.key).collect::<Vec<_>>(), [36, 48]);
        assert!(s.channels[2].mute);
        assert_eq!(s.end(), 4 * BAR);
    }

    #[test]
    fn every_sound_is_heard_in_tune_and_ends() {
        for d in 0..DRUMS.len() as u8 {
            let w = make(&Sound::Drum(d));
            assert!(w.iter().map(|v| v.unsigned_abs()).max() > Some(5000), "drum {d}");
        }
        for i in 0..SYNTHS.len() {
            let mut s = Song::empty();
            s.add_channel(Channel::new(Kind::Synth(i as u8)));
            let mut p = Player { song: Some(Arc::new(s)), ..Default::default() };
            p.press(4, 69, 100, None);
            let mut out = vec![[0.0; 2]; SR as usize / 2];
            p.fill(&mut out);
            let top = peak(&out);
            assert!((0.08..0.96).contains(&top), "{}: {top}", SYNTHS[i].name);
            // 440 Hz: the sound is like itself one turn later (bells: two).
            let part = &out[12000..20000];
            let turn = |by: usize| part.windows(by + 1).map(|w| (w[0][0] - w[by][0]).abs()).sum::<f32>();
            let whole: f32 = (107..=111).chain(215..=221).map(turn).fold(f32::MAX, f32::min);
            assert!(whole < turn(55) * 0.75, "{} is out of tune", SYNTHS[i].name);
            p.let_go(4, 69);
            p.fill(&mut vec![[0.0; 2]; 12 * SR as usize]);
            assert!(!p.sounding(), "{} never ends", SYNTHS[i].name);
        }
    }

    #[test]
    fn notes_land_on_the_beat_and_last_as_long_as_drawn() {
        // 120 BPM: a step is 1/8 s = 6000 samples.
        let mut s = Song { bpm: 120, ..Song::empty() };
        s.patterns[0].notes[0].push(Note { at: 4 * STEP, len: STEP, key: MIDDLE, vel: 127 });
        let w = waves(&s);
        let mut p = Player { song: Some(Arc::new(s.clone())), waves: w.clone(), ..Default::default() };
        p.start(0);
        let mut out = vec![[0.0; 2]; 26000];
        p.fill(&mut out);
        assert_eq!(peak(&out[..23990]), 0.0);
        assert!(peak(&out[24000..]) > 0.1);
        // One pattern twice: two rounds of two seconds and a tail.
        let secs = render(s.clone(), w.clone(), Some(0)).len() as f32 / FS;
        assert!((3.99..5.0).contains(&secs), "{secs}");
        // A long organ note is still there at its end, a short one is not.
        for (len, there) in [(12, true), (2, false)] {
            let mut s = Song { bpm: 120, ..Song::empty() };
            s.add_channel(Channel::new(Kind::Synth(8)));
            s.patterns[0].notes[4].push(Note { at: 0, len: len * STEP, key: 60, vel: 100 });
            let mut p = Player { song: Some(Arc::new(s)), ..Default::default() };
            p.start(0);
            p.fill(&mut vec![[0.0; 2]; 60000]);
            let mut out = vec![[0.0; 2]; 2000];
            p.fill(&mut out);
            assert_eq!(peak(&out) > 0.05, there, "{len}");
        }
    }

    #[test]
    fn swing_moves_the_offbeat_and_keeps_the_beat() {
        let s = Song { swing: 0.5, ..Song::empty() };
        let all = |a: u32, b: u32| (a..b).map(|t| tick_len(&s, t)).sum::<f64>();
        assert!((all(0, 2 * STEP) - 12000.0).abs() < 1e-6);
        assert!((all(0, STEP) - 7500.0).abs() < 1e-6);
    }

    #[test]
    fn the_playlist_plays_clips_where_they_lie_and_repeats_the_pattern() {
        let mut s = Song { bpm: 120, ..Song::empty() };
        s.patterns[0].notes[0].push(Note { at: 0, len: STEP, key: MIDDLE, vel: 127 });
        s.clips = vec![Clip { pattern: 0, lane: 3, at: BAR, len: 2 * BAR }];
        let out = render(s.clone(), waves(&s), None);
        let bar = 96000;
        assert_eq!(peak(&out[..bar - 10]), 0.0);
        assert!(peak(&out[bar..bar + 4000]) > 0.1 && peak(&out[2 * bar..2 * bar + 4000]) > 0.1);
        assert!(peak(&out[2 * bar - 20000..2 * bar - 100]) < 0.001, "silent between the kicks");
    }

    #[test]
    fn solo_effects_and_the_mixer_do_what_they_say() {
        let mut s = Song::first();
        s.channels[1].solo = true;
        assert!(!s.heard(&s.channels[0]) && s.heard(&s.channels[1]));
        // A muted strip is silent; an echo goes on after the sound.
        let mut one = Song { bpm: 120, ..Song::empty() };
        one.channels[0].insert = 1;
        one.patterns[0].notes[0].push(Note { at: 0, len: STEP, key: MIDDLE, vel: 127 });
        let play = |s: &Song| {
            let mut p = Player { song: Some(Arc::new(s.clone())), waves: waves(s), ..Default::default() };
            p.press(0, MIDDLE, 127, None);
            let mut out = vec![[0.0; 2]; 2 * SR as usize];
            p.fill(&mut out);
            out
        };
        let dry = play(&one);
        assert!(peak(&dry[40000..]) < 0.001);
        one.inserts[1].delay = 1.0;
        assert!(peak(&play(&one)[40000..]) > 0.02);
        (one.inserts[1].delay, one.inserts[1].reverb) = (0.0, 1.0);
        let wet = play(&one);
        assert!(peak(&wet[30000..40000]) > 0.002, "{}", peak(&wet[30000..40000]));
        one.inserts[1].mute = true;
        assert_eq!(peak(&play(&one)), 0.0);
        // Everything turned up stays under the top.
        let mut loud = Song::first();
        for i in &mut loud.inserts {
            (i.vol, i.drive, i.squeeze, i.eq) = (1.0, 1.0, 1.0, [1.0; 3]);
        }
        let out = render(loud.clone(), waves(&loud), Some(0));
        assert!(out.iter().all(|f| f[0].is_finite()));
        assert!(peak(&out) <= 0.965, "{}", peak(&out));
    }
}
