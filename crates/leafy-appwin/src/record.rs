//! The recorder and streamer, after OBS: scenes of sources (screens, cameras,
//! pictures, texts, colours) moved about on the picture itself, the
//! computer's sound and the microphone, recording, a stream and "save the
//! last moments". The work is done in `cast`; `leafy-app record VERB`
//! drives the open window from anywhere (a keyboard shortcut).

use crate::app::{sym, App, Cursor, Cx, Ev, Ui, BTN_LEFT};
use crate::cast::{self, Encoder, Engine, Item, Kind, Making, Output, Scene, Show, Target, INKS};
use crate::grab::{self, Pic, Screen};
use crate::kit::{self, Browse, Browsed, Hits, Line, Scroll, PICTURES};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Corners;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

const RED: Color = Color::rgb(255, 69, 58);
const SIZES: [(&str, usize); 6] = [("Like the screen", 0), ("1080p", 1), ("720p", 2), ("1440p", 3), ("Every pixel", 4), ("1080×1920", 5)];
const RATES: [u32; 4] = [24, 30, 50, 60];
/// (name, quality number)
const QUALITIES: [(&str, u32); 3] = [("Small file", 29), ("Good", 24), ("Best", 19)];
const REPLAYS: [u32; 4] = [15, 30, 60, 120];
const RATES_KBIT: [u32; 5] = [2500, 4000, 6000, 8000, 12000];
const SERVERS: [(&str, &str); 3] = [("Twitch", "rtmp://live.twitch.tv/app"), ("YouTube", "rtmp://a.rtmp.youtube.com/live2"), ("Kick", "rtmps://fa723fc1b171.global-contribute.live-video.net/app")];
const INK_NAMES: [&str; 8] = ["White", "Black", "Yellow", "Red", "Green", "Blue", "Pink", "Violet"];

#[derive(Clone, Debug, PartialEq)]
struct Prefs {
    size: usize,
    fps: usize,
    quality: usize,
    mp4: bool,
    hevc: bool,
    replay: usize,
    kbit: usize,
    server: String,
    key: String,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { size: 0, fps: 1, quality: 1, mp4: false, hevc: false, replay: 1, kbit: 2, server: String::new(), key: String::new() }
    }
}

/// What a slider changes on the picked source.
#[derive(Clone, Copy, PartialEq, Debug)]
enum P {
    Opacity,
    Round,
    CropL,
    CropT,
    CropR,
    CropB,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Scene(usize),
    SceneAdd,
    SceneDel,
    Pick(usize),
    Eye(usize),
    Up,
    Down,
    Del,
    Adding,
    AddScreen(usize),
    AddCamera(usize),
    AddPicture,
    AddText,
    AddFill,
    Handle(usize),
    View,
    Slide(P),
    Mirror,
    Key,
    Fill,
    Center,
    Ink(usize),
    Channel(usize),
    Gain(usize),
    Gate,
    Rec,
    Pause,
    Stream,
    Replay,
    Save,
    Shot,
    Size(usize),
    Rate(usize),
    Quality(usize),
    Mp4(bool),
    Hevc,
    Cursor,
    Length(usize),
    Kbit(usize),
    Server(usize),
    Folder,
    Tab(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// Grip in canvas parts, and whether it moved yet.
    Move(f32, f32),
    /// Handle, the rect and crop it began with.
    Size(usize, [f32; 4], [f32; 4]),
    Slide(P),
    Gain(usize),
}

pub struct Recorder {
    mine: leafy_core::appset::Mine,
    engine: Engine,
    show: Show,
    prefs: Prefs,
    screens: Vec<Screen>,
    cameras: Vec<String>,
    encoder: Option<Encoder>,
    hevc_ok: bool,
    finding: Option<Receiver<(Encoder, bool)>>,
    loading: Vec<Receiver<(String, Option<Pic>)>>,
    rec: Option<Output>,
    stream: Option<Output>,
    replay: Option<Output>,
    saving: Option<Receiver<Result<PathBuf, String>>>,
    replay_dir: PathBuf,
    picked: Option<usize>,
    adding: bool,
    tab: usize,
    name: Line,
    server: Line,
    key: Line,
    browse: Option<Browse>,
    hits: Hits<Hit>,
    drag: Option<Drag>,
    /// Lines the dragged source stuck to.
    guides: Vec<(bool, f32)>,
    /// The picture in the window.
    view: Rect,
    view_no: u64,
    shown: Option<Arc<leafy_render::png::Image>>,
    levels: [f32; 2],
    asked: Option<Instant>,
    hidden: bool,
    second: u64,
    note: Option<(String, Instant)>,
    unsaved: Option<Instant>,
    list: Scroll,
    panel: Scroll,
    remote: Option<std::os::unix::net::UnixListener>,
    begin: Option<Instant>,
}

fn prefs_file() -> PathBuf {
    leafy_core::paths::data_dir().join("recorder.json")
}
fn key_file() -> PathBuf {
    leafy_core::paths::data_dir().join("stream-key")
}
fn socket() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from).join("leafy-record.sock")
}
fn folder() -> PathBuf {
    leafy_core::paths::home().join("Videos/Recordings")
}

/// Say `verb` to the open recorder; `false`: there is none.
pub fn tell(verb: &str) -> bool {
    use std::io::Write;
    std::os::unix::net::UnixStream::connect(socket()).is_ok_and(|mut s| writeln!(s, "{verb}").is_ok())
}

fn stamp() -> String {
    // The local time, as the screenshots' names have it.
    kit::capture(std::process::Command::new("date").arg("+%Y-%m-%d %H-%M-%S"), 2).map(|s| s.trim().to_string()).unwrap_or_else(|| "film".into())
}

/// The largest `w`:`h` in the middle of a `cw`:`ch` canvas, in its parts.
fn fitted(w: f32, h: f32, cw: f32, ch: f32, most: f32) -> [f32; 4] {
    let k = (cw / w).min(ch / h) * most;
    let (w, h) = (w * k / cw, h * k / ch);
    [(1.0 - w) * 0.5, (1.0 - h) * 0.5, w, h]
}

fn canvas_size(choice: usize, screen: Option<&Screen>) -> (usize, usize) {
    let (w, h) = screen.map_or((1920, 1080), |s| (s.w as usize, s.h as usize));
    let even = |v: usize| (v & !1).max(2);
    match choice {
        1 => (1920, 1080),
        2 => (1280, 720),
        3 => (2560, 1440),
        4 => (even(w), even(h)),
        5 => (1080, 1920),
        // The short side at most 1080.
        _ => {
            let k = (1080.0 / w.min(h) as f32).min(1.0);
            (even((w as f32 * k).round() as usize), even((h as f32 * k).round() as usize))
        }
    }
}

fn four(v: [f32; 4]) -> J {
    J::Arr(v.iter().map(|x| J::Num((*x as f64 * 10000.0).round() / 10000.0)).collect())
}

fn show_json(show: &Show, prefs: &Prefs, sound: &[cast::Channel; 2]) -> String {
    let scenes = show.scenes.iter().map(|sc| {
        let items = sc.items.iter().map(|i| {
            let (kind, what, ink) = match &i.kind {
                Kind::Screen(s) => ("screen", s.clone(), 0),
                Kind::Camera(s) => ("camera", s.clone(), 0),
                Kind::Picture(p) => ("picture", p.display().to_string(), 0),
                Kind::Text { text, ink } => ("text", text.clone(), *ink),
                Kind::Fill(ink) => ("fill", String::new(), *ink),
            };
            J::obj_from([
                ("kind", J::s(kind)),
                ("what", J::s(what)),
                ("ink", J::Num(ink as f64)),
                ("name", J::s(i.name.clone())),
                ("at", four(i.at)),
                ("crop", four(i.crop)),
                ("shown", J::Bool(i.shown)),
                ("opacity", J::Num(i.opacity as f64)),
                ("mirror", J::Bool(i.mirror)),
                ("round", J::Num(i.round as f64)),
                ("key", J::Bool(i.key)),
            ])
        });
        J::obj_from([("name", J::s(sc.name.clone())), ("items", J::Arr(items.collect()))])
    });
    let sound = sound.iter().map(|c| J::obj_from([("on", J::Bool(c.on.load(Ordering::Relaxed))), ("gain", J::Num(c.gain() as f64)), ("gate", J::Bool(c.gate.load(Ordering::Relaxed)))]));
    J::obj_from([
        ("scenes", J::Arr(scenes.collect())),
        ("now", J::Num(show.now as f64)),
        ("cursor", J::Bool(show.cursor)),
        ("sound", J::Arr(sound.collect())),
        ("size", J::Num(prefs.size as f64)),
        ("fps", J::Num(prefs.fps as f64)),
        ("quality", J::Num(prefs.quality as f64)),
        ("mp4", J::Bool(prefs.mp4)),
        ("hevc", J::Bool(prefs.hevc)),
        ("replay", J::Num(prefs.replay as f64)),
        ("kbit", J::Num(prefs.kbit as f64)),
        ("server", J::s(prefs.server.clone())),
    ])
    .to_json()
}

/// Scenes, the one shown, the cursor, the settings, and on/gain/gate of the
/// two sounds.
type Kept = (Vec<Scene>, usize, bool, Prefs, Vec<(bool, f32, bool)>);

