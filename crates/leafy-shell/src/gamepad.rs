//! Gamepads, read straight from the kernel's joystick interface
//! (`/dev/input/js*`), with no daemon and no library beside libc.
//!
//! One thread waits in `poll` on the pads and on `/dev/input` itself, so a
//! pad plugged in later is found without looking around every two seconds and
//! nothing runs while nobody touches anything. What reaches the compositor
//! depends on the `Mode`: while a game is played only the Guide button does,
//! so a pressed stick never wakes the desktop.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Select,
    Start,
    Guide,
    L3,
    R3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The names of the pads there are now.
    Pads(Vec<String>),
    Guide,
    /// The D-pad or a stick pushed over; repeats while held.
    Nav(Dir),
    Button(Button, bool),
    /// Mouse mode: logical pixels and wheel notches since the last one.
    Move(f32, f32),
    Scroll(f32),
}

/// What the compositor wants to hear about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Mode {
    /// Only the Guide button (a game has the pad).
    Quiet = 0,
    /// Directions and buttons: the console screen is open.
    Menu = 1,
    /// The pad is a mouse.
    Mouse = 2,
}

const FIRST_REPEAT: Duration = Duration::from_millis(420);
const REPEAT: Duration = Duration::from_millis(110);
const STEP: Duration = Duration::from_millis(8);
const PUSHED: i16 = 20000;
const LET_GO: i16 = 11000;
const DEAD: f32 = 0.16;

/// One pad: how its numbers map to buttons and axes, and what is held.
#[derive(Clone, Debug, Default)]
pub struct Pad {
    pub name: String,
    /// Joystick button number → evdev code.
    buttons: Vec<u16>,
    /// Joystick axis number → evdev code.
    axes: Vec<u8>,
    sticks: [i16; 4],
    /// Directions held on the hat and on the left stick.
    hat: (i8, i8),
    tilt: (i8, i8),
}

fn button_of(code: u16) -> Option<Button> {
    Some(match code {
        0x130 => Button::A,
        0x131 => Button::B,
        0x133 => Button::X,
        0x134 => Button::Y,
        0x136 => Button::Lb,
        0x137 => Button::Rb,
        0x138 => Button::Lt,
        0x139 => Button::Rt,
        0x13a => Button::Select,
        0x13b => Button::Start,
        0x13c => Button::Guide,
        0x13d => Button::L3,
        0x13e => Button::R3,
        _ => return None,
    })
}

fn lean(v: i16, was: i8) -> i8 {
    let edge = if was == 0 { PUSHED } else { LET_GO };
    if v >= edge && was >= 0 {
        1
    } else if v <= -edge && was <= 0 {
        -1
    } else {
        0
    }
}

impl Pad {
    pub fn new(name: &str, buttons: Vec<u16>, axes: Vec<u8>) -> Self {
        Self { name: name.into(), buttons, axes, ..Default::default() }
    }

    /// One `struct js_event`: the button it is, or `None` for an axis (its
    /// new place is remembered). Ones marked "initial" only set the state.
    pub fn feed(&mut self, raw: [u8; 8]) -> Option<(Button, bool)> {
        let value = i16::from_ne_bytes([raw[4], raw[5]]);
        let (kind, number) = (raw[6], raw[7] as usize);
        match kind & 0x7f {
            1 => {
                let code = *self.buttons.get(number)?;
                // Pads whose D-pad is four buttons.
                let way = |on: bool, v: i8| if on { v } else { 0 };
                match code {
                    0x220 => self.hat.1 = way(value != 0, -1),
                    0x221 => self.hat.1 = way(value != 0, 1),
                    0x222 => self.hat.0 = way(value != 0, -1),
                    0x223 => self.hat.0 = way(value != 0, 1),
                    _ => {}
                }
                (kind & 0x80 == 0).then_some(())?;
                button_of(code).map(|b| (b, value != 0))
            }
            2 => {
                match *self.axes.get(number)? {
                    0x00 => self.sticks[0] = value,
                    0x01 => self.sticks[1] = value,
                    0x03 => self.sticks[2] = value,
                    0x04 => self.sticks[3] = value,
                    0x10 => self.hat.0 = value.signum() as i8,
                    0x11 => self.hat.1 = value.signum() as i8,
                    _ => {}
                }
                self.tilt = (lean(self.sticks[0], self.tilt.0), lean(self.sticks[1], self.tilt.1));
                None
            }
            _ => None,
        }
    }

