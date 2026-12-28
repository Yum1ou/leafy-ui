//! Music as a real window: the shell's music panel (`leafy_shell::music`)
//! drawn in an xdg toplevel, so it has a title bar, sits in the dock, can be
//! moved, resized and maximized, and stays open when the desktop is clicked.
//!
//! Playback is one `mpv` per session, driven over its IPC socket: a new
//! song replaces the one playing (before, every double click started one
//! more mpv and the songs played over each other) and takes the list it was
//! picked from as its queue, so next and previous work. The transport
//! buttons go through `playerctl`, like the bar, so they drive whatever
//! player is active.

use crate::app::{self, sym, App, Cursor, Cx, Ev, Ui, BTN_LEFT};
use leafy_core::config::Config;
use leafy_core::layout::Rect;
use leafy_core::media::{Media, Repeat, Watcher};
use leafy_shell::music::{self, MusicHit, MusicPanel, MusicRow};
use std::path::{Path, PathBuf};
use leafy_shell::dac::{self, Probe};
use leafy_shell::music::SoundPath;
use leafy_shell::settings::Choice;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

pub struct MusicWin {
    panel: MusicPanel,
    media: Media,
    watch: Watcher,
    config: Config,
    stamp: Option<SystemTime>,
    last_stamp_check: Instant,
    started: Instant,
    area: Rect,
    scale: f32,
    /// Title the cover was last looked up for (a new song from mpv's queue).
    seen_title: String,
    /// A press on a list row: (x, y, row) — it plays on release, unless the
    /// pointer moved (a drag scrolls the list).
    row_press: Option<(f32, f32, usize)>,
    drag_acc: f32,
    /// The volume slider is held.
    volume_drag: bool,
    /// The song `panel.format` was read for, and tries left (mpv knows it
    /// a moment after the song starts).
    format_for: Option<PathBuf>,
    format_tries: u8,
    /// The file and the way it takes, being asked for on a thread.
    probe: Option<Receiver<Option<Probe>>>,
    probed: Instant,
    /// The card has a volume of its own (playing straight to it).
    mixer: bool,
    /// Going to another output, on a thread: whether it opened, and the
    /// loudness it plays at.
    moving: Option<Receiver<(bool, f32)>>,
    pick: Option<crate::pick::Picker>,
    /// What played last time, while nothing does: shown, and played on from
    /// there when asked.
    last: Option<Last>,
}

/// Left behind by `music.lua`.
#[derive(Clone, Debug, PartialEq)]
struct Last {
    path: PathBuf,
    at: f64,
    length: f64,
    pos: usize,
    shuffle: bool,
    smart: bool,
    repeat: Repeat,
}

impl Last {
    fn parse(text: &str, smart: bool) -> Option<Last> {
        let get = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(' '));
        let num = |key: &str| get(key).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0);
        let (at, length) = (num("at"), num("length"));
        let shuffle = get("shuffle") == Some("true");
        Some(Last {
            path: get("path").map(PathBuf::from).filter(|p| p.is_absolute())?,
            // (One that had all but ended starts again.)
            at: if length > 0.0 && at > length - 4.0 { 0.0 } else { at },
            length,
            pos: num("pos") as usize,
            shuffle,
            smart: smart && shuffle,
            repeat: match get("repeat") {
                Some("one") => Repeat::One,
                Some("all") => Repeat::All,
                _ => Repeat::Off,
            },
        })
    }

    fn read() -> Option<Last> {
        Self::parse(&std::fs::read_to_string(state_file()).ok()?, smart_file().exists()).filter(|l| l.path.exists())
    }
}

/// What a look at mpv and the sound server found.
impl MusicWin {
    pub fn new() -> MusicWin {
        let config = Config::load(&leafy_core::paths::config_file()).unwrap_or_default();
        let mut panel = MusicPanel::default();
        panel.open = true;
        panel.windowed = true;
        panel.lyrics_open = crate::kit::mine().on("music_lyrics");
        panel.ensure_library();
        let mut w = MusicWin {
            panel,
            media: Media::default(),
            watch: Watcher::new(),
            config,
            stamp: config_stamp(),
            last_stamp_check: Instant::now(),
            started: Instant::now(),
            area: Rect::default(),
            scale: 1.0,
            seen_title: String::new(),
            row_press: None,
            drag_acc: 0.0,
            volume_drag: false,
            format_for: None,
            format_tries: 0,
            probe: None,
            probed: Instant::now(),
            mixer: false,
            moving: None,
            pick: None,
            last: None,
        };
        w.panel.output = w.device();
        w.panel.volume = mpv::volume().unwrap_or_else(saved_volume);
        w.watch.poll(&mut w.media);
        if leafy_core::mpv::connect().is_some() {
            // (The window was closed, the music went on.)
            w.panel.smart = smart_file().exists() && mpv::shuffled();
        } else {
            w.last = Last::read();
            w.show_last();
        }
        w
    }

