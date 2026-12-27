//! Small covers for the music list. Only the rows on screen ask for one; it
//! is read out of the song's own tags on a thread, made tiny, and kept on
//! disk by album, so the next time is a 27 KB read.

use leafy_render::png::Image;
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Pixels across: a 44 px tile at scale 2.
const SIDE: u32 = 96;
/// Kept in memory (36 KB each).
const KEEP: usize = 72;
/// Waiting at most: rows scrolled past are forgotten.
const QUEUE: usize = 24;
const WORKERS: usize = 2;
const FADE: f32 = 0.18;

struct Tiny {
    image: Option<Arc<Image>>,
    used: u64,
    since: Instant,
}

#[derive(Default)]
struct Queue {
    songs: Vec<(u64, PathBuf)>,
    workers: usize,
}

#[derive(Default)]
pub struct Covers {
    have: HashMap<u64, Tiny>,
    asked: HashSet<u64>,
    queue: Arc<Mutex<Queue>>,
    done: Option<(Sender<(u64, Option<Image>)>, Receiver<(u64, Option<Image>)>)>,
    clock: u64,
}

/// One picture for an album; songs without one are told apart.
pub fn key(artist: &str, album: &str, path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if album.is_empty() {
        path.hash(&mut h);
    } else {
        (artist, album, path.parent()).hash(&mut h);
    }
    h.finish()
}

impl Covers {
    /// The cover and how far it has faded in, or `None` while it is being
    /// read (and when there is none).
    pub fn get(&mut self, key: u64, path: &Path) -> Option<(Arc<Image>, f32)> {
        self.clock += 1;
        if let Some(t) = self.have.get_mut(&key) {
            t.used = self.clock;
            let a = (t.since.elapsed().as_secs_f32() / FADE).min(1.0);
            return t.image.clone().map(|i| (i, a));
        }
        if self.asked.insert(key) {
            let tx = self.done.get_or_insert_with(channel).0.clone();
            let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            q.songs.push((key, path.to_path_buf()));
            while q.songs.len() > QUEUE {
                let (old, _) = q.songs.remove(0);
                self.asked.remove(&old);
            }
            if q.workers < WORKERS {
                q.workers += 1;
                let queue = self.queue.clone();
                std::thread::spawn(move || work(&queue, &tx));
            }
        }
        None
    }

    /// Take in what the threads have read. `true` when something new came.
    pub fn poll(&mut self) -> bool {
        let Some((_, rx)) = &self.done else { return false };
        let mut new = false;
        while let Ok((key, image)) = rx.try_recv() {
            self.asked.remove(&key);
            self.clock += 1;
            self.have.insert(key, Tiny { image: image.map(Arc::new), used: self.clock, since: Instant::now() });
            new = true;
        }
        while self.have.len() > KEEP {
            let Some(old) = self.have.iter().min_by_key(|(_, t)| t.used).map(|(k, _)| *k) else { break };
            self.have.remove(&old);
        }
        new
    }

    pub fn is_loading(&self) -> bool {
        !self.asked.is_empty()
    }

    pub fn is_fading(&self) -> bool {
        self.have.values().any(|t| t.image.is_some() && t.since.elapsed().as_secs_f32() < FADE)
    }
}

/// The newest wish first; the thread ends with the last one.
fn work(queue: &Mutex<Queue>, tx: &Sender<(u64, Option<Image>)>) {
    loop {
        let next = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            let next = q.songs.pop();
            if next.is_none() {
                q.workers -= 1;
            }
            next
        };
        let Some((key, path)) = next else { return };
        if tx.send((key, tiny(key, &path))).is_err() {
            queue.lock().unwrap_or_else(|e| e.into_inner()).workers -= 1;
            return;
        }
    }
}

