//! The screen's system side: the backlight, the accelerometer that turns
//! the picture, and the display modes the compositor found.
//!
//! Brightness follows Android's slider: the position is a perceptual value
//! (`BrightnessUtils`' HLG curve), the backlight gets the linear level.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use leafy_core::output::{orientation_calc, Accelerometer, Orientation, Rotation};

// ---- brightness ---------------------------------------------------------

/// Android `BrightnessUtils` (HLG) constants.
const R: f32 = 0.5;
const A: f32 = 0.178_832_77;
const B: f32 = 0.284_668_92;
const C: f32 = 0.559_910_7;

/// Slider position (0..1) → linear backlight level (0..1).
pub fn gamma_to_linear(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    let ret = if v <= R { (v / R).powi(2) } else { ((v - C) / A).exp() + B };
    (ret / 12.0).clamp(0.0, 1.0)
}

/// Linear backlight level (0..1) → slider position (0..1).
pub fn linear_to_gamma(l: f32) -> f32 {
    let n = l.clamp(0.0, 1.0) * 12.0;
    let ret = if n <= 1.0 { R * n.sqrt() } else { A * (n - B).ln() + C };
    ret.clamp(0.0, 1.0)
}

#[derive(Clone, Debug)]
pub struct Backlight {
    pub dir: PathBuf,
    pub max: u32,
}

impl Backlight {
    /// systemd's preference: firmware, then platform, then raw interfaces.
    pub fn find() -> Option<Self> {
        Self::find_in(std::path::Path::new("/sys/class/backlight"))
    }

    pub fn find_in(root: &std::path::Path) -> Option<Self> {
        let rank = |d: &PathBuf| match std::fs::read_to_string(d.join("type")).unwrap_or_default().trim() {
            "firmware" => 0,
            "platform" => 1,
            _ => 2,
        };
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
        dirs.sort_by_key(|d| (rank(d), d.clone()));
        dirs.into_iter().find_map(|dir| {
            let max = std::fs::read_to_string(dir.join("max_brightness")).ok()?.trim().parse::<u32>().ok()?;
            (max > 0).then_some(Backlight { dir, max })
        })
    }

    /// Linear level 0..1.
    pub fn get(&self) -> Option<f32> {
        let v = std::fs::read_to_string(self.dir.join("brightness")).ok()?.trim().parse::<u32>().ok()?;
        Some(v as f32 / self.max as f32)
    }

    /// Write a linear level; `false` when the file is not writable (the
    /// caller falls back to `brightnessctl`).
    pub fn set(&self, level: f32) -> bool {
        let raw = (level.clamp(0.0, 1.0) * self.max as f32).round() as u32;
        std::fs::write(self.dir.join("brightness"), raw.to_string()).is_ok()
    }
}

/// Slider position in permille; `u32::MAX` = not read yet.
static BRIGHT: AtomicU32 = AtomicU32::new(u32::MAX);

fn backlight() -> Option<&'static Backlight> {
    static CELL: std::sync::OnceLock<Option<Backlight>> = std::sync::OnceLock::new();
    CELL.get_or_init(|| if cfg!(test) { None } else { Backlight::find() }).as_ref()
}

/// The brightness slider position 0..1 (read from the backlight once, then
/// kept as set).
pub fn brightness() -> f32 {
    let cached = BRIGHT.load(Ordering::Relaxed);
    if cached != u32::MAX {
        return cached as f32 / 1000.0;
    }
    let v = backlight().and_then(|b| b.get()).map(linear_to_gamma).unwrap_or(0.6);
    BRIGHT.store((v * 1000.0).round() as u32, Ordering::Relaxed);
    v
}

pub fn has_backlight() -> bool {
    backlight().is_some()
}

/// Set the slider position. `Some(command)` when the backlight file is not
/// writable and `brightnessctl` has to do it.
pub fn set_brightness(position: f32) -> Option<String> {
    let position = position.clamp(0.0, 1.0);
    BRIGHT.store((position * 1000.0).round() as u32, Ordering::Relaxed);
    // Never fully black: 1 % of the linear range is the floor.
    let level = gamma_to_linear(position).max(0.01);
    match backlight() {
        Some(b) if b.set(level) => None,
        _ => Some(format!("brightnessctl set {}% -q", (level * 100.0).round().max(1.0) as u32)),
    }
}

