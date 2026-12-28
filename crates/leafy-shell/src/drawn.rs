//! Widgets drawn by addons: a program prints shapes, one a line, and the
//! shell paints them in the desktop's colours. Only pictures come in, never
//! code. The language is in `docs/ADDONS.md`.

use leafy_core::addons::Item;
use leafy_core::{theme::Theme, Color};
use leafy_render::{
    png::Image,
    scene::Scene,
    text::{TextEngine, TextQuad},
    Rect,
};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// As many in one picture as are painted.
const MOST: usize = 3000;
/// No faster than this, whatever the program prints.
const FRAME: Duration = Duration::from_millis(16);

#[derive(Clone, Debug, PartialEq)]
enum Paint {
    Role(String, f32),
    Own(Color),
}

#[derive(Clone, Debug)]
enum Shape {
    Rect([f32; 4], f32),
    Circle(f32, f32, f32),
    Line([f32; 4], f32),
    /// Middle, radius, width, from and to in turns, clockwise from the top.
    Ring(f32, f32, f32, f32, f32, f32),
    Text { x: f32, y: f32, px: f32, align: f32, bold: bool, said: String },
    Icon(f32, f32, f32, char),
    Image([f32; 4], f32, Arc<Image>),
}

/// One picture: in a field `size` large, with places to tap.
#[derive(Clone, Debug, Default)]
pub struct Picture {
    size: (f32, f32),
    shapes: Vec<(Shape, usize)>,
    paints: Vec<Paint>,
    taps: Vec<([f32; 4], String)>,
}

/// Pictures read from files, kept while they are used.
type Images = Vec<(PathBuf, Option<std::time::SystemTime>, Option<Arc<Image>>)>;

pub struct Reader {
    dir: Option<PathBuf>,
    images: Images,
    now: Picture,
}

impl Reader {
    pub fn new(dir: Option<PathBuf>, size: (f32, f32)) -> Self {
        Self { dir, images: Vec::new(), now: Picture { size, ..Picture::default() } }
    }

    fn image(&mut self, path: &str) -> Option<Arc<Image>> {
        let path = self.dir.as_deref().unwrap_or(Path::new("/")).join(path);
        let time = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Some(i) = self.images.iter().find(|i| i.0 == path && i.1 == time) {
            return i.2.clone();
        }
        let image = leafy_render::png::load_cover(&path, 512, 512).map(Arc::new);
        self.images.retain(|i| i.0 != path);
        self.images.truncate(15);
        self.images.insert(0, (path, time, image.clone()));
        image
    }

    /// One line of the program. A picture when it is ready (`show`).
    pub fn line(&mut self, line: &str) -> Option<Picture> {
        let mut words = line.split_whitespace();
        let name = words.next()?;
        if name == "show" {
            let size = self.now.size;
            return Some(std::mem::replace(&mut self.now, Picture { size, ..Picture::default() }));
        }
        let args: Vec<&str> = words.collect();
        let n = |i: usize| args.get(i).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).map(|v| v.clamp(-1.0e4, 1.0e4));
        let four = || Some([n(0)?, n(1)?, n(2)?, n(3)?]);
        // The rest of the line after the first `i` arguments, as written.
        let rest = |i: usize| -> &str {
            let mut at = line.trim();
            for _ in 0..=i {
                at = at.split_once(char::is_whitespace).map_or("", |p| p.1.trim_start());
            }
            at
        };
        let shape = match name {
            "color" => {
                let (c, a) = args.first()?.split_once('/').unwrap_or((args.first()?, "100"));
                let a = a.parse::<f32>().unwrap_or(100.0).clamp(0.0, 100.0) / 100.0;
                self.now.paints.push(match Color::from_hex(c).filter(|_| c.starts_with('#')) {
                    Some(c) => Paint::Own(c.with_alpha(c.a as f32 / 255.0 * a)),
                    None => Paint::Role(c.into(), a),
                });
                return None;
            }
            "tap" => {
                if self.now.taps.len() < 200 {
                    self.now.taps.push((four()?, rest(4).into()));
                }
                return None;
            }
            "rect" => Shape::Rect(four()?, n(4).unwrap_or(0.0)),
            "circle" => Shape::Circle(n(0)?, n(1)?, n(2)?),
            "line" => Shape::Line(four()?, n(4).unwrap_or(2.0)),
            "ring" => Shape::Ring(n(0)?, n(1)?, n(2)?, n(3)?, n(4).unwrap_or(0.0), n(5).unwrap_or(1.0)),
            "text" | "bold" => Shape::Text {
                x: n(0)?,
                y: n(1)?,
                px: n(2)?.clamp(1.0, 400.0),
                align: match *args.get(3)? {
                    "left" => 0.0,
                    "right" => 1.0,
                    _ => 0.5,
                },
                bold: name == "bold",
                said: rest(4).chars().filter(|c| !c.is_control()).take(200).collect(),
            },
            "icon" => Shape::Icon(n(0)?, n(1)?, n(2)?, crate::addons::glyph(args.get(3)?)?),
            "image" => {
                let (r, round) = (four()?, n(4)?);
                Shape::Image(r, round, self.image(rest(5))?)
            }
            // A newer shell's: left out.
            _ => return None,
        };
        if self.now.shapes.len() < MOST {
            let paint = self.now.paints.len();
            self.now.shapes.push((shape, paint));
        }
        None
    }

    pub fn read(mut self, said: &str) -> Picture {
        for l in said.lines() {
            if let Some(p) = self.line(l) {
                return p;
            }
        }
        self.now
    }
}

