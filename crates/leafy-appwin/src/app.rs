//! What one app gives the window host: a title, a size, painting into a
//! `Scene` and reacting to input. Everything is in buffer pixels (logical
//! size × buffer scale), so the shell's painting code is reused as is.

use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::collections::HashMap;
use std::time::Duration;

/// Pointer buttons (evdev codes).
pub const BTN_LEFT: u32 = 0x110;
pub const BTN_RIGHT: u32 = 0x111;
pub const BTN_MIDDLE: u32 = 0x112;

/// Keysyms the apps look at (X11 values).
pub mod sym {
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const RETURN: u32 = 0xff0d;
    pub const ESCAPE: u32 = 0xff1b;
    pub const HOME: u32 = 0xff50;
    pub const LEFT: u32 = 0xff51;
    pub const UP: u32 = 0xff52;
    pub const RIGHT: u32 = 0xff53;
    pub const DOWN: u32 = 0xff54;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
    pub const END: u32 = 0xff57;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const DELETE: u32 = 0xffff;
    pub const F2: u32 = 0xffbf;
    pub const F3: u32 = 0xffc0;
    pub const F5: u32 = 0xffc2;
}

#[derive(Clone, Debug, Default)]
pub struct Key {
    pub sym: u32,
    /// What the key types (empty for function keys and with Ctrl).
    pub text: String,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// Sent again because it is held.
    pub repeat: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct RawKey {
    pub code: u32,
    pub base: u32,
    /// Super, Ctrl, Alt, Shift.
    pub mods: [bool; 4],
}

#[derive(Clone, Debug)]
pub enum Ev {
    Move(f32, f32),
    Down { x: f32, y: f32, button: u32 },
    Up { x: f32, y: f32, button: u32 },
    /// Wheel notches (positive = down / right).
    Scroll { x: f32, y: f32, dx: f32, dy: f32 },
    Leave,
    /// Files dragged from another window: over here, and let go.
    DragOver(f32, f32),
    Drop { x: f32, y: f32, files: Vec<std::path::PathBuf> },
    Key(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Cursor {
    #[default]
    Default,
    Pointer,
    Text,
    Grab,
    Grabbing,
}

/// What a pen or a finger did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    Down,
    Move,
    Up,
    /// It never counted: a palm, a pen that came after it.
    Cancel,
}

/// A pen on an app's canvas (`App::canvas`).
#[derive(Clone, Copy, Debug)]
pub struct Pen {
    pub tip: Tip,
    pub x: f32,
    pub y: f32,
    /// 0..1
    pub pressure: f32,
    /// Its other end.
    pub eraser: bool,
    /// The button on its side is held.
    pub barrel: bool,
}

/// One of the fingers on an app's canvas.
#[derive(Clone, Copy, Debug)]
pub struct Finger {
    pub id: i32,
    pub tip: Tip,
    pub x: f32,
    pub y: f32,
}

/// What an event handler can use and ask for.
pub struct Cx<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextEngine,
    pub scale: f32,
    pub repaint: bool,
    pub close: bool,
    pub cursor: Cursor,
    /// Modifiers held now (for clicks).
    pub ctrl: bool,
    pub shift: bool,
}

impl Cx<'_> {
    pub fn redraw(&mut self) {
        self.repaint = true;
    }
}

/// What painting can use.
pub struct Ui<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextEngine,
    pub quads: &'a mut Vec<TextQuad>,
    pub scene: &'a mut Scene,
    pub scale: f32,
    /// Pointer position, `None` when it is outside the window.
    pub hover: Option<(f32, f32)>,
    pub pressed: bool,
    pub fx: &'a mut Fx,
}

impl Ui<'_> {
    pub fn hovered(&self, r: Rect) -> bool {
        self.hover.is_some_and(|(x, y)| r.contains(x, y))
    }

    /// 0…1 hover mix for `id` at `r`, eased (`Fx`).
    pub fn hover_mix(&mut self, id: &str, r: Rect) -> f32 {
        let on = self.hovered(r);
        self.fx.mix(id, if on { 1.0 } else { 0.0 })
    }

    /// Press scale for `id` at `r`: 1 at rest, a little bigger hovered,
    /// smaller held (springs). By a few pixels only: a wide button would
    /// reach over its neighbours or past the edge of its page.
    pub fn press_scale(&mut self, id: &str, r: Rect) -> f32 {
        let on = self.hovered(r);
        let target = if on && self.pressed { 1.0 - (12.0 * self.scale / r.w.max(1.0)).min(0.08) } else if on { 1.0 + (2.0 * self.scale / r.w.max(1.0)).min(0.04) } else { 1.0 };
        self.fx.spring(id, target)
    }
}

/// Hover mixes and press springs, keyed by id, advanced by the host.
#[derive(Default)]
pub struct Fx {
    mixes: HashMap<String, (f32, f32)>,
    springs: HashMap<String, (f32, f32, f32)>,
    seen: Vec<String>,
}

impl Fx {
    /// Current value of the mix `id`, which moves towards `target`.
    pub fn mix(&mut self, id: &str, target: f32) -> f32 {
        let e = self.mixes.entry(id.to_string()).or_insert((target, target));
        e.1 = target;
        e.0
    }

