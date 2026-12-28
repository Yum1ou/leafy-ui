//! Pictures of emoji straight from the system's Noto Color Emoji, or the set
//! chosen in the settings: the font keeps a small PNG for each (tables `cmap`,
//! `CBLC` and `CBDT`, or `sbix` as Apple's and Noto's 3D ones). Only what is
//! asked for is read, so ten megabytes of font never sit in memory.

use crate::png::{decode_png, Image};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

pub struct EmojiFont {
    file: File,
    cmap: Vec<u8>,
    kind: Kind,
}

enum Kind {
    /// Where the bitmap index is, how long, and the pictures.
    Cbdt { index: (u64, usize), data: u64 },
    /// The strike that is read, and the number of glyphs.
    Sbix { strike: u64, glyphs: usize },
}

/// The set chosen in the settings.
pub fn chosen_font() -> PathBuf {
    leafy_core::paths::data_dir().parent().map(|p| p.join("fonts")).unwrap_or_default().join("leafy-emoji.ttf")
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// The font file emoji come from, or none.
pub fn system_font() -> Option<PathBuf> {
    let own = chosen_font();
    if own.is_file() {
        return Some(own);
    }
    ["/usr/share/fonts/noto/NotoColorEmoji.ttf", "/usr/share/fonts/truetype/noto/NotoColorEmoji.ttf", "/usr/share/fonts/google-noto-color-emoji-fonts/NotoColorEmoji.ttf", "/usr/share/fonts/noto-emoji/NotoColorEmoji.ttf"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
}

impl EmojiFont {
    pub fn open(path: &Path) -> Option<EmojiFont> {
        let mut file = File::open(path).ok()?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head).ok()?;
        let mut start = 0;
        if &head[..4] == b"ttcf" {
            // Several fonts in one file: the first.
            start = u32_at(&head, 12)? as u64;
            file.seek(SeekFrom::Start(start)).ok()?;
            file.read_exact(&mut head).ok()?;
        }
        file.seek(SeekFrom::Start(start + 12)).ok()?;
        let mut dir = vec![0u8; u16_at(&head, 4)?.min(64) * 16];
        file.read_exact(&mut dir).ok()?;
        let table = |tag: &[u8]| dir.chunks_exact(16).find(|t| &t[..4] == tag).and_then(|t| Some((u32_at(t, 8)? as u64, u32_at(t, 12)?.min(1 << 20))));
        let cmap = table(b"cmap")?;
        let kind = if let (Some(index), Some((data, _))) = (table(b"CBLC"), table(b"CBDT")) {
            Kind::Cbdt { index, data }
        } else {
            let (at, glyphs) = (table(b"sbix")?.0, u16_at(&read(&mut file, table(b"maxp")?.0, 6)?, 4)?);
            let n = u32_at(&read(&mut file, at, 8)?, 4)?.min(32);
            let offsets = read(&mut file, at + 8, n * 4)?;
            let mut strikes = Vec::new();
            for i in 0..n {
                let strike = at + u32_at(&offsets, i * 4)? as u64;
                strikes.push((u16_at(&read(&mut file, strike, 4)?, 0)?, strike));
            }
            // The smallest that is sharp enough, else the largest.
            strikes.sort();
            let strike = strikes.iter().find(|s| s.0 >= 96).or(strikes.last())?.1;
            Kind::Sbix { strike, glyphs }
        };
        let cmap = read(&mut file, cmap.0, cmap.1)?;
        Some(EmojiFont { file, cmap, kind })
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
        let (index, data) = match self.kind {
            Kind::Sbix { strike, glyphs } => return self.from_strike(strike, glyphs, glyph, true),
            Kind::Cbdt { index, data } => (read(&mut self.file, index.0, index.1)?, data),
        };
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
            let body = read(&mut self.file, data + (u32_at(&index, sub + 4)? + from) as u64, len)?;
            return decode_png(body.get(9..9 + u32_at(&body, 5)?)?);
        }
        None
    }

    fn from_strike(&mut self, strike: u64, glyphs: usize, glyph: usize, again: bool) -> Option<Image> {
        if glyph >= glyphs {
            return None;
        }
        let at = read(&mut self.file, strike + 4 + glyph as u64 * 4, 8)?;
        let (from, to) = (u32_at(&at, 0)?, u32_at(&at, 4)?);
        let len = to.checked_sub(from).filter(|l| (9..1 << 20).contains(l))?;
        let body = read(&mut self.file, strike + from as u64, len)?;
        match &body[4..8] {
            b"png " => decode_png(&body[8..]),
            // The same picture as another one's.
            b"dupe" if again => self.from_strike(strike, glyphs, u16_at(&body, 8)?, false),
            _ => None,
        }
    }

    /// The name programs know the font by.
    pub fn family(path: &Path) -> Option<String> {
        let mut file = File::open(path).ok()?;
        let mut head = [0u8; 16];
        file.read_exact(&mut head).ok()?;
        let start = if &head[..4] == b"ttcf" { u32_at(&head, 12)? as u64 } else { 0 };
        let n = u16_at(&read(&mut file, start + 4, 2)?, 0)?.min(64);
        let dir = read(&mut file, start + 12, n * 16)?;
        let t = dir.chunks_exact(16).find(|t| &t[..4] == b"name")?;
        let names = read(&mut file, u32_at(t, 8)? as u64, u32_at(t, 12)?.min(1 << 20))?;
        let (count, texts) = (u16_at(&names, 2)?, u16_at(&names, 4)?);
        (0..count).map(|i| 6 + i * 12).filter(|r| u16_at(&names, r + 6) == Some(1)).find_map(|r| {
            let at = texts + u16_at(&names, r + 10)?;
            let raw = names.get(at..at + u16_at(&names, r + 8)?)?;
            let text = if u16_at(&names, r)? == 1 { raw.iter().map(|b| *b as char).collect() } else { String::from_utf16_lossy(&raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>()) };
            Some(text).filter(|t: &String| !t.trim().is_empty() && !t.chars().any(char::is_control))
        })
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

    /// Other sets, by hand: `LEAFY_EMOJI="a.ttf b.ttf"`, a sheet of each
    /// beside it.
    #[test]
    #[ignore]
    fn other_sets() {
        for p in std::env::var("LEAFY_EMOJI").unwrap_or_default().split(' ').filter(|p| !p.is_empty()) {
            let mut f = EmojiFont::open(Path::new(p)).unwrap();
            println!("{p}: {:?}", EmojiFont::family(Path::new(p)));
            let mut out = Image { width: 160 * 6, height: 160, rgba: vec![0; 160 * 6 * 160 * 4] };
            for (i, c) in "😀💜🔥🐈🎉🍕".chars().enumerate() {
                let img = crate::png::resize_cover(&f.picture(c).unwrap(), 160, 160);
                for y in 0..160 {
                    let (d, s) = ((y * 960 + i * 160) * 4, y * 160 * 4);
                    out.rgba[d..d + 640].copy_from_slice(&img.rgba[s..s + 640]);
                }
            }
            std::fs::write(format!("{p}.png"), crate::png::encode_png(out.width, out.height, &out.rgba)).unwrap();
        }
    }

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
