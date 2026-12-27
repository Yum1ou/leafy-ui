//! The small cover beside the clock: from the file the player names, or the
//! one the Music panel already has for the same song. Read on a thread, kept
//! at 96 px.

use crate::music::MusicPanel;
use leafy_core::media::Media;
use leafy_render::png::{self, Image};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;

const SIDE: u32 = 96;
/// The one in the song popup.
const LARGE: u32 = 256;

#[derive(Default)]
pub struct SongArt {
    /// Whose cover `image` is.
    song: (String, String),
    image: Option<Arc<Image>>,
    large: Option<Arc<Image>>,
    coming: Option<Receiver<Option<(Image, Image)>>>,
}

impl SongArt {
    pub fn image(&self) -> Option<Arc<Image>> {
        self.image.clone()
    }

    pub fn large(&self) -> Option<Arc<Image>> {
        self.large.clone().or_else(|| self.image.clone())
    }

    pub fn poll(&mut self, media: &Media, panel: &MusicPanel) {
        if self.song.0 != media.title || self.song.1 != media.art {
            self.song = (media.title.clone(), media.art.clone());
            self.image = None;
            self.large = None;
            self.coming = None;
            if !media.art.is_empty() && !cfg!(test) {
                let (tx, rx) = channel();
                let path = std::path::PathBuf::from(&media.art);
                let read = move || {
                    // Only a picture of a sane size: the player names the file.
                    let ok = std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() < 32 << 20);
                    let small = ok.then(|| png::load_image(&path)).flatten().map(|i| (png::resize_cover(&i, SIDE, SIDE), png::resize_cover(&i, LARGE, LARGE)));
                    let _ = tx.send(small);
                    leafy_core::mem::trim();
                };
                if std::thread::Builder::new().name("leafy-art".into()).spawn(read).is_ok() {
                    self.coming = Some(rx);
                }
            }
        }
        match self.coming.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(image)) => {
                let (small, large) = image.unzip();
                self.image = small.map(Arc::new);
                self.large = large.map(Arc::new);
                self.coming = None;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => self.coming = None,
            _ => {}
        }
        if self.image.is_none() && self.coming.is_none() && !media.title.is_empty() && panel.plays(&media.title) {
            self.image = panel.cover.as_ref().map(|c| Arc::new(png::resize_cover(c, SIDE, SIDE)));
            self.large = panel.cover.as_ref().map(|c| Arc::new(png::resize_cover(c, LARGE, LARGE)));
        }
    }
}