    /// Nothing plays: the song from last time stands where it was left.
    fn show_last(&mut self) {
        let Some(l) = self.last.clone().filter(|_| self.media.is_empty()) else { return };
        self.panel.smart = l.smart;
        let track = self.panel.track_list.iter().find(|t| t.path == l.path);
        let name = l.path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.media = Media {
            title: track.map_or(name, |t| t.title.clone()),
            artist: track.map(|t| t.artist.clone()).unwrap_or_default(),
            position: l.at,
            length: l.length,
            progress: if l.length > 0.0 { (l.at / l.length).clamp(0.0, 1.0) as f32 } else { 0.0 },
            shuffle: l.shuffle,
            repeat: l.repeat,
            file: l.path.display().to_string(),
            ..Media::default()
        };
        self.seen_title = self.media.title.clone();
        if self.panel.now_path.as_deref() != Some(l.path.as_path()) {
            self.panel.note_playing(&l.path);
        }
    }

    /// Plays on from last time; `step` songs further.
    fn resume(&mut self, step: i32) {
        let Some(l) = self.last.take() else { return };
        let queue = std::fs::read_to_string(list_file()).map(|t| mpv::songs(&t)).unwrap_or_default();
        let at = queue.get(l.pos).filter(|p| **p == l.path).map(|_| l.pos).or_else(|| queue.iter().position(|p| *p == l.path));
        let same = (self.panel.smart, self.media.shuffle) == (l.smart, l.shuffle);
        let to = at.map(|a| (a as i64 + step as i64).rem_euclid(queue.len().max(1) as i64) as usize);
        let start = if step == 0 { self.media.position } else { 0.0 };
        self.media.playing = true;
        match to {
            Some(to) if same => mpv::start(&queue, to, start, self.modes()),
            // Another order was asked for meanwhile, or the queue is gone.
            _ => self.play_from(&to.map_or(l.path, |t| queue[t].clone()), start),
        }
    }

    fn modes(&self) -> mpv::Modes {
        mpv::Modes { shuffle: self.media.shuffle, smart: self.panel.smart, repeat: self.media.repeat }
    }

    fn keep_smart(&self) {
        if self.panel.smart {
            let _ = std::fs::create_dir_all(leafy_core::paths::cache_dir());
            let _ = std::fs::write(smart_file(), "");
        } else {
            let _ = std::fs::remove_file(smart_file());
        }
    }

    /// The card from the settings, when the name can be one.
    fn device(&self) -> String {
        Some(self.config.sounds.music_device.clone()).filter(|d| dac::valid(d)).unwrap_or_default()
    }

    /// The list of outputs, dropping from the format card.
    fn choose_output(&mut self) {
        let now = self.device();
        let choice = |label: String, id: String| Choice { on: id == now, label, id, find: String::new(), dots: Vec::new() };
        let mut items = vec![choice(leafy_core::i18n::t("System output").into(), String::new())];
        items.extend(dac::devices().into_iter().map(|d| choice(format!("DAC · {}", d.label), d.hw)));
        self.pick = Some(crate::pick::Picker::new(self.layout().output, items));
    }