impl Picture {
    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    fn place(&self, r: Rect) -> (f32, f32, f32) {
        let k = (r.w / self.size.0.max(1.0)).min(r.h / self.size.1.max(1.0));
        (k, r.x + (r.w - self.size.0 * k) * 0.5, r.y + (r.h - self.size.1 * k) * 0.5)
    }

    /// A point of `r` in the field.
    pub fn field(&self, r: Rect, x: f32, y: f32) -> (f32, f32) {
        let (k, x0, y0) = self.place(r);
        ((x - x0) / k.max(1.0e-6), (y - y0) / k.max(1.0e-6))
    }

    pub fn tap(&self, x: f32, y: f32) -> Option<&str> {
        self.taps.iter().rev().find(|(r, _)| Rect::new(r[0], r[1], r[2], r[3]).contains(x, y)).map(|t| t.1.as_str())
    }

    pub fn paint(&self, r: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, weight: leafy_core::config::IconWeight) {
        let (k, x0, y0) = self.place(r);
        let area = |b: &[f32; 4]| leafy_render::scene::intersect(Rect::new(x0 + b[0] * k, y0 + b[1] * k, (b[2] * k).max(0.0), (b[3] * k).max(0.0)), r);
        let disc = |scene: &mut Scene, x: f32, y: f32, d: f32, c: Color| {
            let b = Rect::new(x - d * 0.5, y - d * 0.5, d, d);
            // Nothing outside the card.
            if x >= r.x && x <= r.right() && y >= r.y && y <= r.bottom() {
                scene.push_solid(b, d * 0.5, c);
            }
        };
        for (shape, paint) in &self.shapes {
            let c = match paint.checked_sub(1).map(|i| &self.paints[i]) {
                None => theme.roles.on_surface,
                Some(Paint::Own(c)) => *c,
                Some(Paint::Role(name, a)) => role(theme, name).with_alpha(*a),
            };
            match shape {
                Shape::Rect(b, round) => {
                    let b = area(b);
                    scene.push_solid(b, (round * k).clamp(0.0, b.w.min(b.h) * 0.5), c);
                }
                Shape::Circle(x, y, d) => disc(scene, x0 + x * k, y0 + y * k, d * 2.0 * k, c),
                Shape::Line(l, w) => {
                    let w = (w * k).max(0.5);
                    let (a, b) = ((x0 + l[0] * k, y0 + l[1] * k), (x0 + l[2] * k, y0 + l[3] * k));
                    let n = ((b.0 - a.0).hypot(b.1 - a.1) / (w * 0.15).max(0.5)).ceil().clamp(1.0, 400.0) as usize;
                    for i in 0..=n {
                        let t = i as f32 / n as f32;
                        disc(scene, a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, w, c);
                    }
                }
                Shape::Ring(x, y, rad, w, from, to) => {
                    let (rad, w) = (rad * k, (w * k).max(0.5));
                    let n = ((to - from).abs().min(1.0) * std::f32::consts::TAU * rad / (w * 0.15).max(0.5)).ceil().clamp(1.0, 600.0) as usize;
                    for i in 0..=n {
                        let a = (from + (to - from) * i as f32 / n as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                        disc(scene, x0 + x * k + a.cos() * rad, y0 + y * k + a.sin() * rad, w, c);
                    }
                }
                Shape::Text { x, y, px, align, bold, said } => {
                    let (font, px) = (if *bold { crate::fonts::BOLD } else { crate::fonts::MEDIUM }, px * k);
                    let at = x0 + x * k - text.measure(said, font, px) * align;
                    quads.clear();
                    text.layout(said, font, px, at, y0 + y * k + px * 0.36, c, quads);
                    scene.push_text(quads, Some(r));
                }
                Shape::Icon(x, y, d, ch) => {
                    let d = d * k;
                    crate::iconfont::draw(scene, text, Rect::new(x0 + x * k - d * 0.5, y0 + y * k - d * 0.5, d, d), *ch, weight, c);
                }
                Shape::Image(b, round, image) => {
                    let b = area(b);
                    if b.w > 0.0 && b.h > 0.0 {
                        let _ = scene.push_image(b, (round * k).clamp(0.0, b.w.min(b.h) * 0.5), image.clone());
                    }
                }
            }
        }
    }
}

fn role(theme: &Theme, name: &str) -> Color {
    let c = &theme.roles;
    match name {
        "primary" => c.primary,
        "on_primary" => c.on_primary,
        "primary_container" => c.primary_container,
        "on_primary_container" => c.on_primary_container,
        "secondary" => c.secondary,
        "on_secondary" => c.on_secondary,
        "secondary_container" => c.secondary_container,
        "on_secondary_container" => c.on_secondary_container,
        "tertiary" => c.tertiary,
        "on_tertiary" => c.on_tertiary,
        "tertiary_container" => c.tertiary_container,
        "on_tertiary_container" => c.on_tertiary_container,
        "error" => c.error,
        "card" => c.container_high,
        "muted" => c.on_surface_variant,
        _ => c.on_surface,
    }
}

// ---- a program that keeps running ------------------------------------------

#[derive(Default)]
struct Shared {
    picture: Arc<Picture>,
    /// Goes up with every picture.
    count: u64,
    last: Option<Instant>,
}

/// `live = true`: it prints a picture whenever it likes and reads taps.
pub struct Program {
    /// (Taken only when it is over.)
    child: Option<Child>,
    input: Option<ChildStdin>,
    size: (f32, f32),
    shared: Arc<Mutex<Shared>>,
    /// It is in sight. Out of it nobody reads, so it stops at its next word.
    seen: Arc<AtomicBool>,
    pub wanted: Instant,
}

impl Program {
    pub fn start(item: &Item, size: (f32, f32)) -> Option<Self> {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new("sh");
        c.args(["-c", &item.run]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        // A group of its own: what it starts goes with it.
        c.process_group(0).env("LEAFY_W", size.0.to_string()).env("LEAFY_H", size.1.to_string());
        if let Some(d) = &item.dir {
            c.current_dir(d);
        }
        let mut child = c.spawn().ok()?;
        let (out, input) = (child.stdout.take()?, child.stdin.take());
        if let Some(i) = &input {
            // An answer nobody reads must not hold the desktop.
            use std::os::fd::AsRawFd;
            // SAFETY: a flag on a descriptor we own.
            unsafe { libc::fcntl(i.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        }
        let (shared, seen) = (Arc::new(Mutex::new(Shared::default())), Arc::new(AtomicBool::new(true)));
        let (to, on, mut reader) = (shared.clone(), seen.clone(), Reader::new(item.dir.clone(), size));
        std::thread::Builder::new()
            .name("leafy-widget".into())
            .spawn(move || {
                let mut out = std::io::BufReader::new(out);
                let mut line = Vec::new();
                loop {
                    line.clear();
                    // (A line without an end is no reason to fill the memory.)
                    match out.by_ref().take(4096).read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => return,
                        _ => {}
                    }
                    let text = String::from_utf8_lossy(&line);
                    let mut f = text.split_whitespace();
                    if let (Some("size"), Some(Ok(w)), Some(Ok(h))) = (f.next(), f.next().map(str::parse::<f32>), f.next().map(str::parse::<f32>)) {
                        reader.now.size = (w.clamp(1.0, 1.0e4), h.clamp(1.0, 1.0e4));
                        continue;
                    }
                    let Some(p) = reader.line(&text) else { continue };
                    let wait = {
                        let mut s = to.lock().unwrap_or_else(|e| e.into_inner());
                        let wait = s.last.map_or(Duration::ZERO, |t| FRAME.saturating_sub(t.elapsed()));
                        (s.picture, s.last) = (Arc::new(p), Some(Instant::now()));
                        s.count += 1;
                        wait
                    };
                    std::thread::sleep(wait);
                    while !on.load(Ordering::Relaxed) {
                        if Arc::strong_count(&on) == 1 {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
            })
            .ok()?;
        Some(Self { child: Some(child), input, size, shared, seen, wanted: Instant::now() })
    }

    pub fn see(&self, on: bool) {
        self.seen.store(on, Ordering::Relaxed);
    }

    pub fn picture(&self) -> (Arc<Picture>, u64) {
        let s = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        (s.picture.clone(), s.count)
    }

    /// It has just moved: look at it often.
    pub fn is_lively(&self) -> bool {
        self.seen.load(Ordering::Relaxed) && self.shared.lock().unwrap_or_else(|e| e.into_inner()).last.is_some_and(|t| t.elapsed() < Duration::from_millis(700))
    }

    fn say(&mut self, line: &str) {
        if let Some(i) = &mut self.input {
            let _ = i.write_all(line.as_bytes());
        }
    }

    pub fn tap(&mut self, x: f32, y: f32) {
        self.say(&format!("tap {x:.0} {y:.0}\n"));
    }

    pub fn resize(&mut self, size: (f32, f32)) {
        if self.size != size {
            self.size = size;
            self.say(&format!("size {} {}\n", size.0, size.1));
        }
    }

    pub fn is_over(&mut self) -> bool {
        !matches!(self.child.as_mut().map(|c| c.try_wait()), Some(Ok(None)))
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if !self.is_over() {
            // SAFETY: the group we made for it, and it still runs.
            unsafe { libc::kill(-(self.child.as_ref().map_or(0, |c| c.id()) as i32), libc::SIGTERM) };
        }
        self.input = None;
        let Some(mut child) = self.child.take() else { return };
        // One that does not listen has half a second.
        std::thread::spawn(move || {
            for _ in 0..10 {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // SAFETY: as above.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(run: &str) -> Item {
        Item { run: run.into(), live: true, ..leafy_core::addons::parse("a", "[addon]\nname = \"A\"\n[widget.x]\nrun = \"x\"\n", None).unwrap().widgets[0].clone() }
    }

    #[test]
    fn lines_become_a_picture_and_nonsense_is_left_out() {
        let p = Reader::new(None, (100.0, 50.0)).read(
            "color primary/50\nrect 0 0 100 50 8\ncolor #ff0000\ncircle 50 25 10\ntext 50 25 12 center  Two words \nicon 5 5 10 sun\nicon 5 5 10 nothing\n\
             circle 1 nan 3\nwhat 1 2\ntap 0 0 20 20 echo a  b\nring 50 25 20 4 0 0.5\nshow\ncircle 1 1 1",
        );
        assert_eq!(p.shapes.len(), 5);
        assert_eq!((p.tap(10.0, 10.0), p.tap(30.0, 10.0)), (Some("echo a  b"), None));
        assert!(matches!(&p.shapes[2].0, Shape::Text { said, .. } if said == "Two words"));
        // Shown twice as large, and in the middle of what is left.
        assert_eq!(p.field(Rect::new(10.0, 0.0, 200.0, 200.0), 110.0, 100.0), (50.0, 25.0));
    }

    #[test]
    fn a_live_one_hears_taps_and_goes_when_dropped() {
        let mut p = Program::start(&item("while read a x y; do echo \"circle $x $y 5\"; echo show; done"), (100.0, 100.0)).unwrap();
        p.tap(30.0, 40.0);
        let start = Instant::now();
        while p.picture().1 == 0 && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let (pic, n) = p.picture();
        assert!(n == 1 && matches!(pic.shapes[0].0, Shape::Circle(30.0, 40.0, 5.0)));
        assert!(!p.is_over());
        let id = p.child.as_ref().unwrap().id();
        drop(p);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!Path::new(&format!("/proc/{id}/cwd")).exists() || std::fs::read_to_string(format!("/proc/{id}/stat")).is_ok_and(|s| s.contains(") Z")));
    }
}