static PENDING: Mutex<Option<String>> = Mutex::new(None);

/// Set the brightness from a place that cannot run a command (settings):
/// a `brightnessctl` fallback waits for `take_command`.
pub fn queue_brightness(position: f32) {
    if let Some(cmd) = set_brightness(position) {
        if let Ok(mut p) = PENDING.lock() {
            *p = Some(cmd);
        }
    }
}

pub fn take_command() -> Option<String> {
    PENDING.lock().ok()?.take()
}

/// Write a raw linear level without touching the slider (screen off/on).
pub fn set_backlight_level(level: f32) -> bool {
    backlight().is_some_and(|b| b.set(level))
}

pub fn backlight_level() -> Option<f32> {
    backlight().and_then(|b| b.get())
}

// ---- display modes --------------------------------------------------------

static MODES: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Modes of the primary output, "WIDTHxHEIGHT@HZ", best first (the
/// compositor fills this in when it opens the connector).
pub fn set_modes(modes: Vec<String>) {
    // The settings are a window of their own, in another process.
    let _ = std::fs::write(modes_file(), modes.join("\n"));
    if let Ok(mut m) = MODES.lock() {
        *m = modes;
    }
}

fn modes_file() -> std::path::PathBuf {
    leafy_core::paths::runtime_dir().join("leafyui-modes")
}

pub fn modes() -> Vec<String> {
    let Ok(mut m) = MODES.lock() else { return Vec::new() };
    if m.is_empty() && !cfg!(test) {
        let text = std::fs::read_to_string(modes_file()).unwrap_or_default();
        *m = text.lines().filter(|l| l.contains('x')).map(str::to_string).collect();
    }
    m.clone()
}

/// "2736x1824@60" → "2736 × 1824 · 60 Hz".
pub fn mode_label(mode: &str) -> String {
    match mode.split_once('@') {
        Some((size, hz)) => format!("{} · {hz} Hz", size.replace('x', " × ")),
        None => mode.replace('x', " × "),
    }
}

// ---- auto-rotate ------------------------------------------------------------

/// How often the accelerometer is read, and how many equal readings in a
/// row count (≈ Android's settle time before it turns the screen).
pub const ROTATE_POLL: Duration = Duration::from_millis(250);
pub const ROTATE_SETTLE: u32 = 2;
/// The floating rotate button stays this long (SystemUI rotation suggestion).
pub const SUGGESTION_TIMEOUT: Duration = Duration::from_secs(5);
/// Floating rotation button: 40dp, 20dp from the edges.
pub const SUGGESTION_DP: f32 = 40.0;
pub const SUGGESTION_MARGIN_DP: f32 = 20.0;

struct Worker {
    rx: Receiver<Orientation>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct AutoRotate {
    worker: Option<Worker>,
    /// Last orientation the sensor settled on.
    pub orientation: Option<Orientation>,
    /// Rotation locked and the device turned: offer this rotation.
    pub suggestion: Option<(Rotation, Instant)>,
    /// When the picture last turned (the shell fades it in).
    pub rotated_at: Option<Instant>,
}

impl std::fmt::Debug for AutoRotate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutoRotate").field("running", &self.worker.is_some()).field("orientation", &self.orientation).finish()
    }
}

impl AutoRotate {
    /// Start or stop the sensor thread. Unit tests never read the real
    /// sensor (it would turn the shell under them).
    pub fn sync(&mut self, wanted: bool) {
        if wanted && self.worker.is_none() && !cfg!(test) {
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = std::sync::mpsc::channel();
            let flag = stop.clone();
            let spawned = std::thread::Builder::new().name("leafy-rotate".into()).spawn(move || {
                let Some(accel) = Accelerometer::find() else { return };
                let mut prev = None;
                let mut candidate = None;
                let mut count = 0u32;
                let mut sent = None;
                while !flag.load(Ordering::Relaxed) {
                    if let Some((x, y, z)) = accel.read() {
                        let o = orientation_calc(prev, x, y, z);
                        prev = o;
                        if o == candidate {
                            count += 1;
                        } else {
                            candidate = o;
                            count = 1;
                        }
                        if count >= ROTATE_SETTLE && o.is_some() && o != sent {
                            sent = o;
                            if tx.send(o.unwrap()).is_err() {
                                break;
                            }
                        }
                    }
                    std::thread::sleep(ROTATE_POLL);
                }
            });
            if spawned.is_ok() {
                self.worker = Some(Worker { rx, stop });
            }
        } else if !wanted {
            if let Some(w) = self.worker.take() {
                w.stop.store(true, Ordering::Relaxed);
            }
            self.orientation = None;
            self.suggestion = None;
        }
    }