    fn set_output(&mut self, device: String) {
        let file = leafy_core::paths::config_file();
        // A config that cannot be read must not be replaced by the defaults.
        if let Ok(mut c) = Config::load(&file) {
            c.sounds.music_device = device.clone();
            if c.save(&file).is_ok() {
                self.config = c;
                self.stamp = config_stamp();
            }
        }
        let before = std::mem::replace(&mut self.panel.output, device.clone());
        self.panel.path = SoundPath::Unknown;
        self.probe = None;
        // Past the system its volume no longer turns the music down: take it
        // into ours, so that headphones never get suddenly loud.
        let leaving = !device.is_empty() && before.is_empty();
        // Back to the system, which turns the same card: ours is full.
        let volume = if device.is_empty() && self.mixer { 1.0 } else { self.panel.volume };
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let volume = if leaving { volume * dac::system_sink().map_or(0.3, |s| s.volume.min(100) as f32 / 100.0) } else { volume };
            let _ = tx.send((mpv::go_to(&device, volume), volume));
        });
        self.moving = Some(rx);
    }

    fn layout(&self) -> music::Layout {
        music::layout_in(self.area, self.scale, self.panel.two_tags(), true, self.panel.page)
    }

    /// Play `path` with the list it was picked from as the queue.
    fn play(&mut self, path: &Path) {
        self.last = None;
        self.play_from(path, 0.0);
    }

    fn play_from(&mut self, path: &Path, start: f64) {
        let modes = self.modes();
        let queue: Vec<PathBuf> = self
            .panel
            .visible_rows
            .iter()
            .filter_map(|row| match row {
                MusicRow::Track(i) => self.panel.track_list.get(*i).map(|t| t.path.clone()),
                _ => None,
            })
            .collect();
        let queue = if queue.is_empty() { vec![path.to_path_buf()] } else { queue };
        // (A narrow window goes back to the player.)
        self.panel.library_open = false;
        self.panel.note_playing(path);
        self.seen_title.clear();
        if self.panel.smart {
            // The picked song first, then the rest in smart order.
            let rest: Vec<PathBuf> = self.smart_rest(path);
            let mut q = vec![path.to_path_buf()];
            q.extend(rest);
            mpv::play(&q, path, start, modes);
        } else if mpv::shuffled() || modes.shuffle {
            // Shuffle stays on: the picked song, then the rest in any order.
            let mut rest: Vec<PathBuf> = queue.into_iter().filter(|p| p != path).collect();
            let hash = std::collections::hash_map::RandomState::new();
            rest.sort_by_cached_key(|p| std::hash::BuildHasher::hash_one(&hash, p));
            rest.insert(0, path.to_path_buf());
            mpv::play(&rest, path, start, modes);
        } else {
            mpv::play(&queue, path, start, modes);
        }
    }

    /// Paths of the shown songs.
    fn shown_paths(&self) -> Vec<PathBuf> {
        self.panel
            .visible_rows
            .iter()
            .filter_map(|row| match row {
                MusicRow::Track(i) => self.panel.track_list.get(*i).map(|t| t.path.clone()),
                _ => None,
            })
            .collect()
    }

    /// The shown songs but `now`, in smart shuffle order after it.
    fn smart_rest(&self, now: &Path) -> Vec<PathBuf> {
        let list = &self.panel.track_list;
        let index = |p: &Path| list.iter().position(|t| t.path == p);
        let pool: Vec<usize> = self
            .panel
            .visible_rows
            .iter()
            .filter_map(|row| match row {
                MusicRow::Track(i) if list.get(*i).is_some_and(|t| t.path != now) => Some(*i),
                _ => None,
            })
            .collect();
        let seed = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        let favs = &self.panel;
        music::smart_order(list, &pool, index(now), |p| favs.is_fav(p), seed).into_iter().map(|i| list[i].path.clone()).collect()
    }

    /// Shuffle cycles off → shuffled → smart → off, as in Glitter. Smart
    /// orders mpv's queue itself (mpv plays it in turn; its own shuffle is
    /// left on, so the bar still shows shuffle); leaving it turns mpv's
    /// shuffle off and puts the list back in order around the playing song.
    fn cycle_shuffle(&mut self) {
        self.step_shuffle();
        self.keep_smart();
    }

    fn step_shuffle(&mut self) {
        if self.last.is_some() {
            // Nothing plays yet: only what it will be like.
            (self.media.shuffle, self.panel.smart) = match (self.media.shuffle, self.panel.smart) {
                (_, true) => (false, false),
                (true, _) => (true, true),
                _ => (true, false),
            };
            return;
        }
        let now = self.panel.now_path.clone().filter(|_| !self.media.is_empty());
        if self.panel.smart {
            self.panel.smart = false;
            self.media.shuffle = false;
            let Some(now) = now else {
                app::spawn("playerctl shuffle Off");
                return;
            };
            let list = self.shown_paths();
            let at = list.iter().position(|p| *p == now);
            let (before, after) = match at {
                Some(at) => (list[..at].to_vec(), list[at + 1..].to_vec()),
                None => (Vec::new(), list),
            };
            std::thread::spawn(move || {
                // mpv-mpris unshuffles on its own a moment after the
                // property changes: let that pass, then set the order.
                mpv::shuffle_off();
                std::thread::sleep(Duration::from_millis(400));
                mpv::requeue(&before, &after);
            });
        } else if self.media.shuffle {
            self.panel.smart = true;
            if let Some(after) = now.as_deref().map(|n| self.smart_rest(n)) {
                std::thread::spawn(move || mpv::requeue(&[], &after));
            }
        } else {
            self.media.shuffle = true;
            app::spawn("playerctl shuffle On");
        }
    }

    fn transport(&mut self, hit: MusicHit) {
        match hit {
            MusicHit::PlayPause if self.last.is_some() => self.resume(0),
            MusicHit::Previous if self.last.is_some() => self.resume(-1),
            MusicHit::Next if self.last.is_some() => self.resume(1),
            MusicHit::PlayPause => {
                self.media.playing = !self.media.playing;
                app::spawn("playerctl play-pause");
            }
            MusicHit::Previous => app::spawn("playerctl previous"),
            MusicHit::Next => app::spawn("playerctl next"),
            MusicHit::Shuffle => self.cycle_shuffle(),
            MusicHit::Repeat => {
                let (next, word) = self.media.repeat.next();
                self.media.repeat = next;
                app::spawn(&format!("playerctl loop {word}"));
            }
            _ => {}
        }
    }

    fn seek_to(&mut self, frac: f32) {
        if self.media.length > 0.0 {
            let seconds = frac as f64 * self.media.length;
            self.media.position = seconds;
            self.media.progress = frac;
            app::spawn(&format!("playerctl position {}", seconds.max(0.0).floor() as u64));
        }
    }

    /// The song changed inside mpv's queue (next, previous, the end of a
    /// song): fetch that song's cover and lyrics.
    fn follow_song(&mut self) {
        if self.media.title == self.seen_title {
            return;
        }
        self.seen_title = self.media.title.clone();
        if self.media.is_empty() {
            return;
        }
        let path = mpv::current_path().map(PathBuf::from).or_else(|| {
            // Another player, or mpv without its socket: match by title.
            let title = self.media.title.to_lowercase();
            self.panel.track_list.iter().find(|t| t.title.to_lowercase() == title).map(|t| t.path.clone())
        });
        if let Some(path) = path {
            if self.panel.now_path.as_deref() != Some(path.as_path()) {
                self.panel.note_playing(&path);
            }
        }
    }

    /// The player's loudness: ours over its socket, another by playerctl.
    fn set_volume(&mut self, volume: f32, done: bool) {
        let volume = volume.clamp(0.0, 1.0);
        self.panel.volume = volume;
        // (What was being asked is out of date.)
        self.probe = None;
        let ours = dac::set_volume(volume, self.mixer && !self.panel.output.is_empty());
        if done {
            if !ours && !self.media.is_empty() {
                app::spawn(&format!("playerctl volume {volume:.2}"));
            }
            let _ = std::fs::create_dir_all(leafy_core::paths::cache_dir());
            let _ = std::fs::write(volume_file(), format!("{volume:.2}"));
        }
    }

    /// Ask, now and then, what plays and how it gets to the card. `true` when
    /// something new is known.
    fn read_format(&mut self) -> bool {
        let now = self.panel.now_path.clone().filter(|_| !self.media.is_empty());
        let mut changed = false;
        if now != self.format_for {
            self.format_for = now;
            self.format_tries = 4;
            self.probe = None;
            self.panel.format.clear();
            self.panel.path = SoundPath::Unknown;
            changed = true;
        }
        if let Some(rx) = &self.moving {
            match rx.try_recv() {
                Ok((true, volume)) => {
                    self.moving = None;
                    if (volume - self.panel.volume).abs() > 0.004 {
                        self.panel.volume = volume;
                        let _ = std::fs::write(volume_file(), format!("{volume:.2}"));
                        changed = true;
                    }
                }
                Err(TryRecvError::Disconnected) => self.moving = None,
                Ok((false, _)) => {
                    // The card is taken: the system's output goes on.
                    self.moving = None;
                    self.set_output(String::new());
                    self.panel.path = SoundPath::Changed(leafy_core::i18n::t("The DAC is busy").into());
                    self.probed = Instant::now() + Duration::from_secs(4);
                    return true;
                }
                Err(TryRecvError::Empty) => return changed,
            }
        }
        if let Some(rx) = &self.probe {
            match rx.try_recv() {
                Ok(p) => {
                    self.probe = None;
                    let Some(p) = p else { return changed };
                    if p.silent && self.media.playing && !self.panel.output.is_empty() {
                        self.format_tries = self.format_tries.saturating_sub(1);
                        if self.format_tries == 0 {
                            self.set_output(String::new());
                        }
                        return true;
                    }
                    self.format_tries = 0;
                    self.mixer = p.mixer.is_some();
                    // The card's own volume (the volume keys turn it too).
                    if let Some(at) = p.mixer.map(|v| (v / 100.0).clamp(0.0, 1.0)).filter(|_| !self.volume_drag) {
                        changed |= (at - self.panel.volume).abs() > 0.004;
                        self.panel.volume = at;
                    }
                    changed |= p.format != self.panel.format || p.path != self.panel.path;
                    self.panel.format = p.format;
                    self.panel.path = p.path;
                }
                Err(TryRecvError::Disconnected) => self.probe = None,
                Err(TryRecvError::Empty) => {}
            }
            return changed;
        }
        let Some(song) = self.format_for.clone() else { return changed };
        // Until it is known every second; after that the system may change.
        let every = if self.format_tries > 0 { 1 } else { 5 };
        if Instant::now().saturating_duration_since(self.probed) >= Duration::from_secs(every) && (self.media.playing || self.format_tries > 0) {
            self.probed = Instant::now();
            let (tx, rx) = std::sync::mpsc::channel();
            let device = self.panel.output.clone();
            std::thread::spawn(move || {
                let _ = tx.send(dac::probe(&song, &device, true));
            });
            self.probe = Some(rx);
        }
        changed
    }

    fn edit_filter(&mut self, f: impl FnOnce(&mut String)) {
        let mut filter = self.panel.filter.clone();
        f(&mut filter);
        self.panel.set_filter(filter);
        self.panel.library_open = true;
    }
}

