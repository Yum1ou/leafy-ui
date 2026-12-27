//! File operations that must not lose anything: saving, copying, moving and
//! the trash (freedesktop.org Trash specification 1.0).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const EXDEV: i32 = 18;

/// Something is there, a dangling symlink included (`Path::exists` follows
/// the link and says no, and a rename would then replace it).
pub fn taken(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// `name`, else `name (2)`…: the first free path in `dir`. `label` makes the
/// stem of the nth try.
fn free_path(dir: &Path, name: &str, label: impl Fn(&str, usize) -> String) -> PathBuf {
    let first = dir.join(name);
    if !taken(&first) {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
        _ => (name, String::new()),
    };
    (1..).map(|n| dir.join(format!("{}{ext}", label(stem, n)))).find(|p| !taken(p)).expect("endless names")
}

/// A free path in `dir` for a pasted or created `name`.
pub fn free_copy_path(dir: &Path, name: &str) -> PathBuf {
    free_path(dir, name, |stem, n| { let c = crate::i18n::t("copy"); if n == 1 { format!("{stem} ({c})") } else { format!("{stem} ({c} {n})") } })
}

/// Save `bytes` to `path` so that a full disk or a crash leaves the old file
/// whole: written beside it, then renamed over it. Links stay links (the
/// file they point to is replaced) and the mode is kept. Where a rename
/// would lose something (hard links, another owner) or the folder is closed
/// to us, the file is written in place.
pub fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let old = match std::fs::metadata(&real) {
        Ok(m) => {
            // A read-only file must refuse, though its folder would allow a rename.
            std::fs::OpenOptions::new().write(true).open(&real)?;
            Some(m)
        }
        // New, or a dangling link: let the plain write make its target.
        Err(_) if taken(path) => return std::fs::write(path, bytes),
        Err(_) => None,
    };
    let in_place = old.as_ref().is_some_and(|m| !m.is_file() || m.nlink() > 1 || m.uid() != uid());
    let (Some(dir), Some(name)) = (real.parent(), real.file_name()) else {
        return std::fs::write(&real, bytes);
    };
    if in_place {
        return std::fs::write(&real, bytes);
    }
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = dir.join(tmp_name);
    let mode = old.as_ref().map_or(0o666, |m| m.mode() & 0o7777);
    let mut file = match std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp) {
        Ok(f) => f,
        Err(_) => return std::fs::write(&real, bytes),
    };
    let done = (|| {
        file.write_all(bytes)?;
        if let Some(m) = &old {
            // The umask may have cut the mode; FAT has none to set.
            let _ = file.set_permissions(m.permissions());
        }
        file.sync_data()?;
        std::fs::rename(&tmp, &real)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// How far a long copy is, read by the window while a thread works, and the
/// way to stop it.
#[derive(Debug, Default)]
pub struct Progress {
    /// Bytes written, of how many. Zero while that is not known.
    pub done: AtomicU64,
    pub total: AtomicU64,
    stop: AtomicBool,
}

impl Progress {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// 0…1, once the total is known.
    pub fn part(&self) -> Option<f32> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.done.load(Ordering::Relaxed) as f64 / total as f64).min(1.0) as f32)
    }

    fn check(&self) -> io::Result<()> {
        if self.stopped() {
            return Err(io::Error::other(crate::i18n::t("Cancelled")));
        }
        Ok(())
    }
}

/// Bytes in a file or a whole folder (links count as nothing).
pub fn size_of(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.is_dir() {
        std::fs::read_dir(path).map_or(0, |d| d.flatten().map(|e| size_of(&e.path())).sum())
    } else if meta.is_file() {
        meta.len()
    } else {
        0
    }
}

/// Copy a file, a link (as a link) or a whole folder to `target`, which must
/// not exist. Nothing half-copied is left behind on an error.
pub fn copy(source: &Path, target: &Path) -> io::Result<()> {
    copy_with(source, target, &Progress::default())
}

/// [`copy`] that counts its bytes and can be stopped.
pub fn copy_with(source: &Path, target: &Path, progress: &Progress) -> io::Result<()> {
    if taken(target) {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    // Into itself: the copy would find its own copy, without end.
    let real = |p: &Path| std::fs::canonicalize(p);
    if std::fs::symlink_metadata(source)?.is_dir() {
        if let Some(parent) = target.parent() {
            if real(parent)?.starts_with(real(source)?) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::i18n::t("A folder cannot go into itself")));
            }
        }
    }
    let done = copy_tree(source, target, progress);
    if done.is_err() {
        let _ = remove(target);
    }
    done
}

