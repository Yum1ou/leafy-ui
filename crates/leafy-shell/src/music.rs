//! Music: a real library plus the MPRIS Now Playing bar.
//!
//! The library scans `~/Music` for audio files (the same set Glitter accepts),
//! derives artist/title from `Artist - Title` filenames and the album from the
//! containing folder, and persists favourites in `~/.local/share/leafyui-music-favs`.
//! Playback is handed to `mpv --no-video`, whose mpv-mpris bridge feeds the
//! existing Now Playing controls.

use crate::iconfont::{self, glyph};
use leafy_core::config::IconWeight;
use leafy_core::layout::Rect;
use leafy_core::media::Media;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Instant;

/// A decoded cover picture, shared with the scene so painting never copies it.
type CoverImage = std::sync::Arc<leafy_render::png::Image>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MusicRow {
    Track(usize),
    Group { kind: u8, name: String, count: usize },
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MusicHit {
    Tab(usize),
    Search,
    Row(usize),
    Previous,
    PlayPause,
    Next,
    /// Click on progress track: fraction 0..1 (scrub position).
    Seek(f32),
    Fav,
    Shuffle,
    Repeat,
    /// The lyrics button: lyrics in place of the cover, or back.
    Lyrics,
    /// A lyrics line (synced lyrics): play from there.
    LyricLine(usize),
    /// The volume slider: 0..1.
    Volume(f32),
    /// A narrow window: to the library (`true`) or back to the player.
    Page(bool),
    /// The button beside the volume: where the music plays.
    Output,
    Outside,
    Chrome,
}

/// The progress control is `PROGRESS_H` units high in the layout. Its handle is
/// `HANDLE_W` wide with `HANDLE_GAP` of clear space on both sides. These are
/// the numbers `widgets::slider` uses, so the plain slider and the wavy one put
/// the handle under the pointer in exactly the same place.
const PROGRESS_H: f32 = 30.0;
const HANDLE_W: f32 = 5.0;
const HANDLE_GAP: f32 = 5.0;

/// Pointer x → fraction 0..1 along the progress control. The handle's centre
/// travels from half a handle in from the left end to half a handle in from the
/// right end, so after a click or a drag the handle sits under the pointer.
pub fn progress_pick(progress: Rect, x: f32) -> f32 {
    let u = progress.h / PROGRESS_H;
    let handle = HANDLE_W * u;
    let span = progress.w - handle;
    if span <= 0.0 {
        return 0.0;
    }
    ((x - progress.x - handle * 0.5) / span).clamp(0.0, 1.0)
}

/// The wavy progress bar (Android 13+ "squiggle", Material 3 Expressive wavy
/// progress): the played part is a travelling wave, the rest is a flat track
/// with a stop dot at its end, and a vertical pill handle sits between them.
///
/// The wave is drawn as a chain of overlapping discs one stroke-width wide,
/// spaced a quarter of that apart, so the edge is a smooth curve instead of the
/// beads a coarser step gives. While `amp` is 0 (paused) it is a single pill.
#[allow(clippy::too_many_arguments)]
pub fn paint_wave(
    scene: &mut Scene,
    rect: Rect,
    value: f32,
    time: f32,
    theme: &Theme,
    scale: f32,
    amp: f32,
    pressed: bool,
) {
    let r = &theme.roles;
    let v = value.clamp(0.0, 1.0);
    let cy = rect.y + rect.h * 0.5;
    let thick = 6.0 * scale;
    let handle_w = HANDLE_W * scale;
    let gap = HANDLE_GAP * scale;
    let handle_x = rect.x + v * (rect.w - handle_w).max(0.0);

    // Flat track after the handle, closed by a stop dot.
    let in_x = handle_x + handle_w + gap;
    let in_w = rect.right() - in_x;
    if in_w > 1.0 {
        scene.push_solid(
            Rect::new(in_x, cy - thick * 0.5, in_w, thick),
            thick * 0.5,
            r.primary.with_alpha(0.28),
        );
        if in_w > 20.0 * scale {
            let dot = 4.0 * scale;
            scene.push_solid(
                Rect::new(rect.right() - thick * 0.5 - dot * 0.5, cy - dot * 0.5, dot, dot),
                dot * 0.5,
                r.primary,
            );
        }
    }

    // The played part, up to the gap before the handle.
    let wave_w = handle_x - gap - rect.x;
    if wave_w > 1.0 {
        let amplitude = 3.6 * scale * amp.clamp(0.0, 1.0);
        if amplitude < 0.2 || wave_w < thick * 3.0 {
            scene.push_solid(
                Rect::new(rect.x, cy - thick * 0.5, wave_w, thick),
                thick * 0.5,
                r.primary,
            );
        } else {
            let wavelength = 30.0 * scale;
            let k = std::f32::consts::TAU / wavelength;
            // Travels toward the handle, one wavelength in 1.6 s.
            let phase = time * std::f32::consts::TAU / 1.6;
            // The first and last stretch are flat so both ends are plain round
            // caps on the centre line, like the flat track beside them.
            let ramp = (14.0 * scale).min(wave_w * 0.4);
            let x_first = rect.x + thick * 0.5;
            let x_last = rect.x + wave_w - thick * 0.5;
            let step = thick * 0.25;
            let mut x = x_first;
            loop {
                let edge = ((x - x_first).min(x_last - x) / ramp).clamp(0.0, 1.0);
                let env = edge * edge * (3.0 - 2.0 * edge);
                let y = cy + amplitude * env * (k * (x - rect.x) - phase).sin();
                scene.push_solid(
                    Rect::new(x - thick * 0.5, y - thick * 0.5, thick, thick),
                    thick * 0.5,
                    r.primary,
                );
                if x >= x_last {
                    break;
                }
                x = (x + step).min(x_last);
            }
        }
    }

    // Handle: a vertical pill that grows a little while it is being dragged.
    let hh = if pressed { 32.0 } else { 26.0 } * scale;
    scene.push_solid(
        Rect::new(handle_x, cy - hh * 0.5, handle_w, hh),
        handle_w * 0.5,
        r.primary,
    );
}

/// What happens to the playing file on its way to the sound card.
#[derive(Clone, Debug, PartialEq, Default)]
pub enum SoundPath {
    #[default]
    Unknown,
    /// Bit for bit; `direct`: past the system's mixer.
    Exact { direct: bool },
    /// Changed, and by what.
    Changed(String),
}

pub struct MusicPanel {
    pub open: bool,
    /// Track most recently handed to mpv; drives cover art and lyrics.
    pub now_path: Option<PathBuf>,
    pub cover: Option<std::sync::Arc<leafy_render::png::Image>>,
    pub lyrics: String,
    pub wave_amp: f32,
    pub scrubbing: bool,
    pub scrub_value: f32,
    pub track_list: Vec<Track>,
    /// 0 Songs, 1 Albums, 2 Artists, 3 Favourites.
    pub tab: usize,
    pub filter: String,
    pub drill: Option<(u8, String)>,
    pub selected: usize,
    pub favs: Vec<PathBuf>,
    pub visible_rows: Vec<MusicRow>,
    /// Screen rows from the last paint: (rect, row index).
    pub rows: Vec<(Rect, usize)>,
    /// First library row shown. The wheel moves it; a moving selection pulls
    /// it along (`reveal_selection`).
    pub top: usize,
    /// The same in a window, where the list scrolls smoothly: in rows, and
    /// the eased value it is drawn at.
    pub offset: f32,
    drawn: f32,
    offset_max: f32,
    /// Loudness of the player, 0..1, and the format of what plays
    /// ("FLAC · 44.1 kHz · 16 bit"): the window feeds both.
    pub volume: f32,
    pub format: String,
    /// Whether it arrives unchanged, and the card it goes to (empty: the
    /// system's output).
    pub path: SoundPath,
    pub output: String,
    /// How many rows fit, from the last paint.
    pub rows_fit: usize,
    /// Wheel fractions not yet worth a whole row.
    wheel: f32,
    /// The selection `top` was last adjusted for.
    followed: usize,
    scanned: bool,
    last_click: Option<(Instant, usize)>,
    /// Cover art being extracted and decoded off the frame thread.
    cover_rx: Option<Receiver<(PathBuf, Option<CoverImage>)>>,
    /// The list's small covers.
    pub covers: crate::covers::Covers,
    /// The cover of the song that is only picked, shown while nothing plays.
    picked: Option<(PathBuf, Option<CoverImage>)>,
    picked_rx: Option<Receiver<(PathBuf, Option<CoverImage>)>>,
    /// `~/Music` being read off the frame thread: (favourites, tracks).
    library_rx: Option<Receiver<(Vec<PathBuf>, Vec<Track>)>>,
    /// Drawn in a window of its own (`leafy-app music`): it fills the
    /// window, has no title or shadow of its own and never closes on a
    /// click beside it.
    pub windowed: bool,
    /// Pointer over the panel and the button held (the window feeds these;
    /// in the shell they stay empty and nothing lights up).
    pub hover: Option<(f32, f32)>,
    pub pressed: bool,
    /// Lyrics shown in place of the cover (the lyrics button).
    pub lyrics_open: bool,
    /// Smart shuffle (Glitter): the queue is shuffled by weight — favourites
    /// sooner, never the same artist twice running. Shown on the shuffle
    /// button as a small diamond.
    pub smart: bool,
    /// The lyrics of the playing song, timed and drawn word by word.
    pub view: crate::lyrics::LyricsView,
    /// What `view` was last given, to set it again only for a new song.
    view_src: String,
    /// Cover → lyrics, 0..1, eased in `tick`.
    lyrics_mix: f32,
    /// A window too narrow for both shows the player alone, and the library
    /// in its place when asked for; `page` slides 0 → 1 to the library.
    pub library_open: bool,
    pub page: f32,
    /// Playing and the position, as last painted (the lyrics clock).
    play_state: (bool, f64),
    fx: Fx,
}

/// Buttons with hover and press feedback: shuffle, previous, play, next,
/// repeat, heart, the four tabs, then lyrics.
const CONTROLS: usize = 11;

/// Hover layers and press springs, eased in `tick`.
struct Fx {
    /// Where each control was last painted.
    rects: [Rect; CONTROLS],
    hover: [f32; CONTROLS],
    /// (value, velocity); rest 1, a little smaller while held.
    press: [(f32, f32); CONTROLS],
    /// The row highlight glides from row to row: its top and its alpha.
    row_y: f32,
    row_a: f32,
    /// Play button shape: 0 a pill (paused), 1 a rounded square (playing).
    play_shape: f32,
    moving: bool,
}

impl Default for Fx {
    fn default() -> Self {
        Self {
            rects: [Rect::default(); CONTROLS],
            hover: [0.0; CONTROLS],
            press: [(1.0, 0.0); CONTROLS],
            row_y: 0.0,
            row_a: 0.0,
            play_shape: 0.0,
            moving: false,
        }
    }
}

impl Default for MusicPanel {
    fn default() -> Self {
        Self {
            open: false,
            now_path: None,
            cover: None,
            lyrics: String::new(),
            lyrics_open: false,
            smart: false,
            view: crate::lyrics::LyricsView::new(),
            view_src: String::new(),
            lyrics_mix: 0.0,
            library_open: false,
            page: 0.0,
            play_state: (false, 0.0),
            wave_amp: 0.0,
            scrubbing: false,
            scrub_value: 0.0,
            track_list: Vec::new(),
            tab: 0,
            filter: String::new(),
            drill: None,
            selected: 0,
            favs: Vec::new(),
            visible_rows: Vec::new(),
            rows: Vec::new(),
            top: 0,
            offset: 0.0,
            drawn: 0.0,
            offset_max: 0.0,
            volume: 1.0,
            format: String::new(),
            path: SoundPath::Unknown,
            output: String::new(),
            rows_fit: 8,
            wheel: 0.0,
            followed: 0,
            scanned: false,
            last_click: None,
            cover_rx: None,
            covers: Default::default(),
            picked: None,
            picked_rx: None,
            library_rx: None,
            windowed: false,
            hover: None,
            pressed: false,
            fx: Fx::default(),
        }
    }
}

impl MusicPanel {
    /// Called right before mpv starts a track. Loads a sidecar `.lrc`/`.txt`
    /// if there is one and starts fetching the cover art **in the
    /// background**: extracting an embedded picture means running `ffmpeg`,
    /// which takes tens to hundreds of milliseconds — far too long to hold
    /// the frame thread (the click that starts a track used to freeze the
    /// whole desktop for that long). `poll` swaps the cover in when ready.
    pub fn note_playing(&mut self, path: &Path) {
        self.note_playing_with(path, load_cover);
    }

    /// The panel's own track is the song called `title`.
    pub fn plays(&self, title: &str) -> bool {
        self.now_path.as_ref().is_some_and(|p| self.track_list.iter().any(|t| t.path == *p && t.title == title))
    }

    fn note_playing_with(
        &mut self,
        path: &Path,
        loader: impl FnOnce(&Path) -> Option<CoverImage> + Send + 'static,
    ) {
        if self.now_path.as_deref() == Some(path) {
            return;
        }
        self.now_path = Some(path.to_path_buf());
        self.cover = None;
        // Dropping the receiver of an older request means its answer, when it
        // finally comes, is thrown away instead of landing on the wrong track.
        self.cover_rx = None;
        self.lyrics = lyrics_of(path);
        let (tx, rx) = channel();
        let owned = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("leafy-cover".into())
            .spawn(move || {
                let image = loader(&owned);
                let _ = tx.send((owned, image));
            });
        if spawned.is_ok() {
            self.cover_rx = Some(rx);
        }
    }

    /// Pick up whatever the background threads have finished. Returns `true`
    /// when the panel changed and needs a repaint. Costs two `try_recv`s.
    pub fn poll(&mut self) -> bool {
        let mut changed = self.covers.poll();
        if let Some(rx) = &self.picked_rx {
            match rx.try_recv() {
                Ok(p) => {
                    self.picked = Some(p);
                    self.picked_rx = None;
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => self.picked_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.cover_rx {
            match rx.try_recv() {
                Ok((path, image)) => {
                    self.cover_rx = None;
                    if self.now_path.as_deref() == Some(path.as_path()) && image.is_some() {
                        self.cover = image;
                        changed = true;
                    }
                }
                Err(TryRecvError::Disconnected) => self.cover_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.library_rx {
            match rx.try_recv() {
                Ok((favs, tracks)) => {
                    self.library_rx = None;
                    self.favs = favs;
                    self.track_list = tracks;
                    self.rebuild();
                    // The scan's tag reads and paths are freed by now.
                    leafy_core::mem::trim();
                    changed = true;
                }
                Err(TryRecvError::Disconnected) => self.library_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        changed
    }

    /// Wait (up to 30 s) until everything started in the background has
    /// landed. For previews and tests that want a finished picture; the
    /// compositor never calls this.
    pub fn finish_loading(&mut self) {
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        while (self.cover_rx.is_some() || self.library_rx.is_some()) && Instant::now() < deadline {
            if !self.poll() {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
    }

    /// Nothing plays: the picked song's cover, read once it stays picked.
    fn picked_cover(&mut self) -> Option<CoverImage> {
        let path = self.selected_track()?.path.clone();
        match &self.picked {
            Some((p, image)) if *p == path => return image.clone(),
            _ => {}
        }
        if self.picked_rx.is_none() && self.windowed {
            let (tx, rx) = channel();
            std::thread::spawn(move || {
                let image = load_cover(&path);
                let _ = tx.send((path, image));
            });
            self.picked_rx = Some(rx);
        }
        None
    }

    /// There is a second tag to make room for.
    pub fn two_tags(&self) -> bool {
        !self.format.is_empty() && self.path != SoundPath::Unknown
    }

    /// Covers are on their way.
    pub fn loading(&self) -> bool {
        self.covers.is_loading() || self.picked_rx.is_some() || self.cover_rx.is_some()
    }

    /// `~/Music` is still being read.
    pub fn scanning(&self) -> bool {
        self.library_rx.is_some()
    }

    pub fn tick(&mut self, playing: bool, dt: f32) {
        // Paused: the wave settles into a straight line, which is also the cue
        // that playback has stopped.
        let target = if playing { 1.0 } else { 0.0 };
        let k = (dt / 0.45).clamp(0.0, 1.0);
        self.wave_amp += (target - self.wave_amp) * k;
        if (self.wave_amp - target).abs() < 0.002 {
            self.wave_amp = target;
        }
        self.tick_fx(playing, dt);
    }

    /// Hover layers fade, held buttons shrink on a spring, the row
    /// highlight glides to the row under the pointer, and the play button
    /// morphs between its two shapes.
    fn tick_fx(&mut self, playing: bool, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        let ease = |v: &mut f32, target: f32, rate: f32| -> bool {
            *v += (target - *v) * (1.0 - (-dt * rate).exp());
            if (*v - target).abs() < 0.003 {
                *v = target;
            }
            *v != target
        };
        let mut moving = false;
        let at = self.hover;
        for i in 0..CONTROLS {
            let on = at.is_some_and(|(x, y)| self.fx.rects[i].contains(x, y));
            moving |= ease(&mut self.fx.hover[i], if on { 1.0 } else { 0.0 }, 18.0);
            let target = if on && self.pressed { 0.9 } else { 1.0 };
            let (x, v) = &mut self.fx.press[i];
            // Under-damped (stiffness 700, ζ 0.6) in small steps: a press
            // sinks and a release springs back past rest, then settles.
            let steps = ((dt / (1.0 / 240.0)).ceil() as usize).clamp(1, 16);
            let h = dt / steps as f32;
            for _ in 0..steps {
                let a = -700.0 * (*x - target) - 2.0 * 0.6 * 700f32.sqrt() * *v;
                *v += a * h;
                *x += *v * h;
            }
            if (*x - target).abs() < 0.0008 && v.abs() < 0.01 {
                *x = target;
                *v = 0.0;
            } else {
                moving = true;
            }
        }
        let row = at.and_then(|(x, y)| self.rows.iter().find(|(r, _)| r.contains(x, y)).map(|(r, _)| r.y));
        match row {
            Some(y) => {
                if self.fx.row_a < 0.02 {
                    self.fx.row_y = y;
                }
                moving |= ease(&mut self.fx.row_y, y, 24.0);
                moving |= ease(&mut self.fx.row_a, 1.0, 18.0);
            }
            None => moving |= ease(&mut self.fx.row_a, 0.0, 14.0),
        }
        moving |= ease(&mut self.fx.play_shape, if playing { 1.0 } else { 0.0 }, 14.0);
        moving |= ease(&mut self.drawn, self.offset, 18.0);
        moving |= ease(&mut self.lyrics_mix, if self.lyrics_open { 1.0 } else { 0.0 }, 12.0);
        moving |= ease(&mut self.page, if self.library_open { 1.0 } else { 0.0 }, 14.0);
        if self.lyrics_mix > 0.0 {
            let (on, at) = self.play_state;
            self.view.tick(dt, on, at);
        } else {
            self.view.sleep();
        }
        self.fx.moving = moving;
    }

    /// A hover, press, shape or lyrics animation is still running (shown
    /// lyrics of a playing song move all the time: the words light up).
    pub fn is_moving(&self) -> bool {
        self.fx.moving || self.covers.is_fading() || (self.lyrics_mix > 0.0 && (self.view.is_moving() || (self.play_state.0 && self.view.has_lyrics())))
    }

    /// Lyrics shown (or on their way): scrolling over them reads them.
    pub fn lyrics_shown(&self) -> bool {
        self.lyrics_mix > 0.5
    }

    /// Start reading `~/Music` once, on a worker thread (a large library means
    /// thousands of `stat`s and tag reads). The panel shows "Scanning…" until
    /// `poll` delivers the list.
    pub fn ensure_library(&mut self) {
        self.ensure_library_with(|| (load_favs(), scan_tracks()));
    }

    fn ensure_library_with(
        &mut self,
        scan: impl FnOnce() -> (Vec<PathBuf>, Vec<Track>) + Send + 'static,
    ) {
        if self.scanned {
            return;
        }
        self.scanned = true;
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("leafy-library".into())
            .spawn(move || {
                let _ = tx.send(scan());
            });
        if spawned.is_ok() {
            self.library_rx = Some(rx);
        }
    }

    pub fn set_tab(&mut self, tab: usize) {
        self.tab = tab.min(3);
        self.drill = None;
        self.selected = 0;
        self.to_top();
        self.rows.clear();
        self.rebuild();
    }

    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.selected = 0;
        self.to_top();
        self.rebuild();
    }

    pub fn set_drill(&mut self, kind: u8, name: String) {
        self.drill = Some((kind, name));
        self.selected = 0;
        self.to_top();
        self.rebuild();
    }

    /// Wheel over the library: `notches` is positive for "down". Three rows a
    /// notch; a touchpad's fractions add up until they are worth a row.
    pub fn scroll_rows(&mut self, notches: f32) {
        self.wheel += notches * 3.0;
        let whole = self.wheel.trunc();
        self.wheel -= whole;
        let max_top = self.visible_rows.len().saturating_sub(self.rows_fit.max(1));
        self.top = (self.top as i64 + whole as i64).clamp(0, max_top as i64) as usize;
    }

    fn to_top(&mut self) {
        self.top = 0;
        (self.offset, self.drawn) = (0.0, 0.0);
    }

    /// Scroll a window's list by `rows`; `now` follows a finger exactly,
    /// else it glides.
    pub fn scroll_smooth(&mut self, rows: f32, now: bool) {
        self.offset = (self.offset + rows).clamp(0.0, self.offset_max);
        if now {
            self.drawn = self.offset;
        }
    }

    /// Scroll just far enough to show the selected row — but only when the
    /// selection itself moved, so the wheel can park the list anywhere.
    pub fn reveal_selection(&mut self, fit: usize) {
        if self.followed == self.selected {
            return;
        }
        self.followed = self.selected;
        let fit = fit.max(1);
        let at = self.selected as f32;
        self.offset = self.offset.min(at).max(at + 1.0 - fit as f32);
        if self.selected < self.top {
            self.top = self.selected;
        } else if self.selected >= self.top + fit {
            self.top = self.selected + 1 - fit;
        }
    }

    /// The track the heart acts on: the one that is playing, or the selected
    /// row when nothing plays. `None` for a track another player is playing
    /// (there is no file of ours to mark).
    pub fn fav_target(&self, media: &Media) -> Option<PathBuf> {
        if media.is_empty() {
            self.selected_track().map(|t| t.path.clone())
        } else {
            self.now_path.clone()
        }
    }

    pub fn is_fav(&self, path: &Path) -> bool {
        self.favs.iter().any(|p| p == path)
    }

    pub fn toggle_fav(&mut self, path: &Path) {
        if let Some(index) = self.favs.iter().position(|p| p == path) {
            self.favs.remove(index);
        } else {
            self.favs.push(path.to_path_buf());
            self.favs.sort();
        }
        save_favs(&self.favs);
        self.rebuild();
    }

    pub fn selected_track(&self) -> Option<&Track> {
        match self.visible_rows.get(self.selected) {
            Some(MusicRow::Track(index)) => self.track_list.get(*index),
            _ => None,
        }
    }

    pub fn activate_selected(&mut self) -> Option<PathBuf> {
        self.activate_row(self.selected)
    }

    /// A group opens its drill view, Back clears it, a track is returned to the
    /// shell so it can launch mpv.
    pub fn activate_row(&mut self, index: usize) -> Option<PathBuf> {
        let row = self.visible_rows.get(index)?.clone();
        match row {
            MusicRow::Track(track) => self.track_list.get(track).map(|t| t.path.clone()),
            MusicRow::Group { kind, name, .. } => {
                self.set_drill(kind, name);
                None
            }
            MusicRow::Back => {
                self.drill = None;
                self.selected = 0;
                self.to_top();
                self.rebuild();
                None
            }
        }
    }

    /// Single click selects, double click plays/opens.
    pub fn click_row(&mut self, index: usize) -> Option<PathBuf> {
        let double = self
            .last_click
            .is_some_and(|(at, last)| last == index && at.elapsed().as_millis() < 450);
        self.selected = index;
        self.last_click = Some((Instant::now(), index));
        if double {
            return self.activate_row(index);
        }
        None
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.visible_rows.is_empty() {
            self.selected = 0;
            return;
        }
        let next = (self.selected as i32 + delta)
            .clamp(0, self.visible_rows.len() as i32 - 1) as usize;
        self.selected = next;
    }

    fn rebuild(&mut self) {
        let needle = self.filter.trim().to_lowercase();
        let matches = |t: &Track| {
            needle.is_empty()
                || t.title.to_lowercase().contains(&needle)
                || t.artist.to_lowercase().contains(&needle)
                || t.album.to_lowercase().contains(&needle)
        };
        let mut rows = Vec::new();
        if let Some((kind, name)) = &self.drill {
            rows.push(MusicRow::Back);
            for (index, track) in self.track_list.iter().enumerate() {
                let field = if *kind == 1 { &track.album } else { &track.artist };
                if field == name && matches(track) {
                    rows.push(MusicRow::Track(index));
                }
            }
        } else {
            match self.tab {
                1 | 2 => {
                    let mut groups: Vec<(String, usize)> = Vec::new();
                    for track in &self.track_list {
                        if !matches(track) {
                            continue;
                        }
                        let name = if self.tab == 1 {
                            track.album.clone()
                        } else {
                            track.artist.clone()
                        };
                        let name = if name.is_empty() {
                            leafy_core::i18n::t("Unknown").to_string()
                        } else {
                            name
                        };
                        if let Some(group) = groups.iter_mut().find(|(n, _)| *n == name) {
                            group.1 += 1;
                        } else {
                            groups.push((name, 1));
                        }
                    }
                    groups.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
                    for (name, count) in groups {
                        rows.push(MusicRow::Group {
                            kind: self.tab as u8,
                            name,
                            count,
                        });
                    }
                }
                3 => {
                    for (index, track) in self.track_list.iter().enumerate() {
                        if self.is_fav(&track.path) && matches(track) {
                            rows.push(MusicRow::Track(index));
                        }
                    }
                }
                _ => {
                    for (index, track) in self.track_list.iter().enumerate() {
                        if matches(track) {
                            rows.push(MusicRow::Track(index));
                        }
                    }
                }
            }
        }
        if self.selected >= rows.len() {
            self.selected = rows.len().saturating_sub(1);
        }
        self.visible_rows = rows;
    }
}

/// `01 - Title`, `Artist - Title` and plain filenames all become a title;
/// leading track numbers are dropped instead of leaking into the list.
/// Read TITLE / ARTIST / ALBUM from ID3v2 (mp3) or Vorbis comments (flac).
/// Boxed inside a small read limit so a huge file never stalls the scan.
/// Title, artist and album. Only the tags are read, never the pictures or
/// the sound: a library of thousands of songs is a few megabytes this way.
fn read_tags(path: &Path) -> Option<(String, String, String)> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let mut file = std::fs::File::open(path).ok()?;
    match ext.as_str() {
        "mp3" => {
            // The text frames come before the picture.
            let mut head = Vec::new();
            Read::by_ref(&mut file).take(64 * 1024).read_to_end(&mut head).ok()?;
            parse_id3(&head)
        }
        "flac" => read_flac(&mut file),
        "m4a" => read_m4a(&mut file),
        _ => None,
    }
}

fn read_flac(file: &mut (impl Read + Seek)) -> Option<(String, String, String)> {
    let mut out = (String::new(), String::new(), String::new());
    for (key, value) in comments(&flac_comments(file)?) {
        match key.as_str() {
            "TITLE" => out.0 = value,
            "ARTIST" => out.1 = value,
            "ALBUM" => out.2 = value,
            _ => {}
        }
    }
    (!out.0.is_empty() || !out.1.is_empty() || !out.2.is_empty()).then_some(out)
}

/// Walk the metadata blocks to the comments.
fn flac_comments(file: &mut (impl Read + Seek)) -> Option<Vec<u8>> {
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).ok()?;
    if &magic == b"ID3\x02" || &magic == b"ID3\x03" || &magic == b"ID3\x04" {
        // Some taggers put an ID3 block in front.
        let mut rest = [0u8; 6];
        file.read_exact(&mut rest).ok()?;
        let size = rest[2..].iter().fold(0i64, |n, b| n << 7 | (b & 0x7f) as i64);
        file.seek(SeekFrom::Current(size)).ok()?;
        file.read_exact(&mut magic).ok()?;
    }
    if &magic != b"fLaC" {
        return None;
    }
    loop {
        let mut h = [0u8; 4];
        file.read_exact(&mut h).ok()?;
        let len = u32::from_be_bytes([0, h[1], h[2], h[3]]);
        if h[0] & 0x7f == 4 {
            let mut block = Vec::new();
            Read::by_ref(file).take(len as u64).read_to_end(&mut block).ok()?;
            return Some(block);
        }
        if h[0] & 0x80 != 0 {
            return None;
        }
        file.seek(SeekFrom::Current(len as i64)).ok()?;
    }
}

fn read_m4a(file: &mut (impl Read + Seek)) -> Option<(String, String, String)> {
    let [title, artist, album] = m4a_texts(file, [b"\xa9nam", b"\xa9ART", b"\xa9alb"])?;
    (!title.is_empty() || !artist.is_empty() || !album.is_empty()).then_some((title, artist, album))
}

/// Texts in `moov/udta/meta/ilst` of an MP4 file.
fn m4a_texts<const N: usize>(file: &mut (impl Read + Seek), names: [&[u8; 4]; N]) -> Option<[String; N]> {
    let mut end = file.seek(SeekFrom::End(0)).ok()?;
    let mut at = 0u64;
    let mut out: [String; N] = std::array::from_fn(|_| String::new());
    let mut path: &[&[u8; 4]] = &[b"moov", b"udta", b"meta", b"ilst"];
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut h = [0u8; 8];
        file.read_exact(&mut h).ok()?;
        let mut size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let mut head = 8;
        if size == 1 {
            let mut long = [0u8; 8];
            file.read_exact(&mut long).ok()?;
            size = u64::from_be_bytes(long);
            head = 16;
        } else if size == 0 {
            size = end - at;
        }
        if size < head || size > end - at {
            break;
        }
        let kind = [h[4], h[5], h[6], h[7]];
        if let Some((want, rest)) = path.split_first() {
            if kind == **want {
                end = at + size;
                // `meta` has four bytes of flags first.
                at += head + if &kind == b"meta" { 4 } else { 0 };
                path = rest;
                continue;
            }
        } else if size < 64 * 1024 {
            let field = names.iter().position(|n| **n == kind).map(|i| &mut out[i]);
            if let Some(field) = field {
                let mut body = vec![0u8; (size - head) as usize];
                file.read_exact(&mut body).ok()?;
                // One `data` atom: size, name, type, language, then the text.
                *field = String::from_utf8_lossy(body.get(16..).unwrap_or(&[])).into_owned();
            }
        }
        at += size;
    }
    Some(out)
}

fn parse_id3(bytes: &[u8]) -> Option<(String, String, String)> {
    if bytes.len() < 10 || &bytes[0..3] != b"ID3" {
        return None;
    }
    let size = ((bytes[6] as usize & 0x7f) << 21)
        | ((bytes[7] as usize & 0x7f) << 14)
        | ((bytes[8] as usize & 0x7f) << 7)
        | (bytes[9] as usize & 0x7f);
    let end = (10 + size).min(bytes.len());
    let mut pos = 10;
    let mut out = (String::new(), String::new(), String::new());
    while pos + 10 <= end {
        let id = &bytes[pos..pos + 4];
        if !id.iter().all(|b| b.is_ascii_alphanumeric()) {
            break;
        }
        let len = u32::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if len == 0 || pos + 10 + len > end {
            break;
        }
        let body = &bytes[pos + 10..pos + 10 + len];
        let value = decode_id3_text(body);
        match id {
            b"TIT2" => out.0 = value,
            b"TPE1" => out.1 = value,
            b"TALB" => out.2 = value,
            _ => {}
        }
        pos += 10 + len;
    }
    if out.0.is_empty() && out.1.is_empty() && out.2.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn decode_id3_text(body: &[u8]) -> String {
    let Some((&encoding, rest)) = body.split_first() else {
        return String::new();
    };
    let text = if encoding == 1 || encoding == 2 {
        if rest.len() >= 2 {
            let utf16: Vec<u16> = rest
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&utf16)
        } else {
            String::new()
        }
    } else {
        String::from_utf8_lossy(rest).into_owned()
    };
    text.trim_matches(['\0', ' ']).to_string()
}

fn read_le32(bytes: &[u8], at: &mut usize) -> Option<u32> {
    if *at + 4 > bytes.len() {
        return None;
    }
    let value = u32::from_le_bytes([bytes[*at], bytes[*at + 1], bytes[*at + 2], bytes[*at + 3]]);
    *at += 4;
    Some(value)
}

/// Smart shuffle (Glitter's `pickSmart`, for a whole queue): the songs of
/// `pool` (indices into `tracks`) drawn one by one by weight — a favourite
/// 2.5×, the artist that just played 0.35×, the same album 0.7× — so
/// favourites come sooner and one artist rarely plays twice running.
/// `after` is the song playing now. Seeded: the same seed, the same order.
pub fn smart_order(tracks: &[Track], pool: &[usize], after: Option<usize>, fav: impl Fn(&Path) -> bool, seed: u64) -> Vec<usize> {
    let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut random = move || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut left: Vec<(usize, f64)> = pool.iter().filter(|&&i| i < tracks.len()).map(|&i| (i, if fav(&tracks[i].path) { 2.5 } else { 1.0 })).collect();
    let mut out = Vec::with_capacity(left.len());
    let mut prev = after.and_then(|i| tracks.get(i));
    while !left.is_empty() {
        let weight = |(i, base): (usize, f64)| {
            let t = &tracks[i];
            match prev {
                Some(p) if !t.artist.is_empty() && t.artist == p.artist => base * 0.35,
                Some(p) if !t.album.is_empty() && t.album == p.album => base * 0.7,
                _ => base,
            }
        };
        // Any song, kept with a chance of its weight over the largest one:
        // the same odds as weighing them all, without going through the
        // whole list for every song.
        let pick = loop {
            let k = ((random() * left.len() as f64) as usize).min(left.len() - 1);
            if random() * 2.5 <= weight(left[k]) {
                break k;
            }
        };
        let (i, _) = left.swap_remove(pick);
        out.push(i);
        prev = tracks.get(i);
    }
    out
}

/// The song's lyrics file beside it (`song.lrc`, else `song.txt`), as is:
/// `lyrics::Lyrics::parse` reads LRC timestamps and per-word timings.
fn sidecar_lyrics(path: &Path) -> String {
    let (Some(parent), Some(stem)) = (path.parent(), path.file_stem()) else {
        return String::new();
    };
    let stem = stem.to_string_lossy();
    ["lrc", "txt"]
        .iter()
        .find_map(|ext| std::fs::read_to_string(parent.join(format!("{stem}.{ext}"))).ok().filter(|t| !t.trim().is_empty()))
        .unwrap_or_default()
}

/// The song's lyrics: the file beside it, or the ones inside it.
pub fn lyrics_of(path: &Path) -> String {
    let beside = sidecar_lyrics(path);
    if beside.is_empty() { inside_lyrics(path).unwrap_or_default() } else { beside }
}

/// Lyrics written into the song's own tags, timed ones first.
fn inside_lyrics(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let found = match path.extension()?.to_string_lossy().to_lowercase().as_str() {
        "flac" => comments(&flac_comments(&mut file)?).into_iter().filter(|(k, _)| k.contains("LYRICS")).map(|c| c.1).collect(),
        "m4a" => m4a_texts(&mut file, [b"\xa9lyr"])?.to_vec(),
        _ => return None,
    };
    let timed = |t: &String| t.lines().any(|l| l.trim_start().starts_with('[') && l.contains(':') && l.as_bytes().get(1).is_some_and(u8::is_ascii_digit));
    let at = found.iter().position(timed).unwrap_or(0);
    found.into_iter().nth(at).filter(|t| !t.trim().is_empty())
}

/// The names (in capitals) and values of a Vorbis comment block.
fn comments(block: &[u8]) -> Vec<(String, String)> {
    let mut at = 0;
    let vendor = read_le32(block, &mut at).unwrap_or(0) as usize;
    let mut out = Vec::new();
    at = at.saturating_add(vendor).min(block.len());
    let count = read_le32(block, &mut at).unwrap_or(0);
    for _ in 0..count {
        let Some(len) = read_le32(block, &mut at) else { break };
        let Some(text) = at.checked_add(len as usize).and_then(|e| block.get(at..e)) else { break };
        at += len as usize;
        if let Some((k, v)) = String::from_utf8_lossy(text).split_once('=') {
            out.push((k.to_ascii_uppercase(), v.to_string()));
        }
    }
    out
}

/// Extract (once, with `ffmpeg`) and decode a track's embedded cover art.
/// Runs on a worker thread.
pub(crate) fn load_cover(path: &Path) -> Option<CoverImage> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let cache = cover_cache_path(path);
    if !cache.is_file() {
        if let Some(parent) = cache.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Write under a private name and rename, so a second request for the
        // same track can never read (or overwrite) a half-written picture.
        let tmp = cache.with_extension(format!(
            "{}-{}.tmp.png",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let done = std::process::Command::new("ffmpeg")
            .arg("-y")
            .arg("-i")
            .arg(path)
            .arg("-map")
            .arg("0:v:0")
            .arg("-frames:v")
            .arg("1")
            .arg("-vf")
            .arg("scale=480:-1")
            .arg(&tmp)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if done {
            let _ = std::fs::rename(&tmp, &cache);
        } else {
            let _ = std::fs::remove_file(&tmp);
        }
    }
    leafy_render::png::load_image(&cache).map(|image| std::sync::Arc::new(square_crop(image)))
}

fn cover_cache_path(path: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.hash(&mut hasher);
        }
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()).join(".cache"));
    base.join("leafyui/covers")
        .join(format!("{:016x}.png", hasher.finish()))
}

fn split_track_name(base: &str) -> (String, String) {
    let mut rest = base.trim();
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let tail = &rest[digits..];
        if tail.starts_with('-')
            || tail.starts_with('.')
            || tail.starts_with('_')
            || tail.starts_with(' ')
        {
            rest = tail.trim_start_matches(['-', '.', '_', ' ']);
        }
    }
    if let Some((artist, title)) = rest.split_once(" - ") {
        return (artist.trim().to_string(), title.trim().to_string());
    }
    (String::new(), rest.to_string())
}

fn audio_ext(name: &str) -> bool {
    matches!(
        name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).as_deref(),
        Some("mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma")
    )
}

/// Every song in the user's music folder.
fn scan_tracks() -> Vec<Track> {
    scan_folder(&leafy_core::paths::user_dir("MUSIC", "Music"), &leafy_core::paths::cache_dir().join("library-1"))
}

/// Songs under `root`. The tags read are kept in `cache` (a line for each
/// file, with its time and size), so the next time only new ones are opened.
fn scan_folder(root: &Path, cache: &Path) -> Vec<Track> {
    let known = std::fs::read_to_string(cache).unwrap_or_default();
    let known: HashMap<&str, [&str; 4]> = known
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some((f.next()?, [f.next()?, f.next()?, f.next()?, f.next()?]))
        })
        .collect();
    let mut stack = vec![(root.to_path_buf(), 0u8)];
    let mut out: Vec<Track> = Vec::new();
    let mut lines = String::new();
    let mut fresh = 0;
    // A bound for a folder that is not music at all, not for a library.
    const MOST: usize = 50_000;
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if out.len() >= MOST {
                break;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            // Followed: a library often is a link to another disk (the depth
            // ends a link that leads back up).
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            if meta.is_dir() {
                if depth < 8 {
                    stack.push((path, depth + 1));
                }
                continue;
            }
            if !meta.is_file() || !audio_ext(&name) {
                continue;
            }
            let time = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let stamp = format!("{time}.{}", meta.len());
            let key = path.to_string_lossy().into_owned();
            let tags = match known.get(key.as_str()) {
                Some([s, title, artist, album]) if *s == stamp => (title.to_string(), artist.to_string(), album.to_string()),
                _ => {
                    fresh += 1;
                    let clean = |s: String| s.replace(['\t', '\n', '\r', '\0'], " ").trim().to_string();
                    let (a, b, c) = read_tags(&path).unwrap_or_default();
                    (clean(a), clean(b), clean(c))
                }
            };
            if !key.contains(['\t', '\n']) {
                lines.push_str(&format!("{key}\t{stamp}\t{}\t{}\t{}\n", tags.0, tags.1, tags.2));
            }
            let base = name.rsplit_once('.').map(|(b, _)| b).unwrap_or(&name);
            let (mut artist, mut title) = split_track_name(base);
            let mut album = path.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if !tags.0.is_empty() {
                title = tags.0;
            }
            if !tags.1.is_empty() {
                artist = tags.1;
            }
            if !tags.2.is_empty() {
                album = tags.2;
            }
            out.push(Track { path, title, artist, album });
        }
    }
    if fresh > 0 || known.len() != out.len() {
        if let Some(dir) = cache.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = leafy_core::fsio::save(cache, lines.as_bytes());
    }
    out.sort_by_cached_key(|t| (t.artist.to_lowercase(), t.album.to_lowercase(), t.title.to_lowercase()));
    out
}

