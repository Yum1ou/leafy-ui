//! How loud what is playing is, in eight bands: the bar's four strokes, the
//! wallpaper effects and its pulse. Our own player's songs are read once from
//! the file ([`Song`]): it may play straight to a card, where nobody can
//! listen in. For everything else `parec` listens to the output's monitor at
//! 11 kHz. Only while somebody asks ([`levels`]); it stops three seconds
//! after the last question.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const RATE: f32 = 11025.0;
/// Samples looked at together (23 ms).
const BLOCK: usize = 256;
/// The bands' middle frequencies.
const BANDS: [f32; 8] = [60.0, 120.0, 240.0, 480.0, 950.0, 1800.0, 3000.0, 4600.0];

static NOW: Mutex<([f32; 8], Option<Instant>, Option<Instant>)> = Mutex::new(([0.0; 8], None, None));
static RUNNING: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);

/// The bands now, 0..1, low to high; `None` when nothing can listen.
pub fn levels() -> Option<[f32; 8]> {
    // LEAFY_FAKE_AUDIO=1: a made-up song, to look at the effects in silence.
    static FAKE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *FAKE.get_or_init(|| std::env::var_os("LEAFY_FAKE_AUDIO").is_some()) {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        let t = START.get_or_init(Instant::now).elapsed().as_secs_f32();
        let kick = (-(t * 2.0).fract() * 4.0).exp();
        return Some(std::array::from_fn(|i| {
            let x = i as f32;
            (kick * (1.0 - x * 0.12) * 0.8 + 0.3 * (0.5 + 0.5 * (t * (1.7 + x * 0.6) + x * 1.9).sin())).clamp(0.0, 1.0)
        }));
    }
    if cfg!(test) || std::env::var_os("LEAFY_NO_AUDIO").is_some() || FAILED.load(Ordering::Relaxed) {
        return None;
    }
    let (now, heard) = {
        let mut n = NOW.lock().ok()?;
        n.1 = Some(Instant::now());
        (n.0, n.2)
    };
    // `parec` that ended by itself (the sound server is away) is asked again
    // now and then, not at every frame.
    static ENDED: Mutex<Option<Instant>> = Mutex::new(None);
    let resting = ENDED.lock().is_ok_and(|e| e.is_some_and(|t| t.elapsed() < Duration::from_secs(5)));
    if !resting && !RUNNING.swap(true, Ordering::AcqRel) {
        let started = std::thread::Builder::new().name("leafy-audio".into()).spawn(|| {
            let mut song = None;
            while wanted() {
                if let Some((path, at)) = crate::mpv::playing() {
                    follow(&mut song, path, at);
                } else if listen().is_none() {
                    FAILED.store(true, Ordering::Relaxed);
                    break;
                } else if crate::mpv::playing().is_none() {
                    break;
                }
            }
            if wanted() {
                if let Ok(mut e) = ENDED.lock() {
                    *e = Some(Instant::now());
                }
            }
            if let Ok(mut n) = NOW.lock() {
                n.0 = [0.0; 8];
                n.2 = None;
            }
            RUNNING.store(false, Ordering::Release);
        });
        if started.is_err() {
            RUNNING.store(false, Ordering::Release);
        }
    }
    // The monitor of a sink that fell asleep sends nothing at all.
    Some(if heard.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) { now } else { [0.0; 8] })
}

/// The beat: the two lowest bands.
pub fn bass(levels: &[f32; 8]) -> f32 {
    levels[0].max(levels[1])
}

fn wanted() -> bool {
    NOW.lock().is_ok_and(|n| n.1.is_some_and(|t| t.elapsed() < Duration::from_secs(3)))
}

fn listen() -> Option<()> {
    let mut cmd = std::process::Command::new("parec");
    cmd.args(["-d", "@DEFAULT_MONITOR@", "--raw", "--format=s16le", "--rate=11025", "--channels=1", "--latency-msec=30", "--client-name=LeafyUI"]);
    crate::proc::die_with_parent(&mut cmd);
    let mut child = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    // Reading blocks while nothing plays, so somebody else has to notice
    // that nobody listens any more.
    let child = std::sync::Arc::new(Mutex::new(child));
    let guard = child.clone();
    std::thread::spawn(move || {
        // Or our player started: that is read from the file.
        while wanted() && RUNNING.load(Ordering::Acquire) && crate::mpv::playing().is_none() {
            std::thread::sleep(Duration::from_millis(500));
        }
        if let Ok(mut c) = guard.lock() {
            let _ = c.kill();
        }
    });
    let mut show = Show::default();
    while let Some(bands) = block(&mut out) {
        let shown = show.next(bands);
        if let Ok(mut n) = NOW.lock() {
            n.0 = shown;
            n.2 = Some(Instant::now());
        }
    }
    let _ = child.lock().ok().and_then(|mut c| {
        let _ = c.kill();
        c.wait().ok()
    });
    Some(())
}

/// The next block of 16-bit samples, taken apart.
fn block(from: &mut impl Read) -> Option<[f32; 8]> {
    let mut raw = [0u8; BLOCK * 2];
    from.read_exact(&mut raw).ok()?;
    let mut x = [0.0f32; BLOCK];
    for (v, b) in x.iter_mut().zip(raw.chunks_exact(2)) {
        *v = i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0;
    }
    Some(analyse(&x))
}