fn state_file() -> PathBuf {
    leafy_core::paths::cache_dir().join("music-last")
}

fn list_file() -> PathBuf {
    leafy_core::paths::cache_dir().join("music-last.m3u")
}

fn smart_file() -> PathBuf {
    leafy_core::paths::cache_dir().join("music-smart")
}

fn volume_file() -> PathBuf {
    leafy_core::paths::cache_dir().join("music-volume")
}

fn saved_volume() -> f32 {
    std::fs::read_to_string(volume_file()).ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0)
}

fn config_stamp() -> Option<SystemTime> {
    std::fs::metadata(leafy_core::paths::config_file()).and_then(|m| m.modified()).ok()
}

impl App for MusicWin {
    fn app_id(&self) -> &'static str {
        "leafy-music"
    }

    fn title(&self) -> String {
        leafy_core::i18n::t("Music").to_string()
    }

    fn size(&self) -> (u32, u32) {
        (980, 640)
    }

    fn min_size(&self) -> (u32, u32) {
        (320, 420)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.area = area;
        self.scale = ui.scale;
        self.panel.hover = ui.hover;
        self.panel.pressed = ui.pressed;
        let time = self.started.elapsed().as_secs_f32();
        music::paint(
            &mut self.panel,
            &self.media,
            area,
            ui.theme,
            ui.text,
            ui.quads,
            ui.scene,
            ui.scale,
            time,
            self.config.theme.music_wave,
            self.config.theme.icon_weight,
        );
        if let Some(pick) = &mut self.pick {
            pick.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        if let Some(pick) = &mut self.pick {
            match pick.event(cx, area, ev) {
                crate::pick::Picked::No => {}
                crate::pick::Picked::Close => self.pick = None,
                crate::pick::Picked::Choice(c) => {
                    self.pick = None;
                    self.set_output(c.id);
                }
            }
            cx.redraw();
            return;
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                let layout = self.layout();
                match music::hit(&self.panel, &layout, *x, *y) {
                    MusicHit::Tab(tab) => self.panel.set_tab(tab),
                    MusicHit::Row(index) => {
                        self.panel.selected = index;
                        self.row_press = Some((*x, *y, index));
                        self.drag_acc = 0.0;
                    }
                    MusicHit::Fav => {
                        if let Some(path) = self.panel.fav_target(&self.media) {
                            self.panel.toggle_fav(&path);
                        }
                    }
                    MusicHit::Page(library) => self.panel.library_open = library,
                    MusicHit::Output => self.choose_output(),
                    MusicHit::Lyrics => self.panel.lyrics_open = !self.panel.lyrics_open,
                    MusicHit::LyricLine(line) => {
                        if let Some(at) = self.panel.view.start_of(line) {
                            self.media.position = at;
                            if self.media.length > 0.0 {
                                self.media.progress = (at / self.media.length).clamp(0.0, 1.0) as f32;
                            }
                            app::spawn(&format!("playerctl position {}", at.max(0.0)));
                        }
                    }
                    MusicHit::Seek(frac) => {
                        self.panel.scrubbing = true;
                        self.panel.scrub_value = frac;
                    }
                    MusicHit::Volume(v) => {
                        self.volume_drag = true;
                        self.set_volume(v, false);
                    }
                    hit @ (MusicHit::PlayPause
                    | MusicHit::Previous
                    | MusicHit::Next
                    | MusicHit::Shuffle
                    | MusicHit::Repeat) => self.transport(hit),
                    _ => {}
                }
                cx.redraw();
            }
            Ev::Move(x, y) => {
                if self.volume_drag {
                    self.set_volume(music::volume_pick(&self.layout(), *x), false);
                    cx.cursor = Cursor::Grabbing;
                    cx.redraw();
                    return;
                }
                if self.panel.scrubbing {
                    self.panel.scrub_value = music::progress_pick(self.layout().progress, *x);
                    cx.cursor = Cursor::Grabbing;
                    cx.redraw();
                    return;
                }
                if let Some((x0, y0, row)) = self.row_press {
                    // Dragging the list scrolls it under the pointer; once
                    // it moved, the release no longer plays.
                    let dy = *y - y0;
                    if row != usize::MAX && (dy.abs() > 8.0 * self.scale || (*x - x0).abs() > 8.0 * self.scale) {
                        self.row_press = Some((x0, y0, usize::MAX));
                    }
                    if self.row_press.is_some_and(|p| p.2 == usize::MAX) {
                        let rows = -dy / self.layout().row_pitch();
                        self.panel.scroll_smooth(rows - self.drag_acc, true);
                        self.drag_acc = rows;
                    }
                }
                let layout = self.layout();
                cx.cursor = match music::hit(&self.panel, &layout, *x, *y) {
                    MusicHit::Search => Cursor::Text,
                    MusicHit::Chrome => Cursor::Default,
                    MusicHit::Seek(_) | MusicHit::Volume(_) => Cursor::Grab,
                    _ => Cursor::Pointer,
                };
                cx.redraw();
            }
            Ev::Up { x, y, button } if *button == BTN_LEFT => {
                if self.panel.scrubbing {
                    self.panel.scrubbing = false;
                    let frac = music::progress_pick(self.layout().progress, *x);
                    self.seek_to(frac);
                }
                if std::mem::take(&mut self.volume_drag) {
                    self.set_volume(self.panel.volume, true);
                }
                if let Some((_, _, index)) = self.row_press.take() {
                    // One tap plays a song or opens an album (touch first).
                    if index != usize::MAX && self.panel.rows.iter().any(|(r, i)| *i == index && r.contains(*x, *y)) {
                        if let Some(path) = self.panel.activate_row(index) {
                            self.play(&path);
                        }
                    }
                }
                cx.redraw();
            }
            Ev::Leave => {
                self.panel.hover = None;
                cx.redraw();
            }
            Ev::Scroll { x, y, dy, .. } => {
                let layout = self.layout();
                if layout.library.contains(*x, *y) {
                    // A finger's 48 px a notch, followed exactly; a wheel
                    // notch is two rows and glides.
                    if dy.abs() < 0.99 {
                        self.panel.scroll_smooth(dy * 48.0 * self.scale / layout.row_pitch(), true);
                    } else {
                        self.panel.scroll_smooth(dy * 2.0, false);
                    }
                    cx.redraw();
                } else if layout.volume.contains(*x, *y) {
                    self.set_volume(self.panel.volume - dy * 0.05, true);
                    cx.redraw();
                } else if self.panel.lyrics_shown() && layout.lyrics.contains(*x, *y) {
                    self.panel.view.scroll(*dy * 40.0 * self.scale);
                    cx.redraw();
                }
            }
            Ev::Key(k) => {
                match k.sym {
                    sym::ESCAPE => {
                        if self.panel.filter.is_empty() {
                            if self.panel.drill.is_some() {
                                // Back out of an album or artist.
                                if let Some(back) = self.panel.visible_rows.iter().position(|r| *r == MusicRow::Back) {
                                    self.panel.activate_row(back);
                                }
                            } else {
                                self.panel.library_open = false;
                            }
                        } else {
                            self.panel.set_filter(String::new());
                        }
                    }
                    sym::TAB => {
                        let next = if k.shift { (self.panel.tab + 3) % 4 } else { (self.panel.tab + 1) % 4 };
                        self.panel.set_tab(next);
                    }
                    sym::UP => self.panel.move_sel(-1),
                    sym::DOWN => self.panel.move_sel(1),
                    sym::PAGE_UP => self.panel.move_sel(-(self.panel.rows_fit.max(1) as i32)),
                    sym::PAGE_DOWN => self.panel.move_sel(self.panel.rows_fit.max(1) as i32),
                    sym::RETURN | sym::KP_ENTER => {
                        if let Some(path) = self.panel.activate_selected() {
                            self.play(&path);
                        }
                    }
                    sym::LEFT if k.alt || self.panel.filter.is_empty() => self.transport(MusicHit::Previous),
                    sym::RIGHT if k.alt || self.panel.filter.is_empty() => self.transport(MusicHit::Next),
                    sym::BACKSPACE => self.edit_filter(|f| {
                        f.pop();
                    }),
                    0x76 if k.ctrl => {
                        if let Some(text) = crate::textedit::clipboard_get() {
                            self.edit_filter(|f| f.push_str(text.lines().next().unwrap_or("")));
                        }
                    }
                    // Space types a space while searching, else plays/pauses.
                    _ if k.text == " " && self.panel.filter.is_empty() => self.transport(MusicHit::PlayPause),
                    _ if !k.ctrl && !k.text.is_empty() && !k.text.chars().any(char::is_control) => {
                        let typed = k.text.clone();
                        self.edit_filter(|f| f.push_str(&typed));
                    }
                    _ => return,
                }
                cx.redraw();
            }
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.pick.as_ref().is_some_and(|p| p.animating())
            || self.panel.is_moving()
            || self.panel.scrubbing
            || (self.panel.wave_amp - if self.media.playing { 1.0 } else { 0.0 }).abs() > 0.002
    }

    fn tick(&mut self, dt: f32) {
        self.panel.tick(self.media.playing, dt);
    }

    fn wakeup(&self) -> Option<Duration> {
        // While a song plays the wave and the list's equalizer move: about
        // 30 frames a second, like the shell's own clock. Else once a second.
        // (Sung words move all the time: every frame.)
        if self.media.playing && self.panel.lyrics_shown() {
            return Some(Duration::from_millis(16));
        }
        let busy = self.media.playing || self.panel.scanning() || self.panel.loading();
        Some(if busy { Duration::from_millis(33) } else { Duration::from_millis(500) })
    }

    fn poll(&mut self) -> bool {
        let mut changed = self.panel.poll();
        let before = (self.media.position, self.media.playing);
        if self.watch.poll(&mut self.media) {
            if self.media.is_empty() {
                self.show_last();
            } else if self.last.is_some() && !self.media.player.is_empty() {
                // Something plays after all.
                self.last = None;
            }
            self.follow_song();
            changed = true;
        }
        // Its name, once the library is read.
        if let Some(l) = &self.last {
            if self.media.artist.is_empty() && self.panel.track_list.iter().any(|t| t.path == l.path && !t.artist.is_empty()) {
                let at = self.media.position;
                self.media = Media::default();
                if let Some(l) = &mut self.last {
                    l.at = at;
                }
                self.show_last();
                changed = true;
            }
        }
        if self.media.playing || before != (self.media.position, self.media.playing) {
            changed = true;
        }
        // Theme switches (wave, icons) made in Settings.
        if self.last_stamp_check.elapsed() >= Duration::from_secs(1) {
            self.last_stamp_check = Instant::now();
            changed |= self.read_format();
            let stamp = config_stamp();
            if stamp != self.stamp {
                self.stamp = stamp;
                if let Ok(config) = Config::load(&leafy_core::paths::config_file()) {
                    self.config = config;
                    changed = true;
                }
            }
        }
        changed
    }
}