    /// The direction held now; the D-pad goes before the stick.
    pub fn dir(&self, stick: bool) -> Option<Dir> {
        let one = |(x, y): (i8, i8)| match (x, y) {
            (_, -1) => Some(Dir::Up),
            (_, 1) => Some(Dir::Down),
            (-1, _) => Some(Dir::Left),
            (1, _) => Some(Dir::Right),
            _ => None,
        };
        one(self.hat).or_else(|| if stick { one(self.tilt) } else { None })
    }

    /// How hard the sticks are pushed, squared for fine work near the middle.
    fn push(&self) -> [f32; 4] {
        self.sticks.map(|v| {
            let v = v as f32 / 32767.0;
            let a = ((v.abs() - DEAD) / (1.0 - DEAD)).clamp(0.0, 1.0);
            a * a * v.signum()
        })
    }
}

/// Is a joystick device a pad at all (motion sensors and touchpads of the
/// same controller show up as joysticks too)?
pub fn is_pad(name: &str, buttons: usize) -> bool {
    let n = name.to_lowercase();
    buttons >= 6 && !["motion", "touchpad", "accel", "gyro", "imu"].iter().any(|w| n.contains(w))
}

/// Buttons are ✕ ○ △ on Sony's pads.
pub fn is_playstation(name: &str) -> bool {
    let n = name.to_lowercase();
    ["sony", "playstation", "dualshock", "dualsense", "ps3", "ps4", "ps5", "wireless controller"].iter().any(|w| n.contains(w)) && !n.contains("xbox")
}

struct Shared {
    mode: AtomicU8,
    /// Pointer speed, 0..1 as `f32` bits.
    speed: AtomicU32,
    wake: OwnedFd,
}

/// The reading thread, stopped when this is dropped.
pub struct Reader {
    events: mpsc::Receiver<Event>,
    shared: Arc<Shared>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.shared.mode.store(u8::MAX, Ordering::Relaxed);
        self.nudge();
    }
}

impl Reader {
    pub fn start(waker: Arc<dyn Fn() + Send + Sync>) -> Option<Reader> {
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return None;
        }
        let shared = Arc::new(Shared { mode: AtomicU8::new(0), speed: AtomicU32::new(0.5f32.to_bits()), wake: unsafe { OwnedFd::from_raw_fd(fd) } });
        let (tx, events) = mpsc::channel();
        let theirs = shared.clone();
        std::thread::Builder::new().name("leafy-pad".into()).stack_size(128 * 1024).spawn(move || run(theirs, tx, waker)).ok()?;
        Some(Reader { events, shared })
    }

    pub fn set(&self, mode: Mode, speed: f32) {
        self.shared.speed.store(speed.to_bits(), Ordering::Relaxed);
        if self.shared.mode.swap(mode as u8, Ordering::Relaxed) != mode as u8 {
            self.nudge();
        }
    }

    pub fn next(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    fn nudge(&self) {
        let one = 1u64;
        unsafe { libc::write(self.shared.wake.as_raw_fd(), (&one as *const u64).cast(), 8) };
    }
}

struct Open {
    path: String,
    fd: OwnedFd,
    pad: Pad,
}

const JSIOCGAXES: libc::c_ulong = 0x8001_6a11;
const JSIOCGBUTTONS: libc::c_ulong = 0x8001_6a12;
const JSIOCGNAME: libc::c_ulong = 0x8080_6a13;
const JSIOCGAXMAP: libc::c_ulong = 0x8040_6a32;
const JSIOCGBTNMAP: libc::c_ulong = 0x8400_6a34;

