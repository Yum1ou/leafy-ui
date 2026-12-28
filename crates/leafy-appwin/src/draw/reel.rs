//! The animator (`leafy-app animate`): the sketchbook with a strip of frames.
//! Every frame is one drawing over a shared background; the frames around it
//! show through ("onion skin"). Frames not on the paper are kept packed.

use super::*;
use crate::raster::{over, Blend, Layer, Zip};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::TryRecvError;

const BACK: usize = 0;
const SKIN: usize = 1;
const INK: usize = 2;
const MOST: usize = 3000;
pub(super) const EXT: &str = "leafyanim";
const RUN: u32 = 1 << 31;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Do {
    Play,
    Add,
    Copy,
    Drop,
    Hold(i32),
    Step(i32),
    Loop,
    Onion,
    Tint,
    /// Draw on the background rather than on the frame.
    Behind(bool),
    Export(&'static str),
}

/// Line art is mostly the same pixel over and over: runs of it, and the rest
/// as it is.
fn pack(px: &[u8]) -> Vec<u8> {
    let word = |i: usize| -> [u8; 4] {
        let p = &px[i * 4..i * 4 + 4];
        if p[3] == 0 { [0; 4] } else { [p[0], p[1], p[2], p[3]] }
    };
    let n = px.len() / 4;
    let mut out = Vec::new();
    let plain = |out: &mut Vec<u8>, from: usize, to: usize| {
        if to > from {
            out.extend_from_slice(&((to - from) as u32).to_le_bytes());
            (from..to).for_each(|i| out.extend_from_slice(&word(i)));
        }
    };
    let (mut i, mut from) = (0, 0);
    while i < n {
        let w = word(i);
        let mut e = i + 1;
        while e < n && word(e) == w {
            e += 1;
        }
        if e - i >= 3 {
            plain(&mut out, from, i);
            out.extend_from_slice(&((e - i) as u32 | RUN).to_le_bytes());
            out.extend_from_slice(&w);
            from = e;
        }
        i = e;
    }
    plain(&mut out, from, n);
    out.shrink_to_fit();
    out
}

/// Every pixel that is not clear, with its number.
fn walk(packed: &[u8], mut f: impl FnMut(usize, Rgba)) {
    let word = |o: usize| [packed[o], packed[o + 1], packed[o + 2], packed[o + 3]];
    let (mut o, mut at) = (0, 0);
    while o + 8 <= packed.len() {
        let head = u32::from_le_bytes(word(o));
        let n = (head & !RUN) as usize;
        o += 4;
        if head & RUN != 0 {
            let w = word(o);
            if w[3] != 0 {
                (at..at + n).for_each(|i| f(i, w));
            }
            o += 4;
        } else {
            for i in 0..n {
                let w = word(o + i * 4);
                if w[3] != 0 {
                    f(at + i, w);
                }
            }
            o += n * 4;
        }
        at += n;
    }
}

fn unpack(packed: &[u8], pixels: usize) -> Vec<u8> {
    let mut out = vec![0; pixels * 4];
    walk(packed, |i, c| out[i * 4..i * 4 + 4].copy_from_slice(&c));
    out
}

/// `packed` over a finished picture.
fn lay(packed: &[u8], onto: &mut [u8]) {
    walk(packed, |i, c| over(c, c[3] as u32, &mut onto[i * 4..i * 4 + 4]));
}

#[derive(Clone)]
struct Frame {
    id: u32,
    px: Arc<Vec<u8>>,
    /// For how many ticks it stays.
    hold: u32,
    small: Arc<Image>,
}

/// What can be undone: a change of the paper (kept by the `Doc`), or of the
/// strip.
enum Done {
    Paint(u32),
    Strip(Vec<Frame>, usize),
}

pub(super) struct Reel {
    frames: Vec<Frame>,
    at: usize,
    pub(super) fps: u32,
    round: bool,
    onion: bool,
    tint: bool,
    pub(super) before: usize,
    pub(super) after: usize,
    pub(super) strength: f32,
    undo: Vec<Done>,
    redo: Vec<Done>,
    /// How many of the paper's changes are in `undo` already.
    seen: u32,
    /// The paper is newer than its frame.
    stale: bool,
    next: u32,
    playing: Option<(Instant, u32)>,
    /// How far the strip is scrolled, and the frame it was brought to.
    slide: f32,
    shown: usize,
    back: (u32, Arc<Image>),
    export: Option<std::sync::Mutex<Receiver<Result<PathBuf, String>>>>,
    /// Old thumbnails the painter may still hold.
    gone: Vec<Arc<Image>>,
}

const SMALL: i32 = 150;

impl Reel {
    fn new() -> Reel {
        let none = Arc::new(Image { width: 1, height: 1, rgba: vec![0; 4] });
        Reel {
            frames: Vec::new(),
            at: 0,
            fps: 12,
            round: true,
            onion: true,
            tint: true,
            before: 2,
            after: 1,
            strength: 0.5,
            undo: Vec::new(),
            redo: Vec::new(),
            seen: 0,
            stale: false,
            next: 1,
            playing: None,
            slide: 0.0,
            shown: usize::MAX,
            back: (u32::MAX, none),
            export: None,
            gone: Vec::new(),
        }
    }

    fn frame(&mut self, px: &[u8], w: i32, h: i32, hold: u32) -> Frame {
        self.next += 1;
        Frame { id: self.next, px: Arc::new(pack(px)), hold: hold.clamp(1, 99), small: Arc::new(small(px, w, h, SMALL)) }
    }

    fn ticks(&self) -> u32 {
        self.frames.iter().map(|f| f.hold).sum()
    }

    /// The frame seen at a tick.
    fn on(&self, mut tick: u32) -> usize {
        for (i, f) in self.frames.iter().enumerate() {
            if tick < f.hold {
                return i;
            }
            tick -= f.hold;
        }
        self.frames.len().saturating_sub(1)
    }

    fn start_of(&self, frame: usize) -> u32 {
        self.frames[..frame].iter().map(|f| f.hold).sum()
    }

    /// The frames around this one, the nearest on top.
    fn skin(&self, pixels: usize) -> Vec<u8> {
        let mut out = vec![0u8; pixels * 4];
        let mut one = |i: usize, d: usize, of: usize, tint: [u32; 3]| {
            let k = self.strength * (1.0 - (d - 1) as f32 / (of + 1) as f32) * 255.0;
            let mix = |c: u8, t: u32| if self.tint { ((c as u32 + 3 * t) / 4) as u8 } else { c };
            walk(&self.frames[i].px, |p, c| {
                let a = c[3] as u32 * k as u32 / 255;
                over([mix(c[0], tint[0]), mix(c[1], tint[1]), mix(c[2], tint[2]), 0], a, &mut out[p * 4..p * 4 + 4]);
            });
        };
        for d in (1..=self.after).rev().filter(|d| self.at + d < self.frames.len()) {
            one(self.at + d, d, self.after, [20, 150, 90]);
        }
        for d in (1..=self.before).rev().filter(|d| *d <= self.at) {
            one(self.at - d, d, self.before, [225, 50, 50]);
        }
        out
    }
}

/// A PNG, however many there are, on several threads.
fn pngs(frames: &[Frame], w: i32, h: i32) -> Vec<Vec<u8>> {
    let n = std::thread::available_parallelism().map_or(2, |n| n.get()).min(6);
    let one = |f: &Frame| encode_png(w as u32, h as u32, &unpack(&f.px, (w * h) as usize));
    std::thread::scope(|s| {
        let parts: Vec<_> = frames.chunks(frames.len().div_ceil(n).max(1)).map(|c| s.spawn(move || c.iter().map(one).collect::<Vec<_>>())).collect();
        parts.into_iter().flat_map(|p| p.join().unwrap_or_default()).collect()
    })
}

/// Everything a film is made of, for a thread of its own.
struct Film {
    back: Arc<Vec<u8>>,
    frames: Vec<Frame>,
    w: i32,
    h: i32,
    fps: u32,
    round: bool,
}

impl Film {
    /// Every tick's picture, in turn.
    fn each(&self, mut f: impl FnMut(&[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
        let mut px = Vec::new();
        for frame in &self.frames {
            px.clear();
            px.extend_from_slice(&self.back);
            lay(&frame.px, &mut px);
            for _ in 0..frame.hold {
                f(&px)?;
            }
        }
        Ok(())
    }

    fn ffmpeg(&self, more: &[&str], out: &Path) -> Result<(), String> {
        let mut c = Command::new("nice");
        c.args(["ffmpeg", "-v", "error", "-nostdin", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{}x{}", self.w, self.h), "-r", &self.fps.to_string(), "-i", "pipe:0"]);
        let mut child = c.args(more).arg(out).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
        if let Some(mut pipe) = child.stdin.take() {
            let _ = self.each(|px| pipe.write_all(px));
        }
        if child.wait().is_ok_and(|s| s.success()) { Ok(()) } else { Err("ffmpeg".into()) }
    }

    fn save(&self, to: &Path) -> Result<PathBuf, String> {
        let ext = to.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if ext == "png" {
            // A folder of numbered pictures, one for every tick.
            let stem = to.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let dir = leafy_core::fsio::free_copy_path(to.parent().unwrap_or(Path::new(".")), &stem);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let mut n = 0;
            let mut last = (0, Vec::new());
            let mut px = Vec::new();
            for f in &self.frames {
                if last.0 != f.id {
                    px.clear();
                    px.extend_from_slice(&self.back);
                    lay(&f.px, &mut px);
                    last = (f.id, encode_png(self.w as u32, self.h as u32, &px));
                }
                for _ in 0..f.hold {
                    n += 1;
                    std::fs::write(dir.join(format!("{n:04}.png")), &last.1).map_err(|e| e.to_string())?;
                }
            }
            return Ok(dir);
        }
        let tmp = to.with_file_name(format!(".leafy-{}.{ext}", std::process::id()));
        let colours = tmp.with_extension("palette.png");
        let made = match ext.as_str() {
            // Twice through: all frames at once would not fit in memory.
            "gif" => self.ffmpeg(&["-vf", "palettegen=stats_mode=full", "-frames:v", "1", "-update", "1"], &colours).and_then(|_| {
                let p = colours.to_string_lossy().into_owned();
                self.ffmpeg(&["-i", &p, "-lavfi", "[0:v][1:v]paletteuse=dither=sierra2_4a", "-loop", if self.round { "0" } else { "-1" }], &tmp)
            }),
            "webm" => self.ffmpeg(&["-c:v", "libvpx-vp9", "-crf", "28", "-b:v", "0", "-pix_fmt", "yuv420p"], &tmp),
            _ => self.ffmpeg(&["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2", "-c:v", "libx264", "-crf", "16", "-pix_fmt", "yuv420p", "-movflags", "+faststart"], &tmp),
        };
        let made = made.and_then(|_| std::fs::rename(&tmp, to).map_err(|e| e.to_string()));
        let _ = (std::fs::remove_file(&tmp), std::fs::remove_file(&colours));
        made.map(|_| to.to_path_buf())
    }
}

impl Draw {
    /// The animator's window.
    pub fn animator(file: Option<PathBuf>) -> Draw {
        let mut d = Draw::blank(false);
        d.reel = Some(Reel::new());
        d.start((1280, 720));
        d.begin(file);
        d
    }

    /// `d` becomes the background of a film with one empty frame.
    pub(super) fn thread_reel(&mut self) {
        let Some(old) = self.reel.take() else { return };
        let mut r = Reel { onion: old.onion, tint: old.tint, before: old.before, after: old.after, strength: old.strength, export: old.export, ..Reel::new() };
        r.gone = old.frames.into_iter().map(|f| f.small).chain([old.back.1]).collect();
        let (w, h) = (self.doc.w, self.doc.h);
        let clear = vec![0u8; (w * h * 4) as usize];
        let f = r.frame(&clear, w, h, 1);
        r.frames.push(f);
        let clear = Arc::new(clear);
        let layer = |name: &str, px: Arc<Vec<u8>>| Layer { name: name.into(), visible: true, opacity: 1.0, blend: Blend::Normal, px };
        let back = std::mem::take(&mut self.doc.flat.rgba);
        self.doc.layers = vec![layer("Background", Arc::new(back)), layer("Onion skin", clear.clone()), layer("Frame", clear)];
        self.doc.active = INK;
        r.seen = self.doc.pushes;
        self.reel = Some(r);
        self.doc.flat = Image { width: 0, height: 0, rgba: Vec::new() };
        self.doc.refresh();
    }

    /// Note what changed on the paper since the last time.
    pub(super) fn sync(&mut self) {
        let Some(r) = self.reel.as_mut() else { return };
        let id = r.frames[r.at].id;
        while r.seen != self.doc.pushes {
            r.seen = r.seen.wrapping_add(1);
            r.undo.push(Done::Paint(id));
            r.redo.clear();
            r.stale = true;
        }
        // The paper forgets its oldest steps; so must we.
        let kept = self.doc.history().1;
        let paints = r.undo.iter().filter(|d| matches!(d, Done::Paint(_))).count();
        for _ in kept..paints {
            if let Some(i) = r.undo.iter().position(|d| matches!(d, Done::Paint(_))) {
                r.undo.drain(..=i);
            }
        }
    }

    /// The paper goes back into its frame.
    fn stash(&mut self) {
        self.sync();
        let Some(r) = self.reel.as_mut() else { return };
        if std::mem::take(&mut r.stale) {
            let px = &self.doc.layers[INK].px;
            let f = &mut r.frames[r.at];
            f.px = Arc::new(pack(px));
            r.gone.push(std::mem::replace(&mut f.small, Arc::new(small(px, self.doc.w, self.doc.h, SMALL))));
            r.back.0 = u32::MAX;
        }
    }

    /// Put the frame `at` on the paper.
    fn lay_out(&mut self) {
        let Some(r) = self.reel.as_mut() else { return };
        r.at = r.at.min(r.frames.len() - 1);
        let n = (self.doc.w * self.doc.h) as usize;
        self.doc.layers[INK].px = Arc::new(unpack(&r.frames[r.at].px, n));
        let on = r.onion && r.playing.is_none() && r.frames.len() > 1;
        self.doc.layers[SKIN].visible = on;
        if on {
            self.doc.layers[SKIN].px = Arc::new(r.skin(n));
        }
        self.doc.refresh();
    }

    fn show(&mut self, i: usize) {
        self.land();
        self.stash();
        let Some(r) = self.reel.as_mut() else { return };
        (r.at, r.playing) = (i.min(r.frames.len() - 1), None);
        self.ended = None;
        self.lay_out();
    }

    /// Stop playing, on the frame that is seen.
    pub(super) fn halt(&mut self) {
        if self.reel.as_mut().is_some_and(|r| r.playing.take().is_some()) {
            self.lay_out();
        }
    }

    /// A change of the strip, as one step to undo.
    fn strip(&mut self, step: bool, f: impl FnOnce(&mut Reel, i32, i32)) {
        self.land();
        self.stash();
        let (w, h) = (self.doc.w, self.doc.h);
        let Some(r) = self.reel.as_mut() else { return };
        r.playing = None;
        if step {
            r.undo.push(Done::Strip(r.frames.clone(), r.at));
            r.redo.clear();
            self.doc.forget_redo();
        }
        f(r, w, h);
        self.doc.changed = true;
        self.lay_out();
    }

    pub(super) fn can(&self, redo: bool) -> bool {
        match &self.reel {
            Some(r) => !(if redo { &r.redo } else { &r.undo }).is_empty(),
            None if redo => self.doc.can_redo(),
            None => self.doc.can_undo(),
        }
    }

    pub(super) fn step_back(&mut self, redo: bool) {
        if self.reel.is_none() {
            return if redo { self.doc.redo() } else { self.doc.undo() };
        }
        self.halt();
        self.doc.finish();
        self.stash();
        let Some(r) = self.reel.as_mut() else { return };
        let Some(done) = (if redo { r.redo.pop() } else { r.undo.pop() }) else { return };
        let back = match done {
            Done::Paint(id) => {
                if let Some(i) = r.frames.iter().position(|f| f.id == id).filter(|i| *i != r.at) {
                    r.at = i;
                    self.lay_out();
                }
                if redo { self.doc.redo() } else { self.doc.undo() }
                Done::Paint(id)
            }
            Done::Strip(frames, at) => {
                let was = Done::Strip(std::mem::replace(&mut r.frames, frames), r.at);
                r.at = at;
                self.doc.changed = true;
                self.lay_out();
                was
            }
        };
        if let Some(r) = self.reel.as_mut() {
            r.stale |= matches!(back, Done::Paint(_));
            if redo { r.undo.push(back) } else { r.redo.push(back) }
        }
    }

    pub(super) fn reel_do(&mut self, a: Do) {
        self.drag = None;
        let Some(r) = self.reel.as_mut() else { return };
        let (at, n) = (r.at, r.frames.len());
        match a {
            Do::Play if r.playing.is_some() => self.halt(),
            Do::Play => {
                self.land();
                self.stash();
                if let Some(r) = self.reel.as_mut().filter(|r| r.frames.len() > 1) {
                    let from = if r.at + 1 == n { 0 } else { r.start_of(r.at) };
                    r.playing = Some((Instant::now(), from));
                    r.at = r.on(from);
                    self.lay_out();
                } else {
                    self.say(t("Add a second frame first").into());
                }
            }
            Do::Add | Do::Copy if n >= MOST => {}
            Do::Add => self.strip(true, |r, w, h| {
                let f = r.frame(&vec![0; (w * h * 4) as usize], w, h, 1);
                r.at += 1;
                r.frames.insert(r.at, f);
            }),
            Do::Copy => self.strip(true, |r, _, _| {
                r.next += 1;
                let f = Frame { id: r.next, ..r.frames[r.at].clone() };
                r.at += 1;
                r.frames.insert(r.at, f);
            }),
            Do::Drop if n == 1 => self.act(Act::Clear),
            Do::Drop => self.strip(true, |r, _, _| {
                r.frames.remove(r.at);
                r.at = r.at.min(r.frames.len() - 1);
            }),
            Do::Hold(by) => {
                if (1..=99).contains(&(r.frames[at].hold as i32 + by)) {
                    self.strip(true, |r, _, _| r.frames[r.at].hold = (r.frames[r.at].hold as i32 + by) as u32);
                }
            }
            Do::Step(by) => self.show((at as i32 + by).rem_euclid(n as i32) as usize),
            Do::Loop => r.round = !r.round,
            Do::Onion => {
                r.onion = !r.onion;
                self.halt();
                self.redo_skin();
            }
            Do::Tint => {
                r.tint = !r.tint;
                self.redo_skin();
            }
            Do::Behind(back) => {
                self.halt();
                self.land();
                self.doc.active = if back { BACK } else { INK };
            }
            Do::Export(ext) => {
                self.land();
                self.halt();
                let _ = std::fs::create_dir_all(self.folder());
                let stem = self.path.as_ref().and_then(|p| p.file_stem()).map_or_else(|| t("Animation").to_string(), |s| s.to_string_lossy().into_owned());
                let dir = self.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_else(|| self.folder());
                let free = leafy_core::fsio::free_copy_path(&dir, &format!("{stem}.{ext}"));
                let name = free.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.dialog = Some(Dialog::Save(Browse::save("Save as (.gif, .mp4, .webm; .png: a folder of pictures)", &dir, &name)));
            }
        }
    }

    /// The onion skin after a change of how it looks.
    pub(super) fn redo_skin(&mut self) {
        self.land();
        self.stash();
        self.lay_out();
    }

    pub(super) fn take_frame(&mut self, i: usize, x: f32) {
        self.show(i);
        self.drag = Some(Drag::Frame(x, false));
    }

    /// A frame is dragged along the strip.
    pub(super) fn carry_frame(&mut self, from: f32, moved: bool, x: f32) {
        self.drag = Some(Drag::Frame(from, moved));
        if !moved && (x - from).abs() < 10.0 * self.scale {
            return;
        }
        let Some(r) = self.reel.as_ref() else { return };
        // The frame whose place this is: past the middle of its picture.
        let place = (0..r.frames.len()).filter(|i| self.hits.rect(|h| *h == Hit::Frame(*i)).is_some_and(|q| if *i < r.at { x < q.x + q.w * 0.5 } else { x > q.x + q.w * 0.5 }));
        let at = r.at;
        let to = if self.hits.rect(|h| *h == Hit::Frame(at)).is_some_and(|q| x < q.x) { place.filter(|i| *i < at).min() } else { place.filter(|i| *i > at).max() };
        if let Some(to) = to {
            self.strip(!moved, |r, _, _| {
                let f = r.frames.remove(r.at);
                r.frames.insert(to, f);
                r.at = to;
            });
            self.drag = Some(Drag::Frame(from, true));
        }
    }

    /// Paste and insert: onto this frame, small enough to fit, held by the
    /// Move tool.
    pub(super) fn paste_here(&mut self, img: &Image) {
        self.halt();
        self.land();
        let (w, h) = (self.doc.w as f32, self.doc.h as f32);
        let (iw, ih) = (img.width as f32, img.height as f32);
        let k = (w / iw).min(h / ih).min(1.0);
        let (iw, ih) = ((iw * k).round().max(1.0), (ih * k).round().max(1.0));
        let (x, y) = (((w - iw) * 0.5).round(), ((h - ih) * 0.5).round());
        self.doc.select(None, None);
        self.doc.label = "Paste";
        self.doc.begin();
        self.doc.stamp_turned(img, x + iw * 0.5, y + ih * 0.5, iw, ih, 0.0, false);
        self.doc.finish();
        self.doc.select(Some([x as i32, y as i32, (x + iw) as i32, (y + ih) as i32]), None);
        self.set_tool(Tool::Move);
    }

    // ---- files

    pub(super) fn reel_bytes(&mut self) -> Vec<u8> {
        self.stash();
        let (w, h) = (self.doc.w, self.doc.h);
        let Some(r) = self.reel.as_ref() else { return Vec::new() };
        let mut z = Zip::default();
        z.add("mimetype", b"application/x-leafy-animation");
        let mut text = format!("leafy-animation 1\nsize {w} {h}\nfps {}\nloop {}\nonion {} {} {} {} {:.2}\nat {}\n", r.fps, r.round as u8, r.onion as u8, r.before, r.after, r.tint as u8, r.strength, r.at);
        r.frames.iter().for_each(|f| text += &format!("frame {}\n", f.hold));
        z.add("animation.txt", text.as_bytes());
        z.add("background.png", &encode_png(w as u32, h as u32, &self.doc.layers[BACK].px));
        for (i, png) in pngs(&r.frames, w, h).iter().enumerate() {
            z.add(&format!("frames/{:04}.png", i + 1), png);
        }
        z.end()
    }

    pub(super) fn open_reel(&mut self, bytes: &[u8], path: Option<PathBuf>) -> bool {
        let Some(text) = crate::raster::unzip(bytes, "animation.txt").and_then(|b| String::from_utf8(b).ok()) else { return false };
        let rows: Vec<Vec<&str>> = text.lines().map(|l| l.split_whitespace().collect()).collect();
        let num = |key: &str, i: usize| rows.iter().find(|r| r.first() == Some(&key)).and_then(|r| r.get(i + 1)?.parse::<f32>().ok());
        let (Some(w), Some(h)) = (num("size", 0).map(|v| v as i32), num("size", 1).map(|v| v as i32)) else { return false };
        if !sane(w, h) {
            return false;
        }
        let picture = |name: &str| {
            let img = leafy_render::png::decode_png_limit(&crate::raster::unzip(bytes, name)?, (w * h) as u64, (w as usize * 8 + 1) * h as usize)?;
            (img.width as i32 == w && img.height as i32 == h).then_some(img)
        };
        let Some(back) = picture("background.png") else { return false };
        let mut fresh = Reel::new();
        let mut lost = 0;
        for (i, row) in rows.iter().filter(|r| r.first() == Some(&"frame")).take(MOST).enumerate() {
            let hold = row.get(1).and_then(|v| v.parse().ok()).unwrap_or(1);
            match picture(&format!("frames/{:04}.png", i + 1)) {
                Some(img) => {
                    let f = fresh.frame(&img.rgba, w, h, hold);
                    fresh.frames.push(f);
                }
                None => lost += 1,
            }
        }
        self.change(Doc::from_image(back, "1"), path);
        let Some(r) = self.reel.as_mut() else { return false };
        if !fresh.frames.is_empty() {
            (r.frames, r.next) = (fresh.frames, fresh.next);
        }
        r.fps = num("fps", 0).unwrap_or(12.0).clamp(1.0, 60.0) as u32;
        r.round = num("loop", 0) != Some(0.0);
        if let Some(on) = num("onion", 0) {
            let n = |i| num("onion", i).unwrap_or(0.0);
            (r.onion, r.before, r.after, r.tint, r.strength) = (on != 0.0, (n(1) as usize).min(5), (n(2) as usize).min(5), n(3) != 0.0, n(4).clamp(0.05, 1.0));
        }
        r.at = num("at", 0).unwrap_or(0.0) as usize;
        self.lay_out();
        if lost > 0 {
            self.say(format!("{}: {lost}", t("Frames that could not be read")));
        }
        true
    }

    /// Whether `ext` is a film to be made rather than the project.
    pub(super) fn export(&mut self, to: PathBuf) {
        if self.reel.as_ref().is_some_and(|r| r.export.is_some()) {
            return self.say(t("The last one is still being saved").into());
        }
        if to.extension().is_some_and(|e| e != "png") && !kit::has("ffmpeg") {
            return self.say(t("This needs ffmpeg").into());
        }
        self.stash();
        let back = self.doc.layers[BACK].px.clone();
        let (w, h) = (self.doc.w, self.doc.h);
        let Some(r) = self.reel.as_mut() else { return };
        let film = Film { back, frames: r.frames.clone(), w, h, fps: r.fps, round: r.round };
        r.export = Some(kit::background(move || film.save(&to)).into());
    }

    /// Before the window goes: a film under way is finished.
    pub(super) fn wait_export(&mut self) {
        if let Some(e) = self.reel.as_mut().and_then(|r| r.export.take()) {
            let _ = e.into_inner().map(|r| r.recv());
        }
    }

    // ---- time

    pub(super) fn reel_wakeup(&self) -> Option<Duration> {
        let r = self.reel.as_ref()?;
        if let Some((t0, from)) = r.playing {
            let gone = t0.elapsed().as_secs_f32() * r.fps as f32;
            let all = r.ticks().max(1);
            let now = (from + gone as u32) % all;
            let left = r.start_of(r.on(now)) + r.frames[r.on(now)].hold - now;
            return Some(Duration::from_secs_f32((left as f32 - gone.fract()) / r.fps as f32 + 0.001));
        }
        r.export.as_ref().map(|_| Duration::from_millis(150))
    }

    pub(super) fn reel_poll(&mut self) -> bool {
        let Some(r) = self.reel.as_mut() else { return false };
        let said = match r.export.as_mut().and_then(|e| Some(e.get_mut().ok()?.try_recv())) {
            Some(Ok(Ok(p))) => Some(format!("{}{}", t("Saved: "), p.display())),
            Some(Ok(Err(e))) => Some(format!("{}: {e}", t("Cannot save"))),
            Some(Err(TryRecvError::Disconnected)) => Some(t("Cannot save").into()),
            _ => None,
        };
        if let Some(s) = said {
            r.export = None;
            self.say(s);
            return true;
        }
        let Some((t0, from)) = r.playing else { return false };
        let tick = from + (t0.elapsed().as_secs_f32() * r.fps as f32) as u32;
        if !r.round && tick >= r.ticks() {
            r.at = r.frames.len() - 1;
            self.halt();
            return true;
        }
        let i = r.on(tick % r.ticks().max(1));
        if i == r.at {
            return false;
        }
        r.at = i;
        self.lay_out();
        true
    }

    // ---- painting

    /// The strip of frames under the picture.
    pub(super) fn paint_strip(&mut self, ui: &mut Ui, r: Rect) {
        // The frame's own picture follows the pen when it lifts.
        if self.drag.is_none() && self.piece.is_none() {
            self.stash();
        } else {
            self.sync();
        }
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let (w, h) = (self.doc.w, self.doc.h);
        let back = self.doc.layers[BACK].px.clone();
        let behind = self.doc.active == BACK;
        let Some(reel) = self.reel.as_mut() else { return };
        reel.gone.clear();
        if reel.back.0 != reel.seen {
            let old = std::mem::replace(&mut reel.back, (reel.seen, Arc::new(small(&back, w, h, SMALL))));
            reel.gone.push(old.1);
        }
        ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(22.0 * s), ui.theme.card());
        self.hits.add(r, Hit::Panel);

        // What to do with them.
        let pad = 10.0 * s;
        let (bh, y) = (36.0 * s, r.y + pad);
        let playing = reel.playing.is_some();
        let hold = reel.frames[reel.at].hold;
        let mut x = r.x + pad;
        let groups: [&[(&str, char, bool, bool, Do)]; 3] = [
            &[
                ("Previous frame", glyph::SKIP_BACK, false, true, Do::Step(-1)),
                ("Play", if playing { glyph::PAUSE } else { glyph::PLAY }, playing, true, Do::Play),
                ("Next frame", glyph::SKIP_FORWARD, false, true, Do::Step(1)),
                ("Over and over", '\u{e3f6}', reel.round, true, Do::Loop),
            ],
            &[
                ("Add a frame", glyph::PLUS, false, true, Do::Add),
                ("Copy this frame", glyph::COPY, false, true, Do::Copy),
                ("Delete this frame", glyph::TRASH, false, true, Do::Drop),
            ],
            &[("Shorter", glyph::MINUS, false, hold > 1, Do::Hold(-1)), ("Longer", glyph::PLUS, false, hold < 99, Do::Hold(1))],
        ];
        let step = bh * 1.1 + 3.0 * s;
        for (gi, g) in groups.into_iter().enumerate() {
            let label = if gi == 2 { format!("{:.2} s", hold as f32 / reel.fps as f32) } else { String::new() };
            let list: Vec<ui::Tool> = g.iter().map(|b| (b.1, t(b.0), b.2, b.3)).collect();
            if x + step * g.len() as f32 > r.right() - pad {
                break;
            }
            for (b, q) in g.iter().zip(ui::tools(ui, &format!("reel{gi}"), x, y, bh, &list)) {
                if b.3 {
                    self.hits.add(q, Hit::Act(Act::Reel(b.4)));
                }
            }
            x += ui::tools_w(ui, bh, g.len()) + 10.0 * s;
            if !label.is_empty() && x + 60.0 * s < r.right() {
                ui::label(ui, &label, ui::REGULAR, 13.0, x, y + bh * 0.5, c.on_surface_variant, r);
                x += 56.0 * s;
            }
        }
        let onion = kit::text_width(ui, t("Onion skin"), ui::REGULAR, 14.0) + 40.0 * s;
        if x + onion < r.right() - pad {
            let q = kit::chip(ui, "onion", x, y + 2.0 * s, t("Onion skin"), reel.onion);
            self.hits.add(q, Hit::Act(Act::Reel(Do::Onion)));
            x = q.right() + 12.0 * s;
        }
        let what = if reel.export.is_some() {
            t("Saving…").to_string()
        } else if behind {
            t("You are drawing on the background").to_string()
        } else {
            format!("{} {} / {}", t("Frame"), reel.at + 1, reel.frames.len())
        };
        let ww = kit::text_width(ui, &what, ui::BOLD, 13.0);
        if x + ww < r.right() - pad {
            ui::label(ui, &what, ui::BOLD, 13.0, r.right() - pad - 4.0 * s - ww, y + bh * 0.5, if behind { c.tertiary } else { c.on_surface }, r);
        }

        // The frames.
        let row = Rect::new(r.x + pad, y + bh + 8.0 * s, r.w - 2.0 * pad, r.bottom() - pad - y - bh - 8.0 * s);
        let th = row.h - 4.0 * s;
        let tw = (th * w as f32 / h as f32).clamp(th * 0.6, th * 1.9).round();
        let each = tw + 6.0 * s;
        let n = reel.frames.len();
        let most = ((n + 1) as f32 * each - row.w).max(0.0);
        if reel.shown != reel.at {
            // Keep it in sight, with a neighbour on each side.
            let x = reel.at as f32 * each;
            reel.slide = reel.slide.clamp((x + 2.0 * each - row.w).min((x - each).max(0.0)), (x - each).max(0.0));
            reel.shown = reel.at;
        }
        reel.slide = reel.slide.clamp(0.0, most);
        let start = ui.scene.cmds.len();
        let first = (reel.slide / each) as usize;
        for i in first..=n {
            let q = Rect::new((row.x + 2.0 * s + i as f32 * each - reel.slide).round(), row.y + 2.0 * s, tw, th);
            if q.x > row.right() {
                break;
            }
            let round = 10.0 * s;
            if i == n {
                let hov = ui.hover_mix("reel-new", q);
                ui::pane(ui.scene, ui.theme, q, leafy_render::Corners::uniform(round), ui.theme.control().mix(c.on_surface, 0.1 * hov));
                ui::icon(ui, q, glyph::PLUS, 20.0, c.on_surface);
                self.hits.add_in(q, row, Hit::Frame(n));
                break;
            }
            let f = &reel.frames[i];
            let now = i == reel.at;
            if now {
                let ring = Rect::new(q.x - 2.0 * s, q.y - 2.0 * s, q.w + 4.0 * s, q.h + 4.0 * s);
                ui.scene.push_solid(ring, round + 2.0 * s, c.primary);
            }
            ui.scene.push_solid(q, round, Color::rgb(225, 225, 225));
            ui.scene.push_image(q, round, reel.back.1.clone());
            ui.scene.push_image(q, round, f.small.clone());
            let text = if f.hold > 1 { format!("{} ·{}", i + 1, f.hold) } else { (i + 1).to_string() };
            let lw = kit::text_width(ui, &text, ui::BOLD, 11.0) + 12.0 * s;
            let tag = Rect::new(q.x + 4.0 * s, q.bottom() - 20.0 * s, lw, 16.0 * s);
            ui.scene.push_solid(tag, 8.0 * s, if now { c.primary } else { c.inverse_surface.with_alpha(0.75) });
            ui::label_centered(ui, &text, ui::BOLD, 11.0, tag, if now { c.on_primary } else { c.inverse_on_surface });
            self.hits.add_in(q, row, Hit::Frame(i));
        }
        ui.scene.clip_from(start, row);
    }

    pub(super) fn slide(&mut self, by: f32) {
        if let Some(r) = self.reel.as_mut() {
            r.slide += by;
        }
    }

    /// The end of the strip: another frame. `false` for a frame.
    pub(super) fn past_end(&self, i: usize) -> bool {
        self.reel.as_ref().is_some_and(|r| i >= r.frames.len())
    }

    pub(super) fn paint_reel(&mut self, ui: &mut Ui, hits: &mut Hits<Hit>, area: Rect, mut y: f32) -> f32 {
        let s = ui.scale;
        let Some(r) = self.reel.as_ref() else { return y };
        let knob = |hits: &mut Hits<Hit>, ui: &mut Ui, y: &mut f32, k: Knob, name: &str, value: String, f: f32| {
            let track = kit::slider(ui, area, *y, t(name), &value, f);
            hits.add_in(Rect::new(track.x, track.y - 6.0 * s, track.w, track.h + 12.0 * s), area, Hit::Knob(k));
            *y += 54.0 * s;
        };
        let reel = |d: Do| Hit::Act(Act::Reel(d));
        y = kit::chips(ui, hits, "behind", area, y, t("Draw on"), &[t("Frame"), t("Background")], Some((self.doc.active == BACK) as usize), |i| reel(Do::Behind(i == 1)));
        knob(hits, ui, &mut y, Knob::Fps, "Speed", format!("{} {}", r.fps, t("frames a second")), (r.fps - 1) as f32 / 29.0);
        y = kit::chips(ui, hits, "skin", area, y, t("Onion skin"), &[t("On"), t("Off")], Some(!r.onion as usize), |_| reel(Do::Onion));
        if r.onion {
            knob(hits, ui, &mut y, Knob::Before, "Frames before", r.before.to_string(), r.before as f32 / 5.0);
            knob(hits, ui, &mut y, Knob::After, "Frames after", r.after.to_string(), r.after as f32 / 5.0);
            knob(hits, ui, &mut y, Knob::Skin, "Visibility", format!("{:.0}%", r.strength * 100.0), r.strength);
            let q = kit::chip(ui, "skin-tint", area.x, y, t("Red before, green after"), r.tint);
            hits.add_in(q, area, reel(Do::Tint));
            y += 44.0 * s;
        }
        let ways = [("GIF", "gif"), ("Film (MP4)", "mp4"), ("Pictures (PNG)", "png")];
        y = kit::chips(ui, hits, "film", area, y, t("Save as"), &ways.map(|w| t(w.0)), None, |i| reel(Do::Export(ways[i].1)));
        crate::video::lines(ui, t("The left and right arrows change the frame, Enter plays, Insert adds a frame. Drag the frames to put them in another order."), Rect::new(area.x, y + 2.0 * s, area.w, 300.0 * s), 12.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> Draw {
        let mut d = Draw::blank(false);
        d.reel = Some(Reel::new());
        d.start((60, 40));
        d.view = Rect::new(0.0, 0.0, 400.0, 300.0);
        d.fitted = true;
        (d.zoom, d.pan, d.size, d.smooth) = (1.0, (0.0, 0.0), 6.0, 0.0);
        d
    }

    fn dot(d: &mut Draw, x: f32) {
        d.press(x, 20.0, BTN_LEFT);
        d.let_go(x, 20.0, false);
    }

    /// Is there ink of this frame at `x`?
    fn ink(d: &Draw, x: usize) -> bool {
        d.doc.layers[INK].px[(20 * 60 + x) * 4 + 3] > 0
    }

    #[test]
    fn packing_loses_nothing_seen() {
        let mut px = vec![0u8; 4000];
        for i in 0..1000usize {
            if i % 7 < 3 || (300..500).contains(&i) {
                px[i * 4..i * 4 + 4].copy_from_slice(&[(i / 9) as u8, 4, 5, 200]);
            }
        }
        assert_eq!(unpack(&pack(&px), 1000), px);
        assert!(pack(&vec![0; 4 << 20]).len() < 16);
    }

    #[test]
    fn frames_keep_their_drawings_and_every_step_comes_back() {
        let mut d = app();
        dot(&mut d, 10.0);
        d.reel_do(Do::Add);
        assert!(!ink(&d, 10));
        // The one before shows through, but is not in the frame.
        let p = d.doc.pick(10, 20).unwrap();
        assert!(p[0] > p[1] && p[1] < 250, "{p:?}");
        dot(&mut d, 30.0);
        d.reel_do(Do::Copy);
        dot(&mut d, 50.0);
        d.reel_do(Do::Step(-1));
        assert!(ink(&d, 30) && !ink(&d, 50));
        d.reel_do(Do::Drop);
        assert!(ink(&d, 50) && d.reel.as_ref().unwrap().frames.len() == 2);
        // All the way back and all the way there.
        for _ in 0..6 {
            assert!(d.can(false));
            d.step_back(false);
        }
        assert!(!d.can(false) && d.reel.as_ref().unwrap().frames.len() == 1 && !ink(&d, 10));
        for _ in 0..6 {
            d.step_back(true);
        }
        assert!(!d.can(true) && ink(&d, 50) && ink(&d, 30));
        d.reel_do(Do::Step(-1));
        assert!(ink(&d, 10) && !ink(&d, 30));
    }

    #[test]
    fn a_project_and_a_film_are_what_was_drawn() {
        let mut d = app();
        dot(&mut d, 10.0);
        d.reel_do(Do::Hold(2));
        d.reel_do(Do::Add);
        dot(&mut d, 30.0);
        d.reel_do(Do::Behind(true));
        dot(&mut d, 50.0);
        let bytes = d.reel_bytes();
        let mut e = app();
        assert!(e.open_reel(&bytes, None));
        let r = e.reel.as_ref().unwrap();
        assert_eq!((r.frames.len(), r.frames[0].hold, r.at, r.ticks()), (2, 3, 1, 4));
        assert!(ink(&e, 30) && !ink(&e, 50));
        assert_eq!((r.on(2), r.on(3)), (0, 1));
        // No onion in the film, the background in all of it.
        let film = Film { back: e.doc.layers[BACK].px.clone(), frames: r.frames.clone(), w: 60, h: 40, fps: 12, round: true };
        let mut seen = Vec::new();
        film.each(|px| {
            seen.push([10, 30, 50].map(|x| px[(20 * 60 + x) * 4] < 100));
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [[true, false, true], [true, false, true], [true, false, true], [false, true, true]]);
        assert!(!e.open_reel(b"not a zip", None));
    }
}