/// `leafy-app music again`, from `music.lua`.
pub fn again() {
    mpv::again();
}

/// One mpv for the session, behind `$XDG_RUNTIME_DIR/leafy-mpv.sock`.
mod mpv {
    use super::*;
    use leafy_core::mpv::{connect, property, socket};
    use leafy_shell::dac::{send_all, set, set_volume, use_mixer};

    fn queue_file() -> PathBuf {
        leafy_core::paths::runtime_dir().join("leafy-music.m3u")
    }

    /// The m3u body for `queue` (paths with a line break cannot be listed).
    pub(super) fn playlist(queue: &[PathBuf]) -> String {
        let mut out = String::from("#EXTM3U\n");
        for path in queue {
            if listable(path) {
                out.push_str(&path.display().to_string());
                out.push('\n');
            }
        }
        out
    }

    /// Paths an m3u can hold (one per line).
    fn listable(p: &Path) -> bool {
        !p.as_os_str().as_encoded_bytes().iter().any(|b| matches!(b, b'\n' | b'\r'))
    }

    /// Replace whatever plays with `queue`, starting at `path`. A running mpv
    /// is kept, and with it its shuffle, repeat and volume.
    pub fn play(queue: &[PathBuf], path: &Path, start: f64, modes: Modes) {
        let at = queue.iter().filter(|p| listable(p)).position(|p| p == path).unwrap_or(0);
        let go = {
            use leafy_core::json::J;
            let load = J::Arr(vec![J::s("loadfile"), J::s(path.display().to_string()), J::s("replace")]).to_json();
            format!("{{\"command\":{load}}}\n{{\"command\":[\"set_property\",\"pause\",false]}}\n")
        };
        if send_all(&go) {
            let i = queue.iter().position(|p| p == path);
            let (before, after) = i.map_or((&[][..], queue), |i| (&queue[..i], &queue[i + 1..]));
            requeue(before, after);
            return;
        }
        let queue: Vec<PathBuf> = queue.iter().filter(|p| listable(p)).cloned().collect();
        self::start(&queue, at, start, modes);
    }

