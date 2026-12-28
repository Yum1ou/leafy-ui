//! Leafy Music's own mpv, asked over its socket
//! (`$XDG_RUNTIME_DIR/leafy-mpv.sock`): one per session.

use crate::json::J;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

pub fn socket() -> PathBuf {
    crate::paths::runtime_dir().join("leafy-mpv.sock")
}

pub fn connect() -> Option<UnixStream> {
    let stream = UnixStream::connect(socket()).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    Some(stream)
}

/// Several properties over one connection, in order.
pub fn properties(names: &[&str]) -> Option<Vec<Option<J>>> {
    let mut stream = connect()?;
    let ask: String = names.iter().map(|n| format!("{{\"command\":[\"get_property\",\"{n}\"]}}\n")).collect();
    stream.write_all(ask.as_bytes()).ok()?;
    let mut reader = BufReader::new(stream);
    let mut out = Vec::with_capacity(names.len());
    // Event lines can come in between; answers are the ones with "error".
    for _ in 0..names.len() + 16 {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line.contains("\"error\"") {
            out.push(crate::json::parse(line.trim()).and_then(|v| v.get("data").cloned()));
            if out.len() == names.len() {
                return Some(out);
            }
        }
    }
    None
}

pub fn property(name: &str) -> Option<J> {
    properties(&[name])?.pop()?
}

/// The local file it plays right now and how far, in seconds; `None` while
/// it is paused, still opening or not there.
pub fn playing() -> Option<(PathBuf, f64)> {
    let got = properties(&["path", "time-pos", "pause", "core-idle"])?;
    let [path, at, pause, idle] = <[Option<J>; 4]>::try_from(got).ok()?;
    if pause?.bool()? || idle?.bool()? {
        return None;
    }
    let path = PathBuf::from(path?.str()?);
    path.is_absolute().then_some((path, at?.num()?.max(0.0)))
}

/// Songs overlap by so many seconds from now on (`assets/music.lua`).
pub fn fade(seconds: u32) {
    if let Some(mut s) = connect() {
        let _ = s.write_all(format!("{{\"command\":[\"script-message\",\"leafy-fade\",\"{seconds}\"]}}\n").as_bytes());
        // (Taken when it is answered.)
        let _ = BufReader::new(s).read_line(&mut String::new());
    }
}