fn open_pad(path: &str) -> Option<Open> {
    let c = std::ffi::CString::new(path).ok()?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return None;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let raw = fd.as_raw_fd();
    let (mut axes, mut buttons) = (0u8, 0u8);
    let mut name = [0u8; 128];
    let mut axmap = [0u8; 64];
    let mut btnmap = [0u16; 512];
    // Each call writes at most the size its number says.
    let ok = unsafe {
        libc::ioctl(raw, JSIOCGAXES as _, &mut axes) >= 0
            && libc::ioctl(raw, JSIOCGBUTTONS as _, &mut buttons) >= 0
            && libc::ioctl(raw, JSIOCGAXMAP as _, axmap.as_mut_ptr()) >= 0
            && libc::ioctl(raw, JSIOCGBTNMAP as _, btnmap.as_mut_ptr()) >= 0
    };
    if !ok {
        return None;
    }
    unsafe { libc::ioctl(raw, JSIOCGNAME as _, name.as_mut_ptr()) };
    let end = name.iter().position(|b| *b == 0).unwrap_or(name.len());
    let name = String::from_utf8_lossy(&name[..end]).into_owned();
    if !is_pad(&name, buttons as usize) {
        return None;
    }
    let pad = Pad::new(&name, btnmap[..buttons as usize].to_vec(), axmap[..(axes as usize).min(64)].to_vec());
    Some(Open { path: path.into(), fd, pad })
}

/// Open what is new and drop what is gone; true when the list changed.
fn scan(pads: &mut Vec<Open>) -> bool {
    let mut there: Vec<String> = std::fs::read_dir("/dev/input")
        .map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with("js")).map(|n| format!("/dev/input/{n}")).collect())
        .unwrap_or_default();
    there.sort();
    let before = pads.len();
    pads.retain(|p| there.contains(&p.path));
    let mut changed = pads.len() != before;
    for path in there {
        if !pads.iter().any(|p| p.path == path) {
            if let Some(p) = open_pad(&path) {
                pads.push(p);
                changed = true;
            }
        }
    }
    changed
}

fn drain(fd: i32) {
    let mut buf = [0u8; 4096];
    while unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
}

