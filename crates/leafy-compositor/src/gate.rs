//! Files dragged between the desktop and the one in the Sandbox's window
//! (`leafy-app sandbox`). The two compositors never talk directly: the
//! process that keeps the sandbox copies the files and tells the other side
//! where they fell (`leafy-appwin/src/gate.rs`).

use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use smithay::backend::input::ButtonState;
use smithay::input::pointer::{ButtonEvent, GrabStartData};
use smithay::input::Seat;
use smithay::reexports::wayland_server::protocol::{wl_data_device_manager::DndAction, wl_data_source::WlDataSource, wl_surface::WlSurface};
use smithay::utils::SERIAL_COUNTER;
use smithay::wayland::selection::data_device::{start_dnd, with_source_metadata, ClientDndGrabHandler, SourceMetadata};

use crate::App;

const URIS: &str = "text/uri-list";
const WINDOW: &str = "leafy-sandbox";

#[derive(Default)]
pub(crate) struct Gate {
    /// We are the desktop inside: to the process that keeps us.
    out: Option<UnixStream>,
    heard: Vec<u8>,
    /// An app's own drag, with files.
    source: Option<WlDataSource>,
    /// The list such an app was asked for, and where they were let go.
    list: Option<(Receiver<String>, (f64, f64))>,
    /// Files being let go at a place, by us.
    gift: Option<(Instant, (f64, f64))>,
    /// Where a drag that began in the sandbox's window was let go beside it:
    /// good for one delivery.
    beside: Option<((f64, f64), Instant)>,
    /// The button was pressed in the sandbox's window.
    began_inside: bool,
}

impl Gate {
    pub fn new() -> Gate {
        let mut g = Gate::default();
        if let Some(fd) = std::env::var("LEAFY_SANDBOX").ok().and_then(|v| v.parse::<i32>().ok()).filter(|fd| *fd > 2) {
            // SAFETY: the number `jail.rs` left open for us, taken once.
            let s = UnixStream::from(unsafe { OwnedFd::from_raw_fd(fd) });
            // Not for the programs started from here.
            g.out = s.set_nonblocking(true).ok().and_then(|_| s.as_fd().try_clone_to_owned().ok()).map(UnixStream::from);
            // SAFETY: closes the original, which children would inherit.
            drop(s);
        }
        g
    }

    /// When `gate_step` has something to do by itself.
    pub fn deadline(&self) -> Option<Instant> {
        self.gift.map(|g| g.0).or(self.list.as_ref().map(|_| Instant::now() + Duration::from_millis(20)))
    }
}

/// The files of a `text/uri-list`.
fn files_in(list: &str) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = |l: &str| {
        let rest = l.trim().strip_prefix("file://")?;
        let rest = rest[rest.find('/')?..].as_bytes();
        let (mut out, mut i) = (Vec::new(), 0);
        while i < rest.len() {
            let hex = (rest[i] == b'%').then(|| rest.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok())).flatten();
            out.push(hex.unwrap_or(rest[i]));
            i += if hex.is_some() { 3 } else { 1 };
        }
        Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
    };
    list.lines().filter_map(path).collect()
}

impl App {
    fn time(&self) -> u32 {
        self.start_time.elapsed().as_millis() as u32
    }

    /// The process that keeps the sandbox whose window is at (`x`, `y`), and
    /// the place in that window.
    fn sandbox_at(&self, x: f64, y: f64) -> Option<(i32, (f64, f64))> {
        use smithay::reexports::wayland_server::Resource;
        let (id, surface, origin) = self.window_at(x, y)?;
        self.shell.wm.windows().iter().find(|w| w.id == id && w.app_id == WINDOW)?;
        let pid = surface.client()?.get_credentials(&self.dh).ok()?.pid;
        Some((pid, (x - origin.x, y - origin.y)))
    }

    fn off_screen(&self, (x, y): (f64, f64)) -> bool {
        let s = self.shell.full_screen();
        x < s.x as f64 || y < s.y as f64 || x >= s.right() as f64 || y >= s.bottom() as f64
    }

    /// Could files let go here cross over?
    fn crosses(&self, at: (f64, f64)) -> bool {
        self.sandbox_at(at.0, at.1).is_some() || (self.gate.out.is_some() && self.off_screen(at))
    }

