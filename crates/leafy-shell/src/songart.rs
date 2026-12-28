//! What the shell knows about the playing song beyond its name: the small
//! cover beside the clock (from the picture the player names, the song's own
//! file, or the Music panel), its lyrics, and for the song popup the format
//! and whether it reaches the card unchanged. Read on threads; the cover is
//! kept at 96 px.

use crate::lyrics::Lyrics;
use crate::music::MusicPanel;
use leafy_core::media::Media;
use leafy_render::png::{self, Image};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

const SIDE: u32 = 96;
/// The one in the song popup.
const LARGE: u32 = 256;

type Found = (Option<(Image, Image)>, Lyrics);

#[derive(Default)]
pub struct SongArt {
    /// Whose cover `image` is.
    song: (String, String, String),
    image: Option<Arc<Image>>,
    large: Option<Arc<Image>>,
    coming: Option<Receiver<Found>>,
    lyrics: Lyrics,
    clock: f64,
    sound: Option<crate::dac::Probe>,
    asked: Option<(Instant, Option<Receiver<Option<crate::dac::Probe>>>)>,
}

impl SongArt {
    pub fn image(&self) -> Option<Arc<Image>> {
        self.image.clone()
    }

    pub fn large(&self) -> Option<Arc<Image>> {
        self.large.clone().or_else(|| self.image.clone())
    }

    /// Format and way to the card, for our own player.
    pub fn sound(&self) -> Option<&crate::dac::Probe> {
        self.sound.as_ref()
    }

    /// Timed lyrics are known.
    pub fn sings(&self) -> bool {
        self.lyrics.synced && !self.lyrics.is_empty()
    }

    pub fn lyrics(&self) -> &Lyrics {
        &self.lyrics
    }

    /// Where the song is: evened out, the player tells it in jerks.
    pub fn clock(&self) -> f64 {
        self.clock
    }

    pub fn run(&mut self, dt: f32, playing: bool, position: f64) {
        let off = position - self.clock;
        self.clock = if !playing || off.abs() > 1.0 { position } else { self.clock + dt as f64 + off * (1.0 - (-(dt as f64) * 5.0).exp()) };
    }

    /// `true` when something new is known.
    pub fn poll(&mut self, media: &Media, panel: &MusicPanel) -> bool {
        let mut fresh = false;
        if self.song.0 != media.title || self.song.1 != media.art || self.song.2 != media.file {
            *self = SongArt { song: (media.title.clone(), media.art.clone(), media.file.clone()), ..Default::default() };
            fresh = true;
            if (!media.art.is_empty() || !media.file.is_empty()) && !cfg!(test) {
                let (tx, rx) = channel();
                let art = std::path::PathBuf::from(&media.art);
                let file = std::path::PathBuf::from(&media.file);
                let read = move || {
                    let named = !file.as_os_str().is_empty();
                    let lyrics = if named { Lyrics::parse(&crate::music::lyrics_of(&file)) } else { Lyrics::default() };
                    // Only a picture of a sane size: the player names the file.
                    let ok = std::fs::metadata(&art).is_ok_and(|m| m.is_file() && m.len() < 32 << 20);
                    let picture = ok.then(|| png::load_image(&art)).flatten().map(Arc::new).or_else(|| named.then(|| crate::music::load_cover(&file)).flatten());
                    let sizes = picture.map(|i| (png::resize_cover(&i, SIDE, SIDE), png::resize_cover(&i, LARGE, LARGE)));
                    let _ = tx.send((sizes, lyrics));
                    leafy_core::mem::trim();
                };
                if std::thread::Builder::new().name("leafy-art".into()).spawn(read).is_ok() {
                    self.coming = Some(rx);
                }
            }
        }
        match self.coming.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok((images, lyrics))) => {
                let (small, large) = images.unzip();
                self.image = small.map(Arc::new);
                self.large = large.map(Arc::new);
                self.lyrics = lyrics;
                self.coming = None;
                fresh = true;
            }
            Some(Err(TryRecvError::Disconnected)) => self.coming = None,
            _ => {}
        }
        if self.image.is_none() && self.coming.is_none() && !media.title.is_empty() && panel.plays(&media.title) {
            self.image = panel.cover.as_ref().map(|c| Arc::new(png::resize_cover(c, SIDE, SIDE)));
            self.large = panel.cover.as_ref().map(|c| Arc::new(png::resize_cover(c, LARGE, LARGE)));
        }
        fresh
    }

    /// While the popup is open: how the song is played, asked every few
    /// seconds (`device`: the card it should go straight to).
    pub fn listen(&mut self, media: &Media, device: &str) -> bool {
        if media.file.is_empty() || !media.player.starts_with("mpv") || cfg!(test) {
            return false;
        }
        match self.asked.as_mut() {
            Some((_, waiting @ Some(_))) => match waiting.as_ref().map(|rx| rx.try_recv()) {
                Some(Ok(p)) => {
                    *waiting = None;
                    let new = p.as_ref().map(|p| (&p.format, &p.path)) != self.sound.as_ref().map(|p| (&p.format, &p.path));
                    self.sound = p;
                    return new;
                }
                Some(Err(TryRecvError::Disconnected)) => *waiting = None,
                _ => {}
            },
            Some((at, None)) if at.elapsed() < Duration::from_secs(if self.sound.is_some() { 4 } else { 1 }) => {}
            _ => {
                let (tx, rx) = channel();
                let (file, device) = (std::path::PathBuf::from(&media.file), if crate::dac::valid(device) { device.to_string() } else { String::new() });
                let _ = std::thread::Builder::new().name("leafy-sound".into()).spawn(move || {
                    let _ = tx.send(crate::dac::probe(&file, &device, false));
                });
                self.asked = Some((Instant::now(), Some(rx)));
            }
        }
        false
    }
}
