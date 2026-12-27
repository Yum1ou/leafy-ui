//! The picture of a screen, live, for the recorder (`wlr-screencopy`; it
//! works in LeafyUI and in every wlroots-like session). Its own Wayland
//! connection on its own thread. After the first picture the compositor is
//! asked for the next *change* only: a still screen costs nothing.

use smithay_client_toolkit::reexports::protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
};
use std::os::fd::{AsFd, AsRawFd};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wayland_client::protocol::{wl_buffer::WlBuffer, wl_output, wl_registry, wl_shm, wl_shm_pool::WlShmPool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

/// A picture as 0xAARRGGBB, rows without gaps.
#[derive(Clone, Default, PartialEq)]
pub struct Pic {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u32>,
}

impl Pic {
    pub fn new(w: usize, h: usize, fill: u32) -> Pic {
        Pic { w, h, px: vec![fill; w * h] }
    }

    /// Straight-alpha RGBA bytes, for the window and PNG files.
    pub fn image(&self) -> leafy_render::png::Image {
        let mut rgba = Vec::with_capacity(self.px.len() * 4);
        for p in &self.px {
            rgba.extend([(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]);
        }
        leafy_render::png::Image { width: self.w as u32, height: self.h as u32, rgba }
    }

    pub fn from_image(i: &leafy_render::png::Image) -> Pic {
        let px = i.rgba.chunks_exact(4).map(|p| u32::from_le_bytes([p[2], p[1], p[0], p[3]])).collect();
        Pic { w: i.width as usize, h: i.height as usize, px }
    }
}

/// `a` towards `b` by `k`/256, all four channels at once.
#[inline(always)]
pub fn mix(a: u32, b: u32, k: u32) -> u32 {
    const M: u32 = 0x00ff_00ff;
    let j = 256 - k;
    let rb = ((a & M) * j + (b & M) * k) >> 8 & M;
    let ag = ((a >> 8 & M) * j + (b >> 8 & M) * k) & !M;
    rb | ag
}

/// The part `crop` (x, y, w, h in pixels) of `src` drawn as `w`×`h`: smooth,
/// and still smooth when made much smaller. On a few threads when it is big.
pub fn scale(src: &[u32], sw: usize, sh: usize, crop: [f32; 4], w: usize, h: usize) -> Vec<u32> {
    let mut out = vec![0u32; w * h];
    if w == 0 || h == 0 || sw == 0 || sh == 0 || src.len() < sw * sh {
        return out;
    }
    let (kx, ky) = (crop[2] / w as f32, crop[3] / h as f32);
    if (kx - 1.0).abs() < 1e-4 && (ky - 1.0).abs() < 1e-4 && crop[0].fract() < 1e-3 && crop[1].fract() < 1e-3 {
        let (x0, y0) = (crop[0] as usize, crop[1] as usize);
        let n = w.min(sw.saturating_sub(x0));
        for (y, row) in out.chunks_exact_mut(w).enumerate().take(sh.saturating_sub(y0)) {
            row[..n].copy_from_slice(&src[(y0 + y) * sw + x0..][..n]);
        }
        return out;
    }
    // Taps per pixel and direction: 1 up to twice smaller, then more.
    let taps = |k: f32| ((k * 0.5).ceil() as usize).clamp(1, 4);
    let (tx, ty) = (taps(kx), taps(ky));
    // Positions in 1/256 of a source pixel.
    let at = |i: usize, t: usize, n: usize, k: f32, from: f32, size: usize| {
        let c = from + (i as f32 + (t as f32 + 0.5) / n as f32) * k - 0.5;
        (c.clamp(0.0, (size - 1) as f32) * 256.0) as u32
    };
    let columns: Vec<u32> = (0..w).flat_map(|x| (0..tx).map(move |t| (x, t))).map(|(x, t)| at(x, t, tx, kx, crop[0], sw)).collect();
    let work = |first: usize, part: &mut [u32]| {
        for (i, row) in part.chunks_exact_mut(w).enumerate() {
            let lines: [(usize, usize, u32); 4] = std::array::from_fn(|t| {
                let y = at(first + i, t.min(ty - 1), ty, ky, crop[1], sh);
                let a = (y >> 8) as usize;
                (a * sw, (a + 1).min(sh - 1) * sw, y & 255)
            });
            for (x, out) in row.iter_mut().enumerate() {
                let mut sum = [0u32; 4];
                for (top, low, fy) in &lines[..ty] {
                    for c in &columns[x * tx..(x + 1) * tx] {
                        let (a, fx) = ((c >> 8) as usize, c & 255);
                        let b = (a + 1).min(sw - 1);
                        let p = mix(mix(src[top + a], src[top + b], fx), mix(src[low + a], src[low + b], fx), *fy);
                        if tx * ty == 1 {
                            *out = p;
                            continue;
                        }
                        for (s, shift) in sum.iter_mut().zip([0, 8, 16, 24]) {
                            *s += p >> shift & 255;
                        }
                    }
                }
                if tx * ty > 1 {
                    let n = (tx * ty) as u32;
                    *out = sum[0] / n | (sum[1] / n) << 8 | (sum[2] / n) << 16 | (sum[3] / n) << 24;
                }
            }
        }
    };
    if w * h < 200_000 {
        work(0, &mut out);
        return out;
    }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 4);
    let rows = h.div_ceil(threads);
    std::thread::scope(|s| {
        for (i, part) in out.chunks_mut(rows * w).enumerate() {
            let work = &work;
            s.spawn(move || work(i * rows, part));
        }
    });
    out
}

/// A screen, as it is seen (turned upright).
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub w: u32,
    pub h: u32,
}