    /// The newest settled orientation, when it changed.
    pub fn poll(&mut self) -> Option<Orientation> {
        let w = self.worker.as_ref()?;
        let mut last = None;
        loop {
            match w.rx.try_recv() {
                Ok(o) => last = Some(o),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    // No accelerometer: the thread ended.
                    break;
                }
            }
        }
        if let Some(o) = last {
            self.orientation = Some(o);
        }
        last
    }

    /// Feed a settled orientation (from `poll`, or a test).
    pub fn on_orientation(&mut self, o: Orientation, auto: bool, offer: bool, current: Rotation, now: Instant) -> Option<Rotation> {
        self.orientation = Some(o);
        let rot = o.rotation();
        if auto {
            self.suggestion = None;
            return (rot != current).then(|| {
                self.rotated_at = Some(now);
                rot
            });
        }
        self.suggestion = (offer && rot != current).then_some((rot, now));
        None
    }

    pub fn suggestion_visible(&self, now: Instant) -> Option<Rotation> {
        self.suggestion.filter(|(_, at)| now.saturating_duration_since(*at) < SUGGESTION_TIMEOUT).map(|(r, _)| r)
    }

    pub fn is_moving(&self, now: Instant) -> bool {
        self.rotated_at.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(400))
            || self.suggestion.is_some_and(|(_, at)| now.saturating_duration_since(at) < SUGGESTION_TIMEOUT + Duration::from_millis(300))
    }
}

/// The floating rotate button, bottom right like SystemUI's.
pub fn suggestion_rect(screen: leafy_render::Rect, scale: f32) -> leafy_render::Rect {
    let d = SUGGESTION_DP * scale;
    let m = SUGGESTION_MARGIN_DP * scale;
    leafy_render::Rect::new(screen.right() - m - d, screen.bottom() - m - d - crate::tablet::nav_height(scale) * 0.5, d, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brightness_slider_follows_android_hlg() {
        assert_eq!(gamma_to_linear(0.0), 0.0);
        assert!((gamma_to_linear(1.0) - 1.0).abs() < 0.01);
        // Half the slider is a twelfth of the light, as on Android.
        assert!((gamma_to_linear(0.5) - 1.0 / 12.0).abs() < 1e-4);
        for p in [0.1, 0.3, 0.5, 0.7, 0.9] {
            assert!((linear_to_gamma(gamma_to_linear(p)) - p).abs() < 1e-3, "{p}");
        }
    }

    #[test]
    fn the_backlight_is_found_and_written() {
        let root = std::env::temp_dir().join(format!("leafy-bl-{}", std::process::id()));
        let dev = root.join("intel_backlight");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("max_brightness"), "96000").unwrap();
        std::fs::write(dev.join("brightness"), "48000").unwrap();
        std::fs::write(dev.join("type"), "raw").unwrap();
        let b = Backlight::find_in(&root).unwrap();
        assert_eq!(b.get(), Some(0.5));
        assert!(b.set(0.25));
        assert_eq!(std::fs::read_to_string(dev.join("brightness")).unwrap(), "24000");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn locked_rotation_offers_a_button_and_auto_rotate_turns() {
        let now = Instant::now();
        let mut a = AutoRotate::default();
        assert_eq!(a.on_orientation(Orientation::LeftUp, true, true, Rotation::Normal, now), Some(Rotation::R90));
        assert!(a.suggestion.is_none());
        assert_eq!(a.on_orientation(Orientation::LeftUp, false, true, Rotation::Normal, now), None);
        assert_eq!(a.suggestion_visible(now + Duration::from_secs(1)), Some(Rotation::R90));
        assert_eq!(a.suggestion_visible(now + Duration::from_secs(6)), None, "gone after 5 s");
        // Turned back: no button.
        a.on_orientation(Orientation::Normal, false, true, Rotation::Normal, now);
        assert_eq!(a.suggestion_visible(now), None);
        assert_eq!(mode_label("2736x1824@60"), "2736 × 1824 · 60 Hz");
    }
}