    /// Current value of the spring `id` (rest 1), moving towards `target`.
    pub fn spring(&mut self, id: &str, target: f32) -> f32 {
        let e = self.springs.entry(id.to_string()).or_insert((1.0, 0.0, target));
        e.2 = target;
        e.0
    }

    pub fn tick(&mut self, dt: f32) {
        let k = 1.0 - (-dt * 16.0).exp();
        for (v, t) in self.mixes.values_mut() {
            *v += (*t - *v) * k;
            if (*t - *v).abs() < 0.003 {
                *v = *t;
            }
        }
        // Critically under-damped spring (stiffness 700, ζ 0.6), substeps.
        let steps = ((dt / (1.0 / 240.0)).ceil() as usize).clamp(1, 16);
        let h = dt / steps as f32;
        for (x, v, t) in self.springs.values_mut() {
            for _ in 0..steps {
                let a = -700.0 * (*x - *t) - 2.0 * 0.6 * 700f32.sqrt() * *v;
                *v += a * h;
                *x += *v * h;
            }
            if (*x - *t).abs() < 0.0008 && v.abs() < 0.01 {
                *x = *t;
                *v = 0.0;
            }
        }
        self.seen.clear();
    }

    pub fn moving(&self) -> bool {
        self.mixes.values().any(|(v, t)| v != t) || self.springs.values().any(|(x, v, t)| x != t || *v != 0.0)
    }
}

pub trait App {
    /// Wayland app id: the desktop entry the dock and Start know it by.
    fn app_id(&self) -> &'static str;
    fn title(&self) -> String;
    /// Default logical size.
    fn size(&self) -> (u32, u32);
    /// Takes files dropped on it.
    fn takes_files(&self) -> bool {
        false
    }
    /// A finger held still is its right button.
    fn holds_menu(&self) -> bool {
        false
    }
    fn min_size(&self) -> (u32, u32) {
        (420, 320)
    }
    fn paint(&mut self, ui: &mut Ui, area: Rect);
    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev);
    /// A key as the keyboard sends it, before anything else sees it: its
    /// evdev number, its sign without Shift. `true`: it was waited for.
    fn raw_key(&mut self, _key: RawKey) -> bool {
        false
    }
    /// A key was let go (games).
    fn key_up(&mut self, _sym: u32) {}
    /// Still animating on its own (beyond hover springs).
    fn animating(&self) -> bool {
        false
    }
    fn tick(&mut self, _dt: f32) {}
    /// How soon `poll` should run again (playback position, a scan).
    fn wakeup(&self) -> Option<Duration> {
        None
    }
    /// Background work; `true` when there is something new to draw.
    fn poll(&mut self) -> bool {
        false
    }
    /// A finger moving up or down drags (a photo) instead of scrolling.
    fn touch_drags(&self) -> bool {
        false
    }
    /// Wants the pen as a pen (its pressure, the eraser end); fingers are
    /// then ignored while it is near, for they are the hand that holds it.
    fn takes_pen(&self) -> bool {
        false
    }
    /// This place takes a pen and every finger as they are.
    fn canvas(&self, _x: f32, _y: f32) -> bool {
        false
    }
    fn pen(&mut self, _cx: &mut Cx, _pen: &Pen) {}
    fn finger(&mut self, _cx: &mut Cx, _finger: &Finger) {}
    /// The computer has a pen (or it was taken away).
    fn pen_there(&mut self, _there: bool) {}
    /// Wants the whole screen, nothing around it.
    fn full(&self) -> bool {
        false
    }
    /// The window is closing: save what needs saving.
    fn closing(&mut self) {}
    /// A descriptor whose readiness should run `poll` at once (a socket).
    fn wake_fd(&self) -> Option<std::os::fd::RawFd> {
        None
    }
}

/// Pass a shell-style `xdg-open` style command line to `sh`, detached.
pub fn spawn(command: &str) {
    let _ = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("setsid -f {command} >/dev/null 2>&1"))
        .stdin(std::process::Stdio::null())
        .spawn()
        .map(|mut c| c.wait());
}

/// Open `path` with its default app.
pub fn open_path(path: &std::path::Path) {
    let quoted = path.display().to_string().replace('\'', "'\\''");
    spawn(&format!("xdg-open '{quoted}'"));
}

/// Open a page of ours in the browser (never an address from elsewhere).
pub fn open_url(url: &'static str) {
    spawn(&format!("xdg-open '{url}'"));
}

/// Raise an open window of `app_id`; `true` when there was one.
pub fn raise_running(app_id: &str) -> bool {
    use std::io::{BufRead, BufReader, Write};
    let Ok(stream) = std::os::unix::net::UnixStream::connect(leafy_core::paths::control_socket()) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if writeln!(&stream, "window focus:{app_id}").is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = BufReader::new(&stream).read_line(&mut reply);
    // `{"window": -1}` when no such window exists.
    reply.contains("\"window\"") && !reply.contains("-1")
}

/// One request line to the running session (`leafyctl` protocol); its reply.
pub fn session_ask(line: &str) -> Option<String> {
    use std::io::{BufRead, BufReader, Write};
    let stream = std::os::unix::net::UnixStream::connect(leafy_core::paths::control_socket()).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    writeln!(&stream, "{line}").ok()?;
    let mut reply = String::new();
    BufReader::new(&stream).read_line(&mut reply).ok()?;
    Some(reply)
}

pub fn session_request(line: &str) -> bool {
    session_ask(line).is_some()
}
