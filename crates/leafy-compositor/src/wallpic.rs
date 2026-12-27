//! The wallpaper picture of one output. A new one is read on a thread while
//! the old one stays (decoding a photo on the render thread froze the whole
//! desktop for a second); a film or a GIF plays through `ffmpeg`, which only
//! works while its frames are taken: covered, it costs nothing.

use crate::WallpaperTexture;
use leafy_core::wallpaper::is_film;
use leafy_render::png::{self, Image};
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Rectangle, Transform};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Largest a film is decoded: it moves, and every frame is uploaded.
const FILM_WIDTH: i32 = 1440;
pub const FILM_FPS: u32 = 24;

type Read1 = Option<(Image, Option<Image>)>;

#[derive(Default)]
pub struct WallPic {
    /// What is shown, by key; no texture when the file cannot be read.
    pub image: Option<(String, Option<WallpaperTexture>)>,
    /// Blurred copy for glass painted in software.
    pub cpu: Option<(String, Image)>,
    size: (i32, i32),
    /// Reading: first a rough picture, then the whole one.
    job: Option<(String, Receiver<(Read1, bool)>)>,
    film: Option<Film>,
}

struct Film {
    key: String,
    child: Child,
    frames: Receiver<Vec<u8>>,
    size: (i32, i32),
    last: Instant,
    shown: u64,
}

