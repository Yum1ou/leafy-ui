//! Pictures of emoji straight from the system's Noto Color Emoji: the font
//! keeps a small PNG for each (tables `cmap`, `CBLC`, `CBDT`). Only what is
//! asked for is read, so ten megabytes of font never sit in memory.

use crate::png::{decode_png, Image};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub struct EmojiFont {
    file: File,
    cmap: Vec<u8>,
    /// Where the bitmap index is, and how long.
    index: (u64, usize),
    data: u64,
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// The system's font file, or none.
pub fn system_font() -> Option<PathBuf> {
    ["/usr/share/fonts/noto/NotoColorEmoji.ttf", "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf", "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

impl EmojiFont {
    pub fn open(path: &Path) -> Option<EmojiFont> {
        let mut file = File::open(path).ok()?;
        let mut head = [0u8; 12];
        file.read_exact(&mut head).ok()?;
        let mut dir = vec![0u8; u16_at(&head, 4)?.min(64) * 16];
        file.read_exact(&mut dir).ok()?;
        let table = |tag: &[u8]| dir.chunks_exact(16).find(|t| &t[..4] == tag).and_then(|t| Some((u32_at(t, 8)? as u64, u32_at(t, 12)?.min(1 << 20))));
        let (cmap, index, (data, _)) = (table(b"cmap")?, table(b"CBLC")?, table(b"CBDT")?);
        let cmap = read(&mut file, cmap.0, cmap.1)?;
        Some(EmojiFont { file, cmap, index, data })
    }

    fn glyph(&self, ch: char) -> Option<usize> {
        let (c, ch) = (&self.cmap, ch as usize);
        let at = (0..u16_at(c, 2)?).filter_map(|i| u32_at(c, 8 + i * 8)).find(|o| u16_at(c, *o) == Some(12))?;
        (0..u32_at(c, at + 12)?).map(|i| at + 16 + i * 12).find_map(|g| {
            let (from, to) = (u32_at(c, g)?, u32_at(c, g + 4)?);
            (from..=to).contains(&ch).then(|| Some(u32_at(c, g + 8)? + ch - from)).flatten()
        })
    }

    /// The emoji's picture (136 × 128 in Noto).
    pub fn picture(&mut self, ch: char) -> Option<Image> {
        let glyph = self.glyph(ch)?;
        let index = read(&mut self.file, self.index.0, self.index.1)?;
        let list = u32_at(&index, 8)?;
        for i in 0..u32_at(&index, 16)?.min(4096) {
            let e = list + i * 8;
            let (first, last) = (u16_at(&index, e)?, u16_at(&index, e + 2)?);
            if !(first..=last).contains(&glyph) {
                continue;
            }
            let sub = list + u32_at(&index, e + 4)?;
            // Offsets of four bytes, pictures with small metrics: what Noto has.
            if (u16_at(&index, sub)?, u16_at(&index, sub + 2)?) != (1, 17) {
                return None;
            }
            let k = sub + 8 + (glyph - first) * 4;
            let (from, to) = (u32_at(&index, k)?, u32_at(&index, k + 4)?);
            let len = to.checked_sub(from).filter(|l| (9..1 << 20).contains(l))?;
            let body = read(&mut self.file, self.data + (u32_at(&index, sub + 4)? + from) as u64, len)?;
            return decode_png(body.get(9..9 + u32_at(&body, 5)?)?);
        }
        None
    }
}

fn read(file: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    let mut out = vec![0; len];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut out).ok()?;
    Some(out)
}

/// Emoji side by side in cells of `cell` px, four to a row, premultiplied.
/// None without the font or when it lacks any of them.
pub fn sheet(chars: &[char], cell: usize) -> Option<Image> {
    let mut font = EmojiFont::open(&system_font()?)?;
    let (cols, rows) = (4, chars.len().div_ceil(4));
    let mut out = Image { width: (cols * cell) as u32, height: (rows * cell) as u32, rgba: vec![0; cols * rows * cell * cell * 4] };
    for (i, ch) in chars.iter().enumerate() {
        let img = font.picture(*ch)?;
        let (w, h) = (img.width as usize, img.height as usize);
        let (x0, y0) = ((i % 4) * cell + cell.saturating_sub(w) / 2, (i / 4) * cell + cell.saturating_sub(h) / 2);
        for y in 0..h.min(cell) {
            for x in 0..w.min(cell) {
                let s = &img.rgba[(y * w + x) * 4..][..4];
                let d = ((y0 + y) * cols * cell + x0 + x) * 4;
                for c in 0..3 {
                    out.rgba[d + c] = (s[c] as u16 * s[3] as u16 / 255) as u8;
                }
                out.rgba[d + 3] = s[3];
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_come_out_of_the_system_font() {
        // Nothing to check on a machine without it.
        let Some(path) = system_font() else { return };
        let mut font = EmojiFont::open(&path).unwrap();
        let heart = font.picture('💜').unwrap();
        assert!(heart.width > 60 && heart.height > 60);
        let mid = &heart.rgba[((heart.height / 2 * heart.width + heart.width / 2) * 4) as usize..][..4];
        assert!(mid[3] == 255 && mid[2] > mid[1], "purple in the middle: {mid:?}");
        assert!(font.picture('\u{e000}').is_none());
        assert_eq!(sheet(&['🌸', '⭐', '🌈', '🎵', '🌙'], 144).unwrap().height, 288);
    }
}