#[derive(Default)]
struct Out {
    proxy: Option<wl_output::WlOutput>,
    name: String,
    mode: (i32, i32),
    turn: u32,
}

#[derive(Default)]
struct State {
    outs: Vec<Out>,
    shm: Option<wl_shm::WlShm>,
    manager: Option<ZwlrScreencopyManagerV1>,
    /// Of the frame under way.
    offer: Option<(u32, u32, u32, u32)>,
    offered: bool,
    flipped: bool,
    ready: Option<bool>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(st: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = ev {
            match interface.as_str() {
                "wl_output" => {
                    let i = st.outs.len();
                    let proxy = reg.bind(name, version.min(4), qh, i);
                    st.outs.push(Out { proxy: Some(proxy), name: format!("{}", i + 1), ..Default::default() });
                }
                "wl_shm" => st.shm = Some(reg.bind(name, 1, qh, ())),
                "zwlr_screencopy_manager_v1" => st.manager = Some(reg.bind(name, version.min(3), qh, ())),
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(st: &mut Self, _: &wl_output::WlOutput, ev: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(o) = st.outs.get_mut(*i) else { return };
        match ev {
            wl_output::Event::Name { name } => o.name = name,
            wl_output::Event::Mode { flags: WEnum::Value(f), width, height, .. } if f.contains(wl_output::Mode::Current) => o.mode = (width, height),
            wl_output::Event::Geometry { transform: WEnum::Value(t), .. } => o.turn = t as u32,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, ()> for State {
    fn event(st: &mut Self, _: &ZwlrScreencopyFrameV1, ev: zwlr_screencopy_frame_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwlr_screencopy_frame_v1::{Event, Flags};
        match ev {
            Event::Buffer { format, width, height, stride } => {
                let format = match format {
                    WEnum::Value(f) => f as u32,
                    WEnum::Unknown(f) => f,
                };
                // 8 bits a channel is what the rest works with.
                if st.offer.is_none() || matches!(format, 0 | 1) {
                    st.offer = Some((format, width, height, stride));
                }
            }
            Event::BufferDone => st.offered = true,
            Event::Flags { flags: WEnum::Value(f) } => st.flipped = f.contains(Flags::YInvert),
            Event::Ready { .. } => st.ready = Some(true),
            Event::Failed => st.ready = Some(false),
            _ => {}
        }
    }
}

macro_rules! quiet {
    ($($t:ty),*) => {$(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}
quiet!(wl_shm::WlShm, WlShmPool, WlBuffer, ZwlrScreencopyManagerV1);

fn connect() -> Option<(Connection, EventQueue<State>, State)> {
    let conn = Connection::connect_to_env().ok()?;
    let mut queue = conn.new_event_queue();
    conn.display().get_registry(&queue.handle(), ());
    let mut st = State::default();
    queue.roundtrip(&mut st).ok()?;
    queue.roundtrip(&mut st).ok()?;
    Some((conn, queue, st))
}

/// The screens there are; empty when this session cannot be recorded.
pub fn screens() -> Vec<Screen> {
    let Some((_, _, st)) = connect() else { return Vec::new() };
    if st.manager.is_none() || st.shm.is_none() {
        return Vec::new();
    }
    st.outs
        .iter()
        .map(|o| {
            let (w, h) = (o.mode.0.max(1) as u32, o.mode.1.max(1) as u32);
            let (w, h) = if o.turn & 1 == 1 { (h, w) } else { (w, h) };
            Screen { name: o.name.clone(), w, h }
        })
        .collect()
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

extern "C" {
    fn poll(fds: *mut PollFd, n: std::ffi::c_ulong, timeout: i32) -> i32;
    fn mmap(addr: *mut std::ffi::c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut std::ffi::c_void;
    fn munmap(addr: *mut std::ffi::c_void, len: usize) -> i32;
    fn memfd_create(name: *const std::ffi::c_char, flags: u32) -> i32;
}

/// Wait at most `ms` for events and handle them; `false`: the session ended.
fn turn(conn: &Connection, queue: &mut EventQueue<State>, st: &mut State, ms: i32) -> bool {
    match queue.dispatch_pending(st) {
        Ok(n) if n > 0 => return true,
        Err(_) => return false,
        _ => {}
    }
    if conn.flush().is_err() {
        return false;
    }
    let Some(guard) = queue.prepare_read() else { return true };
    let mut p = PollFd { fd: guard.connection_fd().as_raw_fd(), events: 1, revents: 0 };
    // SAFETY: one descriptor, open as long as `guard`.
    if unsafe { poll(&mut p, 1, ms) } > 0 {
        let _ = guard.read();
    }
    queue.dispatch_pending(st).is_ok()
}

/// Memory shared with the compositor, and the buffer made of it.
struct Shared {
    map: *mut u32,
    len: usize,
    offer: (u32, u32, u32, u32),
    pool: WlShmPool,
    buffer: WlBuffer,
    _file: std::fs::File,
}

impl Shared {
    fn new(shm: &wl_shm::WlShm, offer: (u32, u32, u32, u32), qh: &QueueHandle<State>) -> Option<Shared> {
        use std::os::fd::FromRawFd;
        let (format, w, h, stride) = offer;
        if stride < w * 4 || w == 0 || h == 0 || w > 16384 || h > 16384 {
            return None;
        }
        let len = (stride * h) as usize;
        // SAFETY: a fresh descriptor, owned by the file; the mapping is as
        // long as the file and is undone in `drop`.
        let (file, map) = unsafe {
            let fd = memfd_create(c"leafy-record".as_ptr(), 1);
            if fd < 0 {
                return None;
            }
            let file = std::fs::File::from_raw_fd(fd);
            file.set_len(len as u64).ok()?;
            let map = mmap(std::ptr::null_mut(), len, 1 | 2, 1, fd, 0);
            if map as isize == -1 {
                return None;
            }
            (file, map as *mut u32)
        };
        let pool = shm.create_pool(file.as_fd(), len as i32, qh, ());
        let format = wl_shm::Format::try_from(format).ok()?;
        let buffer = pool.create_buffer(0, w as i32, h as i32, stride as i32, format, qh, ());
        Some(Shared { map, len, offer, pool, buffer, _file: file })
    }

    /// The pixels as 0xffRRGGBB, upright, scaled to fit `want`.
    fn read(&self, turned: u32, flipped: bool, want: (usize, usize)) -> Pic {
        let (format, w, h, stride) = self.offer;
        let (mut w, mut h) = (w as usize, h as usize);
        let line = stride as usize / 4;
        // SAFETY: mapped for `len` bytes; the compositor is done with it
        // (`ready`) and gets it again only for the next frame.
        let all = unsafe { std::slice::from_raw_parts(self.map, self.len / 4) };
        let straight = turned == 0 && !flipped && line == w;
        let turned_px;
        let src: &[u32] = if straight {
            all
        } else {
            // Upright (x, y) ← where it lies in the buffer.
            let (bw, bh) = (w, h);
            if turned & 1 == 1 {
                (w, h) = (h, w);
            }
            let mut v = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    let x = if turned >= 4 { w - 1 - x } else { x };
                    let (bx, by) = match turned & 3 {
                        0 => (x, y),
                        1 => (bw - 1 - y, x),
                        2 => (bw - 1 - x, bh - 1 - y),
                        _ => (y, bh - 1 - x),
                    };
                    let by = if flipped { bh - 1 - by } else { by };
                    v.push(all[by * line + bx]);
                }
            }
            turned_px = v;
            &turned_px
        };
        let (tw, th) = if want.0 == 0 || want.0 >= w { (w, h) } else { want };
        let mut px = scale(src, w, h, [0.0, 0.0, w as f32, h as f32], tw, th);
        // A/XBGR: the reds and blues change places.
        let swap = matches!(format, 0x3432_4241 | 0x3432_4258);
        for p in &mut px {
            if swap {
                *p = *p & 0xff00 | (*p & 0xff) << 16 | *p >> 16 & 0xff;
            }
            *p |= 0xff00_0000;
        }
        Pic { w: tw, h: th, px }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        // SAFETY: mapped in `new` with this length.
        unsafe { munmap(self.map as *mut _, self.len) };
    }
}

/// A screen being watched. Dropping it ends the watching.
pub struct Grab {
    latest: Arc<Mutex<Option<Arc<Pic>>>>,
    /// Width << 32 | height the picture is wanted in (0 = as it is).
    want: Arc<AtomicU64>,
    pace: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    pub dead: Arc<AtomicBool>,
    pub born: Instant,
}

impl Grab {
    pub fn start(screen: &str, cursor: bool) -> Grab {
        let g = Grab { latest: Default::default(), want: Default::default(), pace: Arc::new(AtomicU64::new(33)), stop: Default::default(), dead: Default::default(), born: Instant::now() };
        let (latest, want, pace, stop, dead) = (g.latest.clone(), g.want.clone(), g.pace.clone(), g.stop.clone(), g.dead.clone());
        let screen = screen.to_string();
        std::thread::spawn(move || {
            watch(&screen, cursor, &latest, &want, &pace, &stop);
            dead.store(true, Ordering::Relaxed);
        });
        g
    }

    pub fn latest(&self) -> Option<Arc<Pic>> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn wants(&self, w: usize, h: usize, fps: u32) {
        self.want.store((w as u64) << 32 | h as u64, Ordering::Relaxed);
        self.pace.store(1000 / fps.max(1) as u64, Ordering::Relaxed);
    }
}

impl Drop for Grab {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn watch(screen: &str, cursor: bool, latest: &Mutex<Option<Arc<Pic>>>, want: &AtomicU64, pace: &AtomicU64, stop: &AtomicBool) {
    let Some((conn, mut queue, mut st)) = connect() else { return };
    let qh = queue.handle();
    let (Some(manager), Some(shm)) = (st.manager.clone(), st.shm.clone()) else { return };
    let mut shared: Option<Shared> = None;
    let mut sized = u64::MAX;
    let mut failures = 0;
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        let Some(i) = st.outs.iter().position(|o| o.name == screen).or((!st.outs.is_empty()).then_some(0)) else { return };
        let Some(output) = st.outs[i].proxy.clone() else { return };
        (st.offer, st.offered, st.flipped, st.ready) = (None, false, false, None);
        let frame = manager.capture_output(cursor as i32, &output, &qh, ());
        let since = Instant::now();
        while !(st.offered || (manager.version() < 3 && st.offer.is_some())) && st.ready.is_none() {
            if stop.load(Ordering::Relaxed) || !turn(&conn, &mut queue, &mut st, 100) || since.elapsed() > Duration::from_secs(5) {
                return;
            }
        }
        if let (Some(offer), None) = (st.offer, st.ready) {
            if shared.as_ref().is_none_or(|s| s.offer != offer) {
                shared = Shared::new(&shm, offer, &qh);
                sized = u64::MAX;
            }
            let Some(sh) = &shared else { return };
            let size = want.load(Ordering::Relaxed);
            // The first picture, or another size of it: now; then on change.
            if size == sized && manager.version() >= 2 {
                frame.copy_with_damage(&sh.buffer);
            } else {
                frame.copy(&sh.buffer);
            }
            while st.ready.is_none() {
                if stop.load(Ordering::Relaxed) || !turn(&conn, &mut queue, &mut st, 100) {
                    return;
                }
                // Nothing changes, but it is wanted in another size.
                if want.load(Ordering::Relaxed) != size && sized == size {
                    break;
                }
            }
            if st.ready == Some(true) {
                let pic = sh.read(st.outs[i].turn, st.flipped, ((size >> 32) as usize, (size & 0xffff_ffff) as usize));
                *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(pic));
                sized = size;
                failures = 0;
            } else if st.ready.is_none() {
                // Its buffer may still be written to: a new one for the next.
                frame.destroy();
                shared = None;
                continue;
            }
        }
        frame.destroy();
        if st.ready != Some(true) {
            failures += 1;
            shared = None;
            if failures > 20 {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let gap = Duration::from_millis(pace.load(Ordering::Relaxed)).saturating_sub(started.elapsed());
        std::thread::sleep(gap);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_keeps_colours_and_places() {
        // Left half red, right half blue.
        let (w, h) = (640, 400);
        let src: Vec<u32> = (0..w * h).map(|i| if i % w < w / 2 { 0xffff_0000 } else { 0xff00_00ff }).collect();
        for (tw, th) in [(320, 200), (1280, 800), (100, 60), (640, 400), (900, 333)] {
            let out = scale(&src, w, h, [0.0, 0.0, w as f32, h as f32], tw, th);
            assert_eq!(out.len(), tw * th);
            let near = |p: u32, q: u32| (0..4).all(|i| (p >> (8 * i) & 255).abs_diff(q >> (8 * i) & 255) <= 3);
            assert!(near(out[th / 2 * tw + tw / 4], 0xffff_0000), "{tw}: {:x}", out[th / 2 * tw + tw / 4]);
            assert!(near(out[th / 2 * tw + tw * 3 / 4], 0xff00_00ff));
        }
        // A cut-out of the right half is all blue.
        let cut = scale(&src, w, h, [320.0, 0.0, 320.0, 400.0], 50, 50);
        assert!(cut.iter().all(|p| p & 0xff > 250), "{:x}", cut[0]);
        assert_eq!(mix(0xff00_0000, 0xffff_ffff, 128) & 0xff, 127);
    }
}