impl Drop for Film {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Film {
    fn open(key: &str, path: &Path, w: i32, h: i32) -> Option<Film> {
        // Never bigger than it is: the graphics card stretches it for free.
        let probe = leafy_core::proc::run_capture(
            Command::new("ffprobe").args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0"]).arg(path),
            Duration::from_secs(5),
        )?;
        let mut sides = probe.trim().trim_end_matches(',').split(',').filter_map(|v| v.trim().parse::<i32>().ok());
        let size = film_size((sides.next()?, sides.next()?), (w, h));
        let filter = format!("fps={FILM_FPS},crop='min(iw,ih*{0}/{1})':'min(ih,iw*{1}/{0})',scale={0}:{1}:flags=fast_bilinear", size.0, size.1);
        let mut child = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-threads", "2", "-stream_loop", "-1", "-i"])
            .arg(path)
            .args(["-an", "-sn", "-vf", &filter, "-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let (tx, frames) = sync_channel(1);
        std::thread::spawn(move || loop {
            let mut frame = vec![0; size.0 as usize * size.1 as usize * 4];
            if out.read_exact(&mut frame).is_err() || tx.send(frame).is_err() {
                return;
            }
        });
        Some(Film { key: key.into(), child, frames, size, last: Instant::now(), shown: 0 })
    }
}

/// How big to decode a `film` for a `w` × `h` picture: the part of it that
/// is seen, at most [`FILM_WIDTH`] on its longer side.
fn film_size(film: (i32, i32), (w, h): (i32, i32)) -> (i32, i32) {
    let (fw, fh, w, h) = (film.0.max(2) as f32, film.1.max(2) as f32, w.max(1) as f32, h.max(1) as f32);
    let k = (fw / w).min(fh / h).min(1.0);
    let k = k.min(FILM_WIDTH as f32 / w.max(h));
    let even = |v: f32| ((v * k / 2.0).round() as i32 * 2).max(2);
    (even(w), even(h))
}

fn upload(renderer: &mut GlesRenderer, rgba: &[u8], size: (i32, i32)) -> Option<WallpaperTexture> {
    let opaque = vec![Rectangle::from_size(size.into())];
    WallpaperTexture::from_memory(renderer, rgba, Fourcc::Abgr8888, size, false, 1, Transform::Normal, Some(opaque))
        .map_err(|e| eprintln!("leafyui: wallpaper upload: {e}"))
        .ok()
}

fn read(path: &Path, w: i32, h: i32, glass: bool) -> Read1 {
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    Some(with_glass(png::load_cover(path, w, h)?, w as i32, h as i32, glass))
}

/// With the blurred copy for glass, if there is any.
fn with_glass(img: Image, w: i32, h: i32, glass: bool) -> (Image, Option<Image>) {
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    let backdrop = glass.then(|| {
        let mut b = png::box_blur(&png::resize_cover(&img, (w / 3).max(1), (h / 3).max(1)), 3);
        png::dim(&mut b, 0.42);
        b
    });
    (img, backdrop)
}

impl WallPic {
    /// Bring it up to `want` (a key and its file), `w` × `h`; `glass`: keep a
    /// copy the software painter can read; `play`: a film may move.
    pub fn update(&mut self, renderer: &mut GlesRenderer, want: Option<(String, &Path)>, (w, h): (i32, i32), glass: bool, play: bool) {
        let Some((key, path)) = want else {
            *self = WallPic::default();
            return;
        };
        let missing = glass && self.cpu.is_none() && self.image.as_ref().is_some_and(|(_, t)| t.is_some());
        if missing || self.image.as_ref().is_none_or(|(k, _)| *k != key) {
            let done = match &self.job {
                Some((k, rx)) if *k == key => match rx.try_recv() {
                    Ok(done) => Some(done),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some((None, true)),
                },
                // Nothing to show meanwhile (the first frame): wait for it.
                _ if self.image.is_none() => Some((read(path, w, h, glass), true)),
                _ => {
                    let (tx, rx) = sync_channel(2);
                    let path = path.to_path_buf();
                    std::thread::spawn(move || {
                        if !is_film(&path) {
                            let rough = png::load_tiny(&path, (w.max(4) / 4) as u32, (h.max(4) / 4) as u32);
                            let _ = tx.send((rough.map(|i| with_glass(i, w, h, glass)), false));
                        }
                        let _ = tx.send((read(&path, w, h, glass), true));
                    });
                    self.job = Some((key.clone(), rx));
                    None
                }
            };
            // A rough one that cannot be read says nothing: the whole decides.
            if let Some((done, whole)) = done.filter(|(p, whole)| *whole || p.is_some()) {
                if whole {
                    self.job = None;
                }
                let key = if whole { key.clone() } else { format!("{key}~") };
                self.film = None;
                let (img, cpu) = done.unzip();
                self.cpu = cpu.flatten().map(|b| (key.clone(), b));
                let texture = img.and_then(|i| {
                    self.size = (i.width as i32, i.height as i32);
                    upload(renderer, &i.rgba, self.size)
                });
                self.image = Some((key.clone(), texture));
                leafy_core::mem::trim();
            }
        } else {
            self.job = None;
        }
        if !glass {
            self.cpu = None;
        }
        // A film, once its first picture is up.
        if play && is_film(path) && self.job.is_none() {
            if self.film.as_ref().is_none_or(|f| f.key != key) {
                self.film = Film::open(&key, path, w, h);
            }
            if let Some(f) = &mut self.film {
                if f.last.elapsed() >= Duration::from_millis(1000 / FILM_FPS as u64 - 5) {
                    if let Ok(frame) = f.frames.try_recv() {
                        if let Some(t) = upload(renderer, &frame, f.size) {
                            self.size = f.size;
                            self.image = Some((key, Some(t)));
                            f.shown += 1;
                        }
                        f.last = Instant::now();
                    }
                }
            }
        }
    }

    pub fn texture(&self) -> Option<(&WallpaperTexture, (i32, i32))> {
        self.image.as_ref().and_then(|(_, t)| t.as_ref()).map(|t| (t, self.size))
    }

    /// Being read: look again soon.
    pub fn pending(&self) -> bool {
        self.job.is_some()
    }

    /// Names the very picture shown (a film's changes with every frame).
    pub fn stamp(&self) -> Option<String> {
        let (k, _) = self.image.as_ref()?;
        Some(match &self.film {
            Some(f) => format!("{k}#{}", f.shown),
            None => k.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_is_never_decoded_bigger_than_it_is() {
        assert_eq!(film_size((3840, 2160), (2880, 1920)), (1440, 960));
        assert_eq!(film_size((640, 400), (2880, 1800)), (640, 400));
        // A tall screen sees the middle of a wide film.
        assert_eq!(film_size((1920, 1200), (1320, 1680)), (942, 1200));
    }
}
