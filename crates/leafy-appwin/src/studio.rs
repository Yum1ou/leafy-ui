//! Beat Studio, laid out like FL Studio: a rack of channels with steps, a
//! piano roll, a playlist of patterns and a mixer. The sound itself is made
//! in [`crate::beat`]; it is played through `pw-cat`, only while something
//! sounds.

use crate::app::{sym, App, Cx, Ev, Key, Ui, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT};
use crate::beat::{self, to_i16, Channel, Clip, Kind, Note, Player, Song, Sound, Wave, BAR, DRUMS, INSERTS, LANES, MIDDLE, NOTES, SCALES, SR, STEP, SYNTHS};
use crate::kit::{self, Browse, Browsed, Hits, Rng, Scroll, SOUNDS};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Corners;
use std::collections::{BTreeSet, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A colour of its own for channel or pattern `i`: the first is the
/// theme's, the rest lean towards it and stay readable on a light window.
fn tint(i: usize, theme: &leafy_core::theme::Theme) -> Color {
    ui::tint(theme, i)
}

/// The two rows of the keyboard as piano keys, an octave apart (FL's).
const LOW_KEYS: &str = "zsxdcvgbhnjm,l.";
const HIGH_KEYS: &str = "q2w3er5t6y7ui9o0p";
/// Notes may start and end every so many ticks.
const SNAPS: [(u32, &str); 5] = [(STEP * 4, "Beat"), (STEP * 2, "2 steps"), (STEP, "Step"), (STEP / 2, "1/2 step"), (STEP / 3, "1/3 step")];
const CHORDS: [(&str, &[u8]); 7] = [("One note", &[0]), ("Major", &[0, 4, 7]), ("Minor", &[0, 3, 7]), ("Seventh", &[0, 4, 7, 10]), ("Minor seventh", &[0, 3, 7, 10]), ("Fifth", &[0, 7]), ("Octave", &[0, 12])];

/// Feed `pw-cat` while something sounds; it is started for that and ends
/// after two quiet seconds, so an idle window costs nothing.
fn play_thread(player: Arc<Mutex<Player>>) {
    extern "C" {
        fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
    }
    const F_SETPIPE_SZ: i32 = 1031;
    let mut pipe: Option<std::process::Child> = None;
    let mut quiet = 0u32;
    // 5 ms at a time, two in the pipe: played keys answer at once.
    let mut block = [[0.0f32; 2]; 256];
    loop {
        let sounding = {
            let mut p = player.lock().unwrap();
            if p.quit {
                break;
            }
            let s = p.sounding();
            if s || pipe.is_some() {
                p.fill(&mut block);
            }
            s
        };
        quiet = if sounding { 0 } else { quiet + 1 };
        if !sounding && (pipe.is_none() || quiet > 2 * SR / 256) {
            if let Some(mut c) = pipe.take() {
                drop(c.stdin.take());
                let _ = c.wait();
            }
            std::thread::park_timeout(Duration::from_millis(500));
            continue;
        }
        if pipe.is_none() {
            pipe = std::process::Command::new("pw-cat")
                .args(["-p", "-a", "--format", "s16", "--channels", "2", "--latency", "10ms", "--rate", &SR.to_string(), "-"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok();
            if let Some(i) = pipe.as_ref().and_then(|c| c.stdin.as_ref()) {
                use std::os::fd::AsRawFd;
                // SAFETY: a plain fcntl on a pipe this thread owns.
                unsafe { fcntl(i.as_raw_fd(), F_SETPIPE_SZ, 4096) };
            }
        }
        let bytes: Vec<u8> = block.iter().flat_map(|f| f.map(|v| to_i16(v).to_le_bytes())).flatten().collect();
        let sent = pipe.as_mut().and_then(|c| c.stdin.as_mut()).is_some_and(|i| i.write_all(&bytes).is_ok());
        if !sent {
            // No sound server: keep time anyway.
            if let Some(mut c) = pipe.take() {
                let _ = c.wait();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    if let Some(mut c) = pipe {
        let _ = c.kill();
        let _ = c.wait();
    }
}

// ------------------------------------------------------------------ window

/// A value set with a slider.
#[derive(Clone, Copy, PartialEq, Debug)]
enum P {
    Bpm,
    Swing,
    /// Of a channel.
    Vol(usize),
    Pan,
    Tone,
    Attack,
    Release,
    /// Of a strip.
    Fader(usize),
    Side,
    Eq(usize),
    Drive,
    Squeeze,
    Chorus,
    Delay,
    Reverb,
    Feedback,
    Room,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Menu {
    File,
    Add,
    Pattern,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Play,
    Whole(bool),
    Rec,
    Click,
    Undo,
    Redo,
    Menu(Menu),
    View(usize),
    Slide(P),
    Root,
    Scale,
    // patterns
    Pattern(usize),
    PatternNew,
    PatternClone,
    PatternDrop,
    Longer,
    Shorter,
    // rack
    Channel(usize),
    Mute(usize),
    Solo(usize),
    Roll(usize),
    Steps(usize),
    Page(u32),
    Add(Kind),
    Drop,
    Clone,
    Up,
    #[allow(dead_code)] // no button yet, tried by a test
    Down,
    Instrument(u8),
    To(usize),
    Random,
    Clear,
    // piano roll
    Snap,
    Chord,
    InScale,
    Straighten,
    Grid,
    Keys,
    Vels,
    Ruler,
    // playlist and mixer
    Lanes,
    Bars,
    Strip(usize),
    StripMute(usize),
    Echo,
    // file
    New,
    Open,
    Save,
    Export(&'static str),
}

enum Asking {
    Open,
    Save,
    Export,
    Sound,
}

/// What a held button does.
enum Drag {
    /// A number of the display: what it was, where it was taken.
    Turn(P, f32, f32),
    Slide(P),
    /// Steps of a channel switched on or off.
    Paint(usize, bool),
    /// Notes moved: where from (tick, key), and what they were.
    Move { from: (i64, i32), was: Vec<(usize, Note)>, moved: bool },
    /// Their ends moved.
    Size { from: i64, was: Vec<(usize, Note)> },
    Rub,
    Box((f32, f32)),
    Loud,
    Key(u8),
    Seek,
    ClipMove { i: usize, off: i64 },
    ClipSize(usize),
    ClipRub,
    /// The view itself (middle button).
    View { from: (f32, f32), was: (f32, f32) },
}

pub struct Studio {
    song: Song,
    undo: Vec<Song>,
    redo: Vec<Song>,
    view: usize,
    ch: usize,
    pat: usize,
    strip: usize,
    rec: bool,
    click: bool,
    playing: bool,
    whole: bool,
    tick: u32,
    peaks: [f32; INSERTS],
    /// Beat and place painted last.
    place: (u32, u32),
    player: Arc<Mutex<Player>>,
    thread: std::thread::Thread,
    making: Option<Receiver<Vec<(Sound, Wave)>>>,
    saving: Option<Receiver<Result<PathBuf, String>>>,
    browse: Option<(Asking, Browse)>,
    file: Option<PathBuf>,
    menu: Option<Menu>,
    note: String,
    drag: Option<Drag>,
    hits: Hits<Hit>,
    scroll: Scroll,
    /// First bar shown in the rack.
    page: u32,
    /// Piano roll: pixels per tick (at scale 1), first tick, top key.
    zoom: f32,
    left: f32,
    top: f32,
    /// Playlist: pixels per tick, first tick.
    zoom2: f32,
    left2: f32,
    grid: Rect,
    snap: usize,
    chord: usize,
    in_scale: bool,
    picked: BTreeSet<usize>,
    copied: Vec<Note>,
    /// Length and strength of the next drawn note: those of the last one.
    last: (u32, u8),
    pointer: (f32, f32),
    /// Scale of the last frame.
    lead_scale: f32,
    boxed: Option<Rect>,
    lit: HashMap<u8, Instant>,
    rng: Rng,
    prefs: leafy_core::appset::Mine,
}

fn session_file() -> PathBuf {
    leafy_core::paths::data_dir().join("studio.json")
}

fn folder() -> PathBuf {
    leafy_core::paths::home().join("Music/Studio")
}

fn key_name(k: u8) -> String {
    format!("{}{}", NOTES[k as usize % 12], k / 12 - (k >= 12) as u8)
}

fn is_black(k: u8) -> bool {
    [1, 3, 6, 8, 10].contains(&(k % 12))
}

/// Write the mix; anything but WAV through ffmpeg.
fn export(p: PathBuf, song: Song, waves: HashMap<Sound, Wave>, pattern: Option<usize>) -> Result<PathBuf, String> {
    let data = beat::wav(&beat::render(song, waves, pattern));
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "wav" {
        return leafy_core::fsio::save(&p, &data).map(|_| p).map_err(|e| e.to_string());
    }
    // Into place only when whole.
    let tmp = p.with_file_name(format!(".leafy-{}.{ext}", std::process::id()));
    let quality: &[&str] = if ext == "mp3" { &["-b:a", "320k"] } else { &[] };
    let mut c = std::process::Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-i", "-"])
        .args(quality)
        .arg(&tmp)
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let sent = c.stdin.take().is_some_and(|mut i| i.write_all(&data).is_ok());
    let ok = c.wait().is_ok_and(|s| s.success()) && sent;
    let done = if ok { std::fs::rename(&tmp, &p).map(|_| p).map_err(|e| e.to_string()) } else { Err(t("It did not work").to_string()) };
    let _ = std::fs::remove_file(&tmp);
    done
}

impl Studio {
    pub fn new(file: Option<PathBuf>) -> Studio {
        let read = |p: &Path| std::fs::read_to_string(p).ok().and_then(|t| Song::from_json(&t));
        let opened = file.as_deref().and_then(read);
        let missed = file.is_some() && opened.is_none();
        let song = opened.or_else(|| if cfg!(test) { None } else { read(&session_file()) }).unwrap_or_else(Song::first);
        let player = Arc::new(Mutex::new(Player::default()));
        let shared = player.clone();
        let thread = std::thread::spawn(move || play_thread(shared)).thread().clone();
        let prefs = kit::mine();
        let mut s = Studio {
            song,
            undo: Vec::new(),
            redo: Vec::new(),
            view: prefs.index("studio_view"),
            ch: 0,
            pat: 0,
            strip: 0,
            rec: false,
            click: prefs.on("studio_click"),
            playing: false,
            whole: false,
            tick: u32::MAX,
            peaks: [0.0; INSERTS],
            place: (0, 0),
            player,
            thread,
            making: None,
            saving: None,
            browse: None,
            file,
            menu: None,
            note: if missed { t("This project cannot be read").into() } else { String::new() },
            drag: None,
            hits: Hits::new(),
            scroll: Scroll::default(),
            page: 0,
            zoom: 1.6,
            left: 0.0,
            top: 84.0,
            zoom2: 0.12,
            left2: 0.0,
            grid: Rect::default(),
            snap: 2,
            chord: 0,
            in_scale: prefs.on("studio_scale"),
            picked: BTreeSet::new(),
            copied: Vec::new(),
            last: (STEP * 2, 100),
            pointer: (0.0, 0.0),
            lead_scale: 1.0,
            boxed: None,
            lit: HashMap::new(),
            rng: Rng::new(),
            prefs,
        };
        s.sync();
        s
    }

    /// The song changed: tell the player, make the sounds it lacks.
    fn sync(&mut self) {
        self.pat = self.pat.min(self.song.patterns.len() - 1);
        self.ch = self.ch.min(self.song.channels.len() - 1);
        let mut p = self.player.lock().unwrap();
        p.song = Some(Arc::new(self.song.clone()));
        (p.pattern, p.whole, p.click) = (self.pat, self.whole, self.click);
        if self.making.is_none() {
            let all = self.song.sounds();
            let need: Vec<Sound> = all.iter().filter(|s| !p.waves.contains_key(s)).cloned().collect();
            p.waves.retain(|s, _| all.contains(s));
            if !need.is_empty() {
                self.making = Some(kit::background(move || need.into_iter().map(|s| (s.clone(), beat::make(&s))).collect()));
            }
        }
    }

    /// Remember the song as it is, before it is changed.
    fn mark(&mut self) {
        if self.undo.last() != Some(&self.song) {
            self.undo.push(self.song.clone());
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
    }

    fn step_back(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        // A press that changed nothing left the same song behind.
        while from.last() == Some(&self.song) {
            from.pop();
        }
        if let Some(s) = from.pop() {
            to.push(std::mem::replace(&mut self.song, s));
            self.picked.clear();
            self.sync();
        }
    }

    fn load(&mut self, song: Song) {
        self.song = song;
        (self.undo, self.redo) = (Vec::new(), Vec::new());
        (self.ch, self.pat, self.strip, self.page, self.left, self.left2) = (0, 0, 0, 0, 0.0, 0.0);
        self.picked.clear();
        self.sync();
    }

    fn notes(&self) -> &[Note] {
        &self.song.patterns[self.pat].notes[self.ch]
    }
    fn notes_mut(&mut self) -> &mut Vec<Note> {
        &mut self.song.patterns[self.pat].notes[self.ch]
    }

    /// Hear a key of the selected channel; `held` until it is let go.
    fn sound(&mut self, key: u8, held: bool) {
        self.lit.insert(key, Instant::now());
        let mut p = self.player.lock().unwrap();
        p.press(self.ch, key, 100, if held { None } else { Some(STEP * 2) });
        drop(p);
        self.thread.unpark();
    }

    /// A key played by hand: heard, and written down while recording.
    fn played(&mut self, key: u8) {
        self.sound(key, false);
        if self.rec && self.playing && self.tick != u32::MAX {
            if let Some(now) = self.here(self.tick) {
                let snap = SNAPS[self.snap].0;
                let at = (now + snap / 2) / snap * snap % self.song.patterns[self.pat].len;
                if !self.notes().iter().any(|n| n.at == at && n.key == key) {
                    self.mark();
                    self.notes_mut().push(Note { at, len: STEP * 2, key, vel: 100 });
                    self.sync();
                }
            }
        }
    }

    /// Tick of the selected pattern that sounds at `tick` of the playlist.
    fn here(&self, tick: u32) -> Option<u32> {
        if !self.whole {
            return Some(tick);
        }
        let c = self.song.clips.iter().find(|c| c.pattern == self.pat && c.at <= tick && tick < c.at + c.len)?;
        Some((tick - c.at) % self.song.patterns[self.pat].len)
    }

    /// The key steps of the rack play on channel `i`.
    fn step_key(&self, i: usize) -> u8 {
        let c = &self.song.channels[i];
        if matches!(c.kind, Kind::Synth(_)) { self.song.snap(c.low() + 12) } else { MIDDLE }
    }

    fn set_step(&mut self, i: usize, step: u32, on: bool) {
        let key = self.step_key(i);
        let list = &mut self.song.patterns[self.pat].notes[i];
        let there = |n: &Note| n.at / STEP == step;
        if !on {
            list.retain(|n| !there(n));
        } else if !list.iter().any(there) {
            list.push(Note { at: step * STEP, len: STEP, key, vel: 100 });
        }
        self.sync();
    }

    fn random(&mut self) {
        self.mark();
        let steps = self.song.patterns[self.pat].len / STEP;
        let kind = self.song.channels[self.ch].kind;
        let low = self.song.channels[self.ch].low();
        let mut out = Vec::new();
        let r = &mut self.rng;
        let one = |s: u32, vel: f32| Note { at: s * STEP, len: STEP, key: MIDDLE, vel: vel as u8 };
        for s in 0..steps {
            let p = match kind {
                Kind::Drum(0 | 8) => if s % 8 == 0 { 1.0 } else if s % 2 == 0 { 0.18 } else { 0.04 },
                Kind::Drum(1 | 2) => if s % 8 == 4 { 1.0 } else { 0.05 },
                Kind::Drum(3 | 9) => if s % 2 == 0 { 0.95 } else { 0.25 },
                _ => 0.14,
            };
            if !matches!(kind, Kind::Synth(_)) && r.next() < p {
                out.push(one(s, 70.0 + r.next() * 50.0));
            }
        }
        if let Kind::Synth(_) = kind {
            // A walk over the scale.
            let sc = SCALES[self.song.scale].1;
            let (n, mut at, mut row) = (sc.len() as f32, 0, sc.len() as f32);
            while at < steps {
                let len = [1, 2, 2, 3, 4][(r.next() * 4.99) as usize];
                if r.next() < 0.8 {
                    row = (row + (r.next() - 0.5) * 5.0).round().clamp(0.0, n * 2.0);
                    let key = low + self.song.root + sc[row as usize % sc.len()] + 12 * (row as usize / sc.len()) as u8;
                    out.push(Note { at: at * STEP, len: (len * STEP).min((steps - at) * STEP), key, vel: (75.0 + r.next() * 45.0) as u8 });
                }
                at += len;
            }
        }
        *self.notes_mut() = out;
        self.picked.clear();
    }

    fn play(&mut self, from: u32) {
        self.playing = true;
        let mut p = self.player.lock().unwrap();
        p.start(from);
        drop(p);
        self.thread.unpark();
    }

    fn stop(&mut self) {
        self.playing = false;
        self.player.lock().unwrap().stop();
        self.tick = u32::MAX;
    }

    fn value(&self, p: P) -> f32 {
        let (c, i) = (&self.song.channels[self.ch], &self.song.inserts[self.strip]);
        match p {
            P::Bpm => (self.song.bpm as f32 - 60.0) / 140.0,
            P::Swing => self.song.swing / 0.6,
            P::Vol(k) => self.song.channels[k].vol,
            P::Pan => c.pan * 0.5 + 0.5,
            P::Tone => c.tone,
            P::Attack => c.attack,
            P::Release => c.release,
            P::Fader(k) => self.song.inserts[k].vol,
            P::Side => i.pan * 0.5 + 0.5,
            P::Eq(b) => i.eq[b] * 0.5 + 0.5,
            P::Drive => i.drive,
            P::Squeeze => i.squeeze,
            P::Chorus => i.chorus,
            P::Delay => i.delay,
            P::Reverb => i.reverb,
            P::Feedback => self.song.feedback / 0.9,
            P::Room => self.song.room,
        }
        .clamp(0.0, 1.0)
    }

    fn set(&mut self, p: P, f: f32) {
        let f = (f.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        // The middle is easy to find.
        let two = if (f - 0.5).abs() < 0.03 { 0.0 } else { f * 2.0 - 1.0 };
        let (c, i) = (&mut self.song.channels[self.ch], &mut self.song.inserts[self.strip]);
        match p {
            P::Bpm => self.song.bpm = 60 + (f * 140.0).round() as u32,
            P::Swing => self.song.swing = f * 0.6,
            P::Vol(k) => self.song.channels[k].vol = f,
            P::Pan => c.pan = two,
            P::Tone => c.tone = two * 0.5 + 0.5,
            P::Attack => c.attack = f,
            P::Release => c.release = two * 0.5 + 0.5,
            P::Fader(k) => self.song.inserts[k].vol = f,
            P::Side => i.pan = two,
            P::Eq(b) => i.eq[b] = two,
            P::Drive => i.drive = f,
            P::Squeeze => i.squeeze = f,
            P::Chorus => i.chorus = f,
            P::Delay => i.delay = f,
            P::Reverb => i.reverb = f,
            P::Feedback => self.song.feedback = f * 0.9,
            P::Room => self.song.room = f,
        }
        self.sync();
    }

    fn slide(&mut self, p: P, x: f32, y: f32) {
        let Some(r) = self.hits.rect(|w| *w == Hit::Slide(p)) else { return };
        let f = if matches!(p, P::Fader(_)) { 1.0 - (y - r.y) / r.h } else { (x - r.x) / r.w };
        self.set(p, f);
    }

    fn ask(&mut self, what: Asking, ext: &str) {
        let _ = std::fs::create_dir_all(folder());
        let name = self.file.as_ref().and_then(|f| f.file_stem()).map_or(t("project").to_string(), |n| n.to_string_lossy().into_owned());
        let b = match what {
            Asking::Open => Browse::open("Open a project", &folder(), vec!["json"]),
            Asking::Save => Browse::save("Save the project", &folder(), &format!("{name}.json")),
            Asking::Export => Browse::save("Export", &folder(), &format!("{name}.{ext}")),
            Asking::Sound => {
                let from = self.song.channels.iter().rev().find_map(|c| c.file.parent().filter(|p| p.is_dir()).map(Path::to_path_buf));
                Browse::open("Add a sound", &from.unwrap_or_else(|| leafy_core::paths::home().join("Music")), SOUNDS.to_vec())
            }
        };
        self.browse = Some((what, b));
    }

    fn chosen(&mut self, what: Asking, p: PathBuf) {
        match what {
            Asking::Open => match std::fs::read_to_string(&p).ok().and_then(|t| Song::from_json(&t)) {
                Some(s) => {
                    self.load(s);
                    self.file = Some(p);
                    self.note.clear();
                }
                None => self.note = t("This project cannot be read").into(),
            },
            Asking::Save => {
                let p = if p.extension().is_some_and(|x| x == "json") { p } else { PathBuf::from(format!("{}.json", p.display())) };
                match leafy_core::fsio::save(&p, self.song.to_json().as_bytes()) {
                    Ok(()) => {
                        self.note = format!("{}{}", t("Saved: "), p.display());
                        self.file = Some(p);
                    }
                    Err(e) => self.note = e.to_string(),
                }
            }
            Asking::Export => {
                let p = if p.extension().is_some() { p } else { PathBuf::from(format!("{}.wav", p.display())) };
                let waves = self.player.lock().unwrap().waves.clone();
                let song = self.song.clone();
                // An empty playlist: the pattern, twice.
                let pattern = song.clips.is_empty().then_some(self.pat);
                self.note = t("Exporting…").into();
                self.saving = Some(kit::background(move || export(p, song, waves, pattern)));
            }
            Asking::Sound => {
                self.mark();
                let name: String = p.file_stem().map(|n| n.to_string_lossy().chars().take(18).collect()).unwrap_or_default();
                self.song.add_channel(Channel { name, file: p, ..Channel::new(Kind::File) });
                self.ch = self.song.channels.len() - 1;
                self.sync();
            }
        }
    }

    fn act(&mut self, h: Hit) {
        let menu = self.menu.take();
        match h {
            Hit::Play => return if self.playing { self.stop() } else { self.play(0) },
            Hit::Whole(w) => {
                self.whole = w;
                if self.playing {
                    self.play(0);
                }
            }
            Hit::Rec => self.rec = !self.rec,
            Hit::Click => self.click = !self.click,
            Hit::Undo => return self.step_back(true),
            Hit::Redo => return self.step_back(false),
            Hit::Menu(m) => self.menu = (menu != Some(m)).then_some(m),
            Hit::View(v) => {
                self.view = v;
                if v == 1 {
                    self.look_at_notes();
                }
            }
            Hit::Pattern(i) => {
                self.pat = i;
                self.page = 0;
                self.picked.clear();
            }
            Hit::PatternNew | Hit::PatternClone => {
                self.mark();
                let mut p = self.song.patterns[self.pat].clone();
                if h == Hit::PatternNew {
                    p.notes = vec![Vec::new(); self.song.channels.len()];
                }
                p.name.clear();
                self.song.patterns.push(p);
                self.pat = self.song.patterns.len() - 1;
                self.picked.clear();
            }
            Hit::PatternDrop if self.song.patterns.len() > 1 => {
                self.mark();
                self.song.remove_pattern(self.pat);
                self.picked.clear();
            }
            Hit::Longer | Hit::Shorter => {
                self.mark();
                let p = &mut self.song.patterns[self.pat];
                let bars = p.len / BAR;
                p.len = BAR * if h == Hit::Longer { (bars * 2).clamp(1, 32) } else { (bars / 2).max(1) };
                self.page = 0;
            }
            Hit::Root | Hit::Scale => {
                self.mark();
                if h == Hit::Root {
                    self.song.root = (self.song.root + 1) % 12;
                } else {
                    self.song.scale = (self.song.scale + 1) % SCALES.len();
                }
            }
            Hit::Channel(i) => {
                if self.ch != i {
                    self.ch = i;
                    self.picked.clear();
                } else {
                    let k = self.step_key(i);
                    self.sound(k, false);
                }
            }
            Hit::Mute(i) => self.song.channels[i].mute = !self.song.channels[i].mute,
            Hit::Solo(i) => self.song.channels[i].solo = !self.song.channels[i].solo,
            Hit::Roll(i) => {
                (self.ch, self.view) = (i, 1);
                self.picked.clear();
                self.look_at_notes();
            }
            Hit::Page(p) => self.page = p,
            Hit::Add(Kind::File) => self.ask(Asking::Sound, ""),
            Hit::Add(kind) if self.song.channels.len() < 64 => {
                self.mark();
                self.song.add_channel(Channel::new(kind));
                self.ch = self.song.channels.len() - 1;
                self.picked.clear();
            }
            Hit::Drop if self.song.channels.len() > 1 => {
                self.mark();
                self.song.remove_channel(self.ch);
                self.picked.clear();
            }
            Hit::Clone if self.song.channels.len() < 64 => {
                self.mark();
                let c = self.song.channels[self.ch].clone();
                self.song.add_channel(c);
                for p in &mut self.song.patterns {
                    let n = p.notes[self.ch].clone();
                    *p.notes.last_mut().unwrap() = n;
                }
                self.ch = self.song.channels.len() - 1;
            }
            Hit::Up | Hit::Down => {
                let to = if h == Hit::Up { self.ch.checked_sub(1) } else { Some(self.ch + 1) };
                if let Some(to) = to.filter(|t| *t < self.song.channels.len()) {
                    self.mark();
                    self.song.channels.swap(self.ch, to);
                    self.song.patterns.iter_mut().for_each(|p| p.notes.swap(self.ch, to));
                    self.ch = to;
                }
            }
            Hit::Instrument(i) => {
                self.mark();
                let c = &mut self.song.channels[self.ch];
                (c.kind, c.name) = (Kind::Synth(i), String::new());
                self.sync();
                let k = self.step_key(self.ch);
                self.sound(k, false);
            }
            Hit::To(i) => {
                self.mark();
                self.song.channels[self.ch].insert = i;
            }
            Hit::Random => self.random(),
            Hit::Clear => {
                self.mark();
                self.notes_mut().clear();
                self.picked.clear();
            }
            Hit::Snap => self.snap = (self.snap + 1) % SNAPS.len(),
            Hit::Chord => self.chord = (self.chord + 1) % CHORDS.len(),
            Hit::InScale => self.in_scale = !self.in_scale,
            Hit::Straighten => {
                self.mark();
                let (snap, all, picked) = (SNAPS[self.snap].0, self.picked.is_empty(), self.picked.clone());
                let len = self.song.patterns[self.pat].len;
                for (i, n) in self.notes_mut().iter_mut().enumerate().filter(|(i, _)| all || picked.contains(i)) {
                    let _ = i;
                    n.at = (n.at + snap / 2) / snap * snap % len;
                }
            }
            Hit::Strip(i) => self.strip = i,
            Hit::StripMute(i) => self.song.inserts[i].mute = !self.song.inserts[i].mute,
            Hit::Echo => {
                const GAPS: [u32; 5] = [2, 3, 4, 6, 8];
                self.song.echo = GAPS[(GAPS.iter().position(|g| *g == self.song.echo).unwrap_or(0) + 1) % GAPS.len()];
            }
            Hit::New => {
                self.load(Song::empty());
                self.file = None;
            }
            Hit::Open => self.ask(Asking::Open, ""),
            Hit::Save => self.ask(Asking::Save, ""),
            Hit::Export(e) => self.ask(Asking::Export, e),
            _ => {}
        }
        self.sync();
    }

    /// Bring the notes of the channel into the piano roll's view.
    fn look_at_notes(&mut self) {
        let keys: Vec<u8> = self.notes().iter().map(|n| n.key).collect();
        let mid = match (keys.iter().min(), keys.iter().max()) {
            (Some(a), Some(b)) => (*a as f32 + *b as f32) * 0.5,
            _ => self.step_key(self.ch) as f32 + 4.0,
        };
        self.top = mid + 13.0;
        self.left = 0.0;
    }

    // ------------------------------------------------------------ painting

    fn mini(&mut self, ui: &mut Ui, r: Rect, text: &str, on: bool, tint: Color, h: Hit) {
        let c = &ui.theme.roles;
        let (bg, fg) = if on { (tint, c.on_primary) } else { (ui.theme.control(), c.on_surface_variant) };
        let k = ui.press_scale(&format!("{h:?}"), r);
        let d = ui::scaled(r, k);
        leafy_shell::pane(ui.scene, ui.theme, d, Corners::uniform(d.h * if on { 0.3 } else { 0.5 }), bg);
        ui::label_centered(ui, text, ui::BOLD, 12.0, d, fg);
        self.hits.add(r, h);
    }

    /// Chips one after another, wrapped to `a`; `at` is where the next goes.
    fn chip(&mut self, ui: &mut Ui, a: Rect, at: &mut (f32, f32), text: &str, on: bool, h: Hit) {
        let s = ui.scale;
        let w = kit::text_width(ui, text, ui::BOLD, 13.0) + 24.0 * s;
        if at.0 > a.x && at.0 + w > a.right() {
            *at = (a.x, at.1 + 38.0 * s);
        }
        let r = kit::chip(ui, &format!("{h:?}"), at.0, at.1, text, on);
        self.hits.add_in(r, a, h);
        at.0 += w + 6.0 * s;
    }

    fn icon(&mut self, ui: &mut Ui, a: Rect, at: &mut (f32, f32), ch: char, on: bool, enabled: bool, h: Hit) {
        let s = ui.scale;
        if at.0 > a.x && at.0 + 32.0 * s > a.right() {
            *at = (a.x, at.1 + 38.0 * s);
        }
        let r = Rect::new(at.0, at.1, 32.0 * s, 32.0 * s);
        ui::icon_button(ui, &format!("{h:?}"), r, ch, on, enabled);
        if enabled {
            self.hits.add(r, h);
        }
        at.0 += 38.0 * s;
    }

    /// A labelled slider; returns where the next one goes.
    fn param(&mut self, ui: &mut Ui, a: Rect, y: f32, name: &str, value: String, p: P) -> f32 {
        let track = kit::slider(ui, a, y, t(name), &value, self.value(p));
        self.hits.add_in(track, a, Hit::Slide(p));
        y + 50.0 * ui.scale
    }

    fn paint_top(&mut self, ui: &mut Ui, a: Rect) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let h = 40.0 * s;
        let mut at = (a.x, a.y);
        let play = Rect::new(at.0, at.1, 72.0 * s, h);
        let k = ui.press_scale("play", play);
        let hov = ui.hover_mix("play", play);
        let on = ui.fx.mix("playing", self.playing as u8 as f32);
        leafy_shell::pane(ui.scene, ui.theme, play, Corners::uniform(h * (0.5 - 0.2 * on)), c.primary.mix(c.on_primary, hov * 0.12));
        ui::icon(ui, play, if self.playing { '\u{e46c}' } else { glyph::PLAY }, 20.0 * k, c.on_primary);
        self.hits.add(play, Hit::Play);
        at.0 = play.right() + 10.0 * s;
        let room = |at: &mut (f32, f32), w: f32| {
            if at.0 > a.x && at.0 + w > a.right() {
                *at = (a.x, at.1 + h + 6.0 * s);
            }
        };
        let (can, again) = (self.undo.last().is_some_and(|u| self.undo.len() > 1 || *u != self.song), !self.redo.is_empty());
        // The dot of recording is drawn over an empty place.
        let list = [
            (' ', t("Record what you play"), self.rec, true),
            ('\u{ec8e}', t("Metronome"), self.click, true),
            (glyph::UNDO, t("Undo"), false, can),
            ('\u{e036}', t("Redo"), false, again),
        ];
        let rects = ui::tools(ui, "top", at.0, at.1, h, &list);
        let dot = Rect::new(rects[0].x + (rects[0].w - 13.0 * s) * 0.5, rects[0].y + (h - 13.0 * s) * 0.5, 13.0 * s, 13.0 * s);
        ui.scene.push_solid(dot, dot.h * 0.5, if self.rec { c.on_primary } else { c.error });
        at.0 = rects[3].right() + 10.0 * s;
        for (r, (hit, on)) in rects.into_iter().zip([(Hit::Rec, true), (Hit::Click, true), (Hit::Undo, can), (Hit::Redo, again)]) {
            if on {
                self.hits.add(r, hit);
            }
        }
        // What plays: the pattern over and over, or the playlist.
        let seg_w = (kit::text_width(ui, t("Pattern"), ui::BOLD, 14.0) + kit::text_width(ui, t("Song"), ui::BOLD, 14.0)).max(90.0 * s) + 60.0 * s;
        room(&mut at, seg_w);
        let seg = Rect::new(at.0, at.1, seg_w, h);
        for (i, r) in ui::segmented(ui, "whole", seg, &[(t("Pattern"), '\0'), (t("Song"), '\0')], self.whole as usize).into_iter().enumerate() {
            self.hits.add(r, Hit::Whole(i == 1));
        }
        at.0 = seg.right() + 10.0 * s;
        // The display: where it is, the tempo and the swing (drag a number).
        let tick = if self.playing && self.tick != u32::MAX { self.tick } else { 0 };
        let cells = [
            (format!("{}.{}", tick / BAR + 1, tick % BAR / (STEP * 4) + 1), "", 62.0, None),
            (self.song.bpm.to_string(), "BPM", 86.0, Some(P::Bpm)),
            (format!("{:.0}%", self.song.swing * 100.0), "swing", 98.0, Some(P::Swing)),
        ];
        let wide: f32 = cells.iter().map(|c| c.2 * s).sum();
        room(&mut at, wide);
        leafy_shell::pane(ui.scene, ui.theme, Rect::new(at.0, at.1, wide, h), leafy_render::Corners::uniform(14.0 * s), c.container_lowest);
        for (i, (big, small, w, p)) in cells.into_iter().enumerate() {
            let r = Rect::new(at.0, at.1, w * s, h);
            if let Some(p) = p {
                let hov = ui.hover_mix(&format!("lcd{i}"), r);
                ui.scene.push_solid(ui::scaled(r, 0.9), 10.0 * s, c.primary.with_alpha(0.14 * hov));
                self.hits.add(r, Hit::Slide(p));
            }
            let x = ui::label(ui, &big, ui::BOLD, 17.0, r.x + 14.0 * s, r.y + h * 0.5, if i == 0 { c.on_surface } else { c.primary }, r);
            ui::label(ui, small, ui::REGULAR, 11.0, x + 5.0 * s, r.y + h * 0.56, c.on_surface_variant, r);
            at.0 += w * s;
        }
        at.0 += 10.0 * s;
        let fw = kit::text_width(ui, t("File"), ui::BOLD, 14.0) + 34.0 * s;
        room(&mut at, fw);
        let file = Rect::new(if at.1 == a.y { a.right() - fw } else { at.0 }, at.1, fw, h);
        ui::pill_button(ui, "file", file, None, t("File"), false);
        self.hits.add(file, Hit::Menu(Menu::File));
        at.1 += 8.0 * s;
        at.1 + 40.0 * s
    }

    /// Views and the pattern worked on.
    fn paint_tabs(&mut self, ui: &mut Ui, a: Rect, y: f32) -> f32 {
        let s = ui.scale;
        let mut at = (a.x, y);
        let names = [(t("Channels"), '\0'), (t("Piano roll"), '\0'), (t("Playlist"), '\0'), (t("Mixer"), '\0')];
        let tabs = Rect::new(a.x, y, (430.0 * s).min(a.w), 36.0 * s);
        for (i, r) in ui::segmented(ui, "view", tabs, &names, self.view).into_iter().enumerate() {
            self.hits.add(r, Hit::View(i));
        }
        if self.view == 3 {
            return y + 46.0 * s;
        }
        at.0 = tabs.right() + 14.0 * s;
        if at.0 + 300.0 * s > a.right() {
            at = (a.x, y + 42.0 * s);
        } else {
            at.1 += 2.0 * s;
        }
        let name = self.song.pattern_name(self.pat);
        self.chip(ui, a, &mut at, &name, self.menu == Some(Menu::Pattern), Hit::Menu(Menu::Pattern));
        self.icon(ui, a, &mut at, glyph::PLUS, false, true, Hit::PatternNew);
        if self.view < 2 {
            let bars = self.song.patterns[self.pat].len / BAR;
            self.mini(ui, Rect::new(at.0, at.1, 32.0 * s, 32.0 * s), "−", false, Color::BLACK, Hit::Shorter);
            let text = format!("{}{bars}", t("Bars: "));
            let w = kit::text_width(ui, &text, ui::BOLD, 13.0);
            ui::label(ui, &text, ui::BOLD, 13.0, at.0 + 40.0 * s, at.1 + 16.0 * s, ui.theme.roles.on_surface, a);
            self.mini(ui, Rect::new(at.0 + 48.0 * s + w, at.1, 32.0 * s, 32.0 * s), "+", false, Color::BLACK, Hit::Longer);
        }
        at.1 + 42.0 * s
    }

    fn paint_rack(&mut self, ui: &mut Ui, body: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let wide = body.w >= 860.0 * s;
        let side = if wide { 270.0 * s } else { 0.0 };
        let keys_h = 74.0 * s;
        let list = Rect::new(body.x, body.y, body.w - side - if wide { 10.0 * s } else { 0.0 }, body.h - keys_h - 10.0 * s);
        ui::pane(ui.scene, ui.theme, list, Corners::uniform(24.0 * s), ui.theme.card());
        let inner = Rect::new(list.x + 10.0 * s, list.y + 10.0 * s, list.w - 20.0 * s, list.h - 20.0 * s);
        let (row_h, gap) = (42.0 * s, 4.0 * s);
        let roomy = inner.w >= 620.0 * s;
        let name_w = if roomy { 132.0 * s } else { 92.0 * s };
        let lead = 24.0 * s + 34.0 * s + name_w + if roomy { 96.0 * s } else { 8.0 * s };
        // As many whole bars as fit with steps one can hit.
        let p = self.song.patterns[self.pat].clone();
        let bars = p.len / BAR;
        let room = inner.w - lead - 40.0 * s;
        let show = ((room / (15.0 * s * 16.0)) as u32).clamp(1, bars);
        self.page = self.page.min((bars - 1) / show);
        let first = self.page * show * 16;
        let steps = show * 16;
        let cw = room / steps as f32;

        let start = ui.scene.cmds.len();
        let before = std::mem::replace(&mut self.hits, Hits::new());
        let mut y = inner.y - self.scroll.at;
        let now = (self.playing && self.tick != u32::MAX).then(|| self.here(self.tick)).flatten().map(|t| t / STEP);
        for i in 0..self.song.channels.len() {
            let ch = self.song.channels[i].clone();
            let r = Rect::new(inner.x, y, inner.w, row_h);
            y += row_h + gap;
            if r.bottom() < inner.y || r.y > inner.bottom() {
                continue;
            }
            let on = self.ch == i;
            let color = tint(i, ui.theme);
            let heard = self.song.heard(&ch);
            // Lamp: lit when it is heard; pressing mutes.
            let lamp = Rect::new(r.x + 3.0 * s, r.y + (row_h - 14.0 * s) * 0.5, 14.0 * s, 14.0 * s);
            ui.scene.push_solid(lamp, 7.0 * s, if heard { color } else { c.surface_variant });
            self.hits.add(Rect::new(r.x, r.y, 22.0 * s, row_h), Hit::Mute(i));
            self.mini(ui, Rect::new(r.x + 24.0 * s, r.y + 7.0 * s, 28.0 * s, 28.0 * s), "S", ch.solo, c.tertiary, Hit::Solo(i));
            let nr = Rect::new(r.x + 58.0 * s, r.y + 4.0 * s, name_w, row_h - 8.0 * s);
            let mix = ui.fx.mix(&format!("ch{i}"), on as u8 as f32);
            let hov = ui.hover_mix(&format!("chh{i}"), nr);
            leafy_shell::pane(ui.scene, ui.theme, nr, Corners::uniform(nr.h * (0.5 - 0.2 * mix)), ui.theme.control().mix(c.container_highest, hov).mix(c.secondary_container, mix));
            let name = ui::fit(ui, &ch.label(), ui::BOLD, 13.0, nr.w - 22.0 * s);
            ui::label(ui, &name, ui::BOLD, 13.0, nr.x + 12.0 * s, nr.y + nr.h * 0.5, c.on_surface.mix(c.on_secondary_container, mix).with_alpha(if heard { 1.0 } else { 0.5 }), inner);
            self.hits.add(nr, Hit::Channel(i));
            if roomy {
                let v = Rect::new(nr.right() + 8.0 * s, r.y + (row_h - 16.0 * s) * 0.5, 72.0 * s, 16.0 * s);
                leafy_shell::widgets::slider(ui.scene, v, ch.vol, ui.theme, s);
                self.hits.add(v, Hit::Slide(P::Vol(i)));
            }
            let grid = Rect::new(r.x + lead, r.y + 4.0 * s, room, row_h - 8.0 * s);
            let notes = &p.notes[i];
            let key = self.step_key(i);
            // A tune made in the piano roll: a small picture of it.
            let tune = notes.iter().any(|n| n.at % STEP != 0 || n.len != STEP || n.key != key);
            if tune {
                ui.scene.push_solid(grid, 8.0 * s, c.on_surface.with_alpha(0.07));
                preview(ui, grid, notes, first * STEP, steps * STEP, color, grid);
                if let Some(n) = now.filter(|n| (first..first + steps).contains(n)) {
                    ui.scene.push_solid(Rect::new(grid.x + (n - first) as f32 * cw, grid.y, cw, grid.h), 4.0 * s, c.primary.with_alpha(0.25));
                }
                self.hits.add(grid, Hit::Roll(i));
            } else {
                let w = (cw * 0.84).min(cw - 1.0);
                for st in 0..steps {
                    let at = first + st;
                    let note = notes.iter().find(|n| n.at / STEP == at);
                    let r = Rect::new(grid.x + st as f32 * cw, grid.y, w, grid.h);
                    let col = match note {
                        Some(n) => color.with_alpha(0.45 + 0.55 * n.vel as f32 / 127.0),
                        None => c.on_surface.with_alpha(if st / 4 % 2 == 0 { 0.14 } else { 0.07 }),
                    };
                    let col = if now == Some(at) { col.mix(Color::WHITE, if note.is_some() { 0.5 } else { 0.25 }) } else { col };
                    ui.scene.push_solid(r, (w * 0.3).min(8.0 * s), col);
                }
                self.hits.add(grid, Hit::Steps(i));
            }
            let roll = Rect::new(r.right() - 32.0 * s, r.y + 6.0 * s, 30.0 * s, 30.0 * s);
            ui::icon_button(ui, &format!("roll{i}"), roll, glyph::MUSIC_NOTE, false, true);
            self.hits.add(roll, Hit::Roll(i));
        }
        let mut at = (inner.x, y + 4.0 * s);
        self.chip(ui, inner, &mut at, t("Add a channel"), self.menu == Some(Menu::Add), Hit::Menu(Menu::Add));
        if show < bars {
            for i in 0..bars.div_ceil(show) {
                let (a, b) = (i * show + 1, ((i + 1) * show).min(bars));
                let text = if a == b { format!("{} {a}", t("bar")) } else { format!("{a}–{b}") };
                self.chip(ui, inner, &mut at, &text, i == self.page, Hit::Page(i));
            }
        }
        let height = at.1 + 36.0 * s + self.scroll.at - inner.y;
        ui.scene.clip_from(start, inner);
        let mine = std::mem::replace(&mut self.hits, before);
        self.hits.extend_in(mine, inner);
        self.scroll.fit(inner, height);
        self.scroll.bar(ui);

        if wide {
            self.paint_channel(ui, Rect::new(body.right() - side, body.y, side, body.h));
        }
        self.paint_keys(ui, Rect::new(body.x, list.bottom() + 10.0 * s, list.w, keys_h));
    }

    /// Everything about the selected channel.
    fn paint_channel(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), ui.theme.card());
        let a = Rect::new(r.x + 16.0 * s, r.y + 12.0 * s, r.w - 32.0 * s, r.h - 24.0 * s);
        let ch = self.song.channels[self.ch].clone();
        let name = ui::fit(ui, &ch.label(), ui::BOLD, 16.0, a.w);
        ui::label(ui, &name, ui::BOLD, 16.0, a.x, a.y + 12.0 * s, c.on_surface, a);
        let mut at = (a.x, a.y + 30.0 * s);
        self.icon(ui, a, &mut at, leafy_apps::icon::CARET_UP, false, self.ch > 0, Hit::Up);
        self.icon(ui, a, &mut at, glyph::COPY, false, true, Hit::Clone);
        self.icon(ui, a, &mut at, glyph::TRASH, false, self.song.channels.len() > 1, Hit::Drop);
        at = (a.x, at.1 + 38.0 * s);
        self.chip(ui, a, &mut at, t("Random"), false, Hit::Random);
        self.chip(ui, a, &mut at, t("Clear"), false, Hit::Clear);
        let mut y = at.1 + 44.0 * s;
        let percent = |v: f32| format!("{:.0}%", v * 100.0);
        let two = |v: f32| if v == 0.0 { t("middle").to_string() } else { format!("{:+.0}", v * 100.0) };
        y = self.param(ui, a, y, "Volume", percent(ch.vol), P::Vol(self.ch));
        y = self.param(ui, a, y, "Left and right", two(ch.pan), P::Pan);
        if let Kind::Synth(now) = ch.kind {
            y = self.param(ui, a, y, "Darker or brighter", two(ch.tone * 2.0 - 1.0), P::Tone);
            y = self.param(ui, a, y, "Soft start", percent(ch.attack), P::Attack);
            y = self.param(ui, a, y, "Tail", two(ch.release * 2.0 - 1.0), P::Release);
            let names = SYNTHS.map(|p| t(p.name));
            y = kit::chips(ui, &mut self.hits, "inst", a, y, t("Instrument"), &names, Some(now as usize), |i| Hit::Instrument(i as u8));
        }
        let strips: Vec<String> = (0..INSERTS).map(|i| if i == 0 { t("Main").to_string() } else { i.to_string() }).collect();
        let strips: Vec<&str> = strips.iter().map(String::as_str).collect();
        kit::chips(ui, &mut self.hits, "to", a, y, t("Strip of the mixer"), &strips, Some(ch.insert), Hit::To);
    }

    /// Two octaves to press, with the computer's keys on them.
    fn paint_keys(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let low = self.song.channels[self.ch].low();
        let white: Vec<u8> = (0..29).map(|i| low + i).filter(|k| !is_black(*k)).collect();
        let w = r.w / white.len() as f32;
        let color = tint(self.ch, ui.theme);
        let name = |k: u8| -> String {
            let i = (k - low) as usize;
            let ch = if i < 12 { LOW_KEYS.chars().nth(i) } else { HIGH_KEYS.chars().nth(i - 12) };
            ch.map_or(String::new(), |c| c.to_uppercase().collect())
        };
        let lit = |k: u8, m: &HashMap<u8, Instant>| m.get(&k).map_or(0.0, |t| (1.0 - t.elapsed().as_secs_f32() / 0.25).max(0.0));
        for (i, k) in white.iter().enumerate() {
            let d = Rect::new(r.x + i as f32 * w, r.y, w - 2.0 * s, r.h);
            let hov = ui.hover_mix(&format!("key{k}"), d);
            let l = lit(*k, &self.lit);
            leafy_shell::pane(ui.scene, ui.theme, d, ui::row_corners(1, 3, 0.0, (w * 0.25).min(9.0 * s)), ui.theme.control().mix(c.container_highest, hov).mix(color, l));
            let fg = if self.song.in_scale(*k) { c.on_surface } else { c.on_surface.with_alpha(0.35) };
            ui::label_centered(ui, &name(*k), ui::BOLD, 12.0, Rect::new(d.x, d.bottom() - 26.0 * s, d.w, 20.0 * s), fg.mix(c.on_primary, l));
        }
        for i in 0..29u8 {
            let k = low + i;
            if is_black(k) {
                let left = white.iter().filter(|x| **x < k).count() as f32;
                let d = Rect::new(r.x + left * w - w * 0.32, r.y, w * 0.62, r.h * 0.56);
                let l = lit(k, &self.lit);
                leafy_shell::pane(ui.scene, ui.theme, d, leafy_render::Corners::uniform((w * 0.2).min(7.0 * s)), c.surface.mix(c.on_surface, 0.12).mix(color, l));
                let fg = if self.song.in_scale(k) { c.on_surface } else { c.on_surface.with_alpha(0.35) };
                ui::label_centered(ui, &name(k), ui::BOLD, 10.5, Rect::new(d.x, d.bottom() - 20.0 * s, d.w, 16.0 * s), fg);
            }
        }
        self.hits.add(r, Hit::Keys);
        self.grid = r;
    }

    /// The key of the small keyboard at a point.
    fn small_key(&self, x: f32, y: f32) -> u8 {
        let r = self.grid;
        let low = self.song.channels[self.ch].low();
        let white: Vec<u8> = (0..29).map(|i| low + i).filter(|k| !is_black(*k)).collect();
        let w = r.w / white.len() as f32;
        if y < r.y + r.h * 0.56 {
            for k in (0..29).map(|i| low + i).filter(|k| is_black(*k)) {
                let left = white.iter().filter(|x| **x < k).count() as f32;
                if ((r.x + left * w - w * 0.32)..(r.x + left * w + w * 0.3)).contains(&x) {
                    return k;
                }
            }
        }
        white[(((x - r.x) / w).max(0.0) as usize).min(white.len() - 1)]
    }

    fn roll_key_h(&self, s: f32) -> f32 {
        15.0 * s
    }

    fn paint_roll(&mut self, ui: &mut Ui, body: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let mut at = (body.x, body.y);
        for (text, on, h) in [
            (self.song.channels[self.ch].label(), false, Hit::Channel((self.ch + 1) % self.song.channels.len())),
            (format!("{}{}", t("Grid: "), t(SNAPS[self.snap].1)), false, Hit::Snap),
            (t(CHORDS[self.chord].0).to_string(), self.chord > 0, Hit::Chord),
            (format!("{} {}", NOTES[self.song.root as usize], ""), false, Hit::Root),
            (t(SCALES[self.song.scale].0).to_string(), false, Hit::Scale),
            (t("Only the scale").to_string(), self.in_scale, Hit::InScale),
            (t("Straighten").to_string(), false, Hit::Straighten),
            (t("Random").to_string(), false, Hit::Random),
        ] {
            self.chip(ui, body, &mut at, text.trim(), on, h);
        }
        let y = at.1 + 40.0 * s;
        let card = Rect::new(body.x, y, body.w, body.bottom() - y);
        ui::pane(ui.scene, ui.theme, card, Corners::uniform(20.0 * s), ui.theme.card());
        let kw = 54.0 * s;
        let (rh, vh) = (24.0 * s, 64.0 * s);
        let g = Rect::new(card.x + kw + 8.0 * s, card.y + rh, card.w - kw - 18.0 * s, card.h - rh - vh - 10.0 * s);
        self.grid = g;
        let kh = self.roll_key_h(s);
        let z = self.zoom * s;
        let len = self.song.patterns[self.pat].len;
        self.left = self.left.clamp(0.0, (len as f32 - g.w / z).max(0.0));
        self.top = self.top.clamp((g.h / kh).min(127.0) + 11.0, 127.0);
        let start = ui.scene.cmds.len();
        // Rows of keys: those outside the scale are darker.
        let last = (self.top - g.h / kh).floor().max(0.0) as i32;
        for k in last..=(self.top.ceil() as i32).min(127) {
            let r = Rect::new(g.x, g.y + (self.top - k as f32) * kh, g.w, kh - 1.0);
            let k = k as u8;
            let a = if k % 12 == self.song.root { 0.11 } else if self.song.in_scale(k) { 0.065 } else { 0.02 };
            ui.scene.push_solid(r, 0.0, c.on_surface.with_alpha(a));
        }
        self.lines(ui, g, self.left, z, len);
        // Other channels, faintly.
        let xy = |n: &Note, left: f32, top: f32| Rect::new(g.x + (n.at as f32 - left) * z, g.y + (top - n.key as f32) * kh, (n.len as f32 * z - 1.0).max(3.0 * s), kh - 1.0);
        for (i, l) in self.song.patterns[self.pat].notes.iter().enumerate().filter(|(i, _)| *i != self.ch && matches!(self.song.channels[*i].kind, Kind::Synth(_))) {
            let _ = i;
            for n in l {
                let r = xy(n, self.left, self.top);
                if r.right() > g.x && r.x < g.right() {
                    ui.scene.push_solid(r, 3.0 * s, c.on_surface.with_alpha(0.13));
                }
            }
        }
        let color = tint(self.ch, ui.theme);
        let now = (self.playing && self.tick != u32::MAX).then(|| self.here(self.tick)).flatten();
        for (i, n) in self.notes().iter().enumerate() {
            let r = xy(n, self.left, self.top);
            if r.right() < g.x || r.x > g.right() || r.bottom() < g.y || r.y > g.bottom() {
                continue;
            }
            let picked = self.picked.contains(&i);
            let sounds = now.is_some_and(|t| n.at <= t && t < n.at + n.len);
            let col = color.mix(c.surface, 0.45 * (1.0 - n.vel as f32 / 127.0));
            let col = if sounds { col.mix(Color::WHITE, 0.45) } else { col };
            if picked {
                let o = 2.0 * s;
                ui.scene.push_solid(Rect::new(r.x - o, r.y - o, r.w + 2.0 * o, r.h + 2.0 * o), 5.0 * s, c.on_surface);
            }
            ui.scene.push_solid(r, 3.5 * s, col);
            if r.w > 26.0 * s {
                ui::label(ui, &key_name(n.key), ui::BOLD, 9.5, r.x + 4.0 * s, r.y + r.h * 0.5, c.on_primary, r);
            }
        }
        if let Some(t) = now {
            ui.scene.push_solid(Rect::new(g.x + (t as f32 - self.left) * z, g.y, 2.0 * s, g.h), 1.0 * s, c.primary);
        }
        if let Some(b) = self.boxed {
            ui.scene.push_solid(b, 4.0 * s, c.primary.with_alpha(0.2));
        }
        ui.scene.clip_from(start, g);
        // Keys on the left.
        let start = ui.scene.cmds.len();
        for k in last..=(self.top.ceil() as i32).min(127) {
            let r = Rect::new(card.x + 8.0 * s, g.y + (self.top - k as f32) * kh, kw - 2.0 * s, kh - 1.0);
            let k = k as u8;
            let l = self.lit.get(&k).map_or(0.0, |t| (1.0 - t.elapsed().as_secs_f32() / 0.25).max(0.0));
            let base = if is_black(k) { c.surface.mix(c.on_surface, 0.08) } else { c.on_surface.mix(c.surface, 0.22) };
            ui.scene.push_solid(if is_black(k) { Rect::new(r.x, r.y, r.w * 0.66, r.h) } else { r }, 3.0 * s, base.mix(color, l));
            if k % 12 == 0 {
                ui::label(ui, &key_name(k), ui::BOLD, 9.5, r.right() - 20.0 * s, r.y + r.h * 0.5, c.surface, r);
            }
        }
        let keys = Rect::new(card.x + 8.0 * s, g.y, kw, g.h);
        ui.scene.clip_from(start, keys);
        self.hits.add(keys, Hit::Keys);
        self.hits.add(g, Hit::Grid);
        self.ruler(ui, Rect::new(g.x, card.y, g.w, rh), self.left, z, len, Hit::Ruler);
        // How hard every note is struck.
        let v = Rect::new(g.x, g.bottom() + 6.0 * s, g.w, vh - 6.0 * s);
        ui.scene.push_solid(v, 6.0 * s, c.on_surface.with_alpha(0.04));
        ui::label(ui, t("Strength"), ui::REGULAR, 11.0, card.x + 12.0 * s, v.y + v.h * 0.5, c.on_surface_variant, card);
        let start = ui.scene.cmds.len();
        for (i, n) in self.notes().iter().enumerate() {
            let x = g.x + (n.at as f32 - self.left) * z;
            let h = (v.h - 4.0 * s) * n.vel as f32 / 127.0;
            let w = 5.0 * s;
            ui.scene.push_solid(Rect::new(x, v.bottom() - h, w, h), w * 0.4, if self.picked.contains(&i) { c.on_surface } else { color });
        }
        ui.scene.clip_from(start, v);
        self.hits.add(v, Hit::Vels);
    }

    /// Lines of steps, beats and bars.
    fn lines(&self, ui: &mut Ui, g: Rect, left: f32, z: f32, len: u32) {
        let c = ui.theme.roles.clone();
        let s = ui.scale;
        let mut step = STEP;
        while step as f32 * z < 7.0 * s {
            step *= 4;
        }
        let mut at = (left / step as f32) as u32 * step;
        while at <= len && g.x + (at as f32 - left) * z <= g.right() {
            let a = if at % BAR == 0 { 0.32 } else if at % (STEP * 4) == 0 { 0.16 } else { 0.07 };
            ui.scene.push_solid(Rect::new(g.x + (at as f32 - left) * z, g.y, 1.0, g.h), 0.0, c.on_surface.with_alpha(a));
            at += step;
        }
        // Past the end.
        let end = g.x + (len as f32 - left) * z;
        if end < g.right() {
            ui.scene.push_solid(Rect::new(end, g.y, g.right() - end, g.h), 0.0, c.surface.with_alpha(0.35));
        }
    }

    fn ruler(&mut self, ui: &mut Ui, r: Rect, left: f32, z: f32, len: u32, h: Hit) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let mut by = BAR;
        while by as f32 * z < 34.0 * s {
            by *= 2;
        }
        let mut at = (left / by as f32) as u32 * by;
        while at < len && r.x + (at as f32 - left) * z < r.right() {
            let x = r.x + (at as f32 - left) * z;
            ui::label(ui, &(at / BAR + 1).to_string(), ui::BOLD, 11.0, x.max(r.x) + 4.0 * s, r.y + r.h * 0.5, c.on_surface_variant, r);
            at += by;
        }
        self.hits.add(r, h);
    }

    fn paint_list(&mut self, ui: &mut Ui, body: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, body, Corners::uniform(20.0 * s), ui.theme.card());
        let rh = 26.0 * s;
        let g = Rect::new(body.x + 10.0 * s, body.y + rh, body.w - 20.0 * s, body.h - rh - 36.0 * s);
        self.grid = g;
        let z = self.zoom2 * s;
        let lh = g.h / LANES as f32;
        // Always some empty bars to put things in.
        let len = (self.song.end() + 8 * BAR).max(((g.w / z) as u32).div_ceil(BAR) * BAR);
        self.left2 = self.left2.clamp(0.0, (len as f32 - g.w / z).max(0.0));
        let start = ui.scene.cmds.len();
        for l in 0..LANES {
            ui.scene.push_solid(Rect::new(g.x, g.y + l as f32 * lh, g.w, lh - 2.0 * s), 6.0 * s, c.on_surface.with_alpha(if l % 2 == 0 { 0.05 } else { 0.03 }));
        }
        self.lines(ui, g, self.left2, z, len);
        for clip in &self.song.clips {
            let r = Rect::new(g.x + (clip.at as f32 - self.left2) * z, g.y + clip.lane as f32 * lh, clip.len as f32 * z - 2.0 * s, lh - 2.0 * s);
            if r.right() < g.x || r.x > g.right() {
                continue;
            }
            let color = tint(clip.pattern, ui.theme);
            ui.scene.push_solid(r, 8.0 * s, color.with_alpha(0.32));
            let head = Rect::new(r.x, r.y, r.w, (15.0 * s).min(r.h));
            ui.scene.push_solid_corners(head, Corners { tl: 8.0 * s, tr: 8.0 * s, br: 0.0, bl: 0.0 }, color);
            let name = ui::fit(ui, &self.song.pattern_name(clip.pattern), ui::BOLD, 10.5, r.w - 12.0 * s);
            ui::label(ui, &name, ui::BOLD, 10.5, r.x + 6.0 * s, head.y + head.h * 0.5, c.on_primary, r);
            let p = &self.song.patterns[clip.pattern];
            let inside = Rect::new(r.x, head.bottom() + 1.0 * s, r.w, r.bottom() - head.bottom() - 3.0 * s);
            if inside.h > 6.0 * s {
                let kinds = &self.song.channels;
                let all: Vec<Note> = p.notes.iter().enumerate().flat_map(|(i, l)| l.iter().map(move |n| if matches!(kinds[i].kind, Kind::Synth(_)) { *n } else { Note { key: 30u8.saturating_sub(i as u8), ..*n } })).collect();
                let mut at = 0;
                while at < clip.len {
                    let part = Rect::new(inside.x + at as f32 * z, inside.y, p.len as f32 * z, inside.h);
                    preview(ui, part, &all, 0, p.len, color, inside);
                    if at > 0 {
                        ui.scene.push_solid(Rect::new(part.x, inside.y, 1.0, inside.h), 0.0, color.with_alpha(0.5));
                    }
                    at += p.len;
                }
            }
        }
        if self.whole && self.playing && self.tick != u32::MAX {
            ui.scene.push_solid(Rect::new(g.x + (self.tick as f32 - self.left2) * z, g.y, 2.0 * s, g.h), 1.0 * s, c.primary);
        }
        ui.scene.clip_from(start, g);
        self.hits.add(g, Hit::Lanes);
        self.ruler(ui, Rect::new(g.x, body.y, g.w, rh), self.left2, z, len, Hit::Bars);
        let hint = ui::fit(ui, t("Click: put the chosen pattern. Drag its end to repeat it. Right button: remove. Ctrl and wheel: zoom."), ui::REGULAR, 12.0, g.w);
        ui::label(ui, &hint, ui::REGULAR, 12.0, g.x + 4.0 * s, body.bottom() - 17.0 * s, c.on_surface_variant, body);
    }

    fn paint_mixer(&mut self, ui: &mut Ui, body: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let wide = body.w >= 760.0 * s;
        let side = if wide { 290.0 * s } else { 0.0 };
        let board = Rect::new(body.x, body.y, body.w - side - if wide { 10.0 * s } else { 0.0 }, if wide { body.h } else { body.h * 0.45 });
        let gap = 6.0 * s;
        let w = (board.w - gap * (INSERTS as f32 - 1.0)) / INSERTS as f32;
        for i in 0..INSERTS {
            let r = Rect::new(board.x + (w + gap) * i as f32, board.y, w, board.h);
            let set = self.song.inserts[i];
            let on = ui.fx.mix(&format!("strip{i}"), (self.strip == i) as u8 as f32);
            let hov = ui.hover_mix(&format!("striph{i}"), r);
            leafy_shell::pane(ui.scene, ui.theme, r, Corners::uniform((18.0 * s).min(w * 0.3)), ui.theme.card().mix(c.container_highest, hov * 0.4).mix(c.secondary_container, on));
            self.hits.add(r, Hit::Strip(i));
            let name = if i == 0 { t("Main").to_string() } else { i.to_string() };
            let fg = c.on_surface.mix(c.on_secondary_container, on);
            ui::label_centered(ui, &ui::fit(ui, &name, ui::BOLD, 13.0, w - 6.0 * s), ui::BOLD, 13.0, Rect::new(r.x, r.y + 6.0 * s, w, 22.0 * s), fg);
            // Who plays through it.
            let who: Vec<String> = self.song.channels.iter().filter(|c| c.insert == i).map(Channel::label).collect();
            let who = ui::fit(ui, &who.join(", "), ui::REGULAR, 10.0, w - 8.0 * s);
            ui::label_centered(ui, &who, ui::REGULAR, 10.0, Rect::new(r.x, r.y + 26.0 * s, w, 16.0 * s), fg.with_alpha(0.7));
            let mh = 28.0 * s;
            self.mini(ui, Rect::new(r.x + (w - mh) * 0.5, r.bottom() - mh - 8.0 * s, mh, mh), "M", set.mute, c.error, Hit::StripMute(i));
            let f = Rect::new(r.x, r.y + 50.0 * s, w, (r.h - 50.0 * s - mh - 20.0 * s).max(30.0 * s));
            // A thin track with a cap to hold, the meter beside it.
            let cap = Rect::new(r.x + w * 0.5 - (w * 0.5).min(30.0 * s) * 0.8, f.bottom() - 9.0 * s - (f.h - 18.0 * s) * set.vol - 9.0 * s, (w * 0.5).min(30.0 * s), 18.0 * s);
            let track = Rect::new(cap.x + cap.w * 0.5 - 1.5 * s, f.y + 6.0 * s, 3.0 * s, f.h - 12.0 * s);
            ui.scene.push_solid(track, 1.5 * s, c.on_surface_variant.with_alpha(0.35));
            let meter = Rect::new(cap.right() + 5.0 * s, track.y, (w * 0.1).clamp(4.0 * s, 8.0 * s), track.h);
            ui.scene.push_solid(meter, meter.w * 0.5, c.on_surface_variant.with_alpha(0.16));
            let v = (self.peaks[i].max(1e-4).log10() * 20.0 / 48.0 + 1.0).clamp(0.0, 1.0);
            if meter.h * v > 1.0 {
                let col = if set.mute { c.outline } else if self.peaks[i] > 0.95 { c.error } else { c.primary };
                ui.scene.push_solid(Rect::new(meter.x, meter.bottom() - meter.h * v, meter.w, meter.h * v), meter.w * 0.5, col);
            }
            leafy_shell::pane(ui.scene, ui.theme, cap, leafy_render::Corners::uniform(5.4 * s), if set.mute { c.outline } else { c.on_surface.mix(c.primary, on) });
            ui.scene.push_solid(Rect::new(cap.x + 5.0 * s, cap.y + 8.0 * s, cap.w - 10.0 * s, 2.0 * s), s, c.surface.with_alpha(0.6));
            self.hits.add(f, Hit::Slide(P::Fader(i)));
        }
        let r = if wide { Rect::new(body.right() - side, body.y, side, body.h) } else { Rect::new(body.x, board.bottom() + 10.0 * s, body.w, body.bottom() - board.bottom() - 10.0 * s) };
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), ui.theme.card());
        let inner = Rect::new(r.x + 16.0 * s, r.y + 12.0 * s, r.w - 32.0 * s, r.h - 24.0 * s);
        let start = ui.scene.cmds.len();
        let before = std::mem::replace(&mut self.hits, Hits::new());
        let i = self.song.inserts[self.strip];
        let name = if self.strip == 0 { t("Main").to_string() } else { format!("{} {}", t("Strip"), self.strip) };
        let top = inner.y - self.scroll.at;
        let tall = Rect::new(inner.x, top - 1.0, inner.w, 2000.0 * s);
        ui::label(ui, &name, ui::BOLD, 16.0, inner.x, top + 12.0 * s, c.on_surface, inner);
        let mut y = top + 34.0 * s;
        let two = |v: f32| if v == 0.0 { "0".to_string() } else { format!("{:+.0} dB", v * 15.0) };
        let percent = |v: f32| if v < 0.01 { t("Off").to_string() } else { format!("{:.0}%", v * 100.0) };
        y = self.param(ui, tall, y, "Left and right", if i.pan == 0.0 { t("middle").to_string() } else { format!("{:+.0}", i.pan * 100.0) }, P::Side);
        for (b, name) in ["Lows", "Mids", "Highs"].into_iter().enumerate() {
            y = self.param(ui, tall, y, name, two(i.eq[b]), P::Eq(b));
        }
        y = self.param(ui, tall, y, "Overdrive", percent(i.drive), P::Drive);
        y = self.param(ui, tall, y, "Compressor", percent(i.squeeze), P::Squeeze);
        y = self.param(ui, tall, y, "Chorus", percent(i.chorus), P::Chorus);
        if self.strip > 0 {
            y = self.param(ui, tall, y, "Echo", percent(i.delay), P::Delay);
            y = self.param(ui, tall, y, "Reverb", percent(i.reverb), P::Reverb);
        }
        ui::label(ui, t("The echo and the room of every strip"), ui::REGULAR, 12.0, inner.x, y + 8.0 * s, c.on_surface_variant, inner);
        y += 24.0 * s;
        let mut at = (inner.x, y);
        self.chip(ui, tall, &mut at, &format!("{}{}", t("Echo every (steps): "), self.song.echo), false, Hit::Echo);
        y += 42.0 * s;
        y = self.param(ui, tall, y, "How long the echo goes on", percent(self.song.feedback / 0.9), P::Feedback);
        y = self.param(ui, tall, y, "Size of the room", percent(self.song.room), P::Room);
        ui.scene.clip_from(start, inner);
        let mine = std::mem::replace(&mut self.hits, before);
        self.hits.extend_in(mine, inner);
        self.scroll.fit(inner, y - top);
        self.scroll.bar(ui);
    }

    fn paint_menu(&mut self, ui: &mut Ui, area: Rect, m: Menu) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let items: Vec<(String, char, Hit, bool)> = match m {
            Menu::File => vec![
                (t("New project").into(), glyph::PLUS, Hit::New, false),
                (t("Open…").into(), glyph::FOLDER, Hit::Open, false),
                (t("Save…").into(), glyph::NOTE, Hit::Save, false),
                (t("Export to WAV…").into(), glyph::MUSIC_NOTE, Hit::Export("wav"), false),
                (t("Export to FLAC…").into(), glyph::MUSIC_NOTE, Hit::Export("flac"), false),
                (t("Export to MP3…").into(), glyph::MUSIC_NOTE, Hit::Export("mp3"), false),
            ],
            Menu::Add => {
                let mut v = vec![(t("Own sound…").to_string(), glyph::FOLDER, Hit::Add(Kind::File), false)];
                v.extend(SYNTHS.iter().enumerate().map(|(i, p)| (t(p.name).to_string(), glyph::MUSIC_NOTE, Hit::Add(Kind::Synth(i as u8)), false)));
                v.extend(DRUMS.iter().enumerate().map(|(i, p)| (t(p.1).to_string(), '\0', Hit::Add(Kind::Drum(i as u8)), false)));
                v
            }
            Menu::Pattern => {
                let mut v: Vec<_> = (0..self.song.patterns.len()).map(|i| (self.song.pattern_name(i), '\0', Hit::Pattern(i), i == self.pat)).collect();
                v.push((t("Copy this pattern").into(), glyph::COPY, Hit::PatternClone, false));
                if self.song.patterns.len() > 1 {
                    v.push((t("Delete this pattern").into(), glyph::TRASH, Hit::PatternDrop, false));
                }
                v
            }
        };
        let at = self.hits.rect(|h| *h == Hit::Menu(m)).unwrap_or(area);
        let count = items.len();
        let row = 40.0 * s;
        // As many columns as it takes to fit in the window.
        let most = ((area.h - 60.0 * s) / row).max(3.0) as usize;
        let cols = items.len().div_ceil(most.min(13));
        let per = items.len().div_ceil(cols);
        let w = 190.0 * s;
        let gap = 2.0 * s;
        let (mw, mh) = (w * cols as f32 - gap, per as f32 * row - gap);
        let x = at.x.min(area.right() - mw - 8.0 * s).max(area.x + 8.0 * s);
        let y = if at.bottom() + 6.0 * s + mh <= area.bottom() - 8.0 * s { at.bottom() + 6.0 * s } else { (area.bottom() - mh - 8.0 * s).max(area.y + 8.0 * s) };
        let r = Rect::new(x, y, mw, mh);
        // Nothing under it can be pressed.
        self.hits.add(r, Hit::Menu(m));
        for i in 0..cols {
            let n = per.min(count - i * per) as f32;
            ui::menu_shadow(ui, Rect::new(r.x + i as f32 * w, r.y, w - gap, n * row - gap), 18.0 * s);
        }
        for (i, (text, ch, h, on)) in items.into_iter().enumerate() {
            let d = Rect::new(r.x + (i / per) as f32 * w, r.y + (i % per) as f32 * row, w - gap, row - gap);
            let col = per.min(count - i / per * per);
            let corners = if on { Corners::uniform(d.h * 0.3) } else { ui::row_corners(i % per, col, 18.0 * s, 5.0 * s) };
            let hov = ui.hover_mix(&format!("menu{i}"), d);
            ui::pane(ui.scene, ui.theme, d, corners, if on { c.secondary_container } else { c.container_high.mix(c.container_highest, hov) });
            let mut x = d.x + 14.0 * s;
            if ch != '\0' {
                ui::icon(ui, Rect::new(d.x + 8.0 * s, d.y, 28.0 * s, row), ch, 17.0, c.on_surface_variant);
                x = d.x + 42.0 * s;
            } else if let Hit::Pattern(i) = h {
                ui.scene.push_solid(Rect::new(x, d.y + row * 0.5 - 5.0 * s, 10.0 * s, 10.0 * s), 5.0 * s, tint(i, ui.theme));
                x += 20.0 * s;
            }
            let text = ui::fit(ui, &text, ui::REGULAR, 14.0, d.right() - x - 8.0 * s);
            ui::label(ui, &text, ui::REGULAR, 14.0, x, d.y + row * 0.5, if on { c.on_secondary_container } else { c.on_surface }, d);
            self.hits.add(d, h);
        }
    }

    // -------------------------------------------------------------- mouse

    /// Tick and key under a point of the piano roll.
    fn spot(&self, x: f32, y: f32, s: f32) -> (i64, i32) {
        let tick = self.left + (x - self.grid.x) / (self.zoom * s);
        let key = self.top - (y - self.grid.y) / self.roll_key_h(s);
        (tick.floor() as i64, key.ceil().clamp(0.0, 127.0) as i32)
    }

    /// The note under a point, and whether it is held by its end.
    fn note_at(&self, x: f32, y: f32, s: f32) -> Option<(usize, bool)> {
        let (tick, key) = self.spot(x, y, s);
        let i = self.notes().iter().rposition(|n| n.key as i32 == key && n.at as i64 <= tick && tick < (n.at + n.len) as i64)?;
        let n = self.notes()[i];
        let end = self.grid.x + ((n.at + n.len) as f32 - self.left) * self.zoom * s;
        let w = n.len as f32 * self.zoom * s;
        Some((i, end - x < (w * 0.35).min(9.0 * s)))
    }

    fn fit_key(&self, k: i32) -> u8 {
        let k = k.clamp(0, 127) as u8;
        if self.in_scale { self.song.snap(k) } else { k }
    }

    fn press_grid(&mut self, cx: &mut Cx, x: f32, y: f32) {
        let s = cx.scale;
        let snap = SNAPS[self.snap].0;
        if cx.ctrl {
            self.drag = Some(Drag::Box((x, y)));
            return;
        }
        let from = self.spot(x, y, s);
        if let Some((i, end)) = self.note_at(x, y, s) {
            self.mark();
            if !self.picked.contains(&i) {
                if !cx.shift {
                    self.picked.clear();
                }
                self.picked.insert(i);
            }
            let n = self.notes()[i];
            self.last = (n.len, n.vel);
            let was = self.picked.iter().map(|i| (*i, self.notes()[*i])).collect();
            self.drag = Some(if end { Drag::Size { from: from.0, was } } else { Drag::Move { from, was, moved: false } });
            self.sound(n.key, true);
            return;
        }
        let len = self.song.patterns[self.pat].len;
        if from.0 < 0 || from.0 >= len as i64 {
            return;
        }
        // An empty place: a new note (or chord) as long as the last one.
        self.mark();
        self.picked.clear();
        let at = from.0 as u32 / snap * snap;
        let key = self.fit_key(from.1);
        let (l, vel) = self.last;
        for up in CHORDS[self.chord].1 {
            let k = key + up;
            if k < 128 {
                self.notes_mut().push(Note { at, len: l, key: k, vel });
                let i = self.notes().len() - 1;
                self.picked.insert(i);
                self.sound(k, true);
            }
        }
        let was = self.picked.iter().map(|i| (*i, self.notes()[*i])).collect();
        self.drag = Some(Drag::Move { from: (at as i64, key as i32), was, moved: false });
        self.sync();
    }

    fn rub(&mut self, x: f32, y: f32, s: f32) {
        if let Some((i, _)) = self.note_at(x, y, s) {
            self.notes_mut().remove(i);
            self.picked.clear();
            self.sync();
        }
    }

    /// Tick and lane under a point of the playlist.
    fn lane_spot(&self, x: f32, y: f32, s: f32) -> (i64, u8) {
        let tick = self.left2 + (x - self.grid.x) / (self.zoom2 * s);
        (tick.floor() as i64, (((y - self.grid.y) / (self.grid.h / LANES as f32)).max(0.0) as u8).min(LANES - 1))
    }

    fn clip_at(&self, x: f32, y: f32, s: f32) -> Option<(usize, bool)> {
        let (tick, lane) = self.lane_spot(x, y, s);
        let i = self.song.clips.iter().rposition(|c| c.lane == lane && c.at as i64 <= tick && tick < (c.at + c.len) as i64)?;
        let c = self.song.clips[i];
        let end = self.grid.x + ((c.at + c.len) as f32 - self.left2) * self.zoom2 * s;
        Some((i, end - x < (c.len as f32 * self.zoom2 * s * 0.35).min(10.0 * s)))
    }

    /// Clips land on beats when that is wide enough to aim at, else on bars.
    fn clip_snap(&self) -> u32 {
        if self.zoom2 * STEP as f32 * 4.0 >= 12.0 { STEP * 4 } else { BAR }
    }

    fn down(&mut self, cx: &mut Cx, x: f32, y: f32, button: u32) {
        let s = cx.scale;
        let hit = self.hits.at(x, y);
        if self.menu.is_some() {
            return;
        }
        if button == BTN_MIDDLE {
            let was = if self.view == 2 { (self.left2, 0.0) } else { (self.left, self.top) };
            self.drag = Some(Drag::View { from: (x, y), was });
            return;
        }
        match (hit, button) {
            (Some(Hit::Steps(i)), BTN_LEFT | BTN_RIGHT) => {
                let Some(step) = self.step_under(i, x) else { return };
                self.mark();
                let on = button == BTN_LEFT && !self.song.patterns[self.pat].notes[i].iter().any(|n| n.at / STEP == step);
                self.drag = Some(Drag::Paint(i, on));
                self.ch = i;
                self.set_step(i, step, on);
                if on && !self.playing {
                    let k = self.step_key(i);
                    self.sound(k, false);
                }
            }
            (Some(Hit::Slide(p)), BTN_LEFT) => {
                self.mark();
                if let P::Fader(i) = p {
                    self.strip = i;
                }
                if matches!(p, P::Bpm | P::Swing) {
                    self.drag = Some(Drag::Turn(p, self.value(p), x - y));
                } else {
                    self.drag = Some(Drag::Slide(p));
                    self.slide(p, x, y);
                }
            }
            // Back to how it was made.
            (Some(Hit::Slide(p)), BTN_RIGHT) => {
                self.mark();
                let f = match p {
                    P::Pan | P::Side | P::Eq(_) | P::Tone | P::Release | P::Room => 0.5,
                    P::Vol(_) | P::Fader(_) => 0.8,
                    P::Bpm => 0.43,
                    P::Feedback => 0.44,
                    _ => 0.0,
                };
                self.set(p, f);
            }
            (Some(Hit::Grid), BTN_LEFT) => self.press_grid(cx, x, y),
            (Some(Hit::Grid), BTN_RIGHT) => {
                self.mark();
                self.drag = Some(Drag::Rub);
                self.rub(x, y, s);
            }
            (Some(Hit::Vels), BTN_LEFT) => {
                self.mark();
                self.drag = Some(Drag::Loud);
                self.loud(x, y, s);
            }
            (Some(Hit::Keys), BTN_LEFT) => {
                let k = if self.view == 0 { self.small_key(x, y) } else { self.spot(x, y, s).1 as u8 };
                self.drag = Some(Drag::Key(k));
                self.sound(k, true);
            }
            (Some(Hit::Ruler | Hit::Bars), BTN_LEFT) => {
                self.drag = Some(Drag::Seek);
                self.seek(x, s);
            }
            (Some(Hit::Lanes), BTN_LEFT) => {
                self.mark();
                if let Some((i, end)) = self.clip_at(x, y, s) {
                    let c = self.song.clips.remove(i);
                    // The one held is painted over the others.
                    self.song.clips.push(c);
                    let i = self.song.clips.len() - 1;
                    self.pat = c.pattern;
                    self.drag = Some(if end { Drag::ClipSize(i) } else { Drag::ClipMove { i, off: self.lane_spot(x, y, s).0 - c.at as i64 } });
                } else {
                    let (tick, lane) = self.lane_spot(x, y, s);
                    let snap = self.clip_snap();
                    let at = tick.max(0) as u32 / snap * snap;
                    self.song.clips.push(Clip { pattern: self.pat, lane, at, len: self.song.patterns[self.pat].len });
                    self.drag = Some(Drag::ClipMove { i: self.song.clips.len() - 1, off: tick - at as i64 });
                }
                self.sync();
            }
            (Some(Hit::Lanes), BTN_RIGHT) => {
                self.mark();
                self.drag = Some(Drag::ClipRub);
                self.rub_clip(x, y, s);
            }
            _ => {}
        }
    }

    fn rub_clip(&mut self, x: f32, y: f32, s: f32) {
        if let Some((i, _)) = self.clip_at(x, y, s) {
            self.song.clips.remove(i);
            self.sync();
        }
    }

    fn step_under(&self, i: usize, x: f32) -> Option<u32> {
        let r = self.hits.rect(|h| *h == Hit::Steps(i))?;
        let bars = self.song.patterns[self.pat].len / BAR;
        let s = self.lead_scale;
        let show = ((r.w / (15.0 * s * 16.0)) as u32).clamp(1, bars);
        let f = (x - r.x) / r.w;
        (0.0..1.0).contains(&f).then(|| self.page * show * 16 + (f * (show * 16) as f32) as u32)
    }

    fn seek(&mut self, x: f32, s: f32) {
        let (left, z, len) = if self.view == 2 { (self.left2, self.zoom2 * s, self.song.end()) } else { (self.left, self.zoom * s, self.song.patterns[self.pat].len) };
        let at = (left + (x - self.grid.x) / z).max(0.0) as u32 / (STEP * 4) * (STEP * 4);
        let whole = self.view == 2;
        if self.whole != whole {
            self.whole = whole;
            self.sync();
        }
        if at < len {
            self.play(at);
        }
    }

    /// The force of the notes nearest to the pointer.
    fn loud(&mut self, x: f32, y: f32, s: f32) {
        let Some(r) = self.hits.rect(|h| *h == Hit::Vels) else { return };
        let vel = ((1.0 - (y - r.y) / r.h) * 127.0).clamp(1.0, 127.0) as u8;
        let tick = self.left + (x - self.grid.x) / (self.zoom * s);
        let picked = self.picked.clone();
        let far = 10.0 / self.zoom;
        let near = |n: &Note| (n.at as f32 - tick).abs();
        let Some(best) = self.notes().iter().map(near).min_by(f32::total_cmp).filter(|d| *d <= far) else { return };
        for (i, n) in self.notes_mut().iter_mut().enumerate() {
            if (near(n) - best).abs() < 0.5 && (picked.is_empty() || picked.contains(&i) || picked.len() == 1) {
                n.vel = vel;
            }
        }
        self.last.1 = vel;
        self.sync();
    }

    fn moved(&mut self, cx: &mut Cx, x: f32, y: f32) {
        let s = cx.scale;
        self.pointer = (x, y);
        let snap = SNAPS[self.snap].0 as i64;
        let len = self.song.patterns[self.pat].len;
        let Some(mut drag) = self.drag.take() else { return };
        match &mut drag {
            Drag::Slide(p) => self.slide(*p, x, y),
            // Right or up: more.
            Drag::Turn(p, was, from) => {
                let f = *was + (x - y - *from) / (280.0 * s);
                self.set(*p, f);
            }
            Drag::Paint(i, on) => {
                if let Some(step) = self.step_under(*i, x) {
                    self.set_step(*i, step, *on);
                }
            }
            Drag::Move { from, was, moved } => {
                let (tick, key) = self.spot(x, y, s);
                let first = was.iter().map(|w| w.1.at).min().unwrap_or(0) as i64;
                let last = was.iter().map(|w| w.1.at).max().unwrap_or(0) as i64;
                let by = ((tick - from.0) as f32 / snap as f32).round() as i64 * snap;
                let by = by.clamp(-first, (len as i64 - snap - last).max(-first));
                let up = key - from.1;
                if by != 0 || up != 0 || *moved {
                    let new = !*moved;
                    *moved = true;
                    let mut heard = None;
                    for (i, w) in was.iter() {
                        let k = if up == 0 { w.key } else { self.fit_key(w.key as i32 + up) };
                        let n = &mut self.notes_mut()[*i];
                        if n.key != k {
                            heard = Some((n.key, k));
                        }
                        (n.at, n.key) = ((w.at as i64 + by) as u32, k);
                    }
                    if let Some((old, k)) = heard.filter(|_| was.len() == 1 || new) {
                        self.player.lock().unwrap().let_go(self.ch, old);
                        self.sound(k, true);
                    }
                    self.sync();
                }
            }
            Drag::Size { from, was } => {
                let by = ((self.spot(x, y, s).0 - *from) as f32 / snap as f32).round() as i64 * snap;
                for (i, w) in was.iter() {
                    let l = (w.len as i64 + by).clamp(snap.min(w.len as i64), 64 * BAR as i64) as u32;
                    self.notes_mut()[*i].len = l;
                    self.last.0 = l;
                }
                self.sync();
            }
            Drag::Rub => self.rub(x, y, s),
            Drag::Box(from) => {
                let r = Rect::new(from.0.min(x), from.1.min(y), (x - from.0).abs(), (y - from.1).abs());
                self.boxed = Some(r);
                let (a, b) = (self.spot(r.x, r.y, s), self.spot(r.right(), r.bottom(), s));
                self.picked = self.notes().iter().enumerate().filter(|(_, n)| (n.at as i64) < b.0 && (n.at + n.len) as i64 > a.0 && (b.1..=a.1).contains(&(n.key as i32))).map(|(i, _)| i).collect();
            }
            Drag::Loud => self.loud(x, y, s),
            Drag::Key(old) => {
                let k = if self.view == 0 { self.small_key(x, y) } else { self.spot(x, y, s).1 as u8 };
                if k != *old {
                    self.player.lock().unwrap().let_go(self.ch, *old);
                    self.sound(k, true);
                    *old = k;
                }
            }
            Drag::Seek => {}
            Drag::ClipMove { i, off } => {
                let (tick, lane) = self.lane_spot(x, y, s);
                let snap = self.clip_snap() as i64;
                let at = ((tick - *off).max(0) as f32 / snap as f32).round() as i64 * snap;
                let c = &mut self.song.clips[*i];
                if (c.at, c.lane) != (at as u32, lane) {
                    (c.at, c.lane) = (at as u32, lane);
                    self.sync();
                }
            }
            Drag::ClipSize(i) => {
                let tick = self.lane_spot(x, y, s).0;
                let snap = self.clip_snap() as i64;
                let c = &mut self.song.clips[*i];
                let l = (((tick - c.at as i64) as f32 / snap as f32).round() as i64 * snap).max(snap.min(c.len as i64)) as u32;
                if c.len != l {
                    c.len = l;
                    self.sync();
                }
            }
            Drag::ClipRub => self.rub_clip(x, y, s),
            Drag::View { from, was } => {
                if self.view == 2 {
                    self.left2 = was.0 - (x - from.0) / (self.zoom2 * s);
                } else {
                    self.left = was.0 - (x - from.0) / (self.zoom * s);
                    self.top = was.1 + (y - from.1) / self.roll_key_h(s);
                }
            }
        }
        self.drag = Some(drag);
    }

    fn wheel(&mut self, cx: &mut Cx, x: f32, dx: f32, dy: f32) {
        let s = cx.scale;
        let (zoom, left, lo, hi) = if self.view == 2 { (&mut self.zoom2, &mut self.left2, 0.02, 1.2) } else { (&mut self.zoom, &mut self.left, 0.15, 8.0) };
        if cx.ctrl {
            // What is under the pointer stays there.
            let at = *left + (x - self.grid.x) / (*zoom * s);
            *zoom = (*zoom * 1.15f32.powf(-dy)).clamp(lo, hi);
            *left = (at - (x - self.grid.x) / (*zoom * s)).max(0.0);
        } else {
            let across = dx + if cx.shift || self.view == 2 { dy } else { 0.0 };
            *left = (*left + across * 48.0 / *zoom).max(0.0);
            if self.view == 1 && !cx.shift {
                self.top -= dy * 3.0;
            }
        }
    }

    fn key(&mut self, k: &Key) {
        let low = |c: char| k.sym | 0x20 == c as u32;
        if k.ctrl {
            match () {
                _ if low('z') && k.shift || low('y') => self.step_back(false),
                _ if low('z') => self.step_back(true),
                _ if low('s') => self.ask(Asking::Save, ""),
                _ if low('o') => self.ask(Asking::Open, ""),
                _ if low('a') => self.picked = (0..self.notes().len()).collect(),
                _ if low('c') || low('x') => {
                    self.copied = self.picked.iter().map(|i| self.notes()[*i]).collect();
                    if low('x') {
                        self.delete();
                    }
                }
                _ if low('v') => {
                    let first = self.copied.iter().map(|n| n.at).min().unwrap_or(0) / BAR * BAR;
                    let view = (self.left / BAR as f32).ceil() as u32 * BAR;
                    let moved: Vec<Note> = self.copied.iter().map(|n| Note { at: n.at - first + view, ..*n }).collect();
                    self.put(moved);
                }
                _ if low('b') => {
                    // Again, right after itself (whole beats).
                    let all: Vec<Note> = if self.picked.is_empty() { self.notes().to_vec() } else { self.picked.iter().map(|i| self.notes()[*i]).collect() };
                    let from = all.iter().map(|n| n.at).min().unwrap_or(0) / (STEP * 4) * (STEP * 4);
                    let to = all.iter().map(|n| n.at + n.len).max().unwrap_or(0).div_ceil(STEP * 4) * (STEP * 4);
                    self.put(all.iter().map(|n| Note { at: n.at + to - from, ..*n }).collect());
                }
                _ => {}
            }
            return;
        }
        match k.sym {
            sym::ESCAPE => {
                self.menu = None;
                self.picked.clear();
            }
            sym::DELETE | sym::BACKSPACE => self.delete(),
            sym::UP | sym::DOWN if self.view == 1 && !self.picked.is_empty() => {
                self.mark();
                let up = k.sym == sym::UP;
                let picked = self.picked.clone();
                let song = self.song.clone();
                let inside = self.in_scale;
                for i in picked {
                    let n = &mut self.notes_mut()[i];
                    // A semitone, or the next key of the scale; Shift: octave.
                    let mut key = n.key as i32;
                    loop {
                        key += if up { 1 } else { -1 } * if k.shift { 12 } else { 1 };
                        if !(0..128).contains(&key) || k.shift || !inside || song.in_scale(key as u8) {
                            break;
                        }
                    }
                    if (0..128).contains(&key) {
                        n.key = key as u8;
                    }
                }
                self.sync();
            }
            sym::LEFT | sym::RIGHT if self.view == 1 && !self.picked.is_empty() => {
                self.mark();
                let (snap, len) = (SNAPS[self.snap].0, self.song.patterns[self.pat].len);
                let picked = self.picked.clone();
                let ok = picked.iter().all(|i| if k.sym == sym::LEFT { self.notes()[*i].at >= snap } else { self.notes()[*i].at + snap < len });
                if ok {
                    for i in picked {
                        let n = &mut self.notes_mut()[i];
                        n.at = if k.sym == sym::LEFT { n.at - snap } else { n.at + snap };
                    }
                    self.sync();
                }
            }
            _ if k.text == " " => {
                if self.playing {
                    self.stop();
                } else {
                    self.play(0);
                }
            }
            _ => {
                let Some(c) = k.text.to_lowercase().chars().next() else { return };
                let i = LOW_KEYS.chars().position(|x| x == c).or_else(|| HIGH_KEYS.chars().position(|x| x == c).map(|i| i + 12));
                if let Some(i) = i {
                    let low = self.song.channels[self.ch].low();
                    self.played(low + i as u8);
                }
            }
        }
    }

    /// Put notes into the pattern (those that fit) and pick them.
    fn put(&mut self, notes: Vec<Note>) {
        self.mark();
        let len = self.song.patterns[self.pat].len;
        self.picked.clear();
        for n in notes.into_iter().filter(|n| n.at < len) {
            self.notes_mut().push(n);
            let i = self.notes().len() - 1;
            self.picked.insert(i);
        }
        self.sync();
    }

    fn delete(&mut self) {
        if self.view == 1 && !self.picked.is_empty() {
            self.mark();
            let picked = std::mem::take(&mut self.picked);
            let mut i = 0;
            self.notes_mut().retain(|_| {
                i += 1;
                !picked.contains(&(i - 1))
            });
            self.sync();
        }
    }
}

/// Notes as a small picture in `r`, ticks `from`..`from + len`.
fn preview(ui: &mut Ui, r: Rect, notes: &[Note], from: u32, len: u32, color: Color, clip: Rect) {
    let (Some(lo), Some(hi)) = (notes.iter().map(|n| n.key).min(), notes.iter().map(|n| n.key).max()) else { return };
    let rows = (hi - lo) as f32 + 1.0;
    let h = (r.h / rows.max(4.0)).max(1.0);
    let z = r.w / len as f32;
    for n in notes.iter().filter(|n| n.at + n.len > from && n.at < from + len) {
        let x = r.x + (n.at as f32 - from as f32) * z;
        let y = r.y + (hi - n.key) as f32 / rows.max(4.0) * r.h + (rows.max(4.0) - rows) * 0.5 * h;
        let (a, b) = (x.max(clip.x), (x + (n.len as f32 * z - 1.0).max(2.0)).min(clip.right()));
        if b > a {
            ui.scene.push_solid(Rect::new(a, y, b - a, (h - 0.5).max(1.0)), (h * 0.3).min(3.0 * ui.scale), color);
        }
    }
}

impl App for Studio {
    fn app_id(&self) -> &'static str {
        "leafy-studio"
    }
    fn title(&self) -> String {
        match &self.file {
            Some(f) => format!("{} – {}", f.file_stem().unwrap_or_default().to_string_lossy(), t("Beat Studio")),
            None => t("Beat Studio").into(),
        }
    }
    fn size(&self) -> (u32, u32) {
        (1160, 760)
    }
    fn min_size(&self) -> (u32, u32) {
        (480, 460)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        self.lead_scale = ui.scale;
        let s = ui.scale;
        let pad = 12.0 * s;
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad);
        let y = self.paint_top(ui, a);
        let y = self.paint_tabs(ui, a, y);
        let mut body = Rect::new(a.x, y, a.w, a.bottom() - y);
        let note = if self.making.is_some() { t("Preparing sounds…").to_string() } else { self.note.clone() };
        if !note.is_empty() {
            body.h -= 22.0 * s;
            let note = ui::fit(ui, &note, ui::REGULAR, 12.5, a.w);
            ui::label(ui, &note, ui::REGULAR, 12.5, a.x + 4.0 * s, a.bottom() - 8.0 * s, ui.theme.roles.on_surface_variant, area);
        }
        match self.view {
            0 => self.paint_rack(ui, body),
            1 => self.paint_roll(ui, body),
            2 => self.paint_list(ui, body),
            _ => self.paint_mixer(ui, body),
        }
        if let Some(m) = self.menu {
            self.paint_menu(ui, area, m);
        }
        if let Some((_, b)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        cx.redraw();
        if let Some((_, b)) = self.browse.as_mut() {
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    if let Some((what, _)) = self.browse.take() {
                        self.chosen(what, p);
                    }
                }
            }
            return;
        }
        if self.drag.is_none() && matches!(self.view, 0 | 3) && self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Down { x, y, button } => self.down(cx, *x, *y, *button),
            Ev::Move(x, y) => self.moved(cx, *x, *y),
            Ev::Up { x, y, button } => {
                self.boxed = None;
                match self.drag.take() {
                    Some(d) => {
                        if matches!(d, Drag::Key(_) | Drag::Move { .. } | Drag::Size { .. }) {
                            let mut p = self.player.lock().unwrap();
                            (0..128).for_each(|k| p.let_go(self.ch, k));
                        }
                    }
                    None if *button == BTN_LEFT && !self.scroll.dragged() => match self.hits.at(*x, *y) {
                        Some(h) => self.act(h),
                        None => self.menu = None,
                    },
                    None => {}
                }
            }
            Ev::Scroll { x, dx, dy, .. } if matches!(self.view, 1 | 2) => self.wheel(cx, *x, *dx, *dy),
            Ev::Key(k) if !k.repeat || matches!(k.sym, sym::UP | sym::DOWN | sym::LEFT | sym::RIGHT) => self.key(k),
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.lit.values().any(|t| t.elapsed() < Duration::from_millis(270))
    }
    fn wakeup(&self) -> Option<Duration> {
        if self.making.is_some() || self.saving.is_some() {
            return Some(Duration::from_millis(60));
        }
        (self.playing || self.peaks.iter().any(|p| *p > 1e-3)).then_some(Duration::from_millis(30))
    }
    fn poll(&mut self) -> bool {
        let mut new = false;
        if let Some(made) = self.making.as_ref().and_then(|r| r.try_recv().ok()) {
            self.player.lock().unwrap().waves.extend(made);
            self.making = None;
            // Changed meanwhile: more may be missing.
            self.sync();
            new = true;
        }
        if let Some(r) = self.saving.as_ref().and_then(|r| r.try_recv().ok()) {
            self.saving = None;
            self.note = match r {
                Ok(p) => format!("{}{}", t("Saved: "), p.display()),
                Err(e) => e,
            };
            new = true;
        }
        let p = self.player.lock().unwrap();
        if self.playing && p.tick != self.tick {
            self.tick = p.tick;
            // Painted again only when something on screen moves.
            let px = |zoom: f32| (p.tick as f32 * zoom * self.lead_scale) as u32;
            let place = match self.view {
                0 => p.tick / STEP,
                1 => px(self.zoom),
                2 if self.whole => px(self.zoom2),
                _ => 0,
            };
            let now = (p.tick / (STEP * 4), place);
            new |= std::mem::replace(&mut self.place, now) != now;
        }
        if self.view == 3 && p.peaks != self.peaks {
            new = true;
        }
        self.peaks = p.peaks;
        drop(p);
        if self.playing && self.follow() {
            new = true;
        }
        new
    }

    fn closing(&mut self) {
        use leafy_core::appset::Change::On;
        kit::keep(&self.prefs, &[("studio_click", On(self.click)), ("studio_scale", On(self.in_scale))]);
        self.player.lock().unwrap().quit = true;
        self.thread.unpark();
        let _ = std::fs::create_dir_all(leafy_core::paths::data_dir());
        let _ = leafy_core::fsio::save(&session_file(), self.song.to_json().as_bytes());
    }
}