fn tiny(key: u64, song: &Path) -> Option<Image> {
    let file = leafy_core::paths::cache_dir().join("covers-small").join(format!("{key:016x}.rgb"));
    let len = (SIDE * SIDE) as usize;
    if let Ok(rgb) = std::fs::read(&file) {
        if rgb.len() == len * 3 {
            return Some(Image { width: SIDE, height: SIDE, rgba: rgb.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() });
        }
    }
    let picture = embedded(song).or_else(|| beside(song)).or_else(|| by_ffmpeg(song))?;
    let size = format!("{SIDE}x{SIDE}");
    let mut magick = Command::new("magick")
        // (A JPEG is read at a fraction of its size: much quicker.)
        .args(["-define", &format!("jpeg:size={}x{}", SIDE * 2, SIDE * 2), "-[0]", "-resize", &format!("{size}^"), "-gravity", "center", "-extent", &size])
        .args(["-background", "black", "-alpha", "remove", "-colorspace", "sRGB", "-depth", "8", "rgb:-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut to = magick.stdin.take()?;
    let writer = std::thread::spawn(move || {
        let _ = to.write_all(&picture);
    });
    let out = magick.wait_with_output().ok()?;
    let _ = writer.join();
    if out.stdout.len() != len * 3 {
        return None;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = leafy_core::fsio::save(&file, &out.stdout);
    Some(Image { width: SIDE, height: SIDE, rgba: out.stdout.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() })
}

/// The picture in a FLAC file's tags.
fn embedded(song: &Path) -> Option<Vec<u8>> {
    let mut f = std::fs::File::open(song).ok()?;
    let mut four = [0u8; 4];
    f.read_exact(&mut four).ok()?;
    if &four != b"fLaC" {
        return None;
    }
    loop {
        f.read_exact(&mut four).ok()?;
        let len = u32::from_be_bytes([0, four[1], four[2], four[3]]);
        if four[0] & 0x7f == 6 {
            let mut block = vec![0u8; len as usize];
            f.read_exact(&mut block).ok()?;
            return picture(&block);
        }
        if four[0] & 0x80 != 0 {
            return None;
        }
        f.seek(SeekFrom::Current(len as i64)).ok()?;
    }
}

/// Kind, type, description, four numbers, then the picture's own bytes.
fn picture(block: &[u8]) -> Option<Vec<u8>> {
    let num = |at: usize| Some(u32::from_be_bytes(block.get(at..at + 4)?.try_into().ok()?) as usize);
    let mut at = 4;
    at += 4 + num(at)?;
    at += 4 + num(at)?;
    at += 16;
    let len = num(at)?;
    Some(block.get(at + 4..(at + 4).checked_add(len)?)?.to_vec())
}

/// `cover.jpg` and the like in the song's folder.
fn beside(song: &Path) -> Option<Vec<u8>> {
    let dir = song.parent()?;
    ["cover.jpg", "folder.jpg", "cover.png", "Cover.jpg", "Folder.jpg", "front.jpg"].iter().find_map(|n| std::fs::read(dir.join(n)).ok())
}

/// Any other kind of file: ffmpeg copies its picture out.
fn by_ffmpeg(song: &Path) -> Option<Vec<u8>> {
    if song.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac")) {
        return None;
    }
    let out = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(song).args(["-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "image2pipe", "-"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    (!out.stdout.is_empty()).then_some(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_block_gives_its_bytes_and_a_broken_one_nothing() {
        let mut b = vec![0, 0, 0, 3];
        for s in ["image/jpeg", "opis"] {
            b.extend((s.len() as u32).to_be_bytes());
            b.extend(s.as_bytes());
        }
        b.extend([0; 16]);
        b.extend(4u32.to_be_bytes());
        b.extend(b"JPEG");
        assert_eq!(picture(&b).as_deref(), Some(&b"JPEG"[..]));
        assert_eq!(picture(&b[..b.len() - 1]), None);
        assert_eq!(picture(&[0, 0, 0, 3, 255, 255, 255, 255]), None);
    }

    #[test]
    fn an_album_shares_one_cover() {
        let k = |album: &str, p: &str| key("Zespół", album, Path::new(p));
        assert_eq!(k("Płyta", "/m/a.flac"), k("Płyta", "/m/b.flac"));
        assert_ne!(k("", "/m/a.flac"), k("", "/m/b.flac"));
    }
}