/// Bands as they are shown: up fast, down slowly, by the song's own loudness.
struct Show {
    shown: [f32; 8],
    peak: f32,
}

impl Default for Show {
    fn default() -> Self {
        Show { shown: [0.0; 8], peak: 0.05 }
    }
}

impl Show {
    fn next(&mut self, bands: [f32; 8]) -> [f32; 8] {
        let top = bands.iter().copied().fold(0.0, f32::max);
        // Quiet music still fills the strokes; silence does not.
        self.peak = (self.peak * 0.997).max(top).max(0.02);
        for (s, b) in self.shown.iter_mut().zip(bands) {
            let to = (b / self.peak).clamp(0.0, 1.0).powf(0.7);
            *s += (to - *s) * if to > *s { 0.6 } else { 0.18 };
        }
        self.shown
    }
}

/// A whole song's bands, 43 times a second: 100 kB for five minutes. `ffmpeg`
/// goes through the file once, in under a second, and is gone.
struct Song {
    path: std::path::PathBuf,
    bands: std::sync::Arc<Mutex<Vec<[u8; 8]>>>,
}

/// Longer than this (a mix, an audiobook) is not read to the end.
const LONGEST: usize = 3 * 3600 * 43;

impl Song {
    fn read(path: std::path::PathBuf) -> Song {
        let bands = std::sync::Arc::new(Mutex::new(Vec::new()));
        let (to, file) = (std::sync::Arc::downgrade(&bands), path.clone());
        let work = move || -> Option<()> {
            let mut cmd = std::process::Command::new("ffmpeg");
            cmd.args(["-nostdin", "-v", "quiet", "-threads", "1", "-i"]).arg(&file).args(["-map", "0:a:0", "-ac", "1", "-ar", "11025", "-f", "s16le", "-"]);
            crate::proc::die_with_parent(&mut cmd);
            let mut child = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
            let mut out = std::io::BufReader::with_capacity(32 * 1024, child.stdout.take()?);
            let mut show = Show::default();
            let mut n = 0;
            while n < LONGEST {
                let Some(b) = block(&mut out) else { break };
                let b = show.next(b).map(|v| (v * 255.0) as u8);
                // Another song by now: nobody holds this one's bands.
                let Some(to) = to.upgrade() else { break };
                to.lock().ok()?.push(b);
                n += 1;
            }
            let _ = child.kill();
            let _ = child.wait();
            Some(())
        };
        let _ = std::thread::Builder::new().name("leafy-bands".into()).spawn(work);
        Song { path, bands }
    }

    fn at(&self, seconds: f64) -> Option<[f32; 8]> {
        let bands = self.bands.lock().ok()?;
        bands.get((seconds * RATE as f64 / BLOCK as f64) as usize).map(|b| b.map(|v| v as f32 / 255.0))
    }
}

/// Show our player's song from where it is, until it pauses, or nobody looks.
fn follow(song: &mut Option<Song>, path: std::path::PathBuf, at: f64) {
    if song.as_ref().is_none_or(|s| s.path != path) {
        *song = Some(Song::read(path));
    }
    let Some(song) = song else { return };
    let (mut from, mut asked) = (at, Instant::now());
    while wanted() {
        if asked.elapsed() >= Duration::from_millis(700) {
            // Seeked, paused, the next song: the player's word counts.
            let Some((path, at)) = crate::mpv::playing().filter(|p| p.0 == song.path) else { return };
            debug_assert_eq!(path, song.path);
            (from, asked) = (at, Instant::now());
        }
        if let Some(b) = song.at(from + asked.elapsed().as_secs_f64()) {
            if let Ok(mut n) = NOW.lock() {
                n.0 = b;
                n.2 = Some(Instant::now());
            }
        }
        std::thread::sleep(Duration::from_millis(23));
    }
}

/// Goertzel at each band's middle, windowed; high bands lifted, as music
/// falls off there.
fn analyse(x: &[f32; BLOCK]) -> [f32; 8] {
    static WINDOW: std::sync::OnceLock<[f32; BLOCK]> = std::sync::OnceLock::new();
    let window = WINDOW.get_or_init(|| std::array::from_fn(|n| 0.5 - 0.5 * (std::f32::consts::TAU * n as f32 / BLOCK as f32).cos()));
    let mut out = [0.0; 8];
    for (i, (o, f)) in out.iter_mut().zip(BANDS).enumerate() {
        let k = 2.0 * (std::f32::consts::TAU * f / RATE).cos();
        let (mut a, mut b) = (0.0f32, 0.0f32);
        for (v, w) in x.iter().zip(window) {
            let s = v * w + k * a - b;
            b = a;
            a = s;
        }
        *o = (a * a + b * b - k * a * b).max(0.0).sqrt() * 4.0 / BLOCK as f32 * (1.0 + i as f32 * 0.35);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lights_its_own_band() {
        for (i, f) in BANDS.iter().enumerate().skip(1) {
            let mut x = [0.0; BLOCK];
            for (n, v) in x.iter_mut().enumerate() {
                *v = (std::f32::consts::TAU * f * n as f32 / RATE).sin() * 0.5;
            }
            let b = analyse(&x);
            let top = b.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
            assert_eq!(top, i, "{f} Hz: {b:?}");
        }
        assert!(analyse(&[0.0; BLOCK]).iter().all(|v| *v < 1e-6));
    }
}
