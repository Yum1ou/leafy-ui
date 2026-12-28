//! Sound effects for everything that plays: an equalizer, bass, clarity,
//! stereo width, crossfeed for headphones and a voicing for the tablet's own
//! speakers. PipeWire does the work (`pipewire -c`, one filter-chain that puts
//! itself in front of the output); nothing runs while they are off. The same
//! curve can go into a DAC that has an equalizer (`dacq`).

use crate::config::{Section, Value};
use std::fmt::Write as _;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

pub const BANDS: usize = 10;
pub const FREQS: [f32; BANDS] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// One octave a band.
pub const Q: f32 = 1.41;
pub const MOST: f32 = 12.0;
pub const FADES: [u32; 7] = [0, 2, 3, 5, 7, 9, 12];

pub const PRESETS: [(&str, [f32; BANDS]); 9] = [
    ("Flat", [0.0; BANDS]),
    ("Bass boost", [5.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Rock", [4.0, 3.0, 2.0, 0.0, -1.5, -1.0, 1.0, 2.5, 3.5, 3.5]),
    ("Pop", [-1.0, 0.0, 1.5, 2.5, 3.0, 2.5, 1.0, 0.0, -0.5, -1.0]),
    ("Electronic", [4.5, 4.0, 1.5, 0.0, -2.0, 1.0, 0.5, 1.5, 3.5, 4.5]),
    ("Classical", [3.0, 2.5, 1.5, 1.0, -0.5, -0.5, 0.0, 1.5, 2.5, 3.0]),
    ("Jazz", [2.5, 2.0, 1.0, 1.5, -1.0, -1.0, 0.0, 1.0, 2.0, 2.5]),
    ("Vocals", [-3.0, -2.5, -1.0, 1.0, 3.0, 3.5, 3.0, 1.5, 0.0, -1.0]),
    ("Quiet listening", [6.0, 4.5, 2.0, 0.0, -0.5, 0.0, 0.5, 1.5, 4.0, 5.0]),
];

#[derive(Clone, Debug, PartialEq)]
pub struct FxConfig {
    pub on: bool,
    /// dB, one a frequency of `FREQS`.
    pub bands: [f32; BANDS],
    /// 0..1.
    pub bass: f32,
    pub clarity: f32,
    /// Stereo width: 0 mono, 1 as recorded, 2 twice as wide.
    pub width: f32,
    /// A little of each side in the other ear.
    pub crossfeed: f32,
    /// The voicing for the built-in speakers, only while they play.
    pub speaker: bool,
    /// The curve in the DAC itself, when it has one.
    pub dac: bool,
    /// Songs of Leafy Music overlap by so many seconds.
    pub fade: u32,
}

impl Default for FxConfig {
    fn default() -> Self {
        Self { on: false, bands: [0.0; BANDS], bass: 0.0, clarity: 0.0, width: 1.0, crossfeed: 0.0, speaker: true, dac: false, fade: 0 }
    }
}

impl FxConfig {
    pub const KEYS: &'static [&'static str] = &["on", "bands", "bass", "clarity", "width", "crossfeed", "speaker", "dac", "fade"];

    pub fn read(s: &Section) -> Self {
        let mut c = Self::default();
        for (key, to) in [("on", &mut c.on), ("speaker", &mut c.speaker), ("dac", &mut c.dac)] {
            if let Some(v) = s.get(key).and_then(|v| v.as_bool()) {
                *to = v;
            }
        }
        for (key, most, to) in [("bass", 1.0, &mut c.bass), ("clarity", 1.0, &mut c.clarity), ("width", 2.0, &mut c.width), ("crossfeed", 1.0, &mut c.crossfeed)] {
            if let Some(v) = s.get(key).and_then(|v| v.as_f32()).filter(|v| v.is_finite()) {
                *to = v.clamp(0.0, most);
            }
        }
        if let Some(text) = s.get("bands").and_then(|v| v.as_text()) {
            for (to, v) in c.bands.iter_mut().zip(text.split_whitespace()) {
                *to = v.parse::<f32>().ok().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-MOST, MOST);
            }
        }
        if let Some(v) = s.get("fade").and_then(|v| v.as_u32()) {
            c.fade = v.min(12);
        }
        c
    }

    pub fn write(&self, s: &mut Section) {
        for (key, v) in [("on", self.on), ("speaker", self.speaker), ("dac", self.dac)] {
            s.set(key, Value::Bool(v));
        }
        for (key, v) in [("bass", self.bass), ("clarity", self.clarity), ("width", self.width), ("crossfeed", self.crossfeed)] {
            s.set(key, Value::Num((v as f64 * 100.0).round() / 100.0));
        }
        s.set("bands", Value::Str(self.bands.map(|b| format!("{b:.1}")).join(" ")));
        s.set("fade", Value::Num(self.fade as f64));
    }

    /// The preset the bands are, if one.
    pub fn preset(&self) -> Option<usize> {
        PRESETS.iter().position(|p| p.1.iter().zip(self.bands).all(|(a, b)| (a - b).abs() < 0.05))
    }

    fn bass_db(&self) -> f32 {
        self.bass * 9.0
    }

    fn clarity_db(&self) -> f32 {
        self.clarity * 7.0
    }

    /// What it does to `freq`, in dB (without the headroom).
    pub fn response(&self, freq: f32, speaker: bool) -> f32 {
        let bands: f32 = self.bands.iter().zip(FREQS).map(|(g, f)| peak(freq, f, Q, *g)).sum();
        let mut v = bands + shelf(freq, 100.0, self.bass_db(), true) + shelf(freq, 7000.0, self.clarity_db(), false);
        if speaker {
            v += VOICE.iter().map(|(f, q, g)| peak(freq, *f, *q, *g)).sum::<f32>() + shelf(freq, 9000.0, AIR, false);
        }
        v
    }

    /// Turned down by so much that nothing it raises is cut off.
    pub fn headroom(&self, speaker: bool) -> f32 {
        (0..=60).map(|i| 25.0 * 2f32.powf(i as f32 / 6.2)).map(|f| self.response(f, speaker)).fold(0.0, f32::max)
    }
}