impl Studio {
    /// Keep the playing place in view.
    fn follow(&mut self) -> bool {
        if self.drag.is_some() || self.tick == u32::MAX || self.grid.w <= 0.0 {
            return false;
        }
        let s = self.lead_scale;
        let (at, z, left) = match self.view {
            1 => (self.here(self.tick), self.zoom * s, self.left),
            2 if self.whole => (Some(self.tick), self.zoom2 * s, self.left2),
            _ => return false,
        };
        let Some(at) = at.map(|t| t as f32) else { return false };
        let wide = self.grid.w / z;
        if at >= left && at < left + wide * 0.96 {
            return false;
        }
        let to = (at - wide * 0.04).max(0.0);
        *if self.view == 1 { &mut self.left } else { &mut self.left2 } = to;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio() -> Studio {
        let mut s = Studio::new(None);
        s.player.lock().unwrap().quit = true;
        s.lead_scale = 1.0;
        s.grid = Rect::new(100.0, 100.0, 800.0, 400.0);
        s
    }

    #[test]
    fn undo_and_redo_walk_through_the_changes() {
        let mut s = studio();
        let first = s.song.clone();
        s.act(Hit::Add(Kind::Synth(3)));
        s.act(Hit::Random);
        let last = s.song.clone();
        assert!(!s.notes().is_empty());
        s.step_back(true);
        assert!(s.notes().is_empty());
        s.step_back(true);
        assert_eq!(s.song, first);
        s.step_back(false);
        s.step_back(false);
        assert_eq!(s.song, last);
    }

    #[test]
    fn the_mix_is_written_in_every_format() {
        if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
            return;
        }
        let d = std::env::temp_dir().join(format!("leafy-mix-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for (ext, head) in [("wav", &b"RIFF"[..]), ("flac", b"fLaC"), ("mp3", b"ID3")] {
            let p = export(d.join(format!("a.{ext}")), Song::first(), HashMap::new(), Some(0)).unwrap();
            let data = std::fs::read(&p).unwrap();
            assert!(data.starts_with(head) && data.len() > 20_000, "{ext}: {}", data.len());
        }
        // Nothing half-written stays behind.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn channels_and_patterns_keep_their_notes_together() {
        let mut s = studio();
        let kick = s.song.patterns[0].notes[0].clone();
        s.ch = 0;
        s.act(Hit::Down);
        assert_eq!((s.ch, &s.song.patterns[0].notes[1]), (1, &kick));
        s.act(Hit::Clone);
        assert_eq!(s.notes(), &kick[..]);
        s.act(Hit::Drop);
        assert!(s.song.patterns.iter().all(|p| p.notes.len() == s.song.channels.len()));
        s.pat = 0;
        s.act(Hit::PatternDrop);
        assert_eq!(s.song.patterns.len(), 1);
        assert!(s.song.clips.iter().all(|c| c.pattern == 0));
        s.act(Hit::PatternDrop);
        assert_eq!(s.song.patterns.len(), 1, "one always stays");
    }

    #[test]
    fn steps_go_on_and_off_and_the_scale_is_kept() {
        let mut s = studio();
        s.set_step(1, 3, true);
        assert!(s.song.patterns[0].notes[1].iter().any(|n| n.at == 3 * STEP && n.key == MIDDLE));
        s.set_step(1, 3, false);
        assert!(!s.song.patterns[0].notes[1].iter().any(|n| n.at / STEP == 3));
        // C# is not in A minor / C major.
        (s.song.root, s.song.scale) = (0, 0);
        assert!(s.song.in_scale(s.fit_key(61)));
        s.in_scale = false;
        assert_eq!(s.fit_key(61), 61);
    }

    #[test]
    fn notes_are_picked_up_where_they_are_drawn() {
        let mut s = studio();
        s.act(Hit::Roll(4));
        let n = s.notes()[1];
        let x = |t: u32| s.grid.x + (t as f32 - s.left) * s.zoom;
        let y = s.grid.y + (s.top - n.key as f32) * 15.0 + 7.0;
        assert_eq!(s.note_at(x(n.at) + 3.0, y, 1.0), Some((1, false)));
        assert_eq!(s.note_at(x(n.at + n.len) - 3.0, y, 1.0), Some((1, true)));
        assert_eq!(s.note_at(x(n.at) + 3.0, y - 15.0, 1.0), None);
        // Doubled, right after itself.
        let before = s.notes().len();
        s.picked = [1].into();
        s.key(&Key { ctrl: true, sym: 'b' as u32, ..Default::default() });
        assert_eq!(s.notes().len(), before + 1);
        let new = s.notes()[before];
        assert_eq!((new.key, new.len), (n.key, n.len));
        assert!(new.at >= n.at + n.len);
        s.key(&Key { sym: sym::DELETE, ..Default::default() });
        assert_eq!(s.notes().len(), before);
    }
}