    /// How it goes through the queue.
    #[derive(Clone, Copy, Debug)]
    pub struct Modes {
        pub shuffle: bool,
        pub smart: bool,
        pub repeat: Repeat,
    }

    /// The songs of a list as `playlist` writes it.
    pub(super) fn songs(text: &str) -> Vec<PathBuf> {
        text.lines().filter(|l| l.starts_with('/')).map(PathBuf::from).collect()
    }

    /// A new mpv with `queue`, from its song `at`, `from` seconds in.
    pub fn start(queue: &[PathBuf], at: usize, from: f64, modes: Modes) {
        let file = queue_file();
        if std::fs::write(&file, playlist(queue)).is_err() {
            return;
        }
        let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
        // Straight to a card: the sound server lets go of it first.
        let device = Config::load(&leafy_core::paths::config_file()).map(|c| c.sounds.music_device).unwrap_or_default();
        let to = if dac::valid(&device) {
            dac::release_card(&device);
            dac::start_options(&device, saved_volume())
        } else {
            format!(" --volume={:.0}", saved_volume() * 100.0)
        };
        // It writes down where it was (`assets/music.lua`).
        // (With --no-terminal or --no-input-terminal it would not hear SIGTERM, so never at logging out.)
        let dir = leafy_core::paths::runtime_dir();
        let (script, tail) = (dir.join("leafy-music.lua"), dir.join("leafy-music-tail.lua"));
        let _ = std::fs::write(&tail, include_str!("../../../assets/music-tail.lua"));
        let fade = Config::load(&leafy_core::paths::config_file()).map_or(0, |c| c.fx.fade);
        let _ = std::fs::create_dir_all(leafy_core::paths::cache_dir());
        let remember = if std::fs::write(&script, include_str!("../../../assets/music.lua")).is_ok() {
            // (`-append` takes the value as it is.)
            let raw = |p: PathBuf| p.display().to_string().replace('\'', "'\\''");
            format!(" --script={} --script-opts-append='leafy-state={}' --script-opts-append='leafy-list={}' --script-opts-append=leafy-at={from:.1} --script-opts-append=leafy-fade={fade} --script-opts-append='leafy-app={}' --script-opts-append='leafy-tail={}' --script-opts-append='leafy-flag={}' --script-opts-append=leafy-shuffle={}", quote(&script), raw(state_file()), raw(list_file()), raw(std::env::current_exe().unwrap_or_default()), raw(tail), raw(dir.join("leafy-music-flag")), if modes.shuffle { "yes" } else { "no" })
        } else {
            String::new()
        };
        let again = match modes.repeat {
            Repeat::Off => "",
            Repeat::All => " --loop-playlist=inf",
            Repeat::One => " --loop-file=inf",
        };
        app::spawn(&format!(
            "mpv --no-video --really-quiet{to}{remember}{again} --input-ipc-server={} --playlist={} --playlist-start={at}",
            quote(&socket()),
            quote(&file)
        ));
        if modes.smart {
            // Turning shuffle on mixes the queue (mpv-mpris): once more in
            // its order.
            let (before, after) = (queue[..at.min(queue.len())].to_vec(), queue.get(at + 1..).unwrap_or(&[]).to_vec());
            std::thread::spawn(move || {
                for _ in 0..50 {
                    std::thread::sleep(Duration::from_millis(100));
                    if shuffled() {
                        std::thread::sleep(Duration::from_millis(500));
                        return requeue(&before, &after);
                    }
                }
            });
        }
    }