/// One file, a piece at a time: the kernel still copies within the disk
/// (or shares the blocks), and stopping need not wait for a whole film.
fn copy_file(source: &Path, target: &Path, meta: &std::fs::Metadata, progress: &Progress) -> io::Result<()> {
    use std::io::Read;
    let mut from = std::fs::File::open(source)?;
    let mut to = std::fs::OpenOptions::new().write(true).create_new(true).open(target)?;
    loop {
        progress.check()?;
        let n = io::copy(&mut Read::by_ref(&mut from).take(8 << 20), &mut to)?;
        if n == 0 {
            break;
        }
        progress.done.fetch_add(n, Ordering::Relaxed);
    }
    // FAT has neither modes nor exact times.
    let _ = to.set_permissions(meta.permissions());
    if let Ok(time) = meta.modified() {
        let _ = to.set_modified(time);
    }
    Ok(())
}

fn copy_tree(source: &Path, target: &Path, progress: &Progress) -> io::Result<()> {
    progress.check()?;
    let meta = std::fs::symlink_metadata(source)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(source)?, target)
    } else if kind.is_dir() {
        std::fs::create_dir(target)?;
        for entry in std::fs::read_dir(source)? {
            let entry = entry?;
            copy_tree(&entry.path(), &target.join(entry.file_name()), progress)?;
        }
        // Last: a read-only folder could not be filled. FAT has no modes.
        let _ = std::fs::set_permissions(target, meta.permissions());
        Ok(())
    } else if kind.is_file() {
        copy_file(source, target, &meta, progress)
    } else {
        // Reading a pipe or a device would wait for ever.
        Err(io::Error::new(io::ErrorKind::Unsupported, source.display().to_string()))
    }
}

/// Move to `target`, which must not exist. Onto another drive this copies,
/// and removes the source only once everything has arrived.
pub fn relocate(source: &Path, target: &Path) -> io::Result<()> {
    relocate_with(source, target, &Progress::default())
}