fn read_json(text: &str) -> Option<Kept> {
    let j = json::parse(text)?;
    let n = |j: &J, k: &str, most: usize| (j.get(k).and_then(J::num).unwrap_or(0.0).max(0.0) as usize).min(most);
    let yes = |j: &J, k: &str| j.get(k).and_then(J::bool).unwrap_or(false);
    let text = |j: &J, k: &str| j.get(k).and_then(J::str).unwrap_or("").to_string();
    let quad = |j: &J, k: &str, d: [f32; 4]| -> [f32; 4] {
        let v: Vec<f32> = j.get(k).and_then(J::arr).into_iter().flatten().filter_map(J::as_f32).filter(|v| v.is_finite()).map(|v| v.clamp(-4.0, 4.0)).collect();
        v.try_into().unwrap_or(d)
    };
    let mut scenes = Vec::new();
    for sc in j.get("scenes")?.arr()? {
        let mut items = Vec::new();
        for i in sc.get("items").and_then(J::arr).into_iter().flatten() {
            let what = text(i, "what");
            let kind = match i.get("kind").and_then(J::str) {
                Some("screen") => Kind::Screen(what),
                Some("camera") => Kind::Camera(what),
                Some("picture") => Kind::Picture(what.into()),
                Some("text") => Kind::Text { text: what, ink: n(i, "ink", INKS.len() - 1) },
                Some("fill") => Kind::Fill(n(i, "ink", INKS.len() - 1)),
                _ => continue,
            };
            let mut it = Item::new(kind, &text(i, "name"), quad(i, "at", [0.0, 0.0, 1.0, 1.0]));
            it.crop = quad(i, "crop", it.crop);
            it.crop[2] = it.crop[2].clamp(0.02, 1.0);
            it.crop[3] = it.crop[3].clamp(0.02, 1.0);
            it.shown = yes(i, "shown");
            it.opacity = i.get("opacity").and_then(J::as_f32).unwrap_or(1.0).clamp(0.0, 1.0);
            it.mirror = yes(i, "mirror");
            it.round = i.get("round").and_then(J::as_f32).unwrap_or(0.0).clamp(0.0, 1.0);
            it.key = yes(i, "key");
            items.push(it);
        }
        scenes.push(Scene { name: text(sc, "name"), items });
    }
    if scenes.is_empty() {
        return None;
    }
    let sound = j.get("sound").and_then(J::arr).into_iter().flatten().map(|c| (yes(c, "on"), c.get("gain").and_then(J::as_f32).unwrap_or(1.0).clamp(0.0, 2.0), yes(c, "gate"))).collect();
    let prefs = Prefs {
        size: n(&j, "size", SIZES.len() - 1),
        fps: n(&j, "fps", RATES.len() - 1),
        quality: n(&j, "quality", QUALITIES.len() - 1),
        mp4: yes(&j, "mp4"),
        hevc: yes(&j, "hevc"),
        replay: n(&j, "replay", REPLAYS.len() - 1),
        kbit: n(&j, "kbit", RATES_KBIT.len() - 1),
        server: text(&j, "server"),
        key: String::new(),
    };
    let now = n(&j, "now", scenes.len() - 1);
    Some((scenes, now, yes(&j, "cursor"), prefs, sound))
}

impl Recorder {
    /// `verb`: what to do as soon as it is open (`start`, `replay`…).
    pub fn new(verb: Option<&str>) -> Recorder {
        // The names of the first scenes are kept: in the language set.
        if let Ok(c) = leafy_core::config::Config::load(&leafy_core::paths::config_file()) {
            leafy_core::i18n::set(leafy_core::i18n::resolve(&c.theme.language));
        }
        let screens = grab::screens();
        let kept = std::fs::read_to_string(prefs_file()).ok().and_then(|t| read_json(&t));
        let mut show = Show { cursor: true, ..Default::default() };
        let mut prefs = Prefs::default();
        let mut sound = Vec::new();
        match kept {
            Some((scenes, now, cursor, p, s)) => (show.scenes, show.now, show.cursor, prefs, sound) = (scenes, now, cursor, p, s),
            None => {
                let size = canvas_size(0, screens.first());
                let items = screens
                    .first()
                    .map(|s| Item::new(Kind::Screen(s.name.clone()), t("Screen"), fitted(s.w as f32, s.h as f32, size.0 as f32, size.1 as f32, 1.0)))
                    .into_iter()
                    .collect();
                show.scenes = vec![Scene { name: format!("{} 1", t("Scene")), items }];
            }
        }
        let mine = crate::kit::mine();
        prefs.size = mine.index("record_size");
        prefs.fps = mine.index("record_fps");
        prefs.quality = mine.index("record_quality");
        prefs.mp4 = mine.index("record_file") == 1;
        prefs.hevc = mine.on("record_hevc");
        prefs.replay = mine.index("record_replay");
        prefs.key = std::fs::read_to_string(key_file()).unwrap_or_default().trim().to_string();
        show.size = canvas_size(prefs.size, screens.first());
        show.fps = RATES[prefs.fps];
        let engine = Engine::start(show.clone());
        for (c, (on, gain, gate)) in engine.0.sound.iter().zip(sound) {
            c.on.store(on, Ordering::Relaxed);
            c.gain.store(gain.to_bits(), Ordering::Relaxed);
            c.gate.store(gate, Ordering::Relaxed);
        }
        // The address may be left over from a recorder that crashed.
        if !tell("") {
            let _ = std::fs::remove_file(socket());
        }
        let remote = std::os::unix::net::UnixListener::bind(socket()).ok().filter(|l| l.set_nonblocking(true).is_ok());
        let mut r = Recorder {
            engine,
            screens,
            cameras: cast::cameras(),
            encoder: None,
            hevc_ok: false,
            finding: Some(kit::background(|| {
                let e = Encoder::find();
                (e, e.works(true))
            })),
            loading: Vec::new(),
            rec: None,
            stream: None,
            replay: None,
            saving: None,
            replay_dir: leafy_core::paths::cache_dir().join(format!("replay-{}", std::process::id())),
            picked: None,
            adding: false,
            tab: 0,
            name: Line::new("", "Name", glyph::PENCIL),
            server: Line::new(&prefs.server, "rtmp://…", glyph::MONITOR),
            key: Line::new(&prefs.key, "Stream key", glyph::PUSH_PIN),
            browse: None,
            hits: Hits::new(),
            drag: None,
            guides: Vec::new(),
            view: Rect::default(),
            view_no: 0,
            shown: None,
            levels: [0.0; 2],
            asked: None,
            hidden: false,
            second: 0,
            note: None,
            unsaved: None,
            list: Scroll::default(),
            panel: Scroll::default(),
            remote,
            begin: None,
            show,
            prefs,
            mine,
        };
        if r.screens.is_empty() {
            r.say(t("This session does not let its screen be recorded"));
        }
        r.load_pictures();
        r.pick(None);
        match verb {
            Some("start" | "toggle") => r.begin = Some(Instant::now()),
            Some(v @ ("replay" | "stream")) => r.obey(v),
            _ => {}
        }
        r
    }

    fn say(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    fn scene(&self) -> &Scene {
        &self.show.scenes[self.show.now]
    }

    fn item(&mut self) -> Option<&mut Item> {
        let i = self.picked?;
        self.show.scenes[self.show.now].items.get_mut(i)
    }

    /// The scenes changed: the engine gets them, and later the disk.
    fn touch(&mut self) {
        self.show.size = canvas_size(self.prefs.size, self.screens.first());
        self.show.fps = RATES[self.prefs.fps];
        *self.engine.0.show.lock().unwrap_or_else(|e| e.into_inner()) = self.show.clone();
        self.engine.0.touch();
        self.unsaved = Some(Instant::now());
    }

    fn keep(&mut self) {
        self.unsaved = None;
        let _ = std::fs::create_dir_all(leafy_core::paths::data_dir());
        let _ = leafy_core::fsio::save(&prefs_file(), show_json(&self.show, &self.prefs, &self.engine.0.sound).as_bytes());
        // The key opens the channel to anybody: a file only its owner reads.
        let file = key_file();
        if self.prefs.key.is_empty() {
            let _ = std::fs::remove_file(file);
        } else {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file) {
                let _ = f.write_all(self.prefs.key.as_bytes());
            }
        }
    }

    fn load_pictures(&mut self) {
        let wanted: Vec<PathBuf> = self
            .show
            .scenes
            .iter()
            .flat_map(|s| &s.items)
            .filter_map(|i| match &i.kind {
                Kind::Picture(p) if !self.show.stills.contains_key(&cast::still_key(&i.kind)?) => Some(p.clone()),
                _ => None,
            })
            .collect();
        for p in wanted {
            self.loading.push(kit::background(move || {
                let key = cast::still_key(&Kind::Picture(p.clone())).unwrap_or_default();
                let img = leafy_render::png::load_image(&p).or_else(|| cut_frame(&p));
                (key, img.map(|i| Pic::from_image(&i)))
            }));
        }
    }

    fn add(&mut self, kind: Kind, name: &str, w: f32, h: f32, most: f32) {
        let (cw, ch) = self.show.size;
        let items = &mut self.show.scenes[self.show.now].items;
        items.push(Item::new(kind, name, fitted(w, h, cw as f32, ch as f32, most)));
        let last = items.len() - 1;
        self.adding = false;
        self.pick(Some(last));
        self.load_pictures();
        self.touch();
    }

    fn pick(&mut self, i: Option<usize>) {
        self.picked = i;
        let text = match self.item().map(|i| i.clone()) {
            Some(Item { kind: Kind::Text { text, .. }, .. }) => text,
            Some(i) => i.name,
            None => self.scene().name.clone(),
        };
        self.name = Line::new(&text, "Name", glyph::PENCIL);
        self.panel.at = 0.0;
    }

    fn switch(&mut self, to: usize) {
        if to < self.show.scenes.len() && to != self.show.now {
            self.show.was = Some((self.show.now, Instant::now()));
            self.show.now = to;
            self.pick(None);
            self.touch();
        }
    }