    /// mpv's own shuffle off (mpv-mpris shuffles and unshuffles the queue
    /// by this property).
    pub fn shuffle_off() {
        send_all("{\"command\":[\"set_property\",\"shuffle\",false]}\n");
    }

    /// Keep what plays and put `before` ahead of it and `after` behind it
    /// (mpv ≥ 0.38: `loadlist … insert-at`). Nothing when ours is not on.
    pub fn requeue(before: &[PathBuf], after: &[PathBuf]) {
        let dir = leafy_core::paths::runtime_dir();
        let (b, a) = (dir.join("leafy-music-before.m3u"), dir.join("leafy-music-after.m3u"));
        if std::fs::write(&b, playlist(before)).is_err() || std::fs::write(&a, playlist(after)).is_err() {
            return;
        }
        send_all(&requeue_commands(&b, &a, !before.is_empty(), !after.is_empty()));
    }

    pub(super) fn requeue_commands(before: &Path, after: &Path, has_before: bool, has_after: bool) -> String {
        use leafy_core::json::J;
        let line = |args: Vec<J>| format!("{{\"command\":{}}}\n", J::Arr(args).to_json());
        let mut out = line(vec![J::s("playlist-clear")]);
        if has_after {
            out += &line(vec![J::s("loadlist"), J::s(after.display().to_string()), J::s("append")]);
        }
        if has_before {
            out += &line(vec![J::s("loadlist"), J::s(before.display().to_string()), J::s("insert-at"), J::s("0")]);
        }
        out
    }