/// The small speakers: less box, more presence.
const VOICE: [(f32, f32, f32); 2] = [(480.0, 1.0, -2.5), (3000.0, 0.9, 2.0)];
const AIR: f32 = 3.0;

const RATE: f32 = 48000.0;

/// A biquad's gain at `freq`, in dB.
fn gain_at(freq: f32, b: [f32; 3], a: [f32; 3]) -> f32 {
    let w = std::f32::consts::TAU * freq.min(RATE * 0.499) / RATE;
    let size = |c: [f32; 3]| {
        let re = c[0] + c[1] * w.cos() + c[2] * (2.0 * w).cos();
        let im = c[1] * w.sin() + c[2] * (2.0 * w).sin();
        (re as f64).powi(2) + (im as f64).powi(2)
    };
    (10.0 * (size(b).max(1e-20) / size(a).max(1e-20)).log10()) as f32
}

fn peak(freq: f32, f: f32, q: f32, gain: f32) -> f32 {
    if gain == 0.0 {
        return 0.0;
    }
    let a = 10f32.powf(gain / 40.0);
    let w = std::f32::consts::TAU * f / RATE;
    let al = w.sin() / (2.0 * q);
    gain_at(freq, [1.0 + al * a, -2.0 * w.cos(), 1.0 - al * a], [1.0 + al / a, -2.0 * w.cos(), 1.0 - al / a])
}

/// Near enough for the picture and the headroom.
fn shelf(freq: f32, f: f32, gain: f32, low: bool) -> f32 {
    let r = if low { freq / f } else { f / freq };
    gain / (1.0 + r.powi(2))
}