    /// The picked source's own width : height, in pixels of its picture.
    fn natural(&self, it: &Item) -> (f32, f32) {
        let (w, h) = match &it.kind {
            Kind::Screen(n) => self.screens.iter().find(|s| s.name == *n).map_or((16.0, 9.0), |s| (s.w as f32, s.h as f32)),
            Kind::Camera(_) => (16.0, 9.0),
            Kind::Fill(_) => (it.at[2] * self.show.size.0 as f32, it.at[3] * self.show.size.1 as f32),
            k => cast::still_key(k).and_then(|k| self.show.stills.get(&k)).map_or((1.0, 1.0), |p| (p.w as f32, p.h as f32)),
        };
        ((w * it.crop[2]).max(1.0), (h * it.crop[3]).max(1.0))
    }

    fn making(&self) -> Making {
        Making { size: self.show.size, fps: self.show.fps, encoder: self.encoder.unwrap_or(Encoder::Cpu), hevc: self.prefs.hevc && self.hevc_ok, quality: QUALITIES[self.prefs.quality].1 }
    }

    fn start(&mut self, target: Target) -> Option<Output> {
        match Output::start(&self.engine, self.making(), target) {
            Ok(o) => Some(o),
            Err(e) => {
                self.say(format!("ffmpeg: {e}"));
                None
            }
        }
    }

    /// The bar's red dot.
    fn tell_shell(&self) {
        let word = match (&self.rec, &self.stream) {
            (None, None) => "off",
            (Some(r), None) if r.paused() => "paused",
            _ => "on",
        };
        std::thread::spawn(move || crate::app::session_request(&format!("recording {word}")));
    }

    fn obey(&mut self, verb: &str) {
        let (word, rest) = verb.split_once(' ').unwrap_or((verb, ""));
        match word {
            "start" if self.rec.is_none() => self.act(Hit::Rec),
            "stop" if self.rec.is_some() => self.act(Hit::Rec),
            "toggle" => self.act(Hit::Rec),
            "pause" => self.act(Hit::Pause),
            "stream" => self.act(Hit::Stream),
            "replay" => self.act(Hit::Replay),
            "save" => self.act(Hit::Save),
            "shot" => self.act(Hit::Shot),
            "mic" => self.act(Hit::Channel(1)),
            "scene" => {
                let n = rest.trim().parse::<usize>().ok().map(|n| n.wrapping_sub(1)).or_else(|| self.show.scenes.iter().position(|s| s.name.eq_ignore_ascii_case(rest.trim())));
                if let Some(n) = n {
                    self.switch(n);
                }
            }
            _ => {}
        }
    }

    fn act(&mut self, h: Hit) {
        let busy = self.rec.is_some() || self.stream.is_some() || self.replay.is_some();
        match h {
            Hit::Size(_) | Hit::Rate(_) if busy => return self.say(t("Stop recording first")),
            Hit::Scene(i) if i == self.show.now => self.pick(None),
            Hit::Scene(i) => self.switch(i),
            Hit::SceneAdd => {
                let n = self.show.scenes.len() + 1;
                self.show.scenes.push(Scene { name: format!("{} {n}", t("Scene")), items: Vec::new() });
                self.switch(n - 1);
                self.adding = true;
            }
            Hit::SceneDel if self.show.scenes.len() > 1 => {
                self.show.scenes.remove(self.show.now);
                self.show.now = self.show.now.min(self.show.scenes.len() - 1);
                self.show.was = None;
                self.pick(None);
            }
            Hit::Pick(i) => self.pick(Some(i)),
            Hit::Eye(i) => {
                if let Some(it) = self.show.scenes[self.show.now].items.get_mut(i) {
                    it.shown = !it.shown;
                }
            }
            Hit::Up | Hit::Down => {
                if let Some(i) = self.picked {
                    let items = &mut self.show.scenes[self.show.now].items;
                    let j = if h == Hit::Up { i + 1 } else { i.wrapping_sub(1) };
                    if j < items.len() {
                        items.swap(i, j);
                        self.picked = Some(j);
                    }
                }
            }
            Hit::Del => {
                if let Some(i) = self.picked.filter(|i| *i < self.scene().items.len()) {
                    self.show.scenes[self.show.now].items.remove(i);
                    self.pick(None);
                }
            }
            Hit::Adding => {
                self.adding = !self.adding;
                if self.adding {
                    self.cameras = cast::cameras();
                    let now = grab::screens();
                    if !now.is_empty() {
                        self.screens = now;
                    }
                }
                return;
            }
            Hit::AddScreen(i) => {
                if let Some(s) = self.screens.get(i).cloned() {
                    self.add(Kind::Screen(s.name), t("Screen"), s.w as f32, s.h as f32, 1.0);
                }
            }
            Hit::AddCamera(i) => {
                if let Some(c) = self.cameras.get(i).cloned() {
                    self.add(Kind::Camera(c), t("Camera"), 16.0, 9.0, 0.3);
                }
            }
            Hit::AddPicture => {
                self.browse = Some(Browse::open(t("Picture"), &leafy_core::paths::home().join("Pictures"), PICTURES.to_vec()));
                return;
            }
            Hit::AddText => self.add(Kind::Text { text: t("Text").into(), ink: 0 }, t("Text"), 3.0, 1.0, 0.3),
            Hit::AddFill => self.add(Kind::Fill(7), t("Colour"), 16.0, 9.0, 0.5),
            Hit::Mirror => drop(self.item().map(|i| i.mirror ^= true)),
            Hit::Key => drop(self.item().map(|i| i.key ^= true)),
            Hit::Center => {
                if let Some(i) = self.item() {
                    (i.at[0], i.at[1]) = (0.5 - i.at[2] * 0.5, 0.5 - i.at[3] * 0.5);
                }
            }
            Hit::Fill => {
                if let Some(it) = self.item().map(|i| i.clone()) {
                    let ((w, h), (cw, ch)) = (self.natural(&it), self.show.size);
                    let at = if matches!(it.kind, Kind::Fill(_)) { [0.0, 0.0, 1.0, 1.0] } else { fitted(w, h, cw as f32, ch as f32, 1.0) };
                    self.item().unwrap().at = at;
                }
            }
            Hit::Ink(n) => {
                if let Some(Kind::Text { ink, .. } | Kind::Fill(ink)) = self.item().map(|i| &mut i.kind) {
                    *ink = n;
                }
            }
            Hit::Channel(i) => {
                let c = &self.engine.0.sound[i];
                c.on.fetch_xor(true, Ordering::Relaxed);
            }
            Hit::Gate => drop(self.engine.0.sound[1].gate.fetch_xor(true, Ordering::Relaxed)),
            Hit::Rec => {
                match &self.rec {
                    Some(r) => r.finish(),
                    None => {
                        let _ = std::fs::create_dir_all(folder());
                        let path = folder().join(format!("{}.{}", stamp(), if self.prefs.mp4 { "mp4" } else { "mkv" }));
                        self.rec = self.start(Target::File(path));
                        self.tell_shell();
                    }
                }
                return;
            }
            Hit::Pause => {
                if let Some(r) = &self.rec {
                    r.pause(!r.paused());
                    self.tell_shell();
                }
                return;
            }
            Hit::Stream => {
                match &self.stream {
                    Some(s) => s.finish(),
                    None => {
                        let (server, key) = (self.server.text().trim_end_matches('/').to_string(), self.key.text().to_string());
                        if !["rtmp://", "rtmps://", "srt://"].iter().any(|p| server.starts_with(p)) {
                            self.pick(None);
                            self.tab = 3;
                            return self.say(t("Give the address of the stream and its key first"));
                        }
                        let url = if key.is_empty() || server.starts_with("srt://") { server } else { format!("{server}/{key}") };
                        self.stream = self.start(Target::Stream(url, RATES_KBIT[self.prefs.kbit]));
                        self.tell_shell();
                    }
                }
                return;
            }
            Hit::Replay => {
                match &self.replay {
                    Some(s) => s.finish(),
                    None => {
                        let _ = std::fs::create_dir_all(&self.replay_dir);
                        self.replay = self.start(Target::Replay(self.replay_dir.clone(), REPLAYS[self.prefs.replay]));
                    }
                }
                return;
            }
            Hit::Save => {
                if self.replay.is_none() {
                    return self.say(t("Turn the replay on first"));
                }
                if self.saving.is_none() {
                    let (dir, seconds) = (self.replay_dir.clone(), REPLAYS[self.prefs.replay]);
                    self.saving = Some(kit::background(move || {
                        let _ = std::fs::create_dir_all(folder());
                        let out = folder().join(format!("{} {}.mp4", t("Replay"), stamp()));
                        cast::save_replay(&dir, seconds, &out).map(|_| out)
                    }));
                }
                return;
            }
            Hit::Shot => {
                let img = self.engine.still();
                let out = folder().join(format!("{}.png", stamp()));
                let _ = std::fs::create_dir_all(folder());
                let png = leafy_render::png::encode_png(img.width, img.height, &img.rgba);
                match std::fs::write(&out, png) {
                    Ok(()) => self.say(format!("{}{}", t("Saved: "), out.display())),
                    Err(e) => self.say(e.to_string()),
                }
                return;
            }
            Hit::Size(i) => {
                // Sources keep their shape on the new canvas.
                let was = self.show.size;
                self.prefs.size = i;
                let now = canvas_size(i, self.screens.first());
                let full = |a: &[f32; 4]| a[2] > 0.98 || a[3] > 0.98;
                let k = (now.0 as f32 / was.0 as f32).min(now.1 as f32 / was.1 as f32);
                for sc in &mut self.show.scenes {
                    for it in sc.items.iter_mut().filter(|i| !(matches!(i.kind, Kind::Fill(_)) && full(&i.at))) {
                        let (cx, cy) = (it.at[0] + it.at[2] * 0.5, it.at[1] + it.at[3] * 0.5);
                        let (mut w, mut h) = (it.at[2] * was.0 as f32 * k / now.0 as f32, it.at[3] * was.1 as f32 * k / now.1 as f32);
                        if full(&it.at) {
                            let g = 1.0 / w.max(h);
                            (w, h) = (w * g, h * g);
                        }
                        it.at = [cx - w * 0.5, cy - h * 0.5, w, h];
                    }
                }
            }
            Hit::Rate(i) => self.prefs.fps = i,
            Hit::Quality(i) => self.prefs.quality = i,
            Hit::Mp4(on) => self.prefs.mp4 = on,
            Hit::Hevc => self.prefs.hevc = !self.prefs.hevc,
            Hit::Cursor => self.show.cursor = !self.show.cursor,
            Hit::Length(i) => {
                if self.replay.is_some() {
                    return self.say(t("Turn the replay off first"));
                }
                self.prefs.replay = i;
            }
            Hit::Kbit(i) => self.prefs.kbit = i,
            Hit::Server(i) => {
                self.prefs.server = SERVERS[i].1.into();
                self.server = Line::new(SERVERS[i].1, "rtmp://…", glyph::MONITOR);
            }
            Hit::Folder => {
                let _ = std::fs::create_dir_all(folder());
                return crate::app::open_path(&folder());
            }
            Hit::Tab(i) => {
                self.tab = i;
                self.panel.at = 0.0;
                return;
            }
            _ => return,
        }
        self.touch();
    }