    /// `files` were let go at `at`: hand them over if that is another desktop
    /// (`true`: they are not for this one).
    pub(crate) fn cross_over(&mut self, files: &[PathBuf], at: (f64, f64)) -> bool {
        if files.is_empty() || !self.crosses(at) {
            return false;
        }
        if let Some((pid, (x, y))) = self.sandbox_at(at.0, at.1) {
            let list: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            let to = leafy_core::paths::runtime_dir().join(format!("leafy-sandbox-{pid}.sock"));
            if let Ok(mut s) = UnixStream::connect(to) {
                let _ = writeln!(s, "{x} {y}\n{}", list.join("\n"));
            }
        } else if self.gate.out.is_some() && self.off_screen(at) {
            // Copied beside first: what is outside takes them from there.
            let Some(mut out) = self.gate.out.as_ref().and_then(|s| s.try_clone().ok()) else { return true };
            let files = files.to_vec();
            std::thread::spawn(move || {
                let name = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()).to_string();
                let dir = PathBuf::from("/run/leafy/out").join(&name);
                if std::fs::create_dir(&dir).is_err() {
                    return;
                }
                for f in &files {
                    if let Some(n) = f.file_name() {
                        let _ = leafy_core::fsio::copy(f, &dir.join(n));
                    }
                }
                let _ = writeln!(out, "out {name}");
            });
        }
        true
    }

    /// The left button went down or up: a drag from a sandbox's window to a
    /// place beside it is remembered.
    pub(crate) fn held_at(&mut self, x: f64, y: f64, down: bool) {
        let inside = self.sandbox_at(x, y).is_some();
        self.gate.beside = (!down && self.gate.began_inside && !inside).then(|| ((x, y), Instant::now()));
        self.gate.began_inside = down && inside;
    }

    /// Files that came out of a sandbox (`dropped …`).
    pub(crate) fn came_out(&mut self, files: Vec<PathBuf>) {
        // Only what a hand has just let go; copying may take a while.
        if let Some((at, _)) = self.gate.beside.take().filter(|b| b.1.elapsed() < Duration::from_secs(120)) {
            self.give(files, at);
        }
    }

    /// Let go of `files` at `at`, as if they had been dragged there.
    fn give(&mut self, files: Vec<PathBuf>, at: (f64, f64)) {
        let Some(pointer) = self.seat.get_pointer().filter(|p| !p.is_grabbed() && self.dragged.is_empty() && !files.is_empty()) else { return };
        self.dragged = files;
        let start = GrabStartData { focus: None, button: 0x110, location: pointer.current_location() };
        let meta = SourceMetadata { mime_types: vec![URIS.into(), "text/plain".into()], dnd_action: DndAction::Copy | DndAction::Move };
        let (dh, seat) = (self.dh.clone(), self.seat.clone());
        start_dnd(&dh, &seat, self, SERIAL_COUNTER.next_serial(), Some(start), None, meta);
        self.pointer_motion(at.0, at.1, self.time());
        // The window under it has to say first that it takes files.
        self.gate.gift = Some((Instant::now() + Duration::from_millis(250), at));
    }

    /// Every pass of the loop.
    pub(crate) fn gate_step(&mut self) {
        if let Some((_, at)) = self.gate.gift.take_if(|g| Instant::now() >= g.0) {
            self.pointer_motion(at.0, at.1, self.time());
            if let Some(pointer) = self.seat.get_pointer() {
                pointer.button(self, &ButtonEvent { serial: SERIAL_COUNTER.next_serial(), time: self.time(), button: 0x110, state: ButtonState::Released });
                pointer.frame(self);
            }
        }
        if let Some((text, at)) = self.gate.list.as_ref().and_then(|(rx, at)| rx.try_recv().ok().map(|t| (t, *at))) {
            self.gate.list = None;
            self.cross_over(&files_in(&text), at);
        }
        let Some(out) = self.gate.out.as_mut() else { return };
        let mut buf = [0u8; 4096];
        loop {
            match out.read(&mut buf) {
                Ok(n) if n > 0 && self.gate.heard.len() < 1 << 20 => self.gate.heard.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                _ => break,
            }
        }
        while let Some(end) = self.gate.heard.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = self.gate.heard.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let mut parts = line.trim_end().split('\t');
            let at: Vec<f64> = parts.next().and_then(|p| p.strip_prefix("drop ")).unwrap_or("").split(' ').filter_map(|n| n.parse().ok()).collect();
            if let [x, y] = at[..] {
                // The window outside is in its units, we may have others.
                let scale = self.shell.config.output.scale.max(0.5) as f64;
                let k = self.host_scale.max(0.1) / scale;
                self.give(parts.map(PathBuf::from).collect(), (x * k, y * k));
            }
        }
    }
}

impl ClientDndGrabHandler for App {
    fn started(&mut self, source: Option<WlDataSource>, _icon: Option<WlSurface>, _seat: Seat<Self>) {
        let files = |s: &WlDataSource| with_source_metadata(s, |m| m.mime_types.iter().any(|t| t == URIS)).unwrap_or(false);
        self.gate.source = source.filter(files);
    }

    fn dropped(&mut self, _target: Option<WlSurface>, _validated: bool, _seat: Seat<Self>) {
        let Some(source) = self.gate.source.take() else { return };
        let (x, y) = self.shell.pointer_at();
        let at = (x as f64, y as f64);
        if !self.crosses(at) {
            return;
        }
        let Ok((mut read, write)) = std::io::pipe() else { return };
        source.send(URIS.into(), write.as_fd());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = (&mut read).take(1 << 20).read_to_end(&mut text);
            let _ = tx.send(String::from_utf8_lossy(&text).into_owned());
        });
        self.gate.list = Some((rx, at));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_list_of_addresses_gives_paths() {
        assert_eq!(super::files_in("file:///a%20b/%C5%BC%23.txt\r\n#x\nhttp://a/b\nfile://host/c"), [std::path::PathBuf::from("/a b/ż#.txt"), "/c".into()]);
    }
}