/// [`relocate`] that counts its bytes and can be stopped while it copies.
pub fn relocate_with(source: &Path, target: &Path, progress: &Progress) -> io::Result<()> {
    if taken(target) {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    match std::fs::rename(source, target) {
        Err(e) if e.raw_os_error() == Some(EXDEV) => {
            progress.total.fetch_add(size_of(source), Ordering::Relaxed);
            copy_with(source, target, progress)?;
            remove(source)
        }
        other => other,
    }
}

/// Delete for good. A link goes, never what it points to.
pub fn remove(path: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

fn uid() -> u32 {
    std::fs::metadata("/proc/self").map_or(u32::MAX, |m| m.uid())
}

/// The trash in the home folder.
pub fn home_trash() -> PathBuf {
    let set = |k: &str| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    set("XDG_DATA_HOME").unwrap_or_else(|| set("HOME").unwrap_or_default().join(".local/share")).join("Trash")
}

/// The trash `path` lies in (its home or a drive's own), if any.
pub fn trash_of(path: &Path) -> Option<PathBuf> {
    let home = home_trash();
    if path.starts_with(&home) {
        return Some(home);
    }
    let own = format!(".Trash-{}", uid());
    path.ancestors().find(|p| p.file_name().is_some_and(|n| n == own.as_str())).map(Path::to_path_buf)
}

/// Move to the trash, with the note other file managers restore it by.
/// Things on another drive go to that drive's own trash.
pub fn trash(path: &Path) -> io::Result<PathBuf> {
    trash_to(&home_trash(), path)
}

fn trash_to(home: &Path, path: &Path) -> io::Result<PathBuf> {
    let dev = |p: &Path| std::fs::symlink_metadata(p).map(|m| m.dev());
    let name = path.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let parent = path.parent().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    std::fs::create_dir_all(home)?;
    let here = dev(path)?;
    let (bin, noted) = if here == dev(home)? {
        (home.to_path_buf(), path.to_path_buf())
    } else {
        let top = parent.ancestors().take_while(|p| dev(p).is_ok_and(|d| d == here)).last().unwrap_or(parent);
        (top.join(format!(".Trash-{}", uid())), path.strip_prefix(top).unwrap_or(path).to_path_buf())
    };
    let (files, info) = (bin.join("files"), bin.join("info"));
    for dir in [&bin, &files, &info] {
        if !dir.is_dir() {
            std::fs::DirBuilder::new().mode_private().create(dir)?;
        }
    }
    let name = name.to_string_lossy();
    let body = format!("[Trash Info]\nPath={}\nDeletionDate={}\n", percent(&noted), local_stamp());
    // The note goes first and claims the name, as the specification asks.
    loop {
        let dest = free_path(&files, &name, |stem, n| format!("{stem}_{n}"));
        let dest_name = dest.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let mut dest = dest;
        let mut note = info.join(format!("{dest_name}.trashinfo"));
        let mut n = 1;
        // A stale note (its file is gone) must not be overwritten either.
        while taken(&note) || taken(&dest) {
            dest = files.join(format!("{n}_{dest_name}"));
            note = info.join(format!("{n}_{dest_name}.trashinfo"));
            n += 1;
        }
        let mut f = match std::fs::OpenOptions::new().write(true).create_new(true).open(&note) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let done = f.write_all(body.as_bytes()).and_then(|_| std::fs::rename(path, &dest));
        if done.is_err() {
            let _ = std::fs::remove_file(&note);
        }
        return done.map(|_| dest);
    }
}

/// The trash of the drive mounted at `top`, if it has one.
pub fn drive_trash(top: &Path) -> Option<PathBuf> {
    Some(top.join(format!(".Trash-{}", uid()))).filter(|t| t.join("files").is_dir())
}

/// The note of a thing in a trash.
fn note_of(path: &Path) -> Option<PathBuf> {
    let bin = trash_of(path).or_else(|| path.parent()?.parent().map(Path::to_path_buf))?;
    if path.parent() != Some(bin.join("files").as_path()) {
        return None;
    }
    let mut note = path.file_name()?.to_os_string();
    note.push(".trashinfo");
    Some(bin.join("info").join(note))
}

/// Put a thing from a trash back where it was (beside whatever has taken
/// its name since) and say where that is.
pub fn restore(path: &Path) -> io::Result<PathBuf> {
    let lost = || io::Error::new(io::ErrorKind::NotFound, crate::i18n::t("Its old place is not known"));
    let note = note_of(path).ok_or_else(lost)?;
    let text = std::fs::read_to_string(&note).map_err(|_| lost())?;
    let old = text.lines().find_map(|l| l.strip_prefix("Path=")).map(unpercent).filter(|p| p.file_name().is_some()).ok_or_else(lost)?;
    // On a drive's own trash the path counts from the drive's top.
    let old = if old.is_absolute() {
        old
    } else {
        note.ancestors().nth(3).ok_or_else(lost)?.join(old)
    };
    let dir = old.parent().ok_or_else(lost)?;
    std::fs::create_dir_all(dir)?;
    let target = free_copy_path(dir, &old.file_name().unwrap_or_default().to_string_lossy());
    relocate(path, &target)?;
    let _ = std::fs::remove_file(note);
    Ok(target)
}

/// Delete something that is in a trash for good, its note included.
pub fn erase_trashed(path: &Path) -> io::Result<()> {
    let note = note_of(path);
    remove(path)?;
    if let Some(note) = note {
        let _ = std::fs::remove_file(note);
    }
    Ok(())
}

trait Private {
    fn mode_private(&mut self) -> &mut Self;
}
impl Private for std::fs::DirBuilder {
    fn mode_private(&mut self) -> &mut Self {
        use std::os::unix::fs::DirBuilderExt;
        self.mode(0o700)
    }
}

/// A path as in a URL: what is not plain ASCII becomes `%XX`.
fn percent(path: &Path) -> String {
    let mut out = String::new();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn unpercent(s: &str) -> PathBuf {
    let b = s.trim().as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (b[i], b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c))) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    PathBuf::from(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(out))
}

/// Local time as `YYYY-MM-DDThh:mm:ss`.
fn local_stamp() -> String {
    /// glibc and musl agree on these; the rest is only room.
    #[repr(C)]
    struct Tm {
        sec: i32,
        min: i32,
        hour: i32,
        mday: i32,
        mon: i32,
        year: i32,
        rest: [u64; 8],
    }
    extern "C" {
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut tm = Tm { sec: 0, min: 0, hour: 0, mday: 1, mon: 0, year: 70, rest: [0; 8] };
    // SAFETY: both pointers are ours and `Tm` is larger than libc's `tm`.
    unsafe { localtime_r(&now, &mut tm) };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("leafy-fsio-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn saving_keeps_links_modes_and_hard_links() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let d = dir("save");
        let real = d.join("real.conf");
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&real, d.join("link.conf")).unwrap();
        save(&d.join("link.conf"), b"new").unwrap();
        assert!(fs::symlink_metadata(d.join("link.conf")).unwrap().is_symlink());
        assert_eq!(fs::read(&real).unwrap(), b"new");
        assert_eq!(fs::metadata(&real).unwrap().mode() & 0o777, 0o640);
        fs::hard_link(&real, d.join("twin")).unwrap();
        save(&real, b"both").unwrap();
        assert_eq!(fs::read(d.join("twin")).unwrap(), b"both");
        fs::remove_file(d.join("twin")).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o440)).unwrap();
        if uid() != 0 {
            assert_eq!(save(&real, b"no").unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
        save(&d.join("fresh"), b"1").unwrap();
        assert_eq!(fs::read_dir(&d).unwrap().count(), 3, "no temporary file is left");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_is_not_copied_into_itself_and_links_stay_links() {
        let d = dir("copy");
        let a = d.join("a");
        fs::create_dir_all(a.join("in")).unwrap();
        fs::write(a.join("f"), "x").unwrap();
        std::os::unix::fs::symlink("nowhere", a.join("dangling")).unwrap();
        assert!(copy(&a, &a.join("in/a")).is_err());
        assert!(!taken(&a.join("in/a")));
        copy(&a, &d.join("b")).unwrap();
        assert_eq!(fs::read_link(d.join("b/dangling")).unwrap(), Path::new("nowhere"));
        assert_eq!(fs::metadata(a.join("f")).unwrap().modified().unwrap(), fs::metadata(d.join("b/f")).unwrap().modified().unwrap());
        assert!(relocate(&a, &d.join("b")).is_err(), "never over something");
        assert!(relocate(&a, &d.join("b/dangling")).is_err());
        assert_eq!(free_copy_path(&d, "a"), d.join("a (copy)"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn two_files_of_one_name_both_survive_in_the_trash() {
        let d = dir("trash");
        let bin = d.join("Trash");
        for text in ["one", "two"] {
            fs::write(d.join("zażółć 1.txt"), text).unwrap();
            trash_to(&bin, &d.join("zażółć 1.txt")).unwrap();
        }
        assert_eq!(fs::read(bin.join("files/zażółć 1.txt")).unwrap(), b"one");
        assert_eq!(fs::read(bin.join("files/zażółć 1_1.txt")).unwrap(), b"two");
        let note = fs::read_to_string(bin.join("info/zażółć 1_1.txt.trashinfo")).unwrap();
        assert!(note.contains("/za%C5%BC%C3%B3%C5%82%C4%87%201.txt\n"), "{note}");
        let date = note.lines().find_map(|l| l.strip_prefix("DeletionDate=")).unwrap();
        assert!(date.len() == 19 && date.as_bytes()[10] == b'T' && date.starts_with("20"), "{date}");
        assert!(trash_to(&bin, &d.join("missing")).is_err());
        assert_eq!(fs::read_dir(bin.join("info")).unwrap().count(), 2, "no note without its file");
        // Back again, not over a new file of that name.
        assert_eq!(restore(&bin.join("files/zażółć 1.txt")).unwrap(), d.join("zażółć 1.txt"));
        assert_eq!(restore(&bin.join("files/zażółć 1_1.txt")).unwrap(), d.join("zażółć 1 (copy).txt"));
        assert_eq!(fs::read(d.join("zażółć 1.txt")).unwrap(), b"one");
        assert_eq!(fs::read_dir(bin.join("info")).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&d);
    }

    /// `/dev/shm` is another file system than the temp folder on most
    /// machines, or the same one: both ways the move must be whole.
    #[test]
    fn moving_to_another_drive_removes_the_source_and_uses_its_own_trash() {
        let d = dir("move");
        let shm = PathBuf::from(format!("/dev/shm/leafy-fsio-{}", std::process::id()));
        if fs::create_dir_all(&shm).is_err() {
            return;
        }
        fs::create_dir_all(shm.join("s/t")).unwrap();
        fs::write(shm.join("s/t/f"), "x").unwrap();
        let home = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../target");
        let there = home.join(format!("leafy-fsio-{}", std::process::id()));
        if home.is_dir() {
            relocate(&shm.join("s"), &there).unwrap();
            assert_eq!(fs::read(there.join("t/f")).unwrap(), b"x");
            assert!(!taken(&shm.join("s")));
            let _ = fs::remove_dir_all(&there);
        }
        let _ = fs::remove_dir_all(&shm);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_copy_counts_its_bytes_and_can_be_stopped() {
        let dir = std::env::temp_dir().join(format!("leafy-progress-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/one"), vec![7; 9_000_000]).unwrap();
        std::fs::write(dir.join("a/b/two"), b"12345").unwrap();
        assert_eq!(size_of(&dir.join("a")), 9_000_005);
        let p = Progress::default();
        copy_with(&dir.join("a"), &dir.join("c"), &p).unwrap();
        assert_eq!(p.done.load(Ordering::Relaxed), 9_000_005);
        assert_eq!(std::fs::read(dir.join("c/one")).unwrap().len(), 9_000_000);
        p.stop();
        assert!(copy_with(&dir.join("a"), &dir.join("d"), &p).is_err());
        assert!(!dir.join("d").exists() && dir.join("a/one").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