    /// The file our mpv plays now, if it runs.
    pub fn current_path() -> Option<String> {
        property("path")?.str().map(str::to_string)
    }

    /// Whether our mpv runs with shuffle on.
    pub fn shuffled() -> bool {
        property("shuffle").is_some_and(|v| v.to_json() == "true")
    }

    /// Loudness of our mpv, 0..1.
    pub fn volume() -> Option<f32> {
        Some((property("volume")?.num()? / 100.0).clamp(0.0, 1.0) as f32)
    }

    /// The card that was unplugged is back: open it anew.
    pub fn again() {
        let device = Config::load(&leafy_core::paths::config_file()).map(|c| c.sounds.music_device).unwrap_or_default();
        let volume = volume().unwrap_or_else(saved_volume);
        // (The same name again would change nothing.)
        set("audio-device", "null");
        if !dac::valid(&device) || !go_to(&device, volume) {
            go_to("", volume);
        }
    }

    /// Move what plays to `device` (empty: the system's output). `false`
    /// when the card does not open; without an mpv there is nothing to move.
    pub fn go_to(device: &str, volume: f32) -> bool {
        if connect().is_none() {
            return true;
        }
        if device.is_empty() {
            set("audio-device", "auto");
            return set_volume(volume, false);
        }
        // mpv turns the sound down itself until the card's volume is known:
        // it never starts louder than it was.
        set_volume(volume, false);
        set("alsa-mixer-device", &dac::mixer_of(device));
        set("alsa-mixer-name", &dac::mixer(device).0);
        for _ in 0..3 {
            dac::release_card(device);
            set("audio-device", &format!("alsa/{device}"));
            std::thread::sleep(Duration::from_millis(700));
            if property("current-ao").is_some_and(|a| a.str() == Some("alsa")) {
                use_mixer(device);
                return true;
            }
        }
        false
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_played_last_is_read_back() {
        let l = Last::parse("at 61.5\nlength 200.0\npos 3\nshuffle true\nrepeat all\npath /m/a b.flac\n", true).unwrap();
        assert_eq!((l.at, l.pos, l.shuffle, l.smart, l.repeat), (61.5, 3, true, true, Repeat::All));
        assert_eq!(l.path, PathBuf::from("/m/a b.flac"));
        assert_eq!(Last::parse("at 199\nlength 200\npath /m/a.flac\n", true).map(|l| (l.at, l.smart)), Some((0.0, false)));
        assert!(Last::parse("at 1\n", false).is_none());
        assert_eq!(mpv::songs(&mpv::playlist(&[PathBuf::from("/m/a.flac"), PathBuf::from("/m/b c.ogg")])).len(), 2);
    }

    #[test]
    fn the_queue_lists_every_song_once_per_line() {
        let cmds = mpv::requeue_commands(Path::new("/r/b \"x\".m3u"), Path::new("/r/a.m3u"), true, true);
        let lines: Vec<&str> = cmds.lines().collect();
        assert_eq!(lines[0], r#"{"command":["playlist-clear"]}"#);
        assert_eq!(lines[1], r#"{"command":["loadlist","/r/a.m3u","append"]}"#);
        assert_eq!(lines[2], r#"{"command":["loadlist","/r/b \"x\".m3u","insert-at","0"]}"#);
        assert_eq!(mpv::requeue_commands(Path::new("/b"), Path::new("/a"), false, false).lines().count(), 1);
        let body = mpv::playlist(&[PathBuf::from("/m/a.flac"), PathBuf::from("/m/bad\nname.mp3"), PathBuf::from("/m/b c.ogg")]);
        assert_eq!(body, "#EXTM3U\n/m/a.flac\n/m/b c.ogg\n");
    }
}