fn run(shared: Arc<Shared>, tx: mpsc::Sender<Event>, waker: Arc<dyn Fn() + Send + Sync>) {
    let watch = unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) };
    let watch = (watch >= 0).then(|| unsafe { OwnedFd::from_raw_fd(watch) });
    if let Some(w) = &watch {
        // ATTRIB: udev hands the device to us a moment after it appears.
        unsafe { libc::inotify_add_watch(w.as_raw_fd(), c"/dev/input".as_ptr(), libc::IN_CREATE | libc::IN_DELETE | libc::IN_ATTRIB) };
    }
    let mut pads: Vec<Open> = Vec::new();
    let mut look = true;
    let mut held: Option<(Dir, Instant)> = None;
    let mut mode = Mode::Quiet as u8;
    let mut last = Instant::now();
    let mut gliding = false;
    loop {
        let mut sent = false;
        let mut send = |e: Event| {
            sent = true;
            tx.send(e).is_ok()
        };
        if std::mem::take(&mut look) && scan(&mut pads) && !send(Event::Pads(pads.iter().map(|p| p.pad.name.clone()).collect())) {
            return;
        }
        let now = Instant::now();
        // Directions, and their repeats.
        let dir = (mode != Mode::Quiet as u8).then(|| pads.iter().find_map(|p| p.pad.dir(mode == Mode::Menu as u8))).flatten();
        held = match (dir, held) {
            (None, _) => None,
            (Some(d), Some((was, at))) if was == d => {
                if now >= at {
                    send(Event::Nav(d));
                    Some((d, now + REPEAT))
                } else {
                    held
                }
            }
            (Some(d), _) => {
                send(Event::Nav(d));
                Some((d, now + FIRST_REPEAT))
            }
        };
        // The pointer glides while a stick is pushed.
        let push = if mode == Mode::Mouse as u8 {
            pads.iter().fold([0.0f32; 4], |a, p| {
                let b = p.pad.push();
                [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
            })
        } else {
            [0.0; 4]
        };
        let was_gliding = std::mem::replace(&mut gliding, push.iter().any(|v| *v != 0.0));
        if gliding && was_gliding {
            let dt = now.duration_since(last).as_secs_f32().min(0.05);
            let speed = 500.0 + 1700.0 * f32::from_bits(shared.speed.load(Ordering::Relaxed)).clamp(0.0, 4.0);
            if push[0] != 0.0 || push[1] != 0.0 {
                send(Event::Move(push[0] * speed * dt, push[1] * speed * dt));
            }
            if push[3] != 0.0 {
                send(Event::Scroll(push[3] * 9.0 * dt));
            }
        }
        last = now;
        if sent {
            waker();
        }

        let mut fds: Vec<libc::pollfd> = pads.iter().map(|p| libc::pollfd { fd: p.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        fds.push(libc::pollfd { fd: shared.wake.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        if let Some(w) = &watch {
            fds.push(libc::pollfd { fd: w.as_raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        let wait = if gliding {
            STEP.as_millis() as i32
        } else {
            held.map_or(-1, |(_, at)| at.saturating_duration_since(now).as_millis() as i32 + 1)
        };
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, wait) };

        let n = pads.len();
        if fds[n].revents != 0 {
            drain(fds[n].fd);
        }
        let new = shared.mode.load(Ordering::Relaxed);
        if new == u8::MAX {
            return;
        }
        if new != mode {
            mode = new;
            // A direction still held from before does not run off at once.
            held = None;
        }
        if fds.get(n + 1).is_some_and(|f| f.revents != 0) {
            drain(fds[n + 1].fd);
            look = true;
        }
        let mut woke = false;
        let mut gone = Vec::new();
        for (i, p) in pads.iter_mut().enumerate() {
            if fds[i].revents == 0 {
                continue;
            }
            let mut buf = [0u8; 8 * 32];
            loop {
                let got = unsafe { libc::read(p.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if got <= 0 {
                    if got == 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock {
                        gone.push(p.path.clone());
                    }
                    break;
                }
                for raw in buf[..got as usize].chunks_exact(8) {
                    let Some((b, down)) = p.pad.feed(raw.try_into().unwrap()) else { continue };
                    let e = match b {
                        Button::Guide if down => Event::Guide,
                        Button::Guide => continue,
                        _ if mode == Mode::Quiet as u8 => continue,
                        b => Event::Button(b, down),
                    };
                    woke = true;
                    if tx.send(e).is_err() {
                        return;
                    }
                }
            }
        }
        if !gone.is_empty() {
            pads.retain(|p| !gone.contains(&p.path));
            woke = true;
            let _ = tx.send(Event::Pads(pads.iter().map(|p| p.pad.name.clone()).collect()));
        }
        if woke {
            waker();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(value: i16, kind: u8, number: u8) -> [u8; 8] {
        let v = value.to_ne_bytes();
        [0, 0, 0, 0, v[0], v[1], kind, number]
    }

    #[test]
    fn a_pads_events_become_buttons_and_directions() {
        // An Xbox pad: A, B, X, Y …; X, Y, Z, RX, RY, RZ, hat.
        let mut p = Pad::new("Xbox", vec![0x130, 0x131, 0x133, 0x134, 0x136, 0x137, 0x13a, 0x13b, 0x13c], vec![0, 1, 2, 3, 4, 5, 0x10, 0x11]);
        assert_eq!(p.feed(ev(1, 1, 0)), Some((Button::A, true)));
        assert_eq!(p.feed(ev(0, 1, 0)), Some((Button::A, false)));
        assert_eq!(p.feed(ev(1, 1, 8)), Some((Button::Guide, true)));
        assert_eq!(p.feed(ev(1, 0x81, 1)), None, "the state at the start is not a press");
        assert_eq!(p.feed(ev(1, 1, 200)), None);
        p.feed(ev(-32767, 2, 7));
        assert_eq!(p.dir(false), Some(Dir::Up));
        p.feed(ev(0, 2, 7));
        assert_eq!(p.dir(true), None);
        // The stick: pushed far enough, and let go of only near the middle.
        p.feed(ev(15000, 2, 0));
        assert_eq!(p.dir(true), None);
        p.feed(ev(25000, 2, 0));
        assert_eq!(p.dir(true), Some(Dir::Right));
        assert_eq!(p.dir(false), None);
        p.feed(ev(15000, 2, 0));
        assert_eq!(p.dir(true), Some(Dir::Right));
        p.feed(ev(3000, 2, 0));
        assert_eq!(p.dir(true), None);
        assert_eq!(p.push(), [0.0; 4]);
    }

    #[test]
    fn only_real_pads_count() {
        assert!(is_pad("Xbox Wireless Controller", 11));
        assert!(!is_pad("Sony DualSense Motion Sensors", 11) && !is_pad("Lid", 1));
        assert!(is_playstation("Sony Interactive Entertainment DualSense") && !is_playstation("Xbox Wireless Controller"));
    }
}