    fn slot(it: &mut Item, p: P) -> f32 {
        match p {
            P::Opacity => it.opacity,
            P::Round => it.round,
            P::CropL => it.crop[0],
            P::CropT => it.crop[1],
            P::CropR => 1.0 - it.crop[0] - it.crop[2],
            P::CropB => 1.0 - it.crop[1] - it.crop[3],
        }
    }

    /// Cut one side to `v`; what is left stays where it was on the canvas.
    fn crop(it: &mut Item, p: P, v: f32) {
        let (a, c) = (it.at, it.crop);
        let (kx, ky) = (a[2] / c[2], a[3] / c[3]);
        let (mut l, mut t, mut r, mut b) = (c[0], c[1], c[0] + c[2], c[1] + c[3]);
        match p {
            P::CropL => l = v.clamp(0.0, r - 0.05),
            P::CropT => t = v.clamp(0.0, b - 0.05),
            P::CropR => r = (1.0 - v).clamp(l + 0.05, 1.0),
            P::CropB => b = (1.0 - v).clamp(t + 0.05, 1.0),
            _ => {}
        }
        it.at = [a[0] + (l - c[0]) * kx, a[1] + (t - c[1]) * ky, (r - l) * kx, (b - t) * ky];
        it.crop = [l, t, r - l, b - t];
    }

    fn slide(&mut self, p: P, x: f32) {
        let Some(r) = self.hits.rect(|h| *h == Hit::Slide(p)) else { return };
        let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
        if let Some(it) = self.item() {
            match p {
                P::Opacity => it.opacity = f,
                P::Round => it.round = f,
                _ => Self::crop(it, p, f * 0.95),
            }
        }
        self.touch();
    }

    fn to_canvas(&self, x: f32, y: f32) -> (f32, f32) {
        ((x - self.view.x) / self.view.w.max(1.0), (y - self.view.y) / self.view.h.max(1.0))
    }

    /// The source under a point of the canvas, the front one first.
    fn under(&self, cx: f32, cy: f32) -> Option<usize> {
        let inside = |a: &[f32; 4]| cx >= a[0] && cy >= a[1] && cx < a[0] + a[2] && cy < a[1] + a[3];
        self.scene().items.iter().rposition(|i| i.shown && inside(&i.at))
    }

    fn drag_to(&mut self, d: Drag, x: f32, y: f32, scale: f32, ctrl: bool, shift: bool) {
        let (cx, cy) = self.to_canvas(x, y);
        // 8 px of the window, in parts of the canvas.
        let near = (8.0 * scale / self.view.w.max(1.0), 8.0 * scale / self.view.h.max(1.0));
        self.guides.clear();
        match d {
            Drag::Move(gx, gy) => {
                let mut lines = Vec::new();
                if let Some(it) = self.item() {
                    let (mut px, mut py) = (cx - gx, cy - gy);
                    let snap = |p: &mut f32, size: f32, near: f32, upright: bool, lines: &mut Vec<(bool, f32)>| {
                        for (line, at) in [(0.0, 0.0), (1.0, 1.0 - size), (0.5, 0.5 - size * 0.5)] {
                            if (*p - at).abs() < near {
                                *p = at;
                                lines.push((upright, line));
                                break;
                            }
                        }
                    };
                    if !ctrl {
                        snap(&mut px, it.at[2], near.0, true, &mut lines);
                        snap(&mut py, it.at[3], near.1, false, &mut lines);
                    }
                    (it.at[0], it.at[1]) = (px, py);
                }
                self.guides = lines;
            }
            Drag::Size(n, a, c) => {
                // Handles go round from the upper left: 0 2 4 6 are corners.
                let (l, r) = (matches!(n, 0 | 6 | 7), matches!(n, 2 | 3 | 4));
                let (t, b) = (matches!(n, 0 | 1 | 2), matches!(n, 4 | 5 | 6));
                let stick = |v: f32, near: f32| if v.abs() < near { 0.0 } else if (v - 1.0).abs() < near { 1.0 } else { v };
                let (cx, cy) = (stick(cx, near.0), stick(cy, near.1));
                if ctrl {
                    if let Some(it) = self.item() {
                        (it.at, it.crop) = (a, c);
                        let (u, v) = (c[0] + (cx - a[0]) / a[2] * c[2], c[1] + (cy - a[1]) / a[3] * c[3]);
                        for (on, p, v) in [(l, P::CropL, u), (r, P::CropR, 1.0 - u), (t, P::CropT, v), (b, P::CropB, 1.0 - v)] {
                            if on {
                                Self::crop(it, p, v);
                            }
                        }
                    }
                } else {
                    let least = 0.02;
                    let (mut x0, mut y0, mut x1, mut y1) = (a[0], a[1], a[0] + a[2], a[1] + a[3]);
                    if l {
                        x0 = cx.min(x1 - least);
                    }
                    if r {
                        x1 = cx.max(x0 + least);
                    }
                    if t {
                        y0 = cy.min(y1 - least);
                    }
                    if b {
                        y1 = cy.max(y0 + least);
                    }
                    // A corner keeps the shape, unless Shift is held.
                    if n % 2 == 0 && !shift {
                        let k = ((x1 - x0) / a[2]).max((y1 - y0) / a[3]);
                        if l { x0 = x1 - a[2] * k } else { x1 = x0 + a[2] * k }
                        if t { y0 = y1 - a[3] * k } else { y1 = y0 + a[3] * k }
                    }
                    if let Some(it) = self.item() {
                        it.at = [x0, y0, x1 - x0, y1 - y0];
                    }
                }
            }
            Drag::Slide(p) => return self.slide(p, x),
            Drag::Gain(i) => {
                if let Some(r) = self.hits.rect(|h| *h == Hit::Gain(i)) {
                    let f = ((x - r.x) / r.w).clamp(0.0, 1.0) * 2.0;
                    let f = if (f - 1.0).abs() < 0.05 { 1.0 } else { f };
                    self.engine.0.sound[i].gain.store(f.to_bits(), Ordering::Relaxed);
                    self.unsaved = Some(Instant::now());
                }
                return;
            }
        }
        self.touch();
    }

