//! The recorder's engine: scenes of sources put together into one picture,
//! two sounds mixed into one, and both given to ffmpeg — into a file, to a
//! stream, or into short pieces from which the last moments are saved.
//!
//! Threads: one puts pictures together (only when something changed), one
//! mixes 10 ms of sound at a time, and every output has its own two that
//! feed ffmpeg by the clock, so a slow picture never moves the sound.

use crate::grab::{mix, scale, Grab, Pic};
use std::collections::HashMap;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const RATE: usize = 48_000;
/// Frames of sound mixed at once.
const BLOCK: usize = 480;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Screen(String),
    /// A /dev/video device.
    Camera(String),
    Picture(PathBuf),
    Text { text: String, ink: usize },
    Fill(usize),
}

/// One source where it stands in a scene.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub name: String,
    /// x, y, w, h of the canvas (0…1).
    pub at: [f32; 4],
    /// The part of the source shown (0…1).
    pub crop: [f32; 4],
    pub shown: bool,
    pub opacity: f32,
    pub mirror: bool,
    /// Corner radius: 0 square … 1 a circle or a pill.
    pub round: f32,
    /// A green background is seen through.
    pub key: bool,
}

impl Item {
    pub fn new(kind: Kind, name: &str, at: [f32; 4]) -> Item {
        Item { kind, name: name.to_string(), at, crop: [0.0, 0.0, 1.0, 1.0], shown: true, opacity: 1.0, mirror: false, round: 0.0, key: false }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Scene {
    pub name: String,
    /// The first is at the back.
    pub items: Vec<Item>,
}

/// Everything the picture is made of.
#[derive(Clone, Default)]
pub struct Show {
    pub scenes: Vec<Scene>,
    pub now: usize,
    /// The scene left, and when.
    pub was: Option<(usize, Instant)>,
    pub cursor: bool,
    /// Canvas and frames per second.
    pub size: (usize, usize),
    pub fps: u32,
    /// Finished pictures of texts and files, by their source.
    pub stills: HashMap<String, Arc<Pic>>,
}

/// How long one scene fades into another.
pub const FADE: Duration = Duration::from_millis(300);

pub fn still_key(kind: &Kind) -> Option<String> {
    match kind {
        Kind::Picture(p) => Some(format!("p{}", p.display())),
        Kind::Text { text, ink } => Some(format!("t{ink}{text}")),
        _ => None,
    }
}

pub const INKS: [u32; 8] = [0xffff_ffff, 0xff00_0000, 0xffff_d60a, 0xffff_453a, 0xff30_d158, 0xff64_d2ff, 0xffff_9ff3, 0xffcb_a6f7];

/// Put `pic` (its `crop`) on `canvas`.
fn lay(canvas: &mut Pic, pic: &Pic, item: &Item) {
    let (cw, ch) = (canvas.w as f32, canvas.h as f32);
    let (x0, y0) = ((item.at[0] * cw).round() as i32, (item.at[1] * ch).round() as i32);
    let (w, h) = (((item.at[2] * cw).round() as usize).clamp(1, canvas.w * 4), ((item.at[3] * ch).round() as usize).clamp(1, canvas.h * 4));
    let c = item.crop;
    let part = [c[0] * pic.w as f32, c[1] * pic.h as f32, (c[2] * pic.w as f32).max(1.0), (c[3] * pic.h as f32).max(1.0)];
    let whole = part[0] == 0.0 && part[1] == 0.0 && (pic.w, pic.h) == (w, h) && c[2] >= 1.0 && c[3] >= 1.0;
    let fitted;
    let src: &[u32] = if whole {
        &pic.px
    } else {
        fitted = scale(&pic.px, pic.w, pic.h, part, w, h);
        &fitted
    };
    let radius = item.round * w.min(h) as f32 * 0.5;
    let (from_x, to_x) = ((-x0).max(0) as usize, (canvas.w as i32 - x0).clamp(0, w as i32) as usize);
    if from_x >= to_x {
        return;
    }
    let alpha = (item.opacity.clamp(0.0, 1.0) * 256.0) as u32;
    let plain = alpha == 256 && radius < 0.5 && !item.key && !item.mirror && matches!(item.kind, Kind::Screen(_) | Kind::Camera(_));
    for y in (-y0).max(0) as usize..(canvas.h as i32 - y0).clamp(0, h as i32) as usize {
        let line = &src[y * w..][..w];
        let start = (y0 + y as i32) as usize * canvas.w + (x0 + from_x as i32) as usize;
        let out = &mut canvas.px[start..start + to_x - from_x];
        if plain {
            out.copy_from_slice(&line[from_x..to_x]);
            continue;
        }
        for (o, x) in out.iter_mut().zip(from_x..to_x) {
            let p = line[if item.mirror { w - 1 - x } else { x }];
            let mut a = (p >> 24) + (p >> 31);
            if item.key {
                // Greener than anything else: gone, softly at the edge.
                let (r, g, b) = ((p >> 16 & 255) as i32, (p >> 8 & 255) as i32, (p & 255) as i32);
                a = a * (256 - ((g - r.max(b) - 24) * 6).clamp(0, 256) as u32) >> 8;
            }
            if radius >= 0.5 {
                let far = |v: usize, n: usize| (radius - (v as f32 + 0.5)).max(v as f32 + 0.5 - (n as f32 - radius)).max(0.0);
                let (dx, dy) = (far(x, w), far(y, h));
                if dx > 0.0 && dy > 0.0 {
                    a = (a as f32 * (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)) as u32;
                }
            }
            a = a * alpha >> 8;
            if a >= 256 {
                *o = p;
            } else if a > 0 {
                *o = mix(*o, p, a) | 0xff00_0000;
            }
        }
    }
}

enum Live {
    Screen(Grab),
    Camera(Camera),
}

/// Frames of a camera through ffmpeg.
struct Camera {
    latest: Arc<Mutex<Option<Arc<Pic>>>>,
    child: Child,
}

const CAMERA: (usize, usize) = (1280, 720);

impl Camera {
    fn start(dev: &str) -> Option<Camera> {
        let (w, h) = CAMERA;
        let fit = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}");
        let mut child = Command::new("ffmpeg")
            .args(["-v", "quiet", "-nostdin", "-f", "v4l2", "-framerate", "30", "-i", dev, "-vf", &fit, "-pix_fmt", "bgr0", "-f", "rawvideo", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let latest: Arc<Mutex<Option<Arc<Pic>>>> = Default::default();
        let to = latest.clone();
        std::thread::spawn(move || {
            let mut raw = vec![0u8; w * h * 4];
            while out.read_exact(&mut raw).is_ok() {
                let px = raw.chunks_exact(4).map(|p| u32::from_le_bytes([p[0], p[1], p[2], 255])).collect();
                *lock(&to) = Some(Arc::new(Pic { w, h, px }));
            }
        });
        Some(Camera { latest, child })
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub fn cameras() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir("/dev").into_iter().flatten().flatten().map(|e| e.path().display().to_string()).filter(|p| p.starts_with("/dev/video")).collect();
    v.sort();
    v
}

/// One of the two sounds.
pub struct Channel {
    pub on: AtomicBool,
    /// Loudness as f32 bits: 1 = as it is.
    pub gain: AtomicU32,
    /// Quiet parts are silenced (a fan, the street).
    pub gate: AtomicBool,
    /// Loudest sample lately, f32 bits.
    pub level: AtomicU32,
    device: &'static str,
}

impl Channel {
    fn new(device: &'static str, on: bool) -> Channel {
        Channel { on: AtomicBool::new(on), gain: AtomicU32::new(1f32.to_bits()), gate: AtomicBool::new(false), level: AtomicU32::new(0), device }
    }
    pub fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

pub struct Shared {
    pub show: Mutex<Show>,
    /// Goes up with every change of `show`.
    pub changed: AtomicU64,
    /// What the window shows, and its number.
    pub view: Mutex<Option<Arc<leafy_render::png::Image>>>,
    pub view_no: AtomicU64,
    /// Width of the picture in the window, pixels.
    pub view_w: AtomicU64,
    /// When the window was last drawn.
    pub seen: Mutex<Instant>,
    /// The computer's sound, then the microphone.
    pub sound: [Channel; 2],
    /// What the outputs film.
    canvas: Mutex<Arc<Pic>>,
    running: AtomicU64,
    listeners: Mutex<Vec<Sender<Arc<Vec<i16>>>>>,
    stop: AtomicBool,
}

impl Shared {
    fn watched(&self) -> bool {
        lock(&self.seen).elapsed() < Duration::from_millis(1500)
    }
    fn needed(&self) -> bool {
        self.running.load(Ordering::Relaxed) > 0 || self.watched()
    }
    pub fn touch(&self) {
        self.changed.fetch_add(1, Ordering::Relaxed);
    }
}

pub struct Engine(pub Arc<Shared>);

impl Engine {
    pub fn start(show: Show) -> Engine {
        let s = Arc::new(Shared {
            canvas: Mutex::new(Arc::new(Pic::new(show.size.0, show.size.1, 0xff00_0000))),
            show: Mutex::new(show),
            changed: AtomicU64::new(1),
            view: Mutex::new(None),
            view_no: AtomicU64::new(0),
            view_w: AtomicU64::new(960),
            seen: Mutex::new(Instant::now()),
            sound: [Channel::new("@DEFAULT_MONITOR@", true), Channel::new("@DEFAULT_SOURCE@", false)],
            running: AtomicU64::new(0),
            listeners: Mutex::new(Vec::new()),
            stop: AtomicBool::new(false),
        });
        let (a, b) = (s.clone(), s.clone());
        std::thread::spawn(move || picture_loop(&a));
        std::thread::spawn(move || sound_loop(&b));
        Engine(s)
    }

    /// The picture as it would be recorded now.
    pub fn still(&self) -> leafy_render::png::Image {
        let show = lock(&self.0.show).clone();
        let canvas = lock(&self.0.canvas).clone();
        if (canvas.w, canvas.h) == show.size { canvas.image() } else { lock(&self.0.view).as_ref().map_or_else(|| canvas.image(), |v| (**v).clone()) }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.0.stop.store(true, Ordering::Relaxed);
    }
}

fn picture_loop(s: &Shared) {
    let mut live: HashMap<String, (Live, Instant)> = HashMap::new();
    // What the last picture was made of.
    let mut made: (u64, (usize, usize), Vec<usize>) = (0, (0, 0), Vec::new());
    let mut shown_at = Instant::now() - Duration::from_secs(1);
    let mut unshown = false;
    while !s.stop.load(Ordering::Relaxed) {
        if !s.needed() {
            // Nobody looks and nothing is recorded: the screen is let go.
            live.clear();
            std::thread::sleep(Duration::from_millis(120));
            continue;
        }
        let began = Instant::now();
        let recording = s.running.load(Ordering::Relaxed) > 0;
        let show = lock(&s.show).clone();
        let fps = if recording { show.fps } else { show.fps.min(20) };
        // Only the window looks: no more pixels than it shows.
        let k = if recording { 1.0 } else { (s.view_w.load(Ordering::Relaxed) as f32 / show.size.0 as f32).min(1.0) };
        let size = (((show.size.0 as f32 * k) as usize).max(16) & !1, ((show.size.1 as f32 * k) as usize).max(16) & !1);
        let fading = show.was.filter(|w| w.1.elapsed() < FADE && w.0 < show.scenes.len());
        let changed = s.changed.load(Ordering::Relaxed);

        let mut parts: Vec<Vec<(Item, Arc<Pic>)>> = Vec::new();
        let mut from: Vec<usize> = Vec::new();
        for n in fading.map(|w| w.0).into_iter().chain([show.now]) {
            let mut list = Vec::new();
            for it in show.scenes.get(n).map_or(&[][..], |sc| &sc.items).iter().filter(|i| i.shown && i.opacity > 0.0) {
                let pic = match &it.kind {
                    Kind::Screen(name) => {
                        let key = format!("s{}{name}", show.cursor);
                        let l = live.entry(key).or_insert_with(|| (Live::Screen(Grab::start(name, show.cursor)), began));
                        l.1 = began;
                        let Live::Screen(g) = &l.0 else { continue };
                        // The whole screen in the size its part is shown in.
                        g.wants((it.at[2] * size.0 as f32 / it.crop[2].max(0.01)).round() as usize, (it.at[3] * size.1 as f32 / it.crop[3].max(0.01)).round() as usize, fps);
                        if g.dead.load(Ordering::Relaxed) && g.born.elapsed() > Duration::from_secs(1) {
                            live.remove(&format!("s{}{name}", show.cursor));
                            continue;
                        }
                        g.latest()
                    }
                    Kind::Camera(dev) => {
                        let key = format!("c{dev}");
                        if !live.contains_key(&key) {
                            let Some(c) = Camera::start(dev) else { continue };
                            live.insert(key.clone(), (Live::Camera(c), began));
                        }
                        let l = live.get_mut(&key).unwrap();
                        l.1 = began;
                        let Live::Camera(c) = &l.0 else { continue };
                        let p = lock(&c.latest).clone();
                        p
                    }
                    Kind::Fill(ink) => Some(Arc::new(Pic::new(2, 2, INKS[ink % INKS.len()]))),
                    other => still_key(other).and_then(|k| show.stills.get(&k).cloned()),
                };
                if let Some(p) = pic {
                    if !matches!(it.kind, Kind::Fill(_)) {
                        from.push(Arc::as_ptr(&p) as usize);
                    }
                    list.push((it.clone(), p));
                }
            }
            parts.push(list);
        }
        live.retain(|_, l| l.1.elapsed() < Duration::from_secs(2));

        if fading.is_some() || made.0 != changed || made.1 != size || made.2 != from {
            made = (changed, size, from);
            let draw = |list: &[(Item, Arc<Pic>)]| {
                let mut c = Pic::new(size.0, size.1, 0xff00_0000);
                for (it, p) in list {
                    lay(&mut c, p, it);
                }
                c
            };
            let mut canvas = draw(parts.last().unwrap());
            if let Some((_, at)) = fading {
                let t = (at.elapsed().as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0);
                let k = ((t * t * (3.0 - 2.0 * t)) * 256.0) as u32;
                let old = draw(&parts[0]);
                for (n, o) in canvas.px.iter_mut().zip(&old.px) {
                    *n = mix(*o, *n, k) | 0xff00_0000;
                }
                made.0 = 0; // once more when it is over
            }
            *lock(&s.canvas) = Arc::new(canvas);
            unshown = true;
        }
        // The window needs fewer.
        if unshown && s.watched() && shown_at.elapsed() >= Duration::from_millis(48) {
            shown_at = Instant::now();
            unshown = false;
            let c = lock(&s.canvas).clone();
            let w = (s.view_w.load(Ordering::Relaxed) as usize).clamp(64, c.w);
            let h = (c.h * w / c.w).max(1);
            let small = Pic { w, h, px: scale(&c.px, c.w, c.h, [0.0, 0.0, c.w as f32, c.h as f32], w, h) };
            *lock(&s.view) = Some(Arc::new(small.image()));
            s.view_no.fetch_add(1, Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_secs_f32(1.0 / fps.max(1) as f32).saturating_sub(began.elapsed()));
    }
}

/// `parec` on one device, its samples in a queue.
struct Ear {
    queue: Arc<Mutex<VecDeque<i16>>>,
    child: Child,
}

impl Ear {
    fn start(device: &str) -> Option<Ear> {
        let mut child = Command::new("parec")
            .args(["--raw", "--format=s16le", "--rate=48000", "--channels=2", "--latency-msec=20", "-n", "LeafyUI", "-d", device])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let queue: Arc<Mutex<VecDeque<i16>>> = Default::default();
        let to = queue.clone();
        std::thread::spawn(move || {
            let mut raw = [0u8; 3840];
            while out.read_exact(&mut raw).is_ok() {
                let mut q = lock(&to);
                q.extend(raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
                // Clocks drift apart: never more than a fifth of a second.
                let over = q.len().saturating_sub(RATE * 2 / 5);
                if over > 0 {
                    q.drain(..over + over % 2);
                }
            }
        });
        Some(Ear { queue, child })
    }
}

impl Drop for Ear {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One channel's part of a block, and what the gate remembers.
#[derive(Default)]
struct Strip {
    ear: Option<Ear>,
    failed: Option<Instant>,
    /// Waits until a little is stored, so it does not stutter.
    primed: bool,
    open: f32,
    quiet: usize,
}

fn mix_channel(block: &mut [f32], raw: &[i16], ch: &Channel, strip: &mut Strip) {
    let gain = ch.gain();
    let peak = raw.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0;
    let gated = ch.gate.load(Ordering::Relaxed);
    // Opens at once, closes 0.4 s after the last loud block.
    strip.quiet = if peak > 0.02 { 0 } else { strip.quiet + 1 };
    let target = if gated && strip.quiet > 40 { 0.0 } else { 1.0 };
    for (o, v) in block.iter_mut().zip(raw) {
        strip.open += (target - strip.open) * if target > strip.open { 0.02 } else { 0.0008 };
        *o += *v as f32 / 32768.0 * gain * strip.open;
    }
    let was = ch.level();
    ch.level.store((peak * gain * strip.open).max(was * 0.94).to_bits(), Ordering::Relaxed);
}

fn sound_loop(s: &Shared) {
    let mut strips: [Strip; 2] = Default::default();
    let mut start = Instant::now();
    let mut done = 0u64;
    let mut raw = vec![0i16; BLOCK * 2];
    let mut calm = 1.0f32;
    while !s.stop.load(Ordering::Relaxed) {
        if !s.needed() {
            strips = Default::default();
            std::thread::sleep(Duration::from_millis(120));
            (start, done) = (Instant::now(), 0);
            continue;
        }
        for (st, ch) in strips.iter_mut().zip(&s.sound) {
            if !ch.on.load(Ordering::Relaxed) {
                st.ear = None;
                st.primed = false;
                ch.level.store(0, Ordering::Relaxed);
            } else if st.ear.is_none() && st.failed.is_none_or(|f| f.elapsed() > Duration::from_secs(5)) {
                st.ear = Ear::start(ch.device);
                st.failed = st.ear.is_none().then(Instant::now);
            } else if st.ear.as_mut().is_some_and(|e| matches!(e.child.try_wait(), Ok(Some(_)))) {
                st.ear = None;
                st.failed = Some(Instant::now());
            }
        }
        let due = (start.elapsed().as_secs_f64() * RATE as f64 / BLOCK as f64) as u64;
        if due > done + 200 {
            // The computer slept.
            (start, done) = (Instant::now(), 0);
            continue;
        }
        while done < due {
            done += 1;
            let mut block = vec![0f32; BLOCK * 2];
            for (st, ch) in strips.iter_mut().zip(&s.sound) {
                let Some(queue) = st.ear.as_ref().map(|e| e.queue.clone()) else { continue };
                let mut q = lock(&queue);
                if !st.primed && q.len() < BLOCK * 2 * 4 {
                    // Nothing plays: silence, and the meter falls.
                    raw.fill(0);
                } else if q.len() < BLOCK * 2 {
                    st.primed = false;
                    raw.fill(0);
                } else {
                    st.primed = true;
                    for (o, v) in raw.iter_mut().zip(q.drain(..BLOCK * 2)) {
                        *o = v;
                    }
                }
                drop(q);
                mix_channel(&mut block, &raw, ch, st);
            }
            // Two loud sounds together: turned down, not torn.
            let peak = block.iter().fold(0f32, |m, v| m.max(v.abs()));
            let want = if peak > 0.97 { 0.97 / peak } else { 1.0 };
            let from = calm;
            calm = if want < calm { want } else { calm + (want - calm) * 0.02 };
            let n = block.len() as f32;
            let out: Vec<i16> = block
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let k = if calm < from { calm } else { from + (calm - from) * i as f32 / n };
                    ((v * k).clamp(-1.0, 1.0) * 32767.0) as i16
                })
                .collect();
            let out = Arc::new(out);
            lock(&s.listeners).retain(|l| l.send(out.clone()).is_ok());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// How ffmpeg is to make the picture small.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    /// Intel and AMD graphics; the flag: the low-power unit.
    Vaapi(bool),
    Nvenc,
    Cpu,
}

const RENDER: &str = "/dev/dri/renderD128";

impl Encoder {
    /// Arguments before the inputs, the filter's end, and the codec.
    pub fn args(self, hevc: bool) -> (Vec<String>, &'static str, Vec<String>) {
        let v = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match self {
            Encoder::Vaapi(low) => {
                let mut c = v(&["-c:v", if hevc { "hevc_vaapi" } else { "h264_vaapi" }]);
                if low {
                    c.extend(v(&["-low_power", "1"]));
                }
                (v(&["-vaapi_device", RENDER]), "format=nv12,hwupload", c)
            }
            Encoder::Nvenc => (Vec::new(), "format=yuv420p", v(&["-c:v", if hevc { "hevc_nvenc" } else { "h264_nvenc" }, "-preset", "p4"])),
            Encoder::Cpu => (Vec::new(), "format=yuv420p", v(&["-c:v", if hevc { "libx265" } else { "libx264" }, "-preset", if hevc { "ultrafast" } else { "veryfast" }])),
        }
    }

    /// Constant quality; lower is better.
    pub fn quality(self, q: u32) -> Vec<String> {
        let q = q.to_string();
        match self {
            Encoder::Vaapi(_) => vec!["-rc_mode".into(), "CQP".into(), "-qp".into(), q],
            Encoder::Nvenc => vec!["-rc".into(), "constqp".into(), "-qp".into(), q],
            Encoder::Cpu => vec!["-crf".into(), q],
        }
    }

    /// The first that really makes a picture on this computer.
    pub fn find() -> Encoder {
        [Encoder::Vaapi(false), Encoder::Vaapi(true), Encoder::Nvenc].into_iter().find(|e| e.works(false)).unwrap_or(Encoder::Cpu)
    }

    pub fn works(self, hevc: bool) -> bool {
        let (pre, filter, codec) = self.args(hevc);
        Command::new("ffmpeg")
            .args(["-v", "quiet", "-nostdin"])
            .args(pre)
            .args(["-f", "lavfi", "-i", "color=s=640x360:r=30", "-vf", filter])
            .args(codec)
            .args(self.quality(26))
            .args(["-frames:v", "4", "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    pub fn name(self) -> &'static str {
        match self {
            Encoder::Vaapi(_) => "Graphics card",
            Encoder::Nvenc => "NVIDIA",
            Encoder::Cpu => "Processor",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Target {
    File(PathBuf),
    /// Address with the key; kilobits a second.
    Stream(String, u32),
    /// Pieces in a folder: as many seconds as may be asked for.
    Replay(PathBuf, u32),
}

/// Seconds of one replay piece.
const PIECE: u32 = 4;

#[derive(Clone, Debug)]
pub struct Making {
    pub size: (usize, usize),
    pub fps: u32,
    pub encoder: Encoder,
    pub hevc: bool,
    pub quality: u32,
}

fn arguments(m: &Making, to: &Target, sound: &Path) -> Vec<String> {
    let hevc = m.hevc && !matches!(to, Target::Stream(..));
    let (pre, filter, codec) = m.encoder.args(hevc);
    let mut a: Vec<String> = ["-y", "-hide_banner", "-loglevel", "warning", "-nostats"].map(String::from).to_vec();
    a.extend(pre);
    let size = format!("{}x{}", m.size.0, m.size.1);
    a.extend(["-f", "rawvideo", "-pix_fmt", "bgr0", "-s", &size, "-framerate", &m.fps.to_string(), "-i", "pipe:0"].map(String::from));
    a.extend(["-f", "s16le", "-ar", "48000", "-ac", "2", "-i"].map(String::from));
    a.push(sound.display().to_string());
    a.extend(["-map", "0:v", "-map", "1:a", "-vf"].map(String::from));
    a.push(format!("scale=in_range=pc:out_range=tv:out_color_matrix=bt709,{filter}"));
    a.extend(codec);
    match to {
        Target::Stream(_, kbit) => {
            let (b, buf) = (format!("{kbit}k"), format!("{}k", kbit * 2));
            if let Encoder::Vaapi(_) = m.encoder {
                a.extend(["-rc_mode", "CBR"].map(String::from));
            }
            a.extend(["-b:v", &b, "-maxrate", &b, "-bufsize", &buf].map(String::from));
        }
        _ => a.extend(m.encoder.quality(m.quality)),
    }
    let every = m.fps * if matches!(to, Target::Replay(..)) { PIECE } else { 2 };
    a.extend(["-g", &every.to_string(), "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"].map(String::from));
    a.extend(["-c:a", "aac", "-b:a", if matches!(to, Target::Stream(..)) { "160k" } else { "192k" }].map(String::from));
    match to {
        Target::File(p) => {
            if p.extension().is_some_and(|e| e == "mp4") {
                // Whole even when the computer goes off in the middle.
                a.extend(["-movflags", "+frag_keyframe+empty_moov+default_base_moof"].map(String::from));
                if hevc {
                    a.extend(["-tag:v", "hvc1"].map(String::from));
                }
            }
            a.push(p.display().to_string());
        }
        Target::Stream(url, _) => a.extend(["-f".into(), if url.starts_with("srt:") { "mpegts" } else { "flv" }.into(), url.clone()]),
        Target::Replay(dir, seconds) => {
            let n = seconds.div_ceil(PIECE) + 2;
            a.extend(["-f", "segment", "-segment_format", "mpegts", "-segment_time", &PIECE.to_string(), "-segment_wrap", &n.to_string(), "-reset_timestamps", "1"].map(String::from));
            a.push(dir.join("%03d.ts").display().to_string());
        }
    }
    a
}

/// Running time that can be stopped for a while.
struct Watch(Mutex<(Duration, Option<Instant>)>);

impl Watch {
    fn time(&self) -> Duration {
        let w = lock(&self.0);
        w.0 + w.1.map_or(Duration::ZERO, |s| s.elapsed())
    }
}

/// One ffmpeg at work.
pub struct Output {
    pub target: Target,
    watch: Arc<Watch>,
    ending: Arc<AtomicBool>,
    /// How it ended; an error is its last words.
    ended: Receiver<Result<(), String>>,
    /// Pictures that had to be sent twice because it did not keep up.
    pub late: Arc<AtomicU64>,
}

impl Output {
    pub fn start(engine: &Engine, m: Making, target: Target) -> std::io::Result<Output> {
        let s = engine.0.clone();
        static NO: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let fifo = dir.join(format!("leafy-record-{}-{}", std::process::id(), NO.fetch_add(1, Ordering::Relaxed)));
        if !Command::new("mkfifo").args(["-m", "600"]).arg(&fifo).status()?.success() {
            return Err(std::io::Error::other("mkfifo"));
        }
        let child = Command::new("ffmpeg").args(arguments(&m, &target, &fifo)).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_file(&fifo);
                return Err(e);
            }
        };
        s.running.fetch_add(1, Ordering::Relaxed);
        s.touch();
        let watch = Arc::new(Watch(Mutex::new((Duration::ZERO, None))));
        let ending = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(false));
        let late = Arc::new(AtomicU64::new(0));
        let (tell, ended) = channel();

        // --- sound
        let (tx, blocks) = channel::<Arc<Vec<i16>>>();
        {
            let (watch, ending, gone, fifo) = (watch.clone(), ending.clone(), gone.clone(), fifo.clone());
            lock(&s.listeners).push(tx);
            std::thread::spawn(move || {
                // Waits here until ffmpeg opens its end.
                let Ok(mut out) = std::fs::OpenOptions::new().write(true).open(&fifo) else { return };
                let mut sent = 0u64;
                while !gone.load(Ordering::Relaxed) {
                    let Ok(b) = blocks.recv_timeout(Duration::from_millis(200)) else {
                        if ending.load(Ordering::Relaxed) { break } else { continue }
                    };
                    // By the clock: blocks from before the start or from a
                    // pause are left out, missing ones are silence.
                    let due = (watch.time().as_secs_f64() * RATE as f64 / BLOCK as f64) as u64;
                    if sent > due + 2 {
                        continue;
                    }
                    let mut bytes = Vec::with_capacity(BLOCK * 4);
                    if due > sent + 25 {
                        bytes.resize((due - sent) as usize * BLOCK * 4, 0u8);
                        sent = due;
                    } else {
                        bytes.extend(b.iter().flat_map(|v| v.to_le_bytes()));
                        sent += 1;
                    }
                    if out.write_all(&bytes).is_err() || ending.load(Ordering::Relaxed) {
                        break;
                    }
                }
            });
        }

        // --- pictures
        {
            let mut pipe = child.stdin.take().unwrap();
            let (s, watch, ending, gone, late) = (s.clone(), watch.clone(), ending.clone(), gone.clone(), late.clone());
            let (w, h) = m.size;
            std::thread::spawn(move || {
                // The first picture in the right size, then the clock starts.
                let since = Instant::now();
                while lock(&s.canvas).w != w && since.elapsed() < Duration::from_secs(3) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(60));
                lock(&watch.0).1.get_or_insert_with(Instant::now);
                let mut sent = 0u64;
                while !ending.load(Ordering::Relaxed) && !gone.load(Ordering::Relaxed) {
                    let due = (watch.time().as_secs_f64() * m.fps as f64) as u64 + 1;
                    if sent >= due {
                        std::thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    late.fetch_add((due - sent - 1).min(1), Ordering::Relaxed);
                    let c = lock(&s.canvas).clone();
                    let fitted;
                    let px = if (c.w, c.h) == (w, h) {
                        &c.px
                    } else {
                        fitted = scale(&c.px, c.w, c.h, [0.0, 0.0, c.w as f32, c.h as f32], w, h);
                        &fitted
                    };
                    // SAFETY: plain numbers seen as their bytes.
                    let bytes = unsafe { std::slice::from_raw_parts(px.as_ptr() as *const u8, px.len() * 4) };
                    if pipe.write_all(bytes).is_err() {
                        break;
                    }
                    sent += 1;
                }
            });
        }

        // --- its end
        let errors = child.stderr.take().unwrap();
        let stopping = ending.clone();
        std::thread::spawn(move || {
            use std::io::BufRead;
            let mut last = String::new();
            for l in std::io::BufReader::new(errors).split(b'\n').map_while(Result::ok) {
                let l = String::from_utf8_lossy(&l).trim().to_string();
                if !l.is_empty() && (last.is_empty() || l.to_lowercase().contains("error") || l.contains("fail")) {
                    last = l;
                }
            }
            let ok = child.wait().is_ok_and(|s| s.success());
            gone.store(true, Ordering::Relaxed);
            // The sound's thread may still wait for the pipe to be opened.
            let _ = std::fs::OpenOptions::new().read(true).custom_flags_nonblock().open(&fifo);
            let _ = std::fs::remove_file(&fifo);
            s.running.fetch_sub(1, Ordering::Relaxed);
            s.touch();
            let _ = tell.send(if ok && stopping.load(Ordering::Relaxed) { Ok(()) } else { Err(last) });
        });
        Ok(Output { target, watch, ending, ended, late })
    }

    pub fn time(&self) -> Duration {
        self.watch.time()
    }

    pub fn paused(&self) -> bool {
        let w = lock(&self.watch.0);
        w.1.is_none() && w.0 > Duration::ZERO
    }

    pub fn pause(&self, on: bool) {
        let mut w = lock(&self.watch.0);
        match (w.1, on) {
            (Some(s), true) => *w = (w.0 + s.elapsed(), None),
            (None, false) if w.0 > Duration::ZERO => w.1 = Some(Instant::now()),
            _ => {}
        }
    }

    pub fn finish(&self) {
        self.ending.store(true, Ordering::Relaxed);
    }

    pub fn finishing(&self) -> bool {
        self.ending.load(Ordering::Relaxed)
    }

    pub fn ended(&self) -> Option<Result<(), String>> {
        self.ended.try_recv().ok()
    }

    pub fn wait(&self, longest: Duration) -> Option<Result<(), String>> {
        self.finish();
        self.ended.recv_timeout(longest).ok()
    }
}

trait NonBlock {
    fn custom_flags_nonblock(&mut self) -> &mut Self;
}

impl NonBlock for std::fs::OpenOptions {
    fn custom_flags_nonblock(&mut self) -> &mut Self {
        use std::os::unix::fs::OpenOptionsExt;
        self.custom_flags(0o4000)
    }
}

/// The last `seconds` of the replay in `dir` as one file.
pub fn save_replay(dir: &Path, seconds: u32, out: &Path) -> Result<(), String> {
    let mut pieces: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "ts"))
        .filter_map(|e| Some((e.metadata().ok().filter(|m| m.len() > 0)?.modified().ok()?, e.path())))
        .collect();
    pieces.sort();
    // The newest is still being written: it counts for less than a piece.
    let keep = (seconds.div_ceil(PIECE) + 1) as usize;
    let pieces = &pieces[pieces.len().saturating_sub(keep)..];
    if pieces.is_empty() {
        return Err("empty".into());
    }
    let list = dir.join("list.txt");
    let text: String = pieces.iter().map(|p| format!("file '{}'\n", p.1.display().to_string().replace('\'', "'\\''"))).collect();
    std::fs::write(&list, text).map_err(|e| e.to_string())?;
    let done = Command::new("ffmpeg")
        .args(["-y", "-v", "error", "-nostdin", "-f", "concat", "-safe", "0", "-i"])
        .arg(&list)
        .args(["-c", "copy", "-bsf:a", "aac_adtstoasc", "-movflags", "+faststart"])
        .arg(out)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if done.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&done.stderr).lines().last().unwrap_or("ffmpeg").to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet_show() -> Show {
        let fill = Item::new(Kind::Fill(3), "red", [0.0, 0.0, 1.0, 1.0]);
        let mut dot = Item::new(Kind::Fill(4), "green", [0.25, 0.25, 0.5, 0.5]);
        dot.round = 1.0;
        Show { scenes: vec![Scene { name: "a".into(), items: vec![fill, dot] }], size: (320, 180), fps: 30, ..Default::default() }
    }

    #[test]
    fn sources_lie_where_they_are_put() {
        let show = quiet_show();
        let mut c = Pic::new(320, 180, 0xff00_0000);
        for it in &show.scenes[0].items {
            let Kind::Fill(i) = it.kind else { panic!() };
            lay(&mut c, &Pic::new(2, 2, INKS[i]), it);
        }
        let at = |x: usize, y: usize| c.px[y * 320 + x];
        assert_eq!((at(5, 5), at(160, 90)), (INKS[3], INKS[4]));
        assert_eq!(at(82, 47), INKS[3], "the round corner shows what is behind");
        // Half over the edge, half seen through.
        let mut it = Item::new(Kind::Fill(1), "", [-0.5, 0.0, 1.0, 1.0]);
        it.opacity = 0.5;
        lay(&mut c, &Pic::new(2, 2, INKS[1]), &it);
        let p = c.px[90 * 320 + 10];
        assert!((p >> 16 & 255).abs_diff(127) < 3, "{p:x}");
        // Green goes, a face stays.
        let mut key = Item::new(Kind::Camera(String::new()), "", [0.0, 0.0, 1.0, 1.0]);
        key.key = true;
        let before = c.px[100];
        lay(&mut c, &Pic::new(4, 4, 0xff10_f020), &key);
        assert_eq!(c.px[100], before);
        lay(&mut c, &Pic::new(4, 4, 0xffe0_b090), &key);
        assert_eq!(c.px[100], 0xffe0_b090);
    }

    #[test]
    fn the_gate_closes_on_quiet_and_opens_on_speech() {
        let ch = Channel::new("", true);
        ch.gate.store(true, Ordering::Relaxed);
        let mut st = Strip { open: 1.0, ..Default::default() };
        let run = |v: i16, st: &mut Strip, n: usize| {
            let mut last = vec![0.0; BLOCK * 2];
            for _ in 0..n {
                last.fill(0.0);
                mix_channel(&mut last, &vec![v; BLOCK * 2], &ch, st);
            }
            last[BLOCK]
        };
        assert!(run(200, &mut st, 100) < 0.0005);
        assert!(run(10_000, &mut st, 3) > 0.29);
    }

    /// Pictures, sound and length of a real recording, and of a replay.
    #[test]
    fn a_recording_is_really_made() {
        if !crate::kit::has("ffmpeg") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("leafy-cast-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("r")).unwrap();
        let engine = Engine::start(quiet_show());
        // No real device is listened to in a test.
        engine.0.sound.iter().for_each(|c| c.on.store(false, Ordering::Relaxed));
        let m = Making { size: (320, 180), fps: 30, encoder: Encoder::Cpu, hevc: false, quality: 30 };
        let file = dir.join("a.mkv");
        let rec = Output::start(&engine, m.clone(), Target::File(file.clone())).unwrap();
        let rep = Output::start(&engine, m, Target::Replay(dir.join("r"), 8)).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        rec.pause(true);
        std::thread::sleep(Duration::from_millis(700));
        assert!(rec.paused());
        rec.pause(false);
        std::thread::sleep(Duration::from_millis(900));
        let took = rec.time().as_secs_f64();
        assert_eq!(rec.wait(Duration::from_secs(20)), Some(Ok(())));
        assert_eq!(rep.wait(Duration::from_secs(20)), Some(Ok(())));
        let lengths = |p: &Path| -> Vec<f64> {
            let o = Command::new("ffprobe").args(["-v", "error", "-count_packets", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"]).arg(p).output().unwrap();
            let n: Vec<f64> = String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim_matches(',').parse().ok()).collect();
            vec![n[0] / 30.0, n[1] * 1024.0 / 48000.0]
        };
        let l = lengths(&file);
        assert!((l[0] - took).abs() < 0.35 && (l[1] - took).abs() < 0.35, "{l:?} for {took}: a pause is left out");
        let clip = dir.join("last.mp4");
        save_replay(&dir.join("r"), 8, &clip).unwrap();
        assert!(lengths(&clip)[0] > 1.5);
        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
