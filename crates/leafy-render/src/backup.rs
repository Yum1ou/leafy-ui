//! Letters the interface's own faces lack (they carry Latin only): Cyrillic,
//! Greek and the rest from the system's fonts. fontdue turns every glyph it
//! finds in a font's map into geometry, megabytes for a big face, so the map
//! is first cut down to the one block of characters that is needed.

use fontdue::{Font, FontSettings};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

/// Regular and bold files of every backup, the best first.
fn files() -> &'static [[PathBuf; 2]] {
    static FILES: OnceLock<Vec<[PathBuf; 2]>> = OnceLock::new();
    FILES.get_or_init(|| {
        const DIRS: [&str; 9] = ["noto", "truetype/noto", "google-noto", "noto-cjk", "opentype/noto", "TTF", "dejavu", "truetype/dejavu", "liberation"];
        const NAMES: [[&str; 2]; 7] = [
            ["NotoSans-Regular.ttf", "NotoSans-SemiBold.ttf"],
            ["DejaVuSans.ttf", "DejaVuSans-Bold.ttf"],
            ["LiberationSans-Regular.ttf", "LiberationSans-Bold.ttf"],
            ["NotoSansCJK-Regular.ttc", "NotoSansCJK-Bold.ttc"],
            ["NotoSansSymbols2-Regular.ttf", "NotoSansSymbols2-Regular.ttf"],
            ["NotoSansMath-Regular.ttf", "NotoSansMath-Regular.ttf"],
            ["NotoSansGeorgian-Regular.ttf", "NotoSansGeorgian-Bold.ttf"],
        ];
        let find = |name: &str| DIRS.iter().map(|d| PathBuf::from("/usr/share/fonts").join(d).join(name)).find(|p| p.is_file());
        NAMES
            .iter()
            .filter_map(|[plain, bold]| {
                let plain = find(plain)?;
                Some([plain.clone(), find(bold).unwrap_or(plain)])
            })
            .collect()
    })
}

type Blocks = HashMap<(usize, bool, u32), Option<Arc<Font>>>;

#[derive(Default)]
pub struct Backups(Mutex<Blocks>);

impl Backups {
    /// A font that has `ch`, holding little more than its block.
    pub fn font(&self, ch: char, bold: bool) -> Option<Arc<Font>> {
        let code = ch as u32;
        // Private signs belong to icon fonts.
        if (0xE000..0xF900).contains(&code) || code >= 0xF_0000 {
            return None;
        }
        let size = if code < 0x2E80 { 0x100 } else { 0x400 };
        let from = code / size * size;
        let mut blocks = self.0.lock().ok()?;
        (0..files().len()).find_map(|i| {
            blocks
                .entry((i, bold, from))
                .or_insert_with(|| {
                    let data = std::fs::read(&files()[i][usize::from(bold)]).ok()?;
                    let data = only_block(data, from, from + size)?;
                    Font::from_bytes(data, FontSettings { load_substitutions: false, ..Default::default() }).ok().map(Arc::new)
                })
                .clone()
                .filter(|f| f.lookup_glyph_index(ch) != 0)
        })
    }
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_be_bytes(b.get(i..i.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(i..i.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// The font file with its character map holding only `from..to`; `None` when
/// it has none of them.
fn only_block(mut data: Vec<u8>, from: u32, to: u32) -> Option<Vec<u8>> {
    let head = if data.get(..4)? == b"ttcf" { u32_at(&data, 12)? } else { 0 };
    let entry = (0..u16_at(&data, head + 4)?).map(|i| head + 12 + i * 16).find(|e| data.get(*e..*e + 4) == Some(b"cmap"))?;
    let (at, len) = (u32_at(&data, entry + 8)?, u32_at(&data, entry + 12)?);
    let table = data.get(at..at.checked_add(len)?)?;
    let map = glyphs(table, from, to);
    if map.is_empty() {
        return None;
    }
    let mut new = vec![0, 0, 0, 1, 0, 3, 0, 10, 0, 0, 0, 12, 0, 12, 0, 0];
    let room = map.len().min(len.saturating_sub(28) / 12);
    for n in [16 + room as u32 * 12, 0, room as u32] {
        new.extend(n.to_be_bytes());
    }
    for (ch, glyph) in &map[..room] {
        for n in [*ch, *ch, *glyph] {
            new.extend(n.to_be_bytes());
        }
    }
    data.get_mut(at..at + new.len())?.copy_from_slice(&new);
    data[entry + 12..entry + 16].copy_from_slice(&(new.len() as u32).to_be_bytes());
    Some(data)
}

/// Characters of `from..to` in a `cmap` table with their glyphs.
fn glyphs(t: &[u8], from: u32, to: u32) -> Vec<(u32, u32)> {
    let subs: Vec<usize> = (0..u16_at(t, 2).unwrap_or(0)).filter_map(|i| u32_at(t, 8 + i * 8)).collect();
    let with = |format: usize| subs.iter().copied().find(|s| u16_at(t, *s) == Some(format));
    let find = |ch: usize| -> Option<usize> {
        if let Some(s) = with(12) {
            return (0..u32_at(t, s + 12)?).map(|i| s + 16 + i * 12).find_map(|g| {
                let (a, b) = (u32_at(t, g)?, u32_at(t, g + 4)?);
                (a..=b).contains(&ch).then(|| Some(u32_at(t, g + 8)? + ch - a)).flatten()
            });
        }
        let s = with(4)?;
        let n = u16_at(t, s + 6)?;
        let i = (0..n / 2).find(|i| u16_at(t, s + 14 + i * 2).is_some_and(|end| ch <= end))? * 2;
        let (start, delta) = (u16_at(t, s + 16 + n + i)?, u16_at(t, s + 16 + n * 2 + i)?);
        let place = s + 16 + n * 3 + i;
        let step = u16_at(t, place)?;
        if ch < start {
            return None;
        }
        let glyph = if step == 0 { ch } else { u16_at(t, place + step + (ch - start) * 2).filter(|g| *g != 0)? };
        Some((glyph + delta) & 0xffff)
    };
    (from..to).filter_map(|c| Some((c, find(c as usize).filter(|g| *g != 0)? as u32))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyrillic_comes_from_the_system() {
        if files().is_empty() {
            return;
        }
        let b = Backups::default();
        for bold in [false, true] {
            let f = b.font('Ж', bold).unwrap();
            assert!(f.metrics('Ж', 20.0).width > 8);
            assert!(f.glyph_count() < 60_000 && f.lookup_glyph_index('A') == 0, "only its block");
        }
        assert!(b.font('\u{e000}', false).is_none());
    }
}