    fn paint_view(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let (cw, ch) = (self.show.size.0 as f32, self.show.size.1 as f32);
        let k = (r.w / cw).min(r.h / ch);
        let v = Rect::new((r.x + (r.w - cw * k) * 0.5).round(), (r.y + (r.h - ch * k) * 0.5).round(), (cw * k).round(), (ch * k).round());
        self.view = v;
        self.engine.0.view_w.store(v.w.max(64.0) as u64, Ordering::Relaxed);
        ui.scene.push_solid(v, 16.0 * s, Color::BLACK);
        if let Some(img) = &self.shown {
            let _ = ui.scene.push_image(v, 16.0 * s, img.clone());
        }
        self.hits.add(v, Hit::View);
        if self.scene().items.is_empty() {
            let text = ui::fit(ui, t("Add a source: a screen, a camera, a picture or a text"), ui::REGULAR, 14.0, v.w - 20.0 * s);
            ui::label_centered(ui, &text, ui::REGULAR, 14.0, v, Color::WHITE.with_alpha(0.7));
        }
        let live = self.rec.as_ref().is_some_and(|r| !r.paused()) || self.stream.is_some();
        if live {
            let ring = Rect::new(v.x - 3.0 * s, v.y - 3.0 * s, v.w + 6.0 * s, v.h + 6.0 * s);
            ui.scene.push_ring_corners(ring, Corners::uniform(19.0 * s), v, Corners::uniform(16.0 * s), RED);
        }
        for (upright, at) in &self.guides {
            let line = if *upright { Rect::new(v.x + v.w * at - s * 0.5, v.y, s, v.h) } else { Rect::new(v.x, v.y + v.h * at - s * 0.5, v.w, s) };
            ui.scene.push_solid(line, 0.0, c.tertiary);
        }
        if let Some(a) = self.picked.and_then(|i| self.scene().items.get(i)).map(|i| i.at) {
            let b = Rect::new(v.x + a[0] * v.w, v.y + a[1] * v.h, a[2] * v.w, a[3] * v.h);
            let o = Rect::new(b.x - 1.5 * s, b.y - 1.5 * s, b.w + 3.0 * s, b.h + 3.0 * s);
            let start = ui.scene.cmds.len();
            ui.scene.push_ring_corners(o, Corners::uniform(0.0), b, Corners::uniform(0.0), c.primary);
            for n in 0..8 {
                let (fx, fy) = [(0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (1.0, 0.5), (1.0, 1.0), (0.5, 1.0), (0.0, 1.0), (0.0, 0.5)][n];
                // Outside the picture they could not be reached.
                let m = 6.0 * s;
                let (x, y) = ((b.x + b.w * fx).clamp(v.x + m, v.right() - m), (b.y + b.h * fy).clamp(v.y + m, v.bottom() - m));
                let dot = Rect::new(x - m, y - m, 2.0 * m, 2.0 * m);
                ui.scene.push_solid(dot, m, c.on_primary);
                ui.scene.push_solid(Rect::new(x - m + 2.0 * s, y - m + 2.0 * s, 2.0 * m - 4.0 * s, 2.0 * m - 4.0 * s), m, c.primary);
                self.hits.add(Rect::new(x - 12.0 * s, y - 12.0 * s, 24.0 * s, 24.0 * s), Hit::Handle(n));
            }
            ui.scene.clip_from(start, Rect::new(v.x - 4.0 * s, v.y - 4.0 * s, v.w + 8.0 * s, v.h + 8.0 * s));
        }
    }

    /// A row of a list; returns where its text may begin and end.
    #[allow(clippy::too_many_arguments)]
    fn row(&mut self, ui: &mut Ui, id: &str, r: Rect, i: usize, n: usize, on: bool, clip: Rect, h: Hit) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let hov = ui.hover_mix(id, r);
        let mix = ui.fx.mix(&format!("{id}:on"), if on { 1.0 } else { 0.0 });
        ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 14.0 * s, 5.0 * s), ui.theme.control().mix(c.container_highest, hov).mix(c.primary_container, mix));
        self.hits.add_in(r, clip, h);
    }

    fn paint_scenes(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::label(ui, t("Scenes"), ui::BOLD, 14.0, r.x + 2.0 * s, r.y + 15.0 * s, c.on_surface, r);
        let side = 30.0 * s;
        let mut x = r.right() - side;
        for (id, ch, h, live) in [("scene+", glyph::PLUS, Hit::SceneAdd, true), ("scene-", glyph::MINUS, Hit::SceneDel, self.show.scenes.len() > 1)] {
            let b = Rect::new(x, r.y, side, side);
            ui::icon_button(ui, id, b, ch, false, live);
            if live {
                self.hits.add(b, h);
            }
            x -= side + 4.0 * s;
        }
        let list = Rect::new(r.x, r.y + 38.0 * s, r.w, r.h - 38.0 * s);
        let start = ui.scene.cmds.len();
        let n = self.show.scenes.len();
        for i in 0..n {
            let row = Rect::new(list.x, list.y + i as f32 * 37.0 * s, list.w, 34.0 * s);
            let on = i == self.show.now;
            self.row(ui, &format!("scene{i}"), row, i, n, on, list, Hit::Scene(i));
            let name = ui::fit(ui, &self.show.scenes[i].name.clone(), ui::BOLD, 13.0, row.w - 24.0 * s);
            ui::label(ui, &name, ui::BOLD, 13.0, row.x + 12.0 * s, row.y + row.h * 0.5, if on { c.on_primary_container } else { c.on_surface }, list);
        }
        crate::ui::clip_page(ui, start, list);
    }

    fn paint_sources(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::label(ui, t("Sources"), ui::BOLD, 14.0, r.x + 2.0 * s, r.y + 15.0 * s, c.on_surface, r);
        let side = 30.0 * s;
        let mut x = r.right() - side;
        let some = self.picked.is_some();
        for (id, ch, h, live) in [("src+", glyph::PLUS, Hit::Adding, true), ("src-", glyph::MINUS, Hit::Del, some), ("srcv", '\u{e136}', Hit::Down, some), ("src^", '\u{e13c}', Hit::Up, some)] {
            let b = Rect::new(x, r.y, side, side);
            ui::icon_button(ui, id, b, ch, h == Hit::Adding && self.adding, live);
            if live {
                self.hits.add(b, h);
            }
            x -= side + 4.0 * s;
        }
        let list = Rect::new(r.x, r.y + 38.0 * s, r.w, r.h - 38.0 * s);
        let start = ui.scene.cmds.len();
        if self.adding {
            let mut names: Vec<(String, Hit)> = Vec::new();
            for (i, sc) in self.screens.iter().enumerate() {
                names.push((if self.screens.len() > 1 { format!("{} {}", t("Screen"), sc.name) } else { t("Screen").into() }, Hit::AddScreen(i)));
            }
            for i in 0..self.cameras.len().min(4) {
                names.push((format!("{} {}", t("Camera"), i + 1), Hit::AddCamera(i)));
            }
            names.extend([(t("Picture").into(), Hit::AddPicture), (t("Text").into(), Hit::AddText), (t("Colour").into(), Hit::AddFill)]);
            let labels: Vec<&str> = names.iter().map(|n| n.0.as_str()).collect();
            let mut hits = std::mem::replace(&mut self.hits, Hits::new());
            kit::chips(ui, &mut hits, "add", list, list.y, "", &labels, None, |i| names[i].1);
            self.hits = hits;
            crate::ui::clip_page(ui, start, list);
            return self.list.fit(Rect::default(), 0.0);
        }
        let items = self.scene().items.clone();
        let n = items.len();
        // The front one on top, as it lies.
        for (row_no, i) in (0..n).rev().enumerate() {
            let it = &items[i];
            let row = Rect::new(list.x, list.y + row_no as f32 * 37.0 * s - self.list.at, list.w, 34.0 * s);
            let on = self.picked == Some(i);
            self.row(ui, &format!("src{i}"), row, row_no, n, on, list, Hit::Pick(i));
            let ink = if on { c.on_primary_container } else { c.on_surface };
            let ink = if it.shown { ink } else { ink.with_alpha(0.45) };
            let ch = match it.kind {
                Kind::Screen(_) => glyph::MONITOR,
                Kind::Camera(_) => '\u{e792}',
                Kind::Picture(_) => glyph::IMAGES,
                Kind::Text { .. } => '\u{e48a}',
                Kind::Fill(_) => '\u{e18a}',
            };
            ui::icon(ui, Rect::new(row.x + 6.0 * s, row.y, row.h, row.h), ch, 16.0, ink);
            let name = if let Kind::Text { text, .. } = &it.kind { text } else { &it.name };
            let name = ui::fit(ui, name, ui::BOLD, 13.0, row.w - 92.0 * s);
            ui::label(ui, &name, ui::BOLD, 13.0, row.x + 44.0 * s, row.y + row.h * 0.5, ink, list);
            let eye = Rect::new(row.right() - 40.0 * s, row.y, 36.0 * s, row.h);
            ui::icon(ui, eye, if it.shown { '\u{e220}' } else { '\u{e224}' }, 16.0, ink);
            self.hits.add_in(eye, list, Hit::Eye(i));
        }
        crate::ui::clip_page(ui, start, list);
        self.list.fit(list, n as f32 * 37.0 * s);
        self.list.bar(ui);
    }

    fn paint_sound(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::label(ui, t("Sound"), ui::BOLD, 14.0, r.x + 2.0 * s, r.y + 15.0 * s, c.on_surface, r);
        for i in 0..2 {
            let (on, gain, gate) = {
                let ch = &self.engine.0.sound[i];
                (ch.on.load(Ordering::Relaxed), ch.gain(), ch.gate.load(Ordering::Relaxed))
            };
            let y = r.y + 40.0 * s + i as f32 * 84.0 * s;
            let b = Rect::new(r.x, y + 4.0 * s, 40.0 * s, 40.0 * s);
            ui::icon_button(ui, &format!("ch{i}"), b, if i == 0 { glyph::SPEAKER } else { glyph::MICROPHONE }, on, true);
            self.hits.add(b, Hit::Channel(i));
            let a = Rect::new(b.right() + 12.0 * s, y, r.right() - b.right() - 12.0 * s, 78.0 * s);
            let track = kit::slider(ui, a, y - 4.0 * s, t(["Computer's sound", "Microphone"][i]), &if on { format!("{:.0}%", gain * 100.0) } else { t("off").into() }, gain * 0.5);
            self.hits.add(track, Hit::Gain(i));
            // −60 dB … 0 dB
            let level = if self.levels[i] > 0.001 { (1.0 + self.levels[i].log10() / 3.0).clamp(0.0, 1.0) } else { 0.0 };
            let bar = Rect::new(a.x, y + 44.0 * s, a.w, 6.0 * s);
            let tint = if level > 0.97 { RED } else if level > 0.85 { Color::rgb(255, 214, 10) } else { Color::rgb(48, 209, 88) };
            kit::bar(ui, bar, if on { level } else { 0.0 }, tint);
            if i == 1 && r.bottom() > y + 90.0 * s {
                let g = kit::chip(ui, "gate", a.x, y + 60.0 * s, t("Quiet the background"), gate);
                self.hits.add(g, Hit::Gate);
            }
        }
    }

    fn paint_panel(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let start = ui.scene.cmds.len();
        let a = Rect::new(r.x, r.y, r.w - 8.0 * s, r.h);
        let mut y = a.y - self.panel.at;
        let mut hits = std::mem::replace(&mut self.hits, Hits::new());
        let tr = |v: &[&'static str]| v.iter().map(|x| t(x)).collect::<Vec<&str>>();
        let head = |ui: &mut Ui, y: &mut f32, text: &str| {
            ui::label(ui, text, ui::BOLD, 14.0, a.x, *y + 12.0 * s, c.on_surface, a);
            *y += 30.0 * s;
        };
        if let Some(mut it) = self.item().map(|i| i.clone()) {
            let text = matches!(it.kind, Kind::Text { .. });
            head(ui, &mut y, t(if text { "Text" } else { "Source" }));
            self.name.paint(ui, "name", Rect::new(a.x, y, a.w, 42.0 * s));
            y += 54.0 * s;
            if let Kind::Text { ink, .. } | Kind::Fill(ink) = it.kind {
                y = kit::chips(ui, &mut hits, "ink", a, y, t("Colour"), &tr(&INK_NAMES), Some(ink), Hit::Ink);
            }
            y = kit::chips(ui, &mut hits, "place", a, y, t("Place"), &[t("Fill the picture"), t("To the middle")], None, |i| [Hit::Fill, Hit::Center][i]);
            let mut list = vec![(P::Opacity, "Opacity"), (P::Round, "Round corners")];
            if !matches!(it.kind, Kind::Fill(_)) {
                list.extend([(P::CropL, "Cut from the left"), (P::CropT, "Cut from the top"), (P::CropR, "Cut from the right"), (P::CropB, "Cut from the bottom")]);
            }
            for (p, name) in list {
                let v = Self::slot(&mut it, p);
                let f = if matches!(p, P::Opacity | P::Round) { v } else { v / 0.95 };
                let track = kit::slider(ui, a, y, t(name), &format!("{:.0}%", v * 100.0), f.clamp(0.0, 1.0));
                hits.add_in(track, r, Hit::Slide(p));
                y += 50.0 * s;
            }
            if !matches!(it.kind, Kind::Fill(_)) {
                y = kit::chips(ui, &mut hits, "mirror", a, y + 6.0 * s, "", &[t("Mirror")], it.mirror.then_some(0), |_| Hit::Mirror) - 8.0 * s;
                y = kit::chips(ui, &mut hits, "key", a, y, "", &[t("Green screen")], it.key.then_some(0), |_| Hit::Key);
            }
            y = crate::video::lines(ui, t("Drag the source on the picture, pull its corners to resize it; with Ctrl they cut it, with Shift they stretch it."), Rect::new(a.x, y, a.w, 200.0 * s), 12.0);
        } else {
            head(ui, &mut y, t("Scene"));
            self.name.paint(ui, "name", Rect::new(a.x, y, a.w, 42.0 * s));
            y += 58.0 * s;
            head(ui, &mut y, t("Recording"));
            let size = format!("{}: {}×{}", t("Resolution"), self.show.size.0, self.show.size.1);
            y = kit::chips(ui, &mut hits, "size", a, y, &size, &tr(&SIZES.map(|x| x.0)), Some(self.prefs.size), Hit::Size);
            let names = RATES.map(|r| r.to_string());
            y = kit::chips(ui, &mut hits, "fps", a, y, t("Frames per second"), &names.each_ref().map(|x| x.as_str()), Some(self.prefs.fps), Hit::Rate);
            y = kit::chips(ui, &mut hits, "quality", a, y, t("Quality"), &tr(&QUALITIES.map(|x| x.0)), Some(self.prefs.quality), Hit::Quality);
            y = kit::chips(ui, &mut hits, "box", a, y, t("File"), &["MKV", "MP4"], Some(self.prefs.mp4 as usize), |i| Hit::Mp4(i == 1));
            if self.hevc_ok {
                y = kit::chips(ui, &mut hits, "hevc", a, y - 8.0 * s, "", &[t("H.265, half the size")], self.prefs.hevc.then_some(0), |_| Hit::Hevc);
            }
            y = kit::chips(ui, &mut hits, "cursor", a, y - 8.0 * s, "", &[t("Show the pointer")], self.show.cursor.then_some(0), |_| Hit::Cursor);
            let made = format!("{}: {}", t("The picture is made by"), self.encoder.map_or("…", |e| t(e.name())));
            ui::label(ui, &made, ui::REGULAR, 12.0, a.x, y + 6.0 * s, c.on_surface_variant, a);
            y += 28.0 * s;
            if let Some(n) = self.rec.as_ref().map(|r| r.late.load(Ordering::Relaxed)).filter(|n| *n > 5) {
                ui::label(ui, &format!("{}: {n}", t("Pictures the computer was late with")), ui::REGULAR, 12.0, a.x, y - 4.0 * s, RED, a);
                y += 20.0 * s;
            }
            y = kit::chips(ui, &mut hits, "folder", a, y, "", &[t("Open the folder")], None, |_| Hit::Folder);
            head(ui, &mut y, t("Replay"));
            let names = REPLAYS.map(|r| format!("{r} s"));
            y = kit::chips(ui, &mut hits, "replay", a, y, t("How much to keep"), &names.each_ref().map(|x| x.as_str()), Some(self.prefs.replay), Hit::Length);
            head(ui, &mut y, t("Stream"));
            let here = SERVERS.iter().position(|x| x.1 == self.server.text());
            y = kit::chips(ui, &mut hits, "server", a, y, "", &SERVERS.map(|x| x.0), here, Hit::Server) - 4.0 * s;
            self.server.paint(ui, "server", Rect::new(a.x, y, a.w, 42.0 * s));
            y += 50.0 * s;
            let field = Rect::new(a.x, y, a.w, 42.0 * s);
            if self.key.focused || self.key.text().is_empty() {
                self.key.paint(ui, "key", field);
            } else {
                // The key is a secret: only dots, also on the recording.
                self.key.place(field);
                let inside = ui::field(ui, "key", field, self.key.glyph, false);
                ui::label(ui, "••••••••••••", ui::REGULAR, 15.0, inside.x, field.y + field.h * 0.5, c.on_surface, inside);
            }
            y += 54.0 * s;
            let names = RATES_KBIT.map(|r| format!("{:.1} Mb/s", r as f32 / 1000.0));
            y = kit::chips(ui, &mut hits, "kbit", a, y, t("Speed of the stream"), &names.each_ref().map(|x| x.as_str()), Some(self.prefs.kbit), Hit::Kbit);
            y = crate::video::lines(ui, t("From anywhere: leafy-app record toggle | pause | save | shot | mic | scene 2 — set a shortcut for it in the keyboard settings."), Rect::new(a.x, y, a.w, 200.0 * s), 12.0);
        }
        self.hits = hits;
        let height = y + self.panel.at - r.y + 8.0 * s;
        ui.scene.clip_from(start, r);
        self.panel.fit(r, height);
        self.panel.bar(ui);
    }

    /// The big buttons; returns their height.
    fn paint_controls(&mut self, ui: &mut Ui, r: Rect) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let time = |o: &Output| kit::clock(o.time().as_secs_f64());
        let paused = self.rec.as_ref().is_some_and(|r| r.paused());
        let rec = match &self.rec {
            Some(o) if o.finishing() => t("Saving…").to_string(),
            Some(o) => format!("{}  {}", t("Stop"), time(o)),
            None => t("Record a film").to_string(),
        };
        let stream = match &self.stream {
            Some(o) if o.finishing() => t("Ending…").to_string(),
            Some(o) => format!("{}  {}", t("On air"), time(o)),
            None => t("Stream").to_string(),
        };
        let save = format!("{} {} s", t("Save the last"), REPLAYS[self.prefs.replay]);
        let mut list = vec![(rec, Hit::Rec, self.rec.is_some(), '\u{e3ee}')];
        if self.rec.is_some() {
            list.push((t(if paused { "Resume" } else { "Pause" }).into(), Hit::Pause, paused, if paused { glyph::PLAY } else { glyph::PAUSE }));
        }
        list.extend([(stream, Hit::Stream, self.stream.is_some(), glyph::MONITOR), (t("Replay").into(), Hit::Replay, self.replay.is_some(), glyph::HISTORY)]);
        if self.replay.is_some() {
            list.push((save, Hit::Save, false, glyph::CHECK));
        }
        list.push((t("Picture").into(), Hit::Shot, false, glyph::IMAGES));
        let h = 44.0 * s;
        let (mut x, mut y) = (r.x, r.y);
        for (text, hit, on, ch) in list {
            let w = kit::text_width(ui, &text, ui::BOLD, 14.0) + 62.0 * s;
            if x > r.x && x + w > r.right() {
                x = r.x;
                y += h + 6.0 * s;
            }
            let b = Rect::new(x, y, w, h);
            let id = format!("{hit:?}");
            let (hov, k) = (ui.hover_mix(&id, b), ui.press_scale(&id, b));
            let mix = ui.fx.mix(&format!("{id}:on"), if on { 1.0 } else { 0.0 });
            let red = matches!(hit, Hit::Rec | Hit::Stream);
            let lit = if red { RED } else { c.primary };
            let d = ui::scaled(b, k);
            ui::pane(ui.scene, ui.theme, d, Corners::uniform(d.h * (0.5 - 0.2 * mix)), ui.theme.card().mix(c.container_highest, hov).mix(lit, mix));
            let ink = c.on_surface.mix(if red { Color::WHITE } else { c.on_primary }, mix);
            let sign = if hit == Hit::Rec && !on { RED } else { ink };
            ui::icon(ui, Rect::new(d.x + 12.0 * s, d.y, 28.0 * s, d.h), ch, 18.0, sign);
            ui::label(ui, &text, ui::BOLD, 14.0, d.x + 46.0 * s, d.y + d.h * 0.5, ink, d);
            self.hits.add(b, hit);
            x = b.right() + 6.0 * s;
        }
        y + h - r.y
    }
}