fn favs_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("leafyui-music-favs");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".local/share/leafyui-music-favs")
}

fn load_favs() -> Vec<PathBuf> {
    std::fs::read_to_string(favs_path())
        .map(|text| {
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn save_favs(favs: &[PathBuf]) {
    let path = favs_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = favs
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::write(path, body);
}

/// Logical size of the panel at `unit` = 1. Material 3 Expressive: generous
/// padding, 28–32 px containers, controls of 44 px and more.
const PANEL_W: f32 = 1040.0;
const PANEL_H: f32 = 660.0;
/// One library row, including the gap below it.
const ROW_H: f32 = 58.0;

pub struct Layout {
    /// Effective scale: the UI scale, reduced when the panel would not fit the
    /// screen. Everything inside is sized in these units, so a 200 % UI scale
    /// on a small screen shrinks the panel instead of pushing it off-screen.
    pub unit: f32,
    pub panel: Rect,
    pub tabs: Vec<(Rect, usize, &'static str)>,
    pub search: Rect,
    pub library: Rect,
    pub player: Rect,
    pub cover: Rect,
    /// Title and artist of the track (left of the heart).
    pub now: Rect,
    pub fav: Rect,
    /// The lyrics button, left of the heart.
    pub lyrics_btn: Rect,
    /// Where the lyrics go when shown: the cover's place, the card's width,
    /// down to the title.
    pub lyrics: Rect,
    /// Full progress slider rect, for hit/scrub.
    pub progress: Rect,
    /// Elapsed / total time under the slider.
    pub times: Rect,
    pub shuffle: Rect,
    pub previous: Rect,
    pub play: Rect,
    pub next: Rect,
    pub repeat: Rect,
    /// The volume row under the controls (a window tall enough), empty
    /// otherwise: the speaker, then the slider.
    pub volume: Rect,
    /// The format and whether it arrives unchanged (a window only).
    pub quality: Rect,
    /// Where it plays: a button at the end of the volume row.
    pub output: Rect,
    /// One of the two at a time (`MusicPanel::page`), with a button to the
    /// other: over the player's cover, and before the search field.
    pub narrow: bool,
    pub to_library: Rect,
    pub to_player: Rect,
}

impl Layout {
    /// The slider inside the volume row.
    pub fn volume_bar(&self) -> Rect {
        let u = self.unit;
        Rect::new(self.volume.x + 34.0 * u, self.volume.y + self.volume.h * 0.5 - 8.0 * u, (self.volume.w - 34.0 * u).max(0.0), 16.0 * u)
    }

    /// Height of one library row, including the gap below it.
    pub fn row_pitch(&self) -> f32 {
        ROW_H * self.unit
    }

    /// How many rows the library card shows at once.
    pub fn rows_fit(&self) -> usize {
        (((self.library.h - 16.0 * self.unit) / self.row_pitch()).floor() as usize).max(1)
    }
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    layout_for_lyrics(screen, scale, false)
}

pub fn layout_for_lyrics(screen: Rect, scale: f32, has_lyrics: bool) -> Layout {
    let _ = has_lyrics;
    layout_in(screen, scale, false, false, 0.0)
}

/// A player this wide (logical) has its two tags side by side.
const TAGS_SIDE: f32 = 350.0;

/// Narrower than this (logical) a window shows the player alone.
pub const NARROW: f32 = 560.0;

/// The panel's layout. `windowed`: it fills `screen` (a window's area) at
/// the UI scale and reflows to the window's size instead of shrinking.
/// `_has_lyrics` no longer changes anything (the lyrics take the cover's
/// place when shown); kept for the callers.
pub fn layout_in(screen: Rect, scale: f32, two_tags: bool, windowed: bool, page: f32) -> Layout {
    let narrow = windowed && screen.w < NARROW * scale.max(0.25);
    let (u, panel) = if windowed {
        (scale.max(0.25), screen)
    } else {
        let u = scale
            .min(screen.w * 0.94 / PANEL_W)
            .min(screen.h * 0.92 / PANEL_H)
            .max(0.25);
        let width = PANEL_W * u;
        let height = PANEL_H * u;
        (
            u,
            Rect::new(screen.x + (screen.w - width) * 0.5, screen.y + (screen.h - height) * 0.5, width, height),
        )
    };
    let pad = if windowed { 18.0 } else { 24.0 } * u;

    // Header: the search field above the library (in the panel also its
    // title; a window has the title in its title bar). No close button: a
    // click outside or Escape closes the panel.
    let head_y = panel.y + if windowed { 6.0 } else { 20.0 } * u;
    let tabs_y = head_y + 44.0 * u + 14.0 * u;
    let tab_h = 40.0 * u;
    let body_y = tabs_y + tab_h + 14.0 * u;
    let inner = panel.w - pad * 3.0;
    // Side by side; or, in a narrow window, two pages sliding past.
    let slide = if narrow { page.clamp(0.0, 1.0) * panel.w } else { 0.0 };
    let column = panel.w - pad * 2.0;
    let left = panel.x + pad + if narrow { slide - panel.w } else { 0.0 };
    let library_w = if narrow {
        column
    } else if windowed {
        // The player keeps a usable width; a wide window widens the list.
        inner - (inner * 0.42).clamp(300.0 * u, 440.0 * u).min(inner * 0.5)
    } else {
        inner * 0.58
    };
    let library = Rect::new(left, body_y, library_w, panel.bottom() - pad - body_y);
    let player_y = if windowed { head_y } else { tabs_y };
    let player_x = if narrow { panel.x + pad + slide } else { library.right() + pad };
    let player_w = if narrow { column } else { panel.right() - pad - player_x };
    let player = Rect::new(player_x, player_y, player_w, panel.bottom() - pad - player_y);
    let to_player = Rect::new(left, head_y, if narrow { 44.0 * u } else { 0.0 }, 44.0 * u);
    let search_x = left + if narrow { 52.0 * u } else if windowed { 0.0 } else { 118.0 * u };
    let search = Rect::new(search_x, head_y, library.right() - search_x, 44.0 * u);

    // Connected button group: Songs / Albums / Artists / Favorites. When
    // they do not fit the list's width they share it (and drop to icons
    // when a label no longer fits, see `paint`).
    let mut tabs = Vec::new();
    let labels: Vec<&'static str> =
        ["Songs", "Albums", "Artists", "Favorites"].iter().map(|l| leafy_core::i18n::t(l)).collect();
    let natural: Vec<f32> = labels.iter().map(|l| (l.chars().count() as f32 * 8.0 + 62.0) * u).collect();
    let gap_t = 4.0 * u;
    let squeeze = natural.iter().sum::<f32>() + gap_t * 3.0 > library.w;
    let mut x = left;
    for (index, label) in labels.iter().enumerate() {
        let w = if squeeze { (library.w - gap_t * 3.0) / 4.0 } else { natural[index] };
        tabs.push((Rect::new(x, tabs_y, w, tab_h), index, *label));
        x += w + gap_t;
    }

    // Player card, built from the bottom up so the controls never collide
    // with anything above them: controls, then times, then the progress bar.
    let ip = 22.0 * u;
    let cw = player.w - 2.0 * ip;
    let x0 = player.x + ip;
    // As Glitter's player: four round buttons of one size around a wide
    // play button. A narrow card shrinks the row instead of spilling it.
    let natural = (52.0 * 4.0 + 92.0 + 12.0 * 4.0) * u;
    let k = ((player.w - 16.0 * u) / natural).clamp(0.5, 1.0);
    let controls_h = 60.0 * u * k;
    let volume_h = if windowed && player.h >= 500.0 * u { 36.0 * u } else { 0.0 };
    // In a window everything stands close together, one block in the middle of
    // the card: `lift` is what is left under it.
    let head = if narrow { 12.0 + 40.0 + 12.0 } else { 22.0 } * u;
    let tag = 24.0 * u;
    let quality_h = if volume_h > 0.0 { if two_tags && cw < TAGS_SIDE * u { tag * 2.0 + 5.0 * u } else { tag } } else { 0.0 };
    let under_cover = 16.0 * u + 50.0 * u + if quality_h > 0.0 { quality_h + 10.0 * u } else { 0.0 };
    let below_all = 10.0 * u + PROGRESS_H * u + 18.0 * u + 12.0 * u + controls_h + if volume_h > 0.0 { 14.0 * u + volume_h } else { 0.0 };
    let space = player.h - head - 18.0 * u;
    let lift = if windowed {
        let cover = cw.min(380.0 * u).min(space - under_cover - below_all).max(0.0);
        ((space - cover - under_cover - below_all) * 0.5).max(0.0)
    } else {
        0.0
    };
    let volume_y = player.bottom() - if windowed { 18.0 * u + lift } else { ip * 0.8 } - volume_h;
    let volume = Rect::new(x0, volume_y, if volume_h > 0.0 { cw - volume_h - 12.0 * u } else { 0.0 }, volume_h);
    let output = Rect::new(x0 + cw - volume_h, volume_y, volume_h, volume_h);
    let controls_y = if volume_h > 0.0 { volume.y - 14.0 * u } else if windowed { player.bottom() - 18.0 * u - lift } else { player.bottom() - ip } - controls_h;
    let cy = controls_y + controls_h * 0.5;
    let gap = 12.0 * u * k;
    let (side, main) = (52.0 * u * k, 92.0 * u * k);
    let total = side * 4.0 + main + gap * 4.0;
    let mut bx = player.x + (player.w - total) * 0.5;
    let mut round = || {
        let r = Rect::new(bx, cy - side * 0.5, side, side);
        bx += side + gap;
        r
    };
    let shuffle = round();
    let previous = round();
    let play = Rect::new(bx, cy - controls_h * 0.5, main, controls_h);
    bx += main + gap;
    let mut round = || {
        let r = Rect::new(bx, cy - side * 0.5, side, side);
        bx += side + gap;
        r
    };
    let next = round();
    let repeat = round();
    let times = Rect::new(x0, controls_y - 12.0 * u - 18.0 * u, cw, 18.0 * u);
    let progress = Rect::new(x0, times.y - PROGRESS_H * u, cw, PROGRESS_H * u);

    // Top of the card: cover, then title/artist with the heart beside them,
    // then (only when there are lyrics) a lyrics card in the space left over.
    // The cover takes what is left above the title (a window can be short),
    // and in a window grows with it; with room to spare the cover and the
    // title sit in the middle of that space.
    let to_library = Rect::new(player.x + 12.0 * u, player.y + 12.0 * u, if narrow { 132.0 * u } else { 0.0 }, 40.0 * u);
    let top = if narrow { to_library.bottom() + 12.0 * u } else { player.y + ip };
    let below = progress.y - if windowed { 10.0 } else { 12.0 } * u;
    // Under them, in a window with the room: the format.
    let now_block = under_cover;
    let want = if windowed { cw.min(380.0 * u) } else { 268.0 * u };
    let cover_size = want.min(cw).min(below - top - now_block).max(0.0);
    let cover_y = if windowed {
        (below - now_block - cover_size).max(top)
    } else {
        top
    };
    let cover = Rect::new(player.x + (player.w - cover_size) * 0.5, cover_y, cover_size, cover_size);
    let now_y = cover.bottom() + 16.0 * u;
    let fav = Rect::new(player.right() - ip - 44.0 * u, now_y + 2.0 * u, 44.0 * u, 44.0 * u);
    let lyrics_btn = Rect::new(fav.x - 8.0 * u - 44.0 * u, fav.y, 44.0 * u, 44.0 * u);
    let now = Rect::new(x0, now_y, (lyrics_btn.x - 10.0 * u - x0).max(0.0), 50.0 * u);
    let quality = Rect::new(x0, now.bottom() + 10.0 * u, if quality_h > 0.0 { cw } else { 0.0 }, quality_h);
    // The lyrics take the cover's place and the space around it.
    let lyrics = Rect::new(x0, top, cw, (now_y - 10.0 * u - top).max(0.0));

    Layout {
        unit: u,
        panel,
        tabs,
        search,
        library,
        player,
        cover,
        now,
        fav,
        lyrics_btn,
        lyrics,
        progress,
        times,
        shuffle,
        previous,
        play,
        next,
        repeat,
        volume,
        quality,
        output,
        narrow,
        to_library,
        to_player,
    }
}

/// Two small tags: the format of what plays, and below it
/// whether it reaches the card unchanged.
#[allow(clippy::too_many_arguments)]
pub(crate) fn quality_tags(format: &str, path: &SoundPath, rect: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, u: f32) {
    use leafy_core::i18n::t;
    if format.is_empty() {
        return;
    }
    let r = &theme.roles;
    let h = 24.0 * u;
    let round = h * 0.3;
    // One tag, as Glitter's: the codec, then the figures.
    let words = format.replace(" · ", "  ");
    let pad = 9.0 * u;
    let room = rect.w - pad * 2.0;
    let px = (12.0 * u * (room / text.measure(&words, 1, 12.0 * u).max(1.0)).min(1.0)).max(9.0 * u);
    let words = text.fit(&words, 1, px, room + 1.0);
    let tag = Rect::new(rect.x, rect.y, text.measure(&words, 1, px) + pad * 2.0, h);
    scene.push_solid(tag, round, r.primary.with_alpha(0.16));
    put(text, quads, scene, tag, &words, 1, px, tag.x + pad, tag.y + h * 0.5 + px * 0.36, r.primary);
    let (label, exact) = match path {
        SoundPath::Unknown => return,
        SoundPath::Exact { direct: true } => (format!("{} · DAC", t("Bit-perfect")), true),
        SoundPath::Exact { direct: false } => (t("Bit-perfect").to_string(), true),
        SoundPath::Changed(why) => (why.clone(), false),
    };
    // Beside the first one, or under it in a narrow player.
    let (left, y) = if rect.h > h * 1.5 { (rect.x, rect.bottom() - h) } else { (tag.right() + 6.0 * u, rect.y) };
    let (bg, fg) = if exact { (r.primary, r.on_primary) } else { (r.on_surface.with_alpha(0.08), r.on_surface_variant) };
    let mark = if exact { 18.0 * u } else { 0.0 };
    let label = text.fit(&label, 1, 12.0 * u, rect.right() - left - mark - pad * 2.0);
    let tag = Rect::new(left, y, text.measure(&label, 1, 12.0 * u) + mark + pad * 2.0, h);
    scene.push_solid(tag, round, bg);
    if exact {
        icon(scene, text, tag.x + pad + 6.0 * u, y + h * 0.5, 14.0 * u, glyph::CHECK, IconWeight::Bold, fg);
    }
    put(text, quads, scene, tag, &label, 1, 12.0 * u, tag.x + pad + mark, y + h * 0.5 + 12.0 * u * 0.36, fg);
}

/// Pointer x → loudness 0..1 on the volume slider.
pub fn volume_pick(layout: &Layout, x: f32) -> f32 {
    let bar = layout.volume_bar();
    ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0)
}

pub fn hit(panel: &MusicPanel, layout: &Layout, x: f32, y: f32) -> MusicHit {
    if !layout.panel.contains(x, y) {
        return if panel.windowed { MusicHit::Chrome } else { MusicHit::Outside };
    }
    if layout.to_library.contains(x, y) {
        return MusicHit::Page(true);
    }
    if layout.to_player.contains(x, y) {
        return MusicHit::Page(false);
    }
    for (rect, index, _) in &layout.tabs {
        if rect.contains(x, y) {
            return MusicHit::Tab(*index);
        }
    }
    if layout.search.contains(x, y) {
        return MusicHit::Search;
    }
    for (rect, index) in &panel.rows {
        if rect.contains(x, y) {
            return MusicHit::Row(*index);
        }
    }
    if layout.previous.contains(x, y) {
        return MusicHit::Previous;
    }
    if layout.play.contains(x, y) {
        return MusicHit::PlayPause;
    }
    if layout.next.contains(x, y) {
        return MusicHit::Next;
    }
    if layout.progress.contains(x, y) {
        return MusicHit::Seek(progress_pick(layout.progress, x));
    }
    if layout.fav.contains(x, y) {
        return MusicHit::Fav;
    }
    if layout.lyrics_btn.contains(x, y) {
        return MusicHit::Lyrics;
    }
    if panel.lyrics_shown() && layout.lyrics.contains(x, y) {
        return panel.view.line_at(x, y).map_or(MusicHit::Chrome, MusicHit::LyricLine);
    }
    if layout.shuffle.contains(x, y) {
        return MusicHit::Shuffle;
    }
    if layout.repeat.contains(x, y) {
        return MusicHit::Repeat;
    }
    if layout.output.contains(x, y) {
        return MusicHit::Output;
    }
    if layout.volume.contains(x, y) {
        return MusicHit::Volume(volume_pick(layout, x));
    }
    MusicHit::Chrome
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// Left-aligned text on `baseline`.
#[allow(clippy::too_many_arguments)]
fn put(
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    clip: Rect,
    value: &str,
    face: u8,
    px: f32,
    x: f32,
    baseline: f32,
    color: Color,
) {
    if value.is_empty() {
        return;
    }
    quads.clear();
    text.layout(value, face, px, x, baseline, color, quads);
    scene.push_text(quads, Some(clip));
}

/// One icon glyph, `size` px, centred on (cx, cy).
#[allow(clippy::too_many_arguments)]
fn icon(
    scene: &mut Scene,
    text: &mut TextEngine,
    cx: f32,
    cy: f32,
    size: f32,
    ch: char,
    weight: IconWeight,
    color: Color,
) {
    iconfont::draw(
        scene,
        text,
        Rect::new(cx - size * 0.5, cy - size * 0.5, size, size),
        ch,
        weight,
        color,
    );
}

/// An icon centred in `rect`.
fn icon_in(
    scene: &mut Scene,
    text: &mut TextEngine,
    rect: Rect,
    size: f32,
    ch: char,
    weight: IconWeight,
    color: Color,
) {
    icon(scene, text, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5, size, ch, weight, color);
}

/// Tile colours for a list row: the same album or artist always gets the same
/// container, so a library reads as a set of coloured groups instead of one
/// grey wall (the Android 16 media-list look).
fn tile_palette(theme: &Theme, seed: &str) -> (Color, Color) {
    let r = &theme.roles;
    let hash = seed
        .bytes()
        .fold(0x811c_9dc5_u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    match hash % 3 {
        0 => (r.primary_container, r.on_primary_container),
        1 => (r.tertiary_container, r.on_tertiary_container),
        _ => (r.secondary_container, r.on_secondary_container),
    }
}

/// Three bouncing bars: the "this one is playing" marker in the list. Still
/// (but not flat) while paused.
fn equalizer(scene: &mut Scene, tile: Rect, color: Color, playing: bool, time: f32, u: f32) {
    let bar = 4.0 * u;
    let gap = 3.0 * u;
    let x0 = tile.x + (tile.w - (bar * 3.0 + gap * 2.0)) * 0.5;
    let base = tile.y + tile.h * 0.5 + 10.0 * u;
    for i in 0..3 {
        let energy = if playing {
            0.5 + 0.5 * (time * 5.0 + i as f32 * 1.9).sin()
        } else {
            [0.35, 0.8, 0.55][i]
        };
        let h = (5.0 + 15.0 * energy) * u;
        scene.push_solid(
            Rect::new(x0 + i as f32 * (bar + gap), base - h, bar, h),
            bar * 0.5,
            color,
        );
    }
}

/// Square centre crop, so a 4:3 album picture is not squashed into the square
/// cover slot.
fn square_crop(image: leafy_render::png::Image) -> leafy_render::png::Image {
    let (w, h) = (image.width as usize, image.height as usize);
    if w == h || w == 0 || h == 0 || image.rgba.len() < w * h * 4 {
        return image;
    }
    let side = w.min(h);
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    let mut rgba = Vec::with_capacity(side * side * 4);
    for row in top..top + side {
        let start = (row * w + left) * 4;
        rgba.extend_from_slice(&image.rgba[start..start + side * 4]);
    }
    leafy_render::png::Image {
        width: side as u32,
        height: side as u32,
        rgba,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &mut MusicPanel,
    media: &Media,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    time: f32,
    wave: bool,
    icons: IconWeight,
) {
    if !panel.open {
        return;
    }
    let layout = layout_in(screen, scale, panel.two_tags(), panel.windowed, panel.page);
    let u = layout.unit;
    let r = &theme.roles;
    panel.fx.rects[..6].copy_from_slice(&[layout.shuffle, layout.previous, layout.play, layout.next, layout.repeat, layout.fav]);
    panel.fx.rects[10] = layout.lyrics_btn;
    // The lyrics clock, and the lyrics of a new song.
    panel.play_state = (media.playing, media.position);
    let src = if !panel.lyrics.is_empty() { panel.lyrics.as_str() } else { media.lyrics.as_str() };
    if src != panel.view_src {
        panel.view_src = src.to_string();
        let parsed = crate::lyrics::Lyrics::parse(&panel.view_src);
        panel.view.set(parsed);
    }
    for (tab, index, _) in &layout.tabs {
        panel.fx.rects[6 + (*index).min(3)] = *tab;
    }
    let fx_hover = panel.fx.hover;
    let fx_press = panel.fx.press;
    let shown_progress = if panel.scrubbing {
        panel.scrub_value
    } else {
        media.progress
    };

    // Which rows the library shows: the window follows the selection when the
    // selection moves, and otherwise stays wherever the wheel left it.
    let fit_rows = layout.rows_fit();
    panel.rows_fit = fit_rows;
    panel.reveal_selection(fit_rows);
    let max_top = panel.visible_rows.len().saturating_sub(fit_rows);
    panel.top = panel.top.min(max_top);

    let rect = layout.panel;
    // A window brings its own background, shadow and title.
    if !panel.windowed {
        let corner = 32.0 * u;
        scene.push_shadow_off(rect, 12.0 * u, corner, Color::BLACK.with_alpha(0.38), 32.0 * u);
        scene.push_glass(rect, corner, crate::panel_glass(theme, r.container, 0.96));
        put(
            text,
            quads,
            scene,
            rect,
            leafy_core::i18n::t("Music"),
            1,
            26.0 * u,
            rect.x + 24.0 * u,
            rect.y + 20.0 * u + 22.0 * u + 26.0 * u * 0.36,
            r.on_surface,
        );
    }

    if layout.narrow {
        let b = layout.to_player;
        let start = scene.cmds.len();
        scene.push_solid(b, b.h * 0.5, r.container_high.with_alpha(0.7));
        crate::rim(scene, theme, b, Corners::uniform(b.h * 0.5), 1.0);
        icon_in(scene, text, b, 20.0 * u, glyph::ARROW_LEFT, iconfont::stroke_weight(icons), r.on_surface);
        let over = panel.hover.is_some_and(|(x, y)| b.contains(x, y));
        press_fx(scene, start, b, b.h * 0.5, if over { 1.0 } else { 0.0 }, if over && panel.pressed { 0.94 } else { 1.0 }, r.on_surface);
    }

    // Search field: a real pill with a magnifier and a caret, so it reads as
    // somewhere to type (typing goes here whenever the panel is open).
    let sr = layout.search;
    // Pills, cards and their glass edge as in Files and Settings.
    scene.push_solid(sr, sr.h * 0.5, r.container_high.with_alpha(0.7));
    crate::rim(scene, theme, sr, Corners::uniform(sr.h * 0.5), 1.0);
    icon(scene, text, sr.x + 28.0 * u, sr.y + sr.h * 0.5, 20.0 * u, glyph::MAGNIFYING_GLASS, iconfont::stroke_weight(icons), r.on_surface_variant);
    let tx = sr.x + 52.0 * u;
    let text_room = sr.right() - tx - 20.0 * u;
    let baseline = sr.y + sr.h * 0.5 + 15.0 * u * 0.36;
    if panel.filter.is_empty() {
        scene.push_solid(
            Rect::new(tx, sr.y + sr.h * 0.5 - 10.0 * u, 2.0 * u, 20.0 * u),
            1.0 * u,
            r.primary,
        );
        put(text, quads, scene, sr, leafy_core::i18n::t("Search music"), 0, 15.0 * u, tx + 8.0 * u, baseline, r.on_surface_variant);
    } else {
        let shown = text.fit(&panel.filter, 0, 15.0 * u, text_room);
        let width = text.measure(&shown, 0, 15.0 * u);
        put(text, quads, scene, sr, &shown, 0, 15.0 * u, tx, baseline, r.on_surface);
        scene.push_solid(
            Rect::new(tx + width + 2.0 * u, sr.y + sr.h * 0.5 - 10.0 * u, 2.0 * u, 20.0 * u),
            1.0 * u,
            r.primary,
        );
    }

    // Tabs: a connected button group. The active one is a filled, less
    // rounded block (the shell-wide "active = 0.3 × height" rule).
    let tab_icons = [glyph::MUSIC_NOTES, glyph::VINYL_RECORD, glyph::MICROPHONE_STAGE, glyph::HEART];
    let last_tab = layout.tabs.len().saturating_sub(1);
    for (tab, index, name) in &layout.tabs {
        let active = panel.tab == *index && panel.drill.is_none();
        // Round outside (0.3 × height when on), the theme's inner radius
        // where it meets a neighbour, as the top bar's modules.
        let outer = if active { tab.h * 0.3 } else { tab.h * 0.5 };
        let corners = Corners::segment(outer, (theme.inner_radius() * u).min(outer), *index == 0, *index == last_tab, false);
        scene.push_solid_corners(*tab, corners, if active { r.primary } else { r.container_high.with_alpha(0.7) });
        crate::rim(scene, theme, *tab, corners, 1.0);
        let fg = if active { r.on_primary } else { r.on_surface_variant };
        let i = 6 + (*index).min(3);
        if fx_hover[i] > 0.0 {
            scene.push_solid_corners(*tab, corners, fg.with_alpha(0.08 * fx_hover[i]));
        }
        let label_w = text.measure(name, 1, 14.0 * u);
        // Too narrow for the label: the icon alone.
        let labelled = 18.0 * u + 8.0 * u + label_w <= tab.w - 20.0 * u;
        let content = if labelled { 18.0 * u + 8.0 * u + label_w } else { 18.0 * u };
        let left = tab.x + (tab.w - content) * 0.5;
        icon(scene, text, left + 9.0 * u, tab.y + tab.h * 0.5, 18.0 * u, tab_icons[*index], icons, fg);
        if labelled {
            put(text, quads, scene, *tab, name, 1, 14.0 * u, left + 26.0 * u, tab.y + tab.h * 0.5 + 14.0 * u * 0.36, fg);
        }
    }

    // ---- Library -------------------------------------------------------
    // Each song its own card, as the settings' rows: cards of the list
    // touch with small corners, the first and last shown keep round ones.
    let pitch = layout.row_pitch();
    let total = panel.visible_rows.len();
    let view_rows = (layout.library.h / pitch).max(1.0);
    panel.offset_max = (total as f32 - view_rows).max(0.0);
    panel.offset = panel.offset.clamp(0.0, panel.offset_max);
    panel.drawn = panel.drawn.clamp(0.0, panel.offset_max);
    // A window scrolls by pixels, cut at the list's edges; the shell's
    // panel by whole rows.
    let smooth = panel.windowed;
    let scrolls = if smooth { panel.offset_max > 0.0 } else { total > fit_rows };
    let from = if smooth { panel.drawn as usize } else { panel.top };
    let count = if smooth { view_rows as usize + 2 } else { fit_rows };
    let row_x = layout.library.x;
    let row_w = layout.library.w - if scrolls { 12.0 * u } else { 0.0 };
    let shown_rows = total.saturating_sub(from).min(count);
    let list_start = scene.cmds.len();
    let mut hit_rows: Vec<(Rect, usize)> = Vec::new();
    let mut y = if smooth { layout.library.y - panel.drawn.fract() * pitch } else { layout.library.y + 8.0 * u };
    for (index, row) in panel
        .visible_rows
        .iter()
        .enumerate()
        .skip(from)
        .take(count)
    {
        let line = Rect::new(row_x, y, row_w, pitch - 2.0 * u);
        y += pitch;
        hit_rows.push((if smooth { line.intersection(layout.library) } else { line }, index));
        let (first, last) = if smooth { (index == 0, index + 1 == total) } else { (index == from, index + 1 == from + shown_rows) };
        let corners = Corners::segment((line.h * 0.36).min(20.0 * u), 6.0 * u, first, last, true);
        let bg = if panel.selected == index { r.secondary_container.with_alpha(0.55) } else { r.container_low.with_alpha(0.6) };
        scene.push_solid_corners(line, corners, bg);
        crate::rim(scene, theme, line, corners, 1.0);
        // The hover layer glides from card to card under the pointer.
        if panel.fx.row_a > 0.0 {
            let glide = Rect::new(line.x, panel.fx.row_y, line.w, line.h).intersection(line);
            if !glide.is_empty() {
                scene.push_solid_corners(glide, corners, r.on_surface.with_alpha(0.06 * panel.fx.row_a));
            }
        }
        let tile = Rect::new(line.x + 8.0 * u, line.y + (line.h - 44.0 * u) * 0.5, 44.0 * u, 44.0 * u);
        let text_x = tile.right() + 14.0 * u;
        let mid = line.y + line.h * 0.5;
        match row {
            MusicRow::Track(track_index) => {
                let Some(track) = panel.track_list.get(*track_index) else {
                    continue;
                };
                let current = panel.now_path.as_deref() == Some(track.path.as_path());
                let fav = panel.is_fav(&track.path);
                let seed = if track.album.is_empty() { &track.title } else { &track.album };
                let (bg, fg) = if current {
                    (r.primary_container, r.on_primary_container)
                } else {
                    tile_palette(theme, seed)
                };
                let tiny = if panel.windowed { panel.covers.get(crate::covers::key(&track.artist, &track.album, &track.path), &track.path) } else { None };
                let shown = tiny.as_ref().map_or(0.0, |t| t.1);
                if shown < 1.0 {
                    scene.push_solid(tile, 14.0 * u, bg);
                }
                if let Some((image, a)) = tiny {
                    let start = scene.cmds.len();
                    scene.push_image(tile, 14.0 * u, image);
                    if current {
                        scene.push_solid(tile, 14.0 * u, Color::BLACK.with_alpha(0.45));
                    }
                    scene.fade_from(start, a);
                }
                if current {
                    equalizer(scene, tile, if shown > 0.5 { Color::WHITE } else { fg }, media.playing, time, u);
                } else if shown < 1.0 {
                    icon_in(scene, text, tile, 22.0 * u, glyph::MUSIC_NOTES, icons, fg);
                }
                let room = line.right() - text_x - if fav { 44.0 * u } else { 14.0 * u };
                let title = text.fit(&track.title, 1, 16.0 * u, room);
                put(text, quads, scene, line, &title, 1, 16.0 * u, text_x, mid - 4.0 * u, if current { r.primary } else { r.on_surface });
                let sub = match (track.artist.is_empty(), track.album.is_empty()) {
                    (false, false) => format!("{} · {}", track.artist, track.album),
                    (false, true) => track.artist.clone(),
                    (true, false) => track.album.clone(),
                    (true, true) => leafy_core::i18n::t("Unknown artist").to_string(),
                };
                let sub = text.fit(&sub, 0, 13.0 * u, room);
                put(text, quads, scene, line, &sub, 0, 13.0 * u, text_x, mid + 15.0 * u, r.on_surface_variant);
                if fav {
                    icon(scene, text, line.right() - 26.0 * u, mid, 20.0 * u, glyph::HEART, IconWeight::Fill, r.primary);
                }
            }
            MusicRow::Group { kind, name, count } => {
                let (bg, fg) = tile_palette(theme, name);
                // An album by its cover, an artist by a cover of theirs,
                // round as artists are everywhere.
                let radius = if *kind == 1 { 14.0 * u } else { tile.h * 0.5 };
                let of = panel.track_list.iter().find(|t| if *kind == 1 { t.album == *name } else { t.artist == *name }).filter(|_| panel.windowed);
                let tiny = of.and_then(|t| panel.covers.get(crate::covers::key(&t.artist, &t.album, &t.path), &t.path));
                let shown = tiny.as_ref().map_or(0.0, |t| t.1);
                if shown < 1.0 {
                    scene.push_solid(tile, radius, bg);
                    let mark = if *kind == 1 { glyph::VINYL_RECORD } else { glyph::MICROPHONE_STAGE };
                    icon_in(scene, text, tile, 24.0 * u, mark, icons, fg);
                }
                if let Some((image, a)) = tiny {
                    let start = scene.cmds.len();
                    scene.push_image(tile, radius, image);
                    scene.fade_from(start, a);
                }
                let room = line.right() - text_x - 44.0 * u;
                let title = text.fit(name, 1, 16.0 * u, room);
                put(text, quads, scene, line, &title, 1, 16.0 * u, text_x, mid - 4.0 * u, r.on_surface);
                let songs = leafy_core::i18n::counted(*count, ["song", "songs"], ["utwór", "utwory", "utworów"]);
                put(text, quads, scene, line, &songs, 0, 13.0 * u, text_x, mid + 15.0 * u, r.on_surface_variant);
                // A chevron, never the Fill caret: that is a solid triangle and
                // reads as a play button.
                icon(
                    scene,
                    text,
                    line.right() - 26.0 * u,
                    mid,
                    18.0 * u,
                    glyph::CARET_RIGHT,
                    iconfont::stroke_weight(icons),
                    r.on_surface_variant,
                );
            }
            MusicRow::Back => {
                scene.push_solid(tile, 14.0 * u, r.container_highest.with_alpha(0.9));
                icon_in(scene, text, tile, 22.0 * u, glyph::ARROW_LEFT, iconfont::stroke_weight(icons), r.on_surface);
                let (what, name) = match &panel.drill {
                    Some((1, name)) => ("All albums", name.as_str()),
                    Some((_, name)) => ("All artists", name.as_str()),
                    None => ("All", ""),
                };
                let room = line.right() - text_x - 14.0 * u;
                let title = text.fit(name, 1, 16.0 * u, room);
                put(text, quads, scene, line, &title, 1, 16.0 * u, text_x, mid - 4.0 * u, r.on_surface);
                put(text, quads, scene, line, leafy_core::i18n::t(what), 0, 13.0 * u, text_x, mid + 15.0 * u, r.primary);
            }
        }
    }
    panel.rows = hit_rows;
    if smooth {
        scene.clip_from(list_start, layout.library);
    }

    // Scrollbar, only when there is something to scroll to.
    let total_rows = panel.visible_rows.len();
    if scrolls {
        let track = Rect::new(
            layout.library.right() - 5.0 * u,
            layout.library.y + 14.0 * u,
            4.0 * u,
            layout.library.h - 28.0 * u,
        );
        let thumb_h = (track.h * fit_rows as f32 / total_rows as f32).max(28.0 * u);
        let travel = track.h - thumb_h;
        let at = if smooth {
            panel.drawn / panel.offset_max
        } else if total_rows > fit_rows {
            panel.top as f32 / (total_rows - fit_rows) as f32
        } else {
            0.0
        };
        scene.push_solid(
            Rect::new(track.x, track.y + travel * at.clamp(0.0, 1.0), track.w, thumb_h),
            track.w * 0.5,
            r.on_surface_variant.with_alpha(0.45),
        );
    }

    // Empty library / no match: one centred message instead of a blank card.
    if panel.visible_rows.is_empty() {
        let (title, hint, mark) = if panel.scanning() {
            ("Scanning your music…", "This only takes a moment", glyph::WAVEFORM)
        } else if panel.track_list.is_empty() {
            ("No music yet", "Put songs in ~/Music and reopen this panel", glyph::MUSIC_NOTES)
        } else {
            ("No matching songs", "Try a different search", glyph::MAGNIFYING_GLASS)
        };
        let (title, hint) = (leafy_core::i18n::t(title), leafy_core::i18n::t(hint));
        let cx = layout.library.x + layout.library.w * 0.5;
        let cy = layout.library.y + layout.library.h * 0.42;
        let disc = 76.0 * u;
        scene.push_solid(
            Rect::new(cx - disc * 0.5, cy - disc * 0.5, disc, disc),
            disc * 0.5,
            r.container_highest.with_alpha(0.9),
        );
        icon(scene, text, cx, cy, 34.0 * u, mark, icons, r.on_surface_variant);
        let width = text.measure(title, 1, 18.0 * u);
        put(text, quads, scene, layout.library, title, 1, 18.0 * u, cx - width * 0.5, cy + disc * 0.5 + 32.0 * u, r.on_surface);
        let width = text.measure(hint, 0, 14.0 * u);
        put(text, quads, scene, layout.library, hint, 0, 14.0 * u, cx - width * 0.5, cy + disc * 0.5 + 56.0 * u, r.on_surface_variant);
    }

    // ---- Player ----------------------------------------------------------
    scene.push_solid(layout.player, 28.0 * u, r.container_low.with_alpha(0.55));
    crate::rim(scene, theme, layout.player, Corners::uniform(28.0 * u), 1.0);
    if layout.narrow {
        let b = layout.to_library;
        let start = scene.cmds.len();
        scene.push_solid(b, b.h * 0.5, r.container_high.with_alpha(0.7));
        crate::rim(scene, theme, b, Corners::uniform(b.h * 0.5), 1.0);
        icon(scene, text, b.x + 22.0 * u, b.y + b.h * 0.5, 18.0 * u, glyph::MUSIC_NOTES, icons, r.on_surface_variant);
        let label = text.fit(leafy_core::i18n::t("Library"), 1, 14.0 * u, b.w - 52.0 * u);
        put(text, quads, scene, b, &label, 1, 14.0 * u, b.x + 38.0 * u, b.y + b.h * 0.5 + 14.0 * u * 0.36, r.on_surface);
        let over = panel.hover.is_some_and(|(x, y)| b.contains(x, y));
        press_fx(scene, start, b, b.h * 0.5, if over { 1.0 } else { 0.0 }, if over && panel.pressed { 0.94 } else { 1.0 }, r.on_surface);
    }
    let cover_radius = (30.0 * u).min(layout.cover.w * 0.18);
    let mix = panel.lyrics_mix;
    let cover_start = scene.cmds.len();
    if layout.cover.w >= 24.0 * u && mix < 0.999 {
        scene.push_shadow_off(layout.cover, 8.0 * u, cover_radius, Color::BLACK.with_alpha(0.30), 20.0 * u);
        let cover = if media.is_empty() { panel.picked_cover() } else { None }.or_else(|| panel.cover.clone());
        if let Some(cover) = cover {
            scene.push_image(layout.cover, cover_radius, cover);
        } else {
            scene.push_solid(layout.cover, cover_radius, r.tertiary_container);
            icon_in(scene, text, layout.cover, layout.cover.w * 0.38, glyph::MUSIC_NOTES, icons, r.on_tertiary_container.with_alpha(0.9));
        }
    }
    // Cover ↔ lyrics: the cover sinks back and fades as the lyrics come up.
    if mix > 0.0 {
        let c = layout.cover;
        scene.transform_from(cover_start, (c.x + c.w * 0.5, c.y + c.h * 0.5), 1.0 - 0.08 * mix, 0.0, 0.0);
        scene.fade_from(cover_start, (1.0 - mix) * (1.0 - mix));
        let lift = (1.0 - mix) * 18.0 * u;
        let start = scene.cmds.len();
        panel.view.paint(scene, text, layout.lyrics, u, mix, theme, icons);
        scene.transform_from(start, (0.0, 0.0), 1.0, 0.0, lift);
    }

    let (title, artist) = if media.is_empty() {
        panel
            .selected_track()
            .map(|t| (t.title.clone(), t.artist.clone()))
            .unwrap_or_else(|| (leafy_core::i18n::t("Nothing playing").into(), leafy_core::i18n::t("Pick a song from the library").into()))
    } else {
        (media.title.clone(), media.artist.clone())
    };
    let now = layout.now;
    let title = text.fit(&title, 1, 22.0 * u, now.w);
    put(text, quads, scene, layout.player, &title, 1, 22.0 * u, now.x, now.y + 22.0 * u, r.on_surface);
    let artist = text.fit(&artist, 0, 15.0 * u, now.w);
    put(text, quads, scene, layout.player, &artist, 0, 15.0 * u, now.x, now.y + 46.0 * u, r.on_surface_variant);

    // Heart: favourites the playing track (or the selected one when nothing
    // is playing). Outline when off, filled when on.
    let fav_on = panel
        .fav_target(media)
        .map(|path| panel.is_fav(&path))
        .unwrap_or(false);
    let fav_start = scene.cmds.len();
    if fav_on {
        crate::pane(scene, theme, layout.fav, leafy_render::Corners::uniform(layout.fav.h * 0.5), r.tertiary_container);
        icon_in(scene, text, layout.fav, 22.0 * u, glyph::HEART, IconWeight::Fill, r.on_tertiary_container);
    } else {
        scene.push_solid(layout.fav, layout.fav.h * 0.5, r.secondary_container);
        crate::rim(scene, theme, layout.fav, Corners::uniform(layout.fav.h * 0.5), 1.0);
        iconfont::draw_outline(
            scene,
            text,
            Rect::new(
                layout.fav.x + (layout.fav.w - 22.0 * u) * 0.5,
                layout.fav.y + (layout.fav.h - 22.0 * u) * 0.5,
                22.0 * u,
                22.0 * u,
            ),
            glyph::HEART,
            r.on_surface_variant,
        );
    }
    press_fx(scene, fav_start, layout.fav, layout.fav.h * 0.5, fx_hover[5], fx_press[5].0, if fav_on { r.on_tertiary_container } else { r.on_surface });

    // Lyrics button: on, it is tonal with the 0.3 × height corners.
    let lb = layout.lyrics_btn;
    let start = scene.cmds.len();
    let (bg, fg, radius) = if panel.lyrics_open {
        (r.tertiary_container, r.on_tertiary_container, lb.h * 0.3)
    } else {
        (r.secondary_container, r.on_secondary_container, lb.h * 0.5)
    };
    scene.push_solid(lb, radius, bg);
    crate::rim(scene, theme, lb, Corners::uniform(radius), 1.0);
    icon_in(scene, text, lb, 20.0 * u, glyph::QUOTES, icons, fg);
    press_fx(scene, start, lb, radius, fx_hover[10], fx_press[10].0, fg);

    // Progress.
    let bar = if wave {
        layout.progress
    } else {
        Rect::new(
            layout.progress.x,
            layout.progress.y + layout.progress.h * 0.5 - 8.0 * u,
            layout.progress.w,
            16.0 * u,
        )
    };
    if wave {
        paint_wave(
            scene,
            bar,
            shown_progress,
            time,
            theme,
            u,
            panel.wave_amp,
            panel.scrubbing,
        );
    } else {
        crate::widgets::slider(scene, bar, shown_progress, theme, u);
    }
    let position_s = if panel.scrubbing && media.length > 0.0 {
        panel.scrub_value as f64 * media.length
    } else {
        media.position
    };
    let times = layout.times;
    let baseline = times.y + 14.0 * u;
    put(text, quads, scene, times, &clock(position_s), 0, 13.0 * u, times.x, baseline, r.on_surface_variant);
    let length = clock(media.length);
    let width = text.measure(&length, 0, 13.0 * u);
    put(text, quads, scene, times, &length, 0, 13.0 * u, times.right() - width, baseline, r.on_surface_variant);

    // The format, between the times.
    let clear = times.w - (width + text.measure(&clock(position_s), 0, 13.0 * u) + 48.0 * u);
    let format_w = text.measure(&panel.format, 1, 11.0 * u) + 20.0 * u;
    if layout.quality.h > 0.0 {
        quality_tags(if media.is_empty() { "" } else { &panel.format }, &panel.path, layout.quality, theme, text, quads, scene, u);
    } else if !panel.format.is_empty() && !media.is_empty() && format_w <= clear {
        let chip = Rect::new(times.x + (times.w - format_w) * 0.5, times.y - 1.0 * u, format_w, 20.0 * u);
        scene.push_solid(chip, chip.h * 0.5, r.container_highest.with_alpha(0.7));
        put(text, quads, scene, chip, &panel.format, 1, 11.0 * u, chip.x + 10.0 * u, chip.y + chip.h * 0.5 + 11.0 * u * 0.36, r.on_surface_variant);
    }
    if layout.volume.h > 0.0 {
        let v = layout.volume;
        let mark = match panel.volume {
            x if x <= 0.0 => glyph::SPEAKER_SLASH,
            x if x < 0.5 => glyph::SPEAKER_LOW,
            _ => glyph::SPEAKER_HIGH,
        };
        icon(scene, text, v.x + 11.0 * u, v.y + v.h * 0.5, 20.0 * u, mark, icons, r.on_surface_variant);
        crate::widgets::slider(scene, layout.volume_bar(), panel.volume, theme, u);
        // The output: filled and less round when it goes past the system.
        let b = layout.output;
        let start = scene.cmds.len();
        let (bg, fg, radius) = if panel.output.is_empty() {
            (r.secondary_container, r.on_secondary_container, b.h * 0.5)
        } else {
            (r.tertiary_container, r.on_tertiary_container, b.h * 0.3)
        };
        scene.push_solid(b, radius, bg);
        crate::rim(scene, theme, b, Corners::uniform(radius), 1.0);
        icon_in(scene, text, b, 20.0 * u, glyph::SPEAKER_HIFI, icons, fg);
        let hover = panel.hover.is_some_and(|(x, y)| b.contains(x, y));
        press_fx(scene, start, b, radius, if hover { 1.0 } else { 0.0 }, if hover && panel.pressed { 0.94 } else { 1.0 }, fg);
    }

    // Transport. Icons, not words: a quiet shuffle/repeat on either side, a
    // tonal previous/next, and a big filled play that is a rounded square
    // while playing and a pill while paused (the expressive shape change).
    // Shuffle and repeat are toggles: on, they are filled and less round
    // (active = 0.3 × height); repeat-one adds a small "1".
    let k = layout.play.h / (64.0 * u);
    use leafy_core::media::Repeat;
    for (i, button, mark, on) in [
        (0, layout.shuffle, glyph::SHUFFLE, media.shuffle || panel.smart),
        (4, layout.repeat, glyph::REPEAT, media.repeat != Repeat::Off),
    ] {
        let start = scene.cmds.len();
        let (bg, fg, radius) = if on {
            (r.tertiary_container, r.on_tertiary_container, button.h * 0.3)
        } else {
            (r.secondary_container, r.on_secondary_container, button.h * 0.5)
        };
        scene.push_solid(button, radius, bg);
        crate::rim(scene, theme, button, Corners::uniform(radius), 1.0);
        icon_in(scene, text, button, 22.0 * u * k, mark, icons, fg);
        if i == 0 && panel.smart {
            // Smart shuffle: one four-pointed spark lying over the icon, with
            // a thin gap in the button's colour around it.
            let (d, gap) = (15.0 * u * k, 2.5 * u * k);
            let (cx, cy) = (button.x + button.w * 0.5 + 9.0 * u * k, button.y + button.h * 0.5 - 8.0 * u * k);
            for (d, color) in [(d + gap * 2.0, bg), (d, r.primary)] {
                iconfont::draw_shape(scene, text, Rect::new(cx - d * 0.5, cy - d * 0.5, d, d), iconfont::SPARK, color);
            }
        }
        if i == 4 && media.repeat == Repeat::One {
            iconfont::repeat_one(scene, text, button, 22.0 * u * k, fg);
        }
        press_fx(scene, start, button, radius, fx_hover[i], fx_press[i].0, fg);
    }
    for (i, button, mark) in [(1, layout.previous, glyph::SKIP_BACK), (3, layout.next, glyph::SKIP_FORWARD)] {
        let start = scene.cmds.len();
        let radius = button.h * 0.5;
        scene.push_solid(button, radius, r.secondary_container);
        crate::rim(scene, theme, button, Corners::uniform(radius), 1.0);
        icon_in(scene, text, button, 22.0 * u * k, mark, icons, r.on_secondary_container);
        press_fx(scene, start, button, radius, fx_hover[i], fx_press[i].0, r.on_secondary_container);
    }
    // A pill while paused, a rounded square while playing: the shape morphs.
    let start = scene.cmds.len();
    // A pill while paused, the active 0.3 × height corners while playing.
    let play_radius = layout.play.h * (0.5 - 0.2 * panel.fx.play_shape);
    crate::pane(scene, theme, layout.play, leafy_render::Corners::uniform(play_radius), r.primary);
    icon_in(
        scene,
        text,
        layout.play,
        32.0 * u * k,
        if media.playing { glyph::PAUSE } else { glyph::PLAY },
        icons,
        r.on_primary,
    );
    press_fx(scene, start, layout.play, play_radius, fx_hover[2], fx_press[2].0, r.on_primary);
}

/// Hover and press on a button painted since `start`: a faint layer of its
/// foreground colour over it, and the whole button scaled about its centre.
fn press_fx(scene: &mut Scene, start: usize, button: Rect, radius: f32, hover: f32, press: f32, fg: Color) {
    if hover > 0.0 {
        scene.push_solid(button, radius, fg.with_alpha(0.10 * hover));
    }
    let centre = (button.x + button.w * 0.5, button.y + button.h * 0.5);
    scene.transform_from(start, centre, press, 0.0, 0.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_of_any_size_keeps_every_control_apart_and_inside() {
        let inside = |inner: Rect, outer: Rect| {
            inner.x >= outer.x - 0.1
                && inner.y >= outer.y - 0.1
                && inner.right() <= outer.right() + 0.1
                && inner.bottom() <= outer.bottom() + 0.1
        };
        let apart = |a: Rect, b: Rect| a.right() <= b.x + 0.1 || b.right() <= a.x + 0.1 || a.bottom() <= b.y + 0.1 || b.bottom() <= a.y + 0.1;
        for (w, h) in [(640.0, 380.0), (980.0, 600.0), (1800.0, 1100.0), (700.0, 1200.0)] {
            for scale in [1.0, 2.0] {
                let area = Rect::new(0.0, 0.0, w * scale, h * scale);
                for lyrics in [false, true] {
                    let l = layout_in(area, scale, lyrics, true, 0.0);
                    assert_eq!(l.panel, area, "a window is filled, not shrunk");
                    for r in [l.search, l.library, l.player] {
                        assert!(inside(r, area), "{w}x{h}: {r:?}");
                    }
                    assert!(apart(l.library, l.player));
                    for (tab, _, _) in &l.tabs {
                        assert!(tab.x >= l.library.x - 0.1 && tab.right() <= l.library.right() + 0.1, "{w}x{h}: tab {tab:?}");
                    }
                    let row = [l.shuffle, l.previous, l.play, l.next, l.repeat];
                    for (i, a) in row.iter().enumerate() {
                        assert!(inside(*a, l.player), "{w}x{h}: control {a:?}");
                        for b in &row[i + 1..] {
                            assert!(apart(*a, *b));
                        }
                    }
                    assert!(inside(l.cover, l.player) && l.cover.bottom() <= l.now.y + 0.1);
                    assert!(l.now.bottom() <= l.progress.y + 0.1 && l.progress.bottom() <= l.times.bottom());
                    assert!(l.times.bottom() <= l.play.y + 0.1);
                    assert!(l.volume.h == 0.0 || (inside(l.volume, l.player) && l.play.bottom() <= l.volume.y + 0.1));
                    if h >= 600.0 {
                        assert!(l.cover.w >= 150.0 * scale, "{w}x{h}: cover {:?}", l.cover);
                    }
                }
            }
        }
    }

    #[test]
    fn controls_are_inside_the_panel_and_do_not_overlap() {
        let layout = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
        for rect in [
            layout.previous,
            layout.play,
            layout.next,
            layout.search,
            layout.library,
            layout.player,
        ] {
            assert!(rect.x >= layout.panel.x && rect.right() <= layout.panel.right() + 0.1);
            assert!(rect.y >= layout.panel.y && rect.bottom() <= layout.panel.bottom() + 0.1);
        }
        assert!(!layout.previous.contains(layout.play.x, layout.play.y));
        let panel = MusicPanel::default();
        assert_eq!(
            hit(&panel, &layout, layout.play.x + 4.0, layout.play.y + 4.0),
            MusicHit::PlayPause
        );
        assert_eq!(hit(&panel, &layout, 1.0, 1.0), MusicHit::Outside);
    }

    #[test]
    fn clock_never_prints_negative_time() {
        assert_eq!(clock(-5.0), "0:00");
        assert_eq!(clock(125.0), "2:05");
    }

    #[test]
    fn id3_and_flac_tags_are_read() {
        let mut id3 = b"ID3\x03\x00\x00\x00\x00\x00\x30".to_vec();
        let mut frame = |id: &[u8; 4], text: &[u8]| {
            id3.extend_from_slice(id);
            id3.extend_from_slice(&(text.len() as u32).to_be_bytes());
            id3.extend_from_slice(&[0, 0]);
            id3.extend_from_slice(text);
        };
        frame(b"TIT2", b"\x03Song");
        frame(b"TPE1", b"\x03Artist");
        frame(b"TALB", b"\x03Album");
        let tags = parse_id3(&id3).unwrap();
        assert_eq!(tags, ("Song".into(), "Artist".into(), "Album".into()));

        let vendor = b"leafy";
        let comments = b"TITLE=Flac Song\0ARTIST=Flac Artist\0ALBUM=Flac Album";
        let mut block = Vec::new();
        block.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        block.extend_from_slice(vendor);
        block.extend_from_slice(&3u32.to_le_bytes());
        for part in comments.split(|b| *b == 0) {
            block.extend_from_slice(&(part.len() as u32).to_le_bytes());
            block.extend_from_slice(part);
        }
        let mut flac = b"fLaC".to_vec();
        flac.push(0x84);
        flac.extend_from_slice(&(block.len() as u32).to_be_bytes()[1..]);
        flac.extend_from_slice(&block);
        let tags = read_flac(&mut std::io::Cursor::new(&flac)).unwrap();
        assert_eq!(tags, ("Flac Song".into(), "Flac Artist".into(), "Flac Album".into()));

        // Lyrics in the tags: the timed ones, unless a file lies beside.
        let words: [&[u8]; 3] = [b"TITLE=x", b"LYRICS=just words", b"UNSYNCEDLYRICS=[ti:x]\n[00:01.00]v1: <00:01.00>one <00:01.50>two"];
        let mut block = 0u32.to_le_bytes().to_vec();
        block.extend_from_slice(&3u32.to_le_bytes());
        for w in words {
            block.extend_from_slice(&(w.len() as u32).to_le_bytes());
            block.extend_from_slice(w);
        }
        let mut flac = b"fLaC\x84".to_vec();
        flac.extend_from_slice(&(block.len() as u32).to_be_bytes()[1..]);
        flac.extend_from_slice(&block);
        let dir = std::env::temp_dir().join(format!("leafy-tags-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let song = dir.join("x.flac");
        std::fs::write(&song, &flac).unwrap();
        let l = crate::lyrics::Lyrics::parse(&lyrics_of(&song));
        assert!(l.word_synced && l.lines[0].text == "one two", "{l:?}");
        std::fs::write(dir.join("x.lrc"), "[00:02.00]beside").unwrap();
        assert_eq!(lyrics_of(&song), "[00:02.00]beside");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn smart_shuffle_plays_everything_once_favourites_sooner_artists_apart() {
        let tracks: Vec<Track> = (0..40)
            .map(|i| Track { path: PathBuf::from(format!("/m/{i}.flac")), title: format!("t{i}"), artist: format!("a{}", i % 4), album: format!("b{}", i % 8) })
            .collect();
        let pool: Vec<usize> = (1..40).collect();
        let fav = |p: &Path| p.to_string_lossy().ends_with("5.flac");
        let (mut fav_pos, mut other_pos, mut repeats, mut runs) = (0.0, 0.0, 0, 0);
        for seed in 0..60 {
            let order = smart_order(&tracks, &pool, Some(0), fav, seed);
            let mut sorted = order.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, pool, "each song once");
            for (at, &i) in order.iter().enumerate() {
                if fav(&tracks[i].path) {
                    fav_pos += at as f64 / 4.0;
                } else {
                    other_pos += at as f64 / 35.0;
                }
            }
            repeats += order.windows(2).filter(|w| tracks[w[0]].artist == tracks[w[1]].artist).count();
            runs += order.len() - 1;
        }
        assert!(fav_pos < other_pos * 0.8, "favourites come sooner: {fav_pos} vs {other_pos}");
        // Pure chance would put the same artist next a quarter of the time.
        assert!((repeats as f64) < runs as f64 * 0.16, "{repeats} of {runs}");
        assert_eq!(smart_order(&tracks, &pool, Some(0), fav, 7), smart_order(&tracks, &pool, Some(0), fav, 7));
    }

    #[test]
    fn sidecar_lrc_keeps_its_timing_for_the_lyrics_view() {
        let dir = std::env::temp_dir().join(format!("leafy-lrc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let track = dir.join("song.mp3");
        std::fs::write(&track, b"").unwrap();
        std::fs::write(
            dir.join("song.lrc"),
            "[ar:Artist]\n[00:01.20]First line\n[00:04.50]Second line\n",
        )
        .unwrap();
        let lyrics = crate::lyrics::Lyrics::parse(&sidecar_lyrics(&track));
        assert!(lyrics.synced);
        let lines: Vec<(f64, &str)> = lyrics.lines.iter().filter(|l| !l.is_gap()).map(|l| (l.start, l.text.as_str())).collect();
        assert_eq!(lines, [(1.2, "First line"), (4.5, "Second line")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filenames_become_clean_titles() {
        assert_eq!(
            split_track_name("01 -I must be leaving"),
            (String::new(), "I must be leaving".into())
        );
        assert_eq!(
            split_track_name("BLACKPINK - Shut Down"),
            ("BLACKPINK".into(), "Shut Down".into())
        );
        assert_eq!(
            split_track_name("16 - Epilogue"),
            (String::new(), "Epilogue".into())
        );
    }

    fn pixel(width: u32) -> CoverImage {
        std::sync::Arc::new(leafy_render::png::Image {
            width,
            height: 1,
            rgba: vec![255; width as usize * 4],
        })
    }

    fn track(title: &str, artist: &str, album: &str) -> Track {
        Track {
            path: PathBuf::from(format!("/m/{title}.mp3")),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
        }
    }

    /// A loader that does not answer until the test lets it — so "it did not
    /// wait for the loader" is a fact, not a timing guess.
    fn gate() -> (std::sync::mpsc::Sender<()>, impl Fn() + Send + 'static) {
        let (release, wait) = channel::<()>();
        (release, move || {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(5));
        })
    }

    #[test]
    fn cover_art_is_fetched_off_the_calling_thread() {
        let mut panel = MusicPanel::default();
        let (release, wait) = gate();
        panel.note_playing_with(Path::new("/m/slow.mp3"), move |_| {
            wait();
            Some(pixel(3))
        });
        // The loader is still blocked, so the call cannot have waited for it.
        assert!(panel.cover.is_none());
        assert!(!panel.poll(), "nothing has arrived yet");
        release.send(()).unwrap();
        panel.finish_loading();
        assert_eq!(panel.cover.as_ref().map(|c| c.width), Some(3));
        assert!(!panel.poll(), "an answer is delivered once");
    }

    #[test]
    fn a_cover_for_a_skipped_track_never_lands() {
        let mut panel = MusicPanel::default();
        let (release, wait) = gate();
        panel.note_playing_with(Path::new("/m/first.mp3"), move |_| {
            wait();
            Some(pixel(1))
        });
        panel.note_playing_with(Path::new("/m/second.mp3"), |_| Some(pixel(2)));
        panel.finish_loading();
        assert_eq!(panel.cover.as_ref().map(|c| c.width), Some(2));
        // The first track's picture shows up late — and is discarded.
        let _ = release.send(());
        assert!(!panel.poll());
        assert_eq!(panel.cover.as_ref().map(|c| c.width), Some(2));
    }

    #[test]
    fn asking_for_the_same_track_twice_loads_once() {
        let mut panel = MusicPanel::default();
        panel.note_playing_with(Path::new("/m/a.mp3"), |_| Some(pixel(4)));
        panel.finish_loading();
        panel.note_playing_with(Path::new("/m/a.mp3"), |_| panic!("loaded twice"));
        assert!(panel.cover_rx.is_none());
        assert_eq!(panel.cover.as_ref().map(|c| c.width), Some(4));
    }

    #[test]
    fn a_track_without_art_keeps_the_placeholder() {
        let mut panel = MusicPanel::default();
        panel.note_playing_with(Path::new("/m/plain.mp3"), |_| None);
        panel.finish_loading();
        assert!(panel.cover.is_none());
        assert!(panel.cover_rx.is_none());
    }

    #[test]
    fn the_library_is_scanned_off_the_calling_thread() {
        let mut panel = MusicPanel::default();
        let (release, wait) = gate();
        panel.ensure_library_with(move || {
            wait();
            (Vec::new(), vec![track("Alpha", "One", "Record")])
        });
        assert!(panel.scanning());
        assert!(panel.visible_rows.is_empty());
        assert!(!panel.poll());
        release.send(()).unwrap();
        panel.finish_loading();
        assert!(!panel.scanning());
        assert_eq!(panel.visible_rows.len(), 1);
        // Scanning happens once per run.
        panel.ensure_library_with(|| panic!("scanned twice"));
        assert!(!panel.scanning());
    }

    #[test]
    fn library_groups_and_favourites() {
        let mut panel = MusicPanel::default();
        panel.scanned = true;
        panel.track_list = vec![
            Track {
                path: PathBuf::from("/m/a.mp3"),
                title: "Alpha".into(),
                artist: "One".into(),
                album: "Record".into(),
            },
            Track {
                path: PathBuf::from("/m/b.mp3"),
                title: "Beta".into(),
                artist: "Two".into(),
                album: "Record".into(),
            },
        ];
        panel.set_tab(1);
        assert!(matches!(
            panel.visible_rows.first(),
            Some(MusicRow::Group { count: 2, .. })
        ));
        panel.set_drill(1, "Record".into());
        assert_eq!(panel.visible_rows.len(), 3);
        panel.selected = 1;
        assert_eq!(
            panel.activate_selected(),
            Some(PathBuf::from("/m/a.mp3"))
        );
    }

    // ---- the redesigned panel ---------------------------------------------

    /// A panel that has finished scanning `n` tracks, as after the first paint.
    fn panel_with(n: usize) -> MusicPanel {
        let mut panel = MusicPanel::default();
        panel.scanned = true;
        panel.track_list = (0..n)
            .map(|i| {
                track(
                    &format!("Song {i:02}"),
                    &format!("Artist {}", i % 4),
                    &format!("Album {}", i % 3),
                )
            })
            .collect();
        panel.rebuild();
        panel.rows_fit = 8;
        panel
    }

    fn overlap(a: Rect, b: Rect) -> bool {
        a.x < b.right() - 0.01 && b.x < a.right() - 0.01 && a.y < b.bottom() - 0.01 && b.y < a.bottom() - 0.01
    }

    fn engine() -> TextEngine {
        let mut text = TextEngine::new(1024);
        assert!(crate::iconfont::load(&mut text));
        assert!(crate::fonts::load_defaults(&mut text).regular);
        text
    }

    fn dark() -> Theme {
        use leafy_core::color::{Mode, Variant};
        Theme::from_seed(Color::rgb(80, 140, 255), Mode::Dark, Variant::Expressive)
    }

    #[test]
    fn nothing_overlaps_and_everything_fits_on_every_screen() {
        let screens = [
            (800.0, 600.0),
            (1280.0, 720.0),
            (1366.0, 768.0),
            (1600.0, 900.0),
            (1920.0, 1080.0),
            (2560.0, 1440.0),
            (3840.0, 2160.0),
        ];
        for (w, h) in screens {
            for scale in [0.75, 1.0, 1.25, 1.5, 2.0, 3.0] {
                for lyrics in [false, true] {
                    let l = layout_for_lyrics(Rect::new(0.0, 0.0, w, h), scale, lyrics);
                    let ctx = format!("{w}x{h} at {scale}x, lyrics {lyrics}");
                    assert!(l.panel.x >= -0.01 && l.panel.right() <= w + 0.01, "{ctx}: panel off screen");
                    assert!(l.panel.y >= -0.01 && l.panel.bottom() <= h + 0.01, "{ctx}: panel off screen");

                    let tabs: Vec<Rect> = l.tabs.iter().map(|(r, ..)| *r).collect();
                    let mut named: Vec<(String, Rect)> = vec![
                        ("search".into(), l.search),
                        ("library".into(), l.library),
                        ("player".into(), l.player),
                        ("cover".into(), l.cover),
                        ("now".into(), l.now),
                        ("fav".into(), l.fav),
                        ("progress".into(), l.progress),
                        ("times".into(), l.times),
                        ("shuffle".into(), l.shuffle),
                        ("previous".into(), l.previous),
                        ("play".into(), l.play),
                        ("next".into(), l.next),
                        ("repeat".into(), l.repeat),
                    ];
                    if l.lyrics.h > 0.0 {
                        named.push(("lyrics".into(), l.lyrics));
                    }
                    for (i, tab) in tabs.iter().enumerate() {
                        named.push((format!("tab{i}"), *tab));
                    }
                    for (name, rect) in &named {
                        assert!(
                            rect.x >= l.panel.x - 0.01 && rect.right() <= l.panel.right() + 0.01,
                            "{ctx}: {name} sticks out sideways: {rect:?}"
                        );
                        assert!(
                            rect.y >= l.panel.y - 0.01 && rect.bottom() <= l.panel.bottom() + 0.01,
                            "{ctx}: {name} sticks out vertically: {rect:?}"
                        );
                    }

                    // Inside the player card nothing may overlap anything else.
                    let mut inner: Vec<(&str, Rect)> = vec![
                        ("cover", l.cover),
                        ("now", l.now),
                        ("fav", l.fav),
                        ("lyrics button", l.lyrics_btn),
                        ("progress", l.progress),
                        ("times", l.times),
                        ("shuffle", l.shuffle),
                        ("previous", l.previous),
                        ("play", l.play),
                        ("next", l.next),
                        ("repeat", l.repeat),
                    ];
                    if l.lyrics.h > 0.0 {
                        inner.push(("lyrics", l.lyrics));
                    }
                    // The lyrics take the cover's place: those two may share it.
                    let apart = |a: &str, b: &str| !matches!((a, b), ("cover", "lyrics") | ("lyrics", "cover"));
                    for (i, (a_name, a)) in inner.iter().enumerate() {
                        assert!(
                            a.x >= l.player.x - 0.01 && a.right() <= l.player.right() + 0.01,
                            "{ctx}: {a_name} outside the player card"
                        );
                        assert!(
                            a.y >= l.player.y - 0.01 && a.bottom() <= l.player.bottom() + 0.01,
                            "{ctx}: {a_name} outside the player card"
                        );
                        for (b_name, b) in &inner[i + 1..] {
                            assert!(!apart(a_name, b_name) || !overlap(*a, *b), "{ctx}: {a_name} {a:?} overlaps {b_name} {b:?}");
                        }
                    }

                    // The header row and the two cards.
                    let mut header = vec![("search", l.search)];
                    for tab in &tabs {
                        header.push(("tab", *tab));
                    }
                    header.push(("library", l.library));
                    header.push(("player", l.player));
                    for (i, (a_name, a)) in header.iter().enumerate() {
                        for (b_name, b) in &header[i + 1..] {
                            // Tabs touch only their neighbours' gap, never overlap.
                            assert!(!overlap(*a, *b), "{ctx}: {a_name} {a:?} overlaps {b_name} {b:?}");
                        }
                    }
                    assert!(l.rows_fit() >= 3, "{ctx}: only {} rows fit", l.rows_fit());
                }
            }
        }
    }

    #[test]
    fn the_pointer_and_the_handle_agree() {
        for scale in [1.0, 1.5] {
            let l = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), scale);
            let p = l.progress;
            assert_eq!(progress_pick(p, p.x - 50.0), 0.0);
            assert_eq!(progress_pick(p, p.right() + 50.0), 1.0);
            // The handle for value v is centred at x + v·(w − handle) + handle/2;
            // clicking exactly there must give v back, at any scale.
            let handle = HANDLE_W * l.unit;
            for v in [0.0f32, 0.25, 0.5, 0.9, 1.0] {
                let x = p.x + v * (p.w - handle) + handle * 0.5;
                assert!((progress_pick(p, x) - v).abs() < 1e-4, "scale {scale}, value {v}");
            }
        }
    }

    #[test]
    fn the_wheel_scrolls_by_whole_rows_and_stops_at_both_ends() {
        let mut panel = panel_with(30);
        panel.scroll_rows(1.0);
        assert_eq!(panel.top, 3, "three rows a notch");
        panel.scroll_rows(100.0);
        assert_eq!(panel.top, 30 - 8, "stops when the last row is at the bottom");
        panel.scroll_rows(-100.0);
        assert_eq!(panel.top, 0, "stops at the first row");
        // A touchpad: quarter notches add up until they are worth a row.
        for _ in 0..4 {
            panel.scroll_rows(0.25);
        }
        assert_eq!(panel.top, 3);
        // A list that fits never scrolls.
        let mut short = panel_with(5);
        short.scroll_rows(10.0);
        assert_eq!(short.top, 0);
    }

    #[test]
    fn the_window_follows_the_selection_but_not_the_wheel() {
        let mut panel = panel_with(30);
        panel.reveal_selection(8);
        assert_eq!(panel.top, 0, "nothing moved");
        panel.selected = 12;
        panel.reveal_selection(8);
        assert_eq!(panel.top, 12 + 1 - 8, "scrolls just far enough");
        // The wheel parks the list somewhere else; the same selection does not
        // pull it back.
        panel.scroll_rows(-1.0);
        let parked = panel.top;
        panel.reveal_selection(8);
        assert_eq!(panel.top, parked);
        // A selection above the window pulls it up.
        panel.selected = 1;
        panel.reveal_selection(8);
        assert_eq!(panel.top, 1);
    }

    #[test]
    fn the_heart_acts_on_what_is_playing_not_on_a_stale_selection() {
        let mut panel = panel_with(3);
        panel.selected = 0;
        let nothing = Media::default();
        assert_eq!(
            panel.fav_target(&nothing),
            Some(PathBuf::from("/m/Song 00.mp3")),
            "nothing plays: the selected row"
        );
        let mut playing = Media::default();
        playing.title = "Song 02".into();
        panel.now_path = Some(PathBuf::from("/m/Song 02.mp3"));
        assert_eq!(
            panel.fav_target(&playing),
            Some(PathBuf::from("/m/Song 02.mp3")),
            "something plays: that track, whatever is selected"
        );
        // Another player is playing something that is not one of our files.
        panel.now_path = None;
        assert_eq!(panel.fav_target(&playing), None);
    }

    #[test]
    fn covers_are_cropped_to_a_square_instead_of_squashed() {
        let image = |w: u32, h: u32| leafy_render::png::Image {
            width: w,
            height: h,
            // Every pixel's red channel is its column, green its row.
            rgba: (0..h)
                .flat_map(|y| (0..w).flat_map(move |x| [x as u8, y as u8, 0, 255]))
                .collect(),
        };
        // Landscape 4×2 keeps the middle two columns.
        let wide = square_crop(image(4, 2));
        assert_eq!((wide.width, wide.height), (2, 2));
        assert_eq!(wide.rgba[0], 1, "first kept column is column 1");
        assert_eq!(wide.rgba[4], 2);
        // Portrait 2×4 keeps the middle two rows.
        let tall = square_crop(image(2, 4));
        assert_eq!((tall.width, tall.height), (2, 2));
        assert_eq!(tall.rgba[1], 1, "first kept row is row 1");
        // A square one is left alone.
        let square = square_crop(image(3, 3));
        assert_eq!((square.width, square.height), (3, 3));
    }

    #[test]
    fn long_titles_are_cut_with_an_ellipsis_that_fits() {
        let text = engine();
        let room = |px: f32| text.measure("…", 1, px);
        for px in [13.0f32, 15.5, 16.0, 22.0] {
            for max in [60.0f32, 120.0, 333.0] {
                for value in [
                    "Short",
                    "A very long song title that cannot possibly fit in this row",
                    "Ünïcödé — ślężak, żółć & źdźbło (live at the Wembley Arena, remastered 2011)",
                ] {
                    let shown = text.fit(value, 1, px, max);
                    if max >= room(px) {
                        assert!(
                            text.measure(&shown, 1, px) <= max + 0.01,
                            "{shown:?} is {} wide at {px}px, room {max}",
                            text.measure(&shown, 1, px)
                        );
                    }
                    if text.measure(value, 1, px) <= max {
                        assert_eq!(shown, value, "text that fits is left alone");
                    }
                }
            }
        }
    }

    /// Every drawn thing — apart from shadows, which are meant to spill — lies
    /// inside `area`.
    fn assert_inside(scene: &Scene, area: Rect, ctx: &str) {
        for cmd in &scene.cmds {
            if matches!(cmd, leafy_render::Cmd::Shadow(_)) {
                continue;
            }
            let r = cmd.rect();
            assert!(
                r.x >= area.x - 0.5
                    && r.y >= area.y - 0.5
                    && r.right() <= area.right() + 0.5
                    && r.bottom() <= area.bottom() + 0.5,
                "{ctx}: {r:?} sticks out of {area:?}"
            );
        }
    }

    #[test]
    fn painting_stays_inside_the_panel_in_every_state() {
        let mut text = engine();
        let theme = dark();
        let mut quads = Vec::new();
        let cover = std::sync::Arc::new(leafy_render::png::Image {
            width: 2,
            height: 2,
            rgba: vec![200; 16],
        });
        for (w, h) in [(1600.0f32, 900.0f32), (1024.0, 640.0)] {
            for scale in [1.0f32, 2.0] {
                for state in 0..14 {
                    let mut panel = panel_with(30);
                    panel.open = true;
                    let mut media = Media::default();
                    let mut wave = true;
                    let mut icons = IconWeight::Fill;
                    match state {
                        0 => {}
                        1 => panel.set_tab(1),
                        2 => panel.set_tab(2),
                        3 => {
                            panel.favs = vec![PathBuf::from("/m/Song 03.mp3")];
                            panel.set_tab(3);
                        }
                        4 => {
                            panel.set_tab(1);
                            panel.activate_row(0);
                        }
                        5 => panel.set_filter("zzz-no-such-song".into()),
                        6 => panel.scroll_rows(100.0),
                        7 => {
                            media.title = "Song 04".into();
                            media.artist = "Artist 0".into();
                            media.playing = true;
                            media.progress = 0.4;
                            media.length = 200.0;
                            panel.note_playing_with(Path::new("/m/Song 04.mp3"), |_| None);
                            panel.finish_loading();
                            panel.wave_amp = 1.0;
                        }
                        8 => {
                            media.title = "A very very long title that has to be cut somewhere sensible".into();
                            media.artist = "An equally long artist name, feat. several other people".into();
                            media.lyrics = "One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight".into();
                            panel.cover = Some(cover.clone());
                        }
                        9 => {
                            wave = false;
                            media.title = "Song".into();
                            media.progress = 1.0;
                        }
                        10 => {
                            icons = IconWeight::Bold;
                            panel.scrubbing = true;
                            panel.scrub_value = 0.0;
                            media.title = "Song".into();
                        }
                        11 => {
                            // Library still scanning.
                            panel = MusicPanel::default();
                            panel.open = true;
                            panel.scanned = true;
                        }
                        12 => {
                            panel = MusicPanel::default();
                            panel.open = true;
                            panel.scanned = true;
                            panel.library_rx = Some(channel().1);
                        }
                        _ => {
                            panel.selected = 29;
                            media.title = "Song 29".into();
                            media.playing = true;
                            panel.now_path = Some(PathBuf::from("/m/Song 29.mp3"));
                        }
                    }
                    let screen = Rect::new(0.0, 0.0, w, h);
                    let mut scene = Scene::new();
                    paint(
                        &mut panel, &media, screen, &theme, &mut text, &mut quads, &mut scene, scale, 1.3, wave,
                        icons,
                    );
                    let has_lyrics = !media.lyrics.is_empty() || !panel.lyrics.is_empty();
                    let l = layout_for_lyrics(screen, scale, has_lyrics);
                    let ctx = format!("{w}x{h} at {scale}x, state {state}");
                    assert!(!scene.cmds.is_empty(), "{ctx}: nothing painted");
                    assert_inside(&scene, l.panel, &ctx);
                    for (rect, index) in &panel.rows {
                        assert!(
                            rect.x >= l.library.x - 0.01
                                && rect.right() <= l.library.right() + 0.01
                                && rect.y >= l.library.y - 0.01
                                && rect.bottom() <= l.library.bottom() + 0.01,
                            "{ctx}: row {index} {rect:?} outside the library {:?}",
                            l.library
                        );
                    }
                    assert!(panel.rows.len() <= l.rows_fit(), "{ctx}: too many rows drawn");
                }
            }
        }
    }

    #[test]
    fn the_wave_is_a_smooth_ribbon_that_flattens_when_paused() {
        let theme = dark();
        let rect = Rect::new(10.0, 40.0, 300.0, 30.0);
        let draw = |amp: f32, pressed: bool| {
            let mut scene = Scene::new();
            paint_wave(&mut scene, rect, 0.5, 2.0, &theme, 1.0, amp, pressed);
            scene
        };

        // Playing: a chain of 6 px discs whose centres are never more than
        // 1.5 px apart, so there are no gaps between them.
        let playing = draw(1.0, false);
        assert_inside(&playing, rect, "playing wave");
        let mut discs: Vec<Rect> = playing
            .cmds
            .iter()
            .map(|c| c.rect())
            .filter(|r| (r.w - 6.0).abs() < 0.01 && (r.h - 6.0).abs() < 0.01)
            .collect();
        discs.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap());
        // The played part is 142.5 px long and the discs are 1.5 px apart.
        assert!(discs.len() >= 90, "only {} discs", discs.len());
        for pair in discs.windows(2) {
            let dx = pair[1].x - pair[0].x;
            let dy = (pair[1].y - pair[0].y).abs();
            assert!(dx <= 1.51, "gap of {dx} between two discs");
            assert!(dy <= 2.0, "jump of {dy} between two discs");
        }
        // It really is a wave: the ribbon leaves the centre line.
        let cy = rect.y + rect.h * 0.5;
        let reach = discs.iter().map(|r| (r.y + r.h * 0.5 - cy).abs()).fold(0.0f32, f32::max);
        assert!(reach > 2.5, "wave only reaches {reach}");
        // It starts and ends flat, on the centre line, like the flat track.
        let first = discs.first().unwrap();
        let last = discs.last().unwrap();
        assert!((first.y + 3.0 - cy).abs() < 0.01 && (last.y + 3.0 - cy).abs() < 0.01);

        // Paused: no discs at all, just the flat pill, the track, its dot and
        // the handle.
        let paused = draw(0.0, false);
        assert!(paused.cmds.len() <= 5, "{} commands while paused", paused.cmds.len());
        assert_inside(&paused, rect, "paused wave");

        // Dragging makes the handle taller.
        let handle = |scene: &Scene| {
            scene
                .cmds
                .iter()
                .map(|c| c.rect())
                .filter(|r| (r.w - HANDLE_W).abs() < 0.01)
                .map(|r| r.h)
                .fold(0.0f32, f32::max)
        };
        assert!(handle(&draw(1.0, true)) > handle(&draw(1.0, false)));
    }

    #[test]
    fn a_narrow_window_shows_one_page_at_a_time() {
        for (w, h) in [(320.0, 420.0), (360.0, 720.0), (540.0, 600.0)] {
            let area = Rect::new(0.0, 0.0, w, h);
            let within = |r: Rect| r.x >= -0.1 && r.y >= -0.1 && r.right() <= w + 0.1 && r.bottom() <= h + 0.1;
            let away = |r: Rect| r.right() <= 0.1 || r.x >= w - 0.1;
            let p = layout_in(area, 1.0, false, true, 0.0);
            for r in [p.player, p.to_library, p.cover, p.now, p.fav, p.shuffle, p.play, p.repeat, p.progress] {
                assert!(within(r), "{w}x{h} {r:?}");
            }
            assert!(p.to_library.bottom() <= p.cover.y + 0.1 && p.now.bottom() <= p.progress.y + 0.1);
            assert!([p.library, p.search, p.to_player].into_iter().all(away));
            let l = layout_in(area, 1.0, false, true, 1.0);
            assert!([l.library, l.search, l.to_player].into_iter().all(within) && l.to_player.right() < l.search.x);
            assert!(l.tabs.iter().all(|t| within(t.0)));
            assert!([l.player, l.to_library].into_iter().all(away));
        }
        assert!(!layout_in(Rect::new(0.0, 0.0, 600.0, 600.0), 1.0, false, true, 0.0).narrow);
    }

    #[test]
    fn the_library_keeps_its_tags_and_follows_links() {
        let dir = std::env::temp_dir().join(format!("leafy-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("songs")).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        // An atom: size, name, body.
        let atom = |name: &[u8], body: &[u8]| [&(body.len() as u32 + 8).to_be_bytes()[..], name, body].concat();
        let tag = |name: &[u8], s: &str| atom(name, &atom(b"data", &[&[0u8; 8][..], s.as_bytes()].concat()));
        let ilst = atom(b"ilst", &[tag(b"\xa9nam", "Tytuł"), tag(b"\xa9ART", "Zespół")].concat());
        let meta = atom(b"meta", &[&[0u8; 4][..], &ilst].concat());
        let m4a = [atom(b"ftyp", b"M4A "), atom(b"moov", &atom(b"udta", &meta))].concat();
        std::fs::write(dir.join("other/a.m4a"), m4a).unwrap();
        std::fs::write(dir.join("songs/Ktoś - Coś.ogg"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.join("other"), dir.join("songs/link")).unwrap();
        let cache = dir.join("cache/library");
        let first = scan_folder(&dir.join("songs"), &cache);
        assert_eq!(first.iter().map(|t| (t.artist.as_str(), t.title.as_str())).collect::<Vec<_>>(), [("Ktoś", "Coś"), ("Zespół", "Tytuł")]);
        // The second time comes from the cache.
        let kept = std::fs::read_to_string(&cache).unwrap().replace("Tytuł", "Pamięć");
        std::fs::write(&cache, kept).unwrap();
        assert!(scan_folder(&dir.join("songs"), &cache).iter().any(|t| t.title == "Pamięć"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// By hand only: reads the real library (and writes nothing of the user's).
    #[test]
    #[ignore]
    fn time_the_real_library() {
        let cache = std::env::temp_dir().join(format!("leafy-library-time-{}", std::process::id()));
        for _ in 0..2 {
            let t0 = std::time::Instant::now();
            let n = scan_folder(&leafy_core::paths::user_dir("MUSIC", "Music"), &cache).len();
            eprintln!("LIB {n} in {:?}", t0.elapsed());
        }
        let _ = std::fs::remove_file(cache);
    }
}