/// Every control of the chain that changes: (node:control, value).
pub fn params(c: &FxConfig, speaker: bool, bands_here: bool) -> Vec<(String, f32)> {
    let mut c = c.clone();
    if !bands_here {
        c.bands = [0.0; BANDS];
    }
    let speaker = speaker && c.speaker;
    let feed = c.crossfeed * 0.5;
    let pre = 10f32.powf(-c.headroom(speaker) / 20.0) / (1.0 + feed);
    let on = speaker as u8 as f32;
    let mut out = Vec::new();
    for (i, s) in ["l", "r"].into_iter().enumerate() {
        out.push((format!("pre_{s}:Mult"), pre));
        out.extend(c.bands.iter().enumerate().map(|(b, g)| (format!("e{b}_{s}:Gain"), *g)));
        out.push((format!("bass_{s}:Gain"), c.bass_db()));
        out.push((format!("air_{s}:Gain"), c.clarity_db()));
        out.push((format!("way_{s}:Gain 1"), 1.0 - on));
        out.push((format!("way_{s}:Gain 2"), on));
        out.push((format!("way_{s}:Gain 3"), on * 0.9));
        // Mid and side in one step: what is alike stays as loud.
        let (own, other) = ((1.0 + c.width) * 0.5, (1.0 - c.width) * 0.5);
        out.push((format!("wide_{s}:Gain 1"), if i == 0 { own } else { other }));
        out.push((format!("wide_{s}:Gain 2"), if i == 0 { other } else { own }));
        out.push((format!("out_{s}:Gain 2"), feed));
    }
    out
}