/// The first frame of whatever ffmpeg can read (WebP, AVIF, GIF).
fn cut_frame(p: &std::path::Path) -> Option<leafy_render::png::Image> {
    let out = std::process::Command::new("ffmpeg").args(["-v", "quiet", "-nostdin", "-i"]).arg(p).args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "-"]).output().ok()?;
    leafy_render::png::decode_png_limit(&out.stdout, crate::raster::MAX_PIXELS, 300 << 20)
}

impl App for Recorder {
    fn app_id(&self) -> &'static str {
        "leafy-record"
    }
    fn title(&self) -> String {
        t("Recorder").into()
    }
    fn size(&self) -> (u32, u32) {
        (1160, 780)
    }
    fn min_size(&self) -> (u32, u32) {
        (420, 600)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        // How long the window took to be drawn tells whether it is seen.
        if let Some(a) = self.asked.take() {
            self.hidden = a.elapsed() > Duration::from_millis(700);
        }
        self.hits.clear();
        // Texts of the scenes become pictures here, where the letters are.
        let texts: Vec<(String, String, usize)> = self
            .show
            .scenes
            .iter()
            .flat_map(|x| &x.items)
            .filter_map(|i| match &i.kind {
                Kind::Text { text, ink } => Some((cast::still_key(&i.kind)?, text.clone(), *ink)),
                _ => None,
            })
            .filter(|x| !self.show.stills.contains_key(&x.0))
            .collect();
        if !texts.is_empty() {
            for (key, text, ink) in texts {
                let c = INKS[ink];
                let img = crate::draw::letters(ui.text, if text.is_empty() { " " } else { &text }, 120.0, [(c >> 16) as u8, (c >> 8) as u8, c as u8, 255]);
                let pic = img.map_or_else(|| Pic::new(1, 1, 0), |i| Pic::from_image(&i));
                let (w, h) = (pic.w as f32, pic.h as f32);
                self.show.stills.insert(key.clone(), Arc::new(pic));
                // The height stays, the width follows the words.
                let (cw, ch) = (self.show.size.0 as f32, self.show.size.1 as f32);
                for it in self.show.scenes.iter_mut().flat_map(|x| &mut x.items).filter(|i| cast::still_key(&i.kind).as_ref() == Some(&key)) {
                    it.at[2] = it.at[3] * ch * w * it.crop[2] / (h * it.crop[3]) / cw;
                }
            }
            let used: Vec<String> = self.show.scenes.iter().flat_map(|x| &x.items).filter_map(|i| cast::still_key(&i.kind)).collect();
            self.show.stills.retain(|k, _| used.contains(k));
            self.touch();
        }
        let s = ui.scale;
        let (pad, g) = (12.0 * s, 10.0 * s);
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad);
        let inner = |r: Rect| Rect::new(r.x + 12.0 * s, r.y + 10.0 * s, r.w - 24.0 * s, r.h - 20.0 * s);
        let card = |ui: &mut Ui, r: Rect| ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), ui.theme.card());
        if a.w >= 860.0 * s {
            let side = 300.0 * s;
            let panel = Rect::new(a.right() - side, a.y, side, a.h);
            let left = Rect::new(a.x, a.y, a.w - side - g, a.h);
            let controls = Rect::new(left.x, left.bottom() - 44.0 * s, left.w, 44.0 * s);
            let row = Rect::new(left.x, controls.y - g - 226.0 * s, left.w, 226.0 * s);
            self.paint_view(ui, Rect::new(left.x, left.y, left.w, row.y - g - left.y));
            let w = (left.w - 2.0 * g) / 10.0;
            let (scenes, sources) = (Rect::new(row.x, row.y, w * 2.7, row.h), Rect::new(row.x + w * 2.7 + g, row.y, w * 3.6, row.h));
            let sound = Rect::new(sources.right() + g, row.y, row.right() - sources.right() - g, row.h);
            for r in [scenes, sources, sound, panel] {
                card(ui, r);
            }
            self.paint_scenes(ui, inner(scenes));
            self.paint_sources(ui, inner(sources));
            self.paint_sound(ui, inner(sound));
            self.paint_controls(ui, controls);
            self.paint_panel(ui, inner(panel));
        } else {
            let (cw, ch) = (self.show.size.0 as f32, self.show.size.1 as f32);
            let h = (a.w * ch / cw).min(a.h * 0.42);
            self.paint_view(ui, Rect::new(a.x, a.y, a.w, h));
            let used = self.paint_controls(ui, Rect::new(a.x, a.y + h + g, a.w, 0.0));
            let tabs = Rect::new(a.x, a.y + h + used + 2.0 * g, a.w, 38.0 * s);
            for (i, r) in ui::segmented(ui, "tab", tabs, &[(t("Scenes"), glyph::QUEUE), (t("Sources"), glyph::IMAGES), (t("Sound"), glyph::SPEAKER), (t("Options"), glyph::PENCIL)], self.tab).into_iter().enumerate() {
                self.hits.add(r, Hit::Tab(i));
            }
            let body = Rect::new(a.x, tabs.bottom() + 8.0 * s, a.w, a.bottom() - tabs.bottom() - 8.0 * s);
            card(ui, body);
            let body = inner(body);
            if self.tab != 1 {
                self.list.fit(Rect::default(), 0.0);
            }
            if self.tab != 3 {
                self.panel.fit(Rect::default(), 0.0);
            }
            match self.tab {
                0 => self.paint_scenes(ui, body),
                1 => self.paint_sources(ui, body),
                2 => self.paint_sound(ui, body),
                _ => self.paint_panel(ui, body),
            }
        }
        if let Some((text, _)) = self.note.clone() {
            let c = ui.theme.roles.clone();
            let text = ui::fit(ui, &text, ui::BOLD, 13.0, a.w - 60.0 * s);
            let w = kit::text_width(ui, &text, ui::BOLD, 13.0) + 36.0 * s;
            let r = Rect::new(self.view.x + (self.view.w - w) * 0.5, self.view.bottom() - 50.0 * s, w, 38.0 * s);
            let r = Rect::new(r.x.max(a.x), r.y, r.w, r.h);
            ui.scene.push_solid(r, r.h * 0.5, c.inverse_surface);
            ui::label_centered(ui, &text, ui::BOLD, 13.0, r, c.inverse_on_surface);
        }
        if let Some(b) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        cx.redraw();
        if let Some(b) = self.browse.as_mut() {
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    let name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    // Its shape is known when it is read (`poll`).
                    self.add(Kind::Picture(p), &name, 1.0, 1.0, 0.6);
                    if let Some(i) = self.item() {
                        i.at[2] = 0.0;
                    }
                }
            }
            return;
        }
        if self.drag.is_none() {
            let on_slider = matches!(ev, Ev::Down { x, y, .. } if matches!(self.hits.at(*x, *y), Some(Hit::Slide(_) | Hit::Gain(_) | Hit::View | Hit::Handle(_))));
            if !on_slider && (self.panel.event(cx, ev) | self.list.event(cx, ev)) {
                return;
            }
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                self.name.press(cx, *x, *y);
                self.server.press(cx, *x, *y);
                self.key.press(cx, *x, *y);
                match self.hits.at(*x, *y) {
                    Some(Hit::View) => {
                        let (px, py) = self.to_canvas(*x, *y);
                        // The picked one can be moved from under others.
                        let own = self.picked.filter(|i| {
                            self.scene().items.get(*i).is_some_and(|i| i.shown && px >= i.at[0] && py >= i.at[1] && px < i.at[0] + i.at[2] && py < i.at[1] + i.at[3])
                        });
                        let full = own.is_some_and(|i| self.scene().items[i].at[2] >= 0.98 && self.scene().items[i].at[3] >= 0.98);
                        let i = if full { self.under(px, py) } else { own.or_else(|| self.under(px, py)) };
                        if i != self.picked {
                            self.pick(i);
                        }
                        if let Some(at) = self.item().map(|i| i.at) {
                            self.drag = Some(Drag::Move(px - at[0], py - at[1]));
                        }
                    }
                    Some(Hit::Handle(n)) => {
                        if let Some(it) = self.item().map(|i| i.clone()) {
                            self.drag = Some(Drag::Size(n, it.at, it.crop));
                        }
                    }
                    Some(Hit::Slide(p)) => {
                        self.drag = Some(Drag::Slide(p));
                        self.slide(p, *x);
                    }
                    Some(Hit::Gain(i)) => {
                        self.drag = Some(Drag::Gain(i));
                        self.drag_to(Drag::Gain(i), *x, *y, cx.scale, false, false);
                    }
                    _ => {}
                }
            }
            Ev::Move(x, y) => match self.drag {
                Some(d) => self.drag_to(d, *x, *y, cx.scale, cx.ctrl, cx.shift),
                None => {
                    cx.cursor = match self.hits.at(*x, *y) {
                        Some(Hit::View) => Cursor::Default,
                        Some(Hit::Handle(_)) => Cursor::Grab,
                        Some(_) => Cursor::Pointer,
                        None => Cursor::Default,
                    }
                }
            },
            Ev::Up { x, y, .. } => {
                self.guides.clear();
                if self.drag.take().is_none() && !self.panel.dragged() && !self.list.dragged() {
                    if let Some(h) = self.hits.at(*x, *y) {
                        self.act(h);
                    }
                }
            }
            Ev::Key(k) => {
                if self.name.focused || self.server.focused || self.key.focused {
                    if matches!(k.sym, sym::ESCAPE | sym::RETURN | sym::KP_ENTER) {
                        (self.name.focused, self.server.focused, self.key.focused) = (false, false, false);
                    } else if self.name.key(cx, k) {
                        let text = self.name.text().to_string();
                        let now = self.show.now;
                        match self.item() {
                            Some(Item { kind: Kind::Text { text: old, .. }, .. }) => *old = text,
                            Some(i) => i.name = text,
                            None => self.show.scenes[now].name = text,
                        }
                        self.touch();
                    } else if self.server.key(cx, k) | self.key.key(cx, k) {
                        self.prefs.server = self.server.text().to_string();
                        self.prefs.key = self.key.text().to_string();
                        self.unsaved = Some(Instant::now());
                    }
                    return;
                }
                let step = if k.shift { 0.02 } else { 0.0025 };
                match k.sym {
                    sym::DELETE => self.act(Hit::Del),
                    sym::ESCAPE => self.pick(None),
                    sym::LEFT | sym::RIGHT | sym::UP | sym::DOWN => {
                        if let Some(i) = self.item() {
                            match k.sym {
                                sym::LEFT => i.at[0] -= step,
                                sym::RIGHT => i.at[0] += step,
                                sym::UP => i.at[1] -= step,
                                _ => i.at[1] += step,
                            }
                            self.touch();
                        }
                    }
                    _ if k.ctrl && matches!(k.sym, 0x72 | 0x52) && !k.repeat => self.act(Hit::Rec),
                    _ => {
                        if let Some(n) = k.text.parse::<usize>().ok().filter(|n| *n > 0) {
                            self.switch(n - 1);
                        } else if k.text == " " {
                            self.act(Hit::Pause);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        let quick = !self.hidden || self.rec.is_some() || self.stream.is_some() || self.saving.is_some();
        Some(Duration::from_millis(if quick { 40 } else { 250 }))
    }

    fn wake_fd(&self) -> Option<std::os::fd::RawFd> {
        use std::os::fd::AsRawFd;
        self.remote.as_ref().map(|r| r.as_raw_fd())
    }

    fn poll(&mut self) -> bool {
        let mut new = false;
        let seen = !self.hidden && self.asked.is_none_or(|a| a.elapsed() < Duration::from_millis(700));
        if seen {
            *self.engine.0.seen.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        }
        while let Some((stream, _)) = self.remote.as_ref().and_then(|r| r.accept().ok()) {
            use std::io::BufRead;
            let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
            let mut line = String::new();
            let _ = std::io::BufReader::new(stream).read_line(&mut line);
            self.obey(line.trim());
            new = true;
        }
        if let Some((e, hevc)) = self.finding.as_ref().and_then(|r| r.try_recv().ok()) {
            (self.encoder, self.hevc_ok, self.finding) = (Some(e), hevc, None);
            new = true;
        }
        // Asked to record before the window was there.
        if self.begin.is_some() && self.encoder.is_some() {
            self.begin = None;
            self.act(Hit::Rec);
        }
        let mut read = Vec::new();
        self.loading.retain(|r| match r.try_recv() {
            Ok(x) => {
                read.push(x);
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        for (key, pic) in read {
            let Some(pic) = pic else {
                self.say(t("The picture cannot be read"));
                continue;
            };
            let (w, h) = (pic.w as f32, pic.h as f32);
            self.show.stills.insert(key.clone(), Arc::new(pic));
            let (cw, ch) = self.show.size;
            for it in self.show.scenes.iter_mut().flat_map(|x| &mut x.items).filter(|i| cast::still_key(&i.kind).as_ref() == Some(&key) && i.at[2] == 0.0) {
                it.at = fitted(w, h, cw as f32, ch as f32, 0.6);
            }
            self.touch();
            new = true;
        }
        let no = self.engine.0.view_no.load(Ordering::Relaxed);
        if no != self.view_no {
            self.view_no = no;
            self.shown = self.engine.0.view.lock().unwrap_or_else(|e| e.into_inner()).clone();
            new = true;
        }
        for i in 0..2 {
            let l = self.engine.0.sound[i].level();
            if (l - self.levels[i]).abs() > 0.004 {
                self.levels[i] = l;
                new = true;
            }
        }
        for which in 0..3 {
            let slot = [&mut self.rec, &mut self.stream, &mut self.replay];
            let slot = slot.into_iter().nth(which).unwrap();
            let Some(end) = slot.as_ref().and_then(|o| o.ended()) else { continue };
            let out = slot.take().unwrap();
            new = true;
            match (&out.target, end) {
                (Target::File(p), Ok(())) => {
                    let text = format!("{}{}", t("Saved: "), p.display());
                    let _ = kit::Task::start(std::process::Command::new("notify-send").args(["-a", t("Recorder"), t("Recording saved"), &p.display().to_string()])).map(std::mem::forget);
                    self.say(text);
                }
                (Target::Replay(dir, _), Ok(())) => drop(std::fs::remove_dir_all(dir)),
                (_, Ok(())) => self.say(t("The stream ended")),
                (Target::Stream(..), Err(e)) => {
                    // ffmpeg repeats the address with the key.
                    let e = if self.prefs.key.is_empty() { e } else { e.replace(&self.prefs.key, "•••") };
                    self.say(format!("{}: {e}", t("The stream was cut")));
                }
                (_, Err(e)) => self.say(format!("{}: {e}", t("Recording failed"))),
            }
            self.tell_shell();
        }
        if let Some(r) = self.saving.as_ref().and_then(|r| r.try_recv().ok()) {
            self.saving = None;
            match r {
                Ok(p) => self.say(format!("{}{}", t("Saved: "), p.display())),
                Err(e) => self.say(e),
            }
            new = true;
        }
        let second = self.rec.iter().chain(&self.stream).map(|o| o.time().as_secs()).sum();
        if second != self.second {
            self.second = second;
            new = true;
        }
        if self.note.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(5)) {
            self.note = None;
            new = true;
        }
        if self.drag.is_none() && self.unsaved.is_some_and(|u| u.elapsed() > Duration::from_millis(1500)) {
            self.keep();
        }
        // A hidden window asks once a second whether it is still so.
        new |= self.hidden;
        if new && self.asked.is_none() {
            self.asked = Some(Instant::now());
        }
        new
    }

    fn closing(&mut self) {
        use leafy_core::appset::Change;
        let p = &self.prefs;
        crate::kit::keep(
            &self.mine,
            &[
                ("record_size", Change::Index(p.size)),
                ("record_fps", Change::Index(p.fps)),
                ("record_quality", Change::Index(p.quality)),
                ("record_file", Change::Index(p.mp4 as usize)),
                ("record_hevc", Change::On(p.hevc)),
                ("record_replay", Change::Index(p.replay)),
            ],
        );
        if self.unsaved.is_some() {
            self.keep();
        }
        for o in [&self.rec, &self.stream, &self.replay].into_iter().flatten() {
            o.finish();
        }
        for o in [self.rec.take(), self.stream.take(), self.replay.take()].into_iter().flatten() {
            let _ = o.wait(Duration::from_secs(8));
        }
        let _ = crate::app::session_request("recording off");
        if self.remote.is_some() {
            let _ = std::fs::remove_file(socket());
        }
        let _ = std::fs::remove_dir_all(&self.replay_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scenes_survive_the_file() {
        let mut cam = Item::new(Kind::Camera("/dev/video0".into()), "Me", [0.7, 0.7, 0.25, 0.25]);
        (cam.round, cam.mirror, cam.key, cam.shown) = (1.0, true, true, false);
        Recorder::crop(&mut cam, P::CropL, 0.5);
        assert!((cam.at[0] - 0.825).abs() < 1e-4 && (cam.at[2] - 0.125).abs() < 1e-4, "what is left stays in place");
        let text = Item::new(Kind::Text { text: "Cześć \"ty\"".into(), ink: 3 }, "Text", [0.0, 0.0, 0.5, 0.125]);
        let show = Show { scenes: vec![Scene { name: "A".into(), items: vec![text, cam] }, Scene::default()], now: 1, cursor: true, ..Default::default() };
        let prefs = Prefs { size: 2, mp4: true, server: "rtmp://x".into(), key: "secret".into(), ..Default::default() };
        let engine = Engine::start(Show { scenes: vec![Scene::default()], size: (64, 36), fps: 5, ..Default::default() });
        engine.0.sound.iter().for_each(|c| c.on.store(false, Ordering::Relaxed));
        let text = show_json(&show, &prefs, &engine.0.sound);
        assert!(!text.contains("secret"), "the key is kept apart");
        let (scenes, now, cursor, back, sound) = read_json(&text).unwrap();
        assert_eq!((scenes, now, cursor), (show.scenes, 1, true));
        assert_eq!(back, Prefs { key: String::new(), ..prefs });
        assert_eq!(sound, vec![(false, 1.0, false); 2]);
    }

    #[test]
    fn pictures_fit_the_canvas() {
        let screen = Screen { name: "a".into(), w: 2736, h: 1824 };
        assert_eq!(canvas_size(0, Some(&screen)), (1620, 1080));
        assert_eq!(canvas_size(4, Some(&screen)), (2736, 1824));
        let [x, y, w, h] = fitted(3.0, 2.0, 1920.0, 1080.0, 1.0);
        assert!(y == 0.0 && h == 1.0 && (x + w * 0.5 - 0.5).abs() < 1e-6 && (w - 0.84375).abs() < 1e-5);
    }
}
