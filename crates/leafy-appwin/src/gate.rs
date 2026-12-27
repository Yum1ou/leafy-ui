//! Files dragged into the Sandbox and out of it. This part runs outside.
//!
//! Nothing inside ever learns a path from outside, and nothing that comes out
//! is trusted: links are not followed (they would name the user's own files),
//! only plain files and folders pass, and none stays executable. What comes
//! out is laid where the mouse was let go; the desktop outside remembers that
//! place itself, and only for one drag.

use std::io::{BufRead, BufReader, Error, Result, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

/// Where the desktop outside sends what is dropped on the sandbox's window,
/// whose connection belongs to process `pid`.
pub fn socket(pid: u32) -> PathBuf {
    leafy_core::paths::runtime_dir().join(format!("leafy-sandbox-{pid}.sock"))
}

fn fresh(dir: &Path) -> Result<PathBuf> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let d = dir.join(N.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_string());
    std::fs::create_dir(&d)?;
    Ok(d)
}

/// Copy the user's `files` in; the paths they have inside.
pub fn put_in(layer: &Path, files: &[PathBuf]) -> Result<Vec<PathBuf>> {
    // Made where nobody inside can see it, then moved in whole.
    let stage = fresh(&layer.join("stage"))?;
    let name = stage.file_name().unwrap_or_default().to_owned();
    let mut out = Vec::new();
    for f in files {
        let Some(n) = f.file_name() else { continue };
        let to = stage.join(n);
        leafy_core::fsio::copy(f, &to)?;
        if f.is_file() && crate::jail::is_program(f) {
            std::fs::set_permissions(&to, PermissionsExt::from_mode(0o755))?;
        }
        out.push(Path::new("/run/leafy/in").join(&name).join(n));
    }
    std::fs::rename(&stage, layer.join("in").join(&name))?;
    Ok(out)
}

/// A plain copy of what may be anything. Paths go through open folders, so
/// that a folder swapped for a link meanwhile changes nothing.
fn copy_untrusted(from: &Path, to: &Path, depth: u32) -> Result<()> {
    use std::os::fd::AsRawFd;
    let open = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(from);
    // (A link gives an error here: left behind.)
    let Ok(mut file) = open else { return Ok(()) };
    let kind = file.metadata()?.file_type();
    if kind.is_file() {
        let mut new = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(to)?;
        std::io::copy(&mut file, &mut new)?;
    } else if kind.is_dir() && depth < 64 {
        std::fs::create_dir(to)?;
        let here = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        for e in std::fs::read_dir(&here)?.flatten() {
            copy_untrusted(&here.join(e.file_name()), &to.join(e.file_name()), depth + 1)?;
        }
    }
    Ok(())
}

/// Take out folder `name` of `out`; the copies.
pub fn take_out(layer: &Path, name: &str) -> Result<Vec<PathBuf>> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::other("not a name"));
    }
    let to = fresh(&layer.join("taken"))?;
    let from = layer.join("out").join(name);
    if !std::fs::symlink_metadata(&from)?.is_dir() {
        return Err(Error::other("not a folder"));
    }
    copy_untrusted(&from, &to.join("files"), 0)?;
    std::fs::read_dir(to.join("files"))?.map(|e| e.map(|e| e.path())).collect()
}

/// Pass files both ways until the sandbox closes. `talk`: the desktop inside.
pub fn serve(layer: PathBuf, talk: UnixStream) {
    let path = socket(std::process::id());
    let _ = std::fs::remove_file(&path);
    if let (Ok(door), Ok(mut inside)) = (UnixListener::bind(&path), talk.try_clone()) {
        let layer = layer.clone();
        // "X Y", then a path a line, from the desktop outside.
        std::thread::spawn(move || {
            for client in door.incoming().flatten() {
                let mut lines = BufReader::new(client).lines().map_while(Result::ok);
                let Some(at) = lines.next() else { continue };
                let files: Vec<PathBuf> = lines.map(PathBuf::from).filter(|p| p.is_absolute()).collect();
                match put_in(&layer, &files) {
                    Ok(paths) => {
                        let list: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                        let _ = writeln!(inside, "drop {at}\t{}", list.join("\t"));
                    }
                    Err(e) => eprintln!("leafy-app sandbox: {e}"),
                }
            }
        });
    }
    for line in BufReader::new(talk).lines().map_while(Result::ok) {
        let Some(name) = line.strip_prefix("out ") else { continue };
        match take_out(&layer, name) {
            Ok(files) if !files.is_empty() => {
                let list: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
                crate::app::session_request(&format!("dropped {}", list.join("\t")));
            }
            Ok(_) => {}
            Err(e) => eprintln!("leafy-app sandbox: {e}"),
        }
    }
    let _ = std::fs::remove_file(&path);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_never_brings_out_what_it_names() {
        let d = std::env::temp_dir().join(format!("leafy-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for n in ["in", "out/7/sub", "stage", "taken", "mine"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        std::fs::write(d.join("mine/secret"), "s").unwrap();
        std::fs::write(d.join("out/7/sub/good"), "g").unwrap();
        std::fs::set_permissions(d.join("out/7/sub/good"), PermissionsExt::from_mode(0o755)).unwrap();
        for (to, at) in [("mine/secret", "out/7/a"), ("mine", "out/7/b"), ("mine", "out/9")] {
            std::os::unix::fs::symlink(d.join(to), d.join(at)).unwrap();
        }
        let got = take_out(&d, "7").unwrap();
        assert_eq!(got.len(), 1);
        let good = got[0].join("good");
        assert_eq!(std::fs::read_to_string(&good).unwrap(), "g");
        assert_eq!(std::fs::metadata(&good).unwrap().permissions().mode() & 0o111, 0);
        assert!(take_out(&d, "9").is_err() && take_out(&d, "../mine").is_err());
        let inside = put_in(&d, &[d.join("mine/secret")]).unwrap();
        assert!(inside[0].starts_with("/run/leafy/in") && d.join("in").read_dir().unwrap().count() == 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