/// The `pipewire -c` file.
pub fn chain(c: &FxConfig, speaker: bool, bands_here: bool) -> String {
    let now = params(c, speaker, bands_here);
    let mut nodes = String::new();
    let mut links = String::new();
    let mut node = |name: String, label: &str, config: &str, fixed: &[(&str, f32)]| {
        let own = now.iter().filter_map(|(k, v)| Some((k.strip_prefix(&name)?.strip_prefix(':')?, *v)));
        let control: Vec<String> = fixed.iter().copied().chain(own).map(|(k, v)| format!("\"{k}\" = {v:.5}")).collect();
        let _ = writeln!(nodes, "{{ type = builtin name = {name} label = {label} {config} control = {{ {} }} }}", control.join(" "));
    };
    let mut link = |from: String, to: String| {
        let from = if from.contains(':') { from } else { from + ":Out" };
        let to = if to.contains(':') { to } else { to + ":In" };
        let _ = writeln!(links, "{{ output = \"{from}\" input = \"{to}\" }}");
    };
    for (s, o) in [("l", "r"), ("r", "l")] {
        node(format!("pre_{s}"), "linear", "", &[("Add", 0.0)]);
        let mut last = format!("pre_{s}");
        let mut next = |name: String| {
            link(std::mem::replace(&mut last, name.clone()), name);
        };
        for (b, f) in FREQS.iter().enumerate() {
            node(format!("e{b}_{s}"), "bq_peaking", "", &[("Freq", *f), ("Q", Q)]);
            next(format!("e{b}_{s}"));
        }
        node(format!("bass_{s}"), "bq_lowshelf", "", &[("Freq", 100.0), ("Q", 0.7)]);
        next(format!("bass_{s}"));
        node(format!("air_{s}"), "bq_highshelf", "", &[("Freq", 7000.0), ("Q", 0.7)]);
        next(format!("air_{s}"));
        // The speakers' way: nothing they cannot move, less box, more words…
        node(format!("hp_{s}"), "bq_highpass", "", &[("Freq", 120.0), ("Q", 0.7)]);
        next(format!("hp_{s}"));
        for (i, (f, q, g)) in VOICE.iter().enumerate() {
            node(format!("v{i}_{s}"), "bq_peaking", "", &[("Freq", *f), ("Q", *q), ("Gain", *g)]);
            next(format!("v{i}_{s}"));
        }
        node(format!("va_{s}"), "bq_highshelf", "", &[("Freq", 9000.0), ("Q", 0.7), ("Gain", AIR)]);
        next(format!("va_{s}"));
        // …and the bass they cannot play as its overtones: the ear adds the
        // missing note itself.
        node(format!("lp_{s}"), "bq_lowpass", "", &[("Freq", 130.0), ("Q", 0.7)]);
        node(format!("drive_{s}"), "linear", "", &[("Mult", 3.0), ("Add", 0.0)]);
        node(format!("cut_{s}"), "clamp", "", &[("Min", -0.3), ("Max", 0.3)]);
        node(format!("over_{s}"), "bq_bandpass", "", &[("Freq", 280.0), ("Q", 0.7)]);
        node(format!("way_{s}"), "mixer", "", &[]);
        node(format!("wide_{s}"), "mixer", "", &[]);
        node(format!("ear_{s}"), "bq_lowpass", "", &[("Freq", 700.0), ("Q", 0.5)]);
        node(format!("late_{s}"), "delay", "config = { \"max-delay\" = 0.01 }", &[("Delay (s)", 0.0003)]);
        node(format!("out_{s}"), "mixer", "", &[("Gain 1", 1.0)]);
        node(format!("end_{s}"), "clamp", "", &[("Min", -1.0), ("Max", 1.0)]);
        link(format!("air_{s}"), format!("lp_{s}"));
        link(format!("lp_{s}"), format!("drive_{s}"));
        link(format!("drive_{s}"), format!("cut_{s}"));
        link(format!("cut_{s}"), format!("over_{s}"));
        link(format!("air_{s}"), format!("way_{s}:In 1"));
        link(format!("va_{s}"), format!("way_{s}:In 2"));
        link(format!("over_{s}"), format!("way_{s}:In 3"));
        link("way_l".into(), format!("wide_{s}:In 1"));
        link("way_r".into(), format!("wide_{s}:In 2"));
        link(format!("wide_{o}"), format!("ear_{s}"));
        link(format!("ear_{s}"), format!("late_{s}"));
        link(format!("wide_{s}"), format!("out_{s}:In 1"));
        link(format!("late_{s}"), format!("out_{s}:In 2"));
        link(format!("out_{s}"), format!("end_{s}"));
    }
    format!(
        r#"context.properties = {{ log.level = 1 }}
context.spa-libs = {{ audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }}
context.modules = [
{{ name = libpipewire-module-rt args = {{ nice.level = -11 }} flags = [ ifexists nofail ] }}
{{ name = libpipewire-module-protocol-native }}
{{ name = libpipewire-module-client-node }}
{{ name = libpipewire-module-adapter }}
{{ name = libpipewire-module-filter-chain args = {{
node.description = "Leafy sound effects"
media.name = "Leafy sound effects"
audio.channels = 2
audio.position = [ FL FR ]
filter.graph = {{
nodes = [
{nodes}]
links = [
{links}]
inputs = [ "pre_l:In" "pre_r:In" ]
outputs = [ "end_l:Out" "end_r:Out" ]
}}
capture.props = {{ node.name = "{NODE}" media.class = Audio/Sink filter.smart = true filter.smart.name = "leafy-fx" }}
playback.props = {{ node.name = "{NODE}_out" node.passive = true }}
}} }}
]
"#
    )
}

pub const NODE: &str = "leafy_fx";

/// What `pw-cli set-param … Props` takes.
fn props(params: &[(String, f32)]) -> String {
    let all: Vec<String> = params.iter().map(|(k, v)| format!("\"{k}\" {v:.5}")).collect();
    format!("{{ params = [ {} ] }}", all.join(" "))
}

/// Where the sound goes: the default output and whether it is the machine's
/// own speakers. `list` is what `pactl list sinks` says.
pub fn is_speaker(list: &str, sink: &str) -> bool {
    list.split("\n\n")
        .find(|b| b.lines().any(|l| l.trim().strip_prefix("Name: ") == Some(sink)))
        .and_then(|b| b.lines().find_map(|l| l.trim().strip_prefix("Active Port: ")))
        .is_some_and(|p| p.to_lowercase().contains("speaker") && !sink.contains(".usb-") && !sink.starts_with("bluez"))
}

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Only in a real session.
pub fn allow() {
    ALLOWED.store(true, Ordering::Relaxed);
}

enum Msg {
    Config(FxConfig),
    /// The outputs changed.
    Output,
}

/// Keeps the sound as the config says, on its own thread.
#[derive(Default)]
pub struct Engine {
    was: Option<FxConfig>,
    tx: Option<Sender<Msg>>,
}

impl Engine {
    /// Cheap when nothing changed.
    pub fn sync(&mut self, c: &FxConfig) {
        if self.was.as_ref() == Some(c) || !ALLOWED.load(Ordering::Relaxed) {
            return;
        }
        self.was = Some(c.clone());
        if self.tx.is_none() {
            if !c.on {
                return;
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let back = tx.clone();
            let _ = std::thread::Builder::new().name("leafy-fx".into()).spawn(move || run(rx, back));
            self.tx = Some(tx);
        }
        if let Some(tx) = &self.tx {
            let _ = tx.send(Msg::Config(c.clone()));
        }
    }
}

fn ask(args: &[&str]) -> String {
    crate::proc::run_capture(Command::new("pactl").args(args).env("LC_ALL", "C"), Duration::from_secs(2)).unwrap_or_default()
}

fn stop(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn run(rx: Receiver<Msg>, back: Sender<Msg>) {
    let mut cfg = FxConfig::default();
    let mut child: Option<Child> = None;
    let mut dac = crate::dacq::Keeper::default();
    let mut sent = Vec::new();
    let mut listening: Option<Arc<AtomicBool>> = None;
    let mut failed = 0;
    while let Ok(first) = rx.recv() {
        // A held slider or volume key sends many: the last one counts.
        let mut quiet = if matches!(first, Msg::Config(_)) { 25 } else { 250 };
        let mut msg = Some(first);
        while let Some(m) = msg {
            if let Msg::Config(c) = m {
                (cfg, quiet, failed) = (c, 25, 0);
            }
            msg = rx.recv_timeout(Duration::from_millis(quiet)).ok();
            if matches!(msg, Some(Msg::Config(_))) && child.is_some() {
                // Heard while it is being dragged.
                if let Some(Msg::Config(c)) = msg.take() {
                    cfg = c;
                }
            }
        }
        if !cfg.on {
            stop(&mut child);
            sent.clear();
            dac.off();
            if let Some(l) = listening.take() {
                l.store(false, Ordering::Relaxed);
            }
            continue;
        }
        if listening.is_none() {
            let on = Arc::new(AtomicBool::new(true));
            listening = Some(on.clone());
            let back = back.clone();
            let _ = std::thread::Builder::new().name("leafy-fx-out".into()).spawn(move || listen(on, back));
        }
        let in_dac = cfg.dac && dac.on(&cfg.bands, cfg.headroom(false));
        if !cfg.dac {
            dac.off();
        }
        let sink = ask(&["get-default-sink"]).trim().to_string();
        let speaker = is_speaker(&ask(&["list", "sinks"]), &sink);
        // Not twice.
        let here = !(in_dac && crate::dacq::is_it(&sink));
        let want = params(&cfg, speaker, here);
        if child.as_mut().is_some_and(|c| c.try_wait().is_ok_and(|s| s.is_some())) {
            child = None;
            failed += 1;
        }
        if child.is_none() && failed < 3 {
            let file = crate::paths::runtime_dir().join("leafy-fx.conf");
            if std::fs::write(&file, chain(&cfg, speaker, here)).is_ok() {
                let mut cmd = Command::new("pipewire");
                cmd.arg("-c").arg(&file).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
                crate::proc::die_with_parent(&mut cmd);
                child = cmd.spawn().ok();
                sent = want;
            }
        } else if sent != want {
            let changed: Vec<_> = want.iter().filter(|p| !sent.contains(p)).cloned().collect();
            let done = Command::new("pw-cli").args(["set-param", NODE, "Props", &props(&changed)]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
            if done.is_ok_and(|s| s.success()) {
                sent = want;
            }
        }
    }
    stop(&mut child);
}

/// Headphones in and out, another output, a DAC plugged in.
fn listen(on: Arc<AtomicBool>, tx: Sender<Msg>) {
    while on.load(Ordering::Relaxed) {
        let keep = |l: &str| l.contains(" on sink #") || l.contains(" on server") || l.contains(" on card #");
        let Some(lines) = crate::proc::follow_lines(Command::new("pactl").arg("subscribe").env("LC_ALL", "C"), keep) else { return };
        loop {
            match lines.recv_timeout(Duration::from_secs(20)) {
                Ok(_) if tx.send(Msg::Output).is_err() => return,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
            if !on.load(Ordering::Relaxed) {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_is_what_was_asked_and_never_too_loud() {
        let mut c = FxConfig { on: true, ..Default::default() };
        assert_eq!((c.headroom(false), c.preset()), (0.0, Some(0)));
        c.bands[5] = 6.0;
        assert!((c.response(1000.0, false) - 6.0).abs() < 0.1);
        assert!(c.response(60.0, false).abs() < 0.3);
        let pre = params(&c, false, true).iter().find(|p| p.0 == "pre_l:Mult").unwrap().1;
        assert!((20.0 * pre.log10() + c.headroom(false)).abs() < 0.01 && c.headroom(false) > 5.5);
        // In the DAC: nothing of it here.
        assert!(params(&c, false, false).iter().all(|p| !p.0.starts_with('e') || p.1 == 0.0));
    }

    #[test]
    fn it_is_read_back_as_written() {
        let c = FxConfig { on: true, bands: PRESETS[2].1, bass: 0.25, width: 1.4, dac: true, fade: 5, ..Default::default() };
        let mut cfg = crate::config::Config::default();
        cfg.fx = c.clone();
        let back = crate::config::Config::from_doc(&crate::config::Doc::parse(&cfg.to_text()).unwrap());
        assert_eq!(back.fx, c);
        assert_eq!(back.fx.preset(), Some(2));
    }

    /// The chain as a file, to try by hand: `LEAFY_FX_OUT=file`.
    #[test]
    #[ignore]
    fn write_it() {
        let Ok(to) = std::env::var("LEAFY_FX_OUT") else { return };
        let mut c = FxConfig { on: true, ..Default::default() };
        std::fs::write(&to, chain(&c, false, true)).unwrap();
        c.bands[5] = 6.0;
        std::fs::write(to.clone() + ".eq", props(&params(&c, false, true))).unwrap();
        (c.bands[5], c.width) = (0.0, 2.0);
        std::fs::write(to.clone() + ".wide", props(&params(&c, false, true))).unwrap();
        c.width = 1.0;
        std::fs::write(to + ".speaker", props(&params(&c, true, true))).unwrap();
    }

    #[test]
    fn only_the_own_speakers_are_speakers() {
        let list = "Sink #1\n\tName: alsa_output.pci-0.stereo\n\tPorts:\n\t\tanalog-output-speaker: Speakers\n\tActive Port: analog-output-speaker\n\nSink #2\n\tName: alsa_output.usb-X\n\tActive Port: analog-output\n";
        assert!(is_speaker(list, "alsa_output.pci-0.stereo") && !is_speaker(list, "alsa_output.usb-X") && !is_speaker(list, "none"));
        assert!(!is_speaker(&list.replace("Port: analog-output-speaker", "Port: analog-output-headphones"), "alsa_output.pci-0.stereo"));
    }

    #[test]
    fn every_link_joins_nodes_that_are_there() {
        let text = chain(&FxConfig::default(), true, true);
        let names: Vec<&str> = text.lines().filter_map(|l| l.split("name = ").nth(1)?.split(' ').next()).collect();
        for l in text.lines().filter(|l| l.starts_with("{ output")) {
            for end in l.split('"').skip(1).step_by(2) {
                assert!(names.contains(&end.split(':').next().unwrap()), "{l}");
            }
        }
        for (k, _) in params(&FxConfig::default(), true, true) {
            assert!(names.contains(&k.split(':').next().unwrap()), "{k}");
        }
    }
}
