//! Music: a real library plus the MPRIS Now Playing bar.
//!
//! The library scans `~/Music` for audio files (the same set Glitter accepts),
//! derives artist/title from `Artist - Title` filenames and the album from the
//! containing folder, and persists favourites in `~/.local/share/leafyui-music-favs`.
//! Playback is handed to `mpv --no-video`, whose mpv-mpris bridge feeds the
//! existing Now Playing controls.

use leafy_core::layout::Rect;
use leafy_core::media::Media;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MusicRow {
    Track(usize),
    Group { kind: u8, name: String, count: usize },
    Back,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MusicHit {
    Close,
    Tab(usize),
    Search,
    Row(usize),
    Previous,
    PlayPause,
    Next,
    /// Click on progress track: fraction 0..1 (scrub position).
    Seek(f32),
    Fav,
    Shuffle,
    Repeat,
    Outside,
    Chrome,
}

/// Glitter WaveSlide geometry (QML103): implicitHeight 30, handle width 6,
/// gap 7, track thickness 6. `pick` maps an x inside `rect` to a fraction.
pub fn wave_pick(rect: Rect, x: f32) -> f32 {
    if rect.w <= 6.0 {
        return 0.0;
    }
    ((x - rect.x - 3.0) / (rect.w - 6.0)).clamp(0.0, 1.0)
}

pub fn compact_pick(rect: Rect, x: f32) -> f32 {
    if rect.w <= 0.0 {
        return 0.0;
    }
    ((x - rect.x) / rect.w).clamp(0.0, 1.0)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_wave(
    scene: &mut Scene,
    rect: Rect,
    value: f32,
    playing: bool,
    time: f32,
    theme: &Theme,
    scale: f32,
    amp: f32,
    pressed: bool,
) {
    let v = value.clamp(0.0, 1.0);
    let cy = rect.y + rect.h * 0.5;
    let th = 6.0 * scale;
    let hw = 6.0 * scale;
    scene.push_solid(
        Rect::new(rect.x, cy - th * 0.5, rect.w, th),
        th * 0.5,
        theme.roles.surface_variant.with_alpha(0.9),
    );
    let hx = rect.x + 3.0 * scale + v * (rect.w - 6.0 * scale);
    if hx > rect.x {
        scene.push_solid(
            Rect::new(rect.x, cy - th * 0.5, hx - rect.x, th),
            th * 0.5,
            theme.roles.primary.with_alpha(0.35),
        );
    }
    let amp = amp.clamp(0.0, 1.0);
    let a = 3.4 * amp * scale;
    let k = 2.0 * std::f32::consts::PI / (24.0 * scale).max(1.0);
    let phase = if playing {
        time * 2.0 * std::f32::consts::PI / 1.5
    } else {
        0.0
    };
    let seg_w = 3.0 * scale;
    let mut x = rect.x + 3.0 * scale;
    let end = rect.x + rect.w - 3.0 * scale;
    while x < end {
        let local = x - rect.x;
        let fade = (local / (14.0 * scale).max(1.0)).min(1.0);
        let y = cy + (k * local + phase).sin() * a * fade;
        let dot = (2.2 * scale).max(1.0);
        let col = if x <= hx {
            theme.roles.primary
        } else {
            theme.roles.on_surface_variant.with_alpha(0.55)
        };
        scene.push_solid(
            Rect::new(x, y - dot * 0.5, seg_w.max(dot), dot),
            dot * 0.5,
            col,
        );
        x += seg_w;
    }
    let hh = if pressed { 28.0 * scale } else { 24.0 * scale };
    scene.push_solid(
        Rect::new(hx - hw * 0.5, cy - hh * 0.5, hw, hh),
        hw * 0.5,
        theme.roles.primary,
    );
}

pub struct MusicPanel {
    pub open: bool,
    /// Track most recently handed to mpv; drives cover art and lyrics.
    pub now_path: Option<PathBuf>,
    pub cover: Option<leafy_render::png::Image>,
    pub lyrics: String,
    pub wave_amp: f32,
    pub scrubbing: bool,
    pub scrub_value: f32,
    pub track_list: Vec<Track>,
    /// 0 Songs, 1 Albums, 2 Artists, 3 Favourites.
    pub tab: usize,
    pub filter: String,
    pub drill: Option<(u8, String)>,
    pub selected: usize,
    pub favs: Vec<PathBuf>,
    pub visible_rows: Vec<MusicRow>,
    /// Screen rows from the last paint: (rect, row index).
    pub rows: Vec<(Rect, usize)>,
    scanned: bool,
    last_click: Option<(Instant, usize)>,
}

impl Default for MusicPanel {
    fn default() -> Self {
        Self {
            open: false,
            now_path: None,
            cover: None,
            lyrics: String::new(),
            wave_amp: 0.25,
            scrubbing: false,
            scrub_value: 0.0,
            track_list: Vec::new(),
            tab: 0,
            filter: String::new(),
            drill: None,
            selected: 0,
            favs: Vec::new(),
            visible_rows: Vec::new(),
            rows: Vec::new(),
            scanned: false,
            last_click: None,
        }
    }
}

impl MusicPanel {
    /// Called right before mpv starts a track. Extracts embedded cover art to
    /// a cache PNG and loads a sidecar `.lrc`/`.txt` if one exists.
    pub fn note_playing(&mut self, path: &Path) {
        if self.now_path.as_deref() == Some(path) {
            return;
        }
        self.now_path = Some(path.to_path_buf());
        self.cover = None;
        self.lyrics = sidecar_lyrics(path);
        let cache = cover_cache_path(path);
        if !cache.is_file() {
            if let Some(parent) = cache.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::process::Command::new("ffmpeg")
                .arg("-y")
                .arg("-i")
                .arg(path)
                .arg("-map")
                .arg("0:v:0")
                .arg("-frames:v")
                .arg("1")
                .arg("-vf")
                .arg("scale=480:-1")
                .arg(&cache)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
        self.cover = leafy_render::png::load_image(&cache);
    }

    pub fn tick(&mut self, playing: bool, dt: f32) {
        let target = if playing { 1.0 } else { 0.25 };
        let k = (dt / 0.45).clamp(0.0, 1.0);
        self.wave_amp += (target - self.wave_amp) * k;
        if (self.wave_amp - target).abs() < 0.002 {
            self.wave_amp = target;
        }
    }

    pub fn ensure_library(&mut self) {
        if self.scanned {
            return;
        }
        self.scanned = true;
        self.favs = load_favs();
        self.track_list = scan_tracks();
        self.rebuild();
    }

    pub fn set_tab(&mut self, tab: usize) {
        self.tab = tab.min(3);
        self.drill = None;
        self.selected = 0;
        self.rows.clear();
        self.rebuild();
    }

    pub fn set_filter(&mut self, filter: String) {
        self.filter = filter;
        self.selected = 0;
        self.rebuild();
    }

    pub fn set_drill(&mut self, kind: u8, name: String) {
        self.drill = Some((kind, name));
        self.selected = 0;
        self.rebuild();
    }

    pub fn is_fav(&self, path: &Path) -> bool {
        self.favs.iter().any(|p| p == path)
    }

    pub fn toggle_fav(&mut self, path: &Path) {
        if let Some(index) = self.favs.iter().position(|p| p == path) {
            self.favs.remove(index);
        } else {
            self.favs.push(path.to_path_buf());
            self.favs.sort();
        }
        save_favs(&self.favs);
        self.rebuild();
    }

    pub fn selected_track(&self) -> Option<&Track> {
        match self.visible_rows.get(self.selected) {
            Some(MusicRow::Track(index)) => self.track_list.get(*index),
            _ => None,
        }
    }

    pub fn activate_selected(&mut self) -> Option<PathBuf> {
        self.activate_row(self.selected)
    }

    /// A group opens its drill view, Back clears it, a track is returned to the
    /// shell so it can launch mpv.
    pub fn activate_row(&mut self, index: usize) -> Option<PathBuf> {
        let row = self.visible_rows.get(index)?.clone();
        match row {
            MusicRow::Track(track) => self.track_list.get(track).map(|t| t.path.clone()),
            MusicRow::Group { kind, name, .. } => {
                self.set_drill(kind, name);
                None
            }
            MusicRow::Back => {
                self.drill = None;
                self.selected = 0;
                self.rebuild();
                None
            }
        }
    }

    /// Single click selects, double click plays/opens.
    pub fn click_row(&mut self, index: usize) -> Option<PathBuf> {
        let double = self
            .last_click
            .is_some_and(|(at, last)| last == index && at.elapsed().as_millis() < 450);
        self.selected = index;
        self.last_click = Some((Instant::now(), index));
        if double {
            return self.activate_row(index);
        }
        None
    }

    pub fn move_sel(&mut self, delta: i32) {
        if self.visible_rows.is_empty() {
            self.selected = 0;
            return;
        }
        let next = (self.selected as i32 + delta)
            .clamp(0, self.visible_rows.len() as i32 - 1) as usize;
        self.selected = next;
    }

    fn rebuild(&mut self) {
        let needle = self.filter.trim().to_lowercase();
        let matches = |t: &Track| {
            needle.is_empty()
                || t.title.to_lowercase().contains(&needle)
                || t.artist.to_lowercase().contains(&needle)
                || t.album.to_lowercase().contains(&needle)
        };
        let mut rows = Vec::new();
        if let Some((kind, name)) = &self.drill {
            rows.push(MusicRow::Back);
            for (index, track) in self.track_list.iter().enumerate() {
                let field = if *kind == 1 { &track.album } else { &track.artist };
                if field == name && matches(track) {
                    rows.push(MusicRow::Track(index));
                }
            }
        } else {
            match self.tab {
                1 | 2 => {
                    let mut groups: Vec<(String, usize)> = Vec::new();
                    for track in &self.track_list {
                        if !matches(track) {
                            continue;
                        }
                        let name = if self.tab == 1 {
                            track.album.clone()
                        } else {
                            track.artist.clone()
                        };
                        let name = if name.is_empty() {
                            "(brak)".to_string()
                        } else {
                            name
                        };
                        if let Some(group) = groups.iter_mut().find(|(n, _)| *n == name) {
                            group.1 += 1;
                        } else {
                            groups.push((name, 1));
                        }
                    }
                    groups.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
                    for (name, count) in groups {
                        rows.push(MusicRow::Group {
                            kind: self.tab as u8,
                            name,
                            count,
                        });
                    }
                }
                3 => {
                    for (index, track) in self.track_list.iter().enumerate() {
                        if self.is_fav(&track.path) && matches(track) {
                            rows.push(MusicRow::Track(index));
                        }
                    }
                }
                _ => {
                    for (index, track) in self.track_list.iter().enumerate() {
                        if matches(track) {
                            rows.push(MusicRow::Track(index));
                        }
                    }
                }
            }
        }
        if self.selected >= rows.len() {
            self.selected = rows.len().saturating_sub(1);
        }
        self.visible_rows = rows;
    }
}

/// `01 - Title`, `Artist - Title` and plain filenames all become a title;
/// leading track numbers are dropped instead of leaking into the list.
/// Read TITLE / ARTIST / ALBUM from ID3v2 (mp3) or Vorbis comments (flac).
/// Boxed inside a small read limit so a huge file never stalls the scan.
fn read_tags(path: &Path) -> Option<(String, String, String)> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len().min(1024 * 1024) as usize;
    let mut bytes = vec![0u8; size];
    file.read_exact(&mut bytes).ok()?;
    let head = &bytes;
    match ext.as_str() {
        "mp3" => parse_id3(head),
        "flac" => parse_flac(head),
        _ => None,
    }
}

fn parse_id3(bytes: &[u8]) -> Option<(String, String, String)> {
    if bytes.len() < 10 || &bytes[0..3] != b"ID3" {
        return None;
    }
    let size = ((bytes[6] as usize & 0x7f) << 21)
        | ((bytes[7] as usize & 0x7f) << 14)
        | ((bytes[8] as usize & 0x7f) << 7)
        | (bytes[9] as usize & 0x7f);
    let end = (10 + size).min(bytes.len());
    let mut pos = 10;
    let mut out = (String::new(), String::new(), String::new());
    while pos + 10 <= end {
        let id = &bytes[pos..pos + 4];
        if !id.iter().all(|b| b.is_ascii_alphanumeric()) {
            break;
        }
        let len = u32::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if len == 0 || pos + 10 + len > end {
            break;
        }
        let body = &bytes[pos + 10..pos + 10 + len];
        let value = decode_id3_text(body);
        match id {
            b"TIT2" => out.0 = value,
            b"TPE1" => out.1 = value,
            b"TALB" => out.2 = value,
            _ => {}
        }
        pos += 10 + len;
    }
    if out.0.is_empty() && out.1.is_empty() && out.2.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn decode_id3_text(body: &[u8]) -> String {
    let Some((&encoding, rest)) = body.split_first() else {
        return String::new();
    };
    let text = if encoding == 1 || encoding == 2 {
        if rest.len() >= 2 {
            let utf16: Vec<u16> = rest
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16_lossy(&utf16)
        } else {
            String::new()
        }
    } else {
        String::from_utf8_lossy(rest).into_owned()
    };
    text.trim_matches(['\0', ' ']).to_string()
}

fn parse_flac(bytes: &[u8]) -> Option<(String, String, String)> {
    if bytes.len() < 8 || &bytes[0..4] != b"fLaC" {
        return None;
    }
    let mut pos = 4;
    while pos + 4 <= bytes.len() {
        let header = bytes[pos];
        let last = header & 0x80 != 0;
        let kind = header & 0x7f;
        let len = ((bytes[pos + 1] as usize) << 16)
            | ((bytes[pos + 2] as usize) << 8)
            | bytes[pos + 3] as usize;
        pos += 4;
        if pos + len > bytes.len() {
            break;
        }
        if kind == 4 {
            let block = &bytes[pos..pos + len];
            let mut at = 0usize;
            let vendor = read_le32(block, &mut at)? as usize;
            at = at.checked_add(vendor)?;
            if at + 4 > block.len() {
                return None;
            }
            let count = read_le32(block, &mut at)? as usize;
            let mut out = (String::new(), String::new(), String::new());
            for _ in 0..count {
                let size = read_le32(block, &mut at)? as usize;
                if at + size > block.len() {
                    break;
                }
                let comment = String::from_utf8_lossy(&block[at..at + size]);
                at += size;
                if let Some((key, value)) = comment.split_once('=') {
                    match key.to_ascii_uppercase().as_str() {
                        "TITLE" => out.0 = value.to_string(),
                        "ARTIST" => out.1 = value.to_string(),
                        "ALBUM" => out.2 = value.to_string(),
                        _ => {}
                    }
                }
            }
            return if out.0.is_empty() && out.1.is_empty() && out.2.is_empty() {
                None
            } else {
                Some(out)
            };
        }
        pos += len;
        if last {
            break;
        }
    }
    None
}

fn read_le32(bytes: &[u8], at: &mut usize) -> Option<u32> {
    if *at + 4 > bytes.len() {
        return None;
    }
    let value = u32::from_le_bytes([bytes[*at], bytes[*at + 1], bytes[*at + 2], bytes[*at + 3]]);
    *at += 4;
    Some(value)
}

fn sidecar_lyrics(path: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    for ext in ["lrc", "txt"] {
        let candidate = parent.join(format!("{stem}.{ext}"));
        let Ok(text) = std::fs::read_to_string(&candidate) else {
            continue;
        };
        let mut out = Vec::new();
        for raw in text.lines() {
            let mut line = raw.trim().to_string();
            // LRC timestamps and metadata tags such as [ar:...] are not lyrics.
            while let Some(start) = line.find('[') {
                let Some(end) = line[start..].find(']') else { break };
                let tag = &line[start + 1..start + end];
                if tag.contains(':') && !tag.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    line = line[end + 1..].trim().to_string();
                } else {
                    line = format!("{}{}", &line[..start], &line[start + end + 1..]).trim().to_string();
                }
            }
            // Enhanced LRC adds per-word timestamps like <00:12.34>.
            while let Some(start) = line.find('<') {
                let Some(end) = line[start..].find('>') else { break };
                line = format!("{}{}", &line[..start], &line[start + end + 1..])
                    .trim()
                    .to_string();
            }
            if let Some((prefix, rest)) = line.split_once(": ") {
                if prefix.starts_with('v') && prefix[1..].chars().all(|c| c.is_ascii_digit()) {
                    line = rest.trim().to_string();
                }
            }
            let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
            if !line.is_empty() {
                out.push(line);
            }
        }
        if !out.is_empty() {
            return out.join("\n");
        }
    }
    String::new()
}

fn cover_cache_path(path: &Path) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(path) {
        meta.len().hash(&mut hasher);
        if let Ok(modified) = meta.modified() {
            modified.hash(&mut hasher);
        }
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default()).join(".cache"));
    base.join("leafyui/covers")
        .join(format!("{:016x}.png", hasher.finish()))
}

fn split_track_name(base: &str) -> (String, String) {
    let mut rest = base.trim();
    let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let tail = &rest[digits..];
        if tail.starts_with('-')
            || tail.starts_with('.')
            || tail.starts_with('_')
            || tail.starts_with(' ')
        {
            rest = tail.trim_start_matches(['-', '.', '_', ' ']);
        }
    }
    if let Some((artist, title)) = rest.split_once(" - ") {
        return (artist.trim().to_string(), title.trim().to_string());
    }
    (String::new(), rest.to_string())
}

fn audio_ext(name: &str) -> bool {
    matches!(
        name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).as_deref(),
        Some("mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" | "wma")
    )
}

fn scan_tracks() -> Vec<Track> {
    let root = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Music");
    let mut stack = vec![(root, 0u8)];
    let mut out = Vec::new();
    while let Some((dir, depth)) = stack.pop() {
        if out.len() >= 2000 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if depth < 8 {
                    stack.push((entry.path(), depth + 1));
                }
                continue;
            }
            if !kind.is_file() || !audio_ext(&name) {
                continue;
            }
            let path = entry.path();
            let base = name.rsplit_once('.').map(|(b, _)| b).unwrap_or(&name);
            let (artist, title) = split_track_name(base);
            let mut album = path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let (mut title, mut artist) = (title, artist);
            if let Some((tag_title, tag_artist, tag_album)) = read_tags(&path) {
                if !tag_title.is_empty() {
                    title = tag_title;
                }
                if !tag_artist.is_empty() {
                    artist = tag_artist;
                }
                if !tag_album.is_empty() {
                    album = tag_album;
                }
            }
            out.push(Track {
                path,
                title,
                artist,
                album,
            });
        }
    }
    out.sort_by(|a, b| {
        a.artist
            .to_lowercase()
            .cmp(&b.artist.to_lowercase())
            .then_with(|| a.album.to_lowercase().cmp(&b.album.to_lowercase()))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    out
}

fn favs_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(dir).join("leafyui-music-favs");
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join(".local/share/leafyui-music-favs")
}

fn load_favs() -> Vec<PathBuf> {
    std::fs::read_to_string(favs_path())
        .map(|text| {
            text.lines()
                .filter(|l| !l.trim().is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn save_favs(favs: &[PathBuf]) {
    let path = favs_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let body = favs
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let _ = std::fs::write(path, body);
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub tabs: Vec<(Rect, usize, &'static str)>,
    pub search: Rect,
    pub library: Rect,
    pub player: Rect,
    pub cover: Rect,
    pub previous: Rect,
    pub play: Rect,
    pub next: Rect,
    /// Full progress slider rect, for hit/scrub.
    pub progress: Rect,
    pub visualizer: Rect,
    pub fav: Rect,
    pub shuffle: Rect,
    pub repeat: Rect,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    layout_for_lyrics(screen, scale, false)
}

pub fn layout_for_lyrics(screen: Rect, scale: f32, has_lyrics: bool) -> Layout {
    let width = (980.0 * scale).min(screen.w * 0.94);
    let height = (620.0 * scale).min(screen.h * 0.9);
    let panel = Rect::new(
        screen.x + (screen.w - width) * 0.5,
        screen.y + (screen.h - height) * 0.5,
        width,
        height,
    );
    let pad = 20.0 * scale;
    let tabs_y = panel.y + 54.0 * scale;
    let tab_h = 30.0 * scale;
    let mut tabs = Vec::new();
    let mut x = panel.x + pad;
    for (index, label) in ["Songs", "Albums", "Artists", "Favorites"].iter().enumerate() {
        let w = (label.chars().count() as f32 * 7.2 + 26.0) * scale;
        tabs.push((Rect::new(x, tabs_y, w, tab_h), index, *label));
        x += w + 6.0 * scale;
    }
    let search = Rect::new(
        panel.right() - pad - 210.0 * scale,
        tabs_y,
        210.0 * scale,
        tab_h,
    );
    let body_y = panel.y + 96.0 * scale;
    let body_h = panel.bottom() - body_y - pad;
    let library_w = ((panel.w - pad * 3.0) * 0.62).max(300.0 * scale);
    let library = Rect::new(panel.x + pad, body_y, library_w, body_h);
    let player = Rect::new(
        library.right() + pad,
        body_y,
        panel.right() - pad - (library.right() + pad),
        body_h,
    );
    let cover_size = (player.w * 0.55).min(180.0 * scale);
    let cover = Rect::new(
        player.x + (player.w - cover_size) * 0.5,
        player.y + 18.0 * scale,
        cover_size,
        cover_size,
    );
    let button = 42.0 * scale;
    let controls_y = player.bottom() - 92.0 * scale;
    let center = player.x + player.w * 0.5;
    let previous = Rect::new(center - button * 1.7, controls_y, button, button);
    let play = Rect::new(center - button * 0.5, controls_y - 5.0 * scale, button, button + 10.0 * scale);
    let next = Rect::new(center + button * 0.7, controls_y, button, button);
    let progress = Rect::new(
        player.x + 16.0 * scale,
        controls_y - 38.0 * scale,
        player.w - 32.0 * scale,
        30.0 * scale,
    );
    let visualizer = Rect::new(
        player.x + 16.0 * scale,
        progress.bottom() + 24.0 * scale,
        player.w - 32.0 * scale,
        26.0 * scale,
    );
    let _ = has_lyrics;
    Layout {
        panel,
        close: Rect::new(
            panel.right() - 38.0 * scale,
            panel.y + 12.0 * scale,
            26.0 * scale,
            26.0 * scale,
        ),
        tabs,
        search,
        library,
        player,
        cover,
        previous,
        play,
        next,
        progress,
        visualizer,
        fav: Rect::new(player.x + 16.0 * scale, player.bottom() - 38.0 * scale, 60.0 * scale, 24.0 * scale),
        shuffle: Rect::new(player.right() - 130.0 * scale, player.bottom() - 38.0 * scale, 56.0 * scale, 24.0 * scale),
        repeat: Rect::new(player.right() - 70.0 * scale, player.bottom() - 38.0 * scale, 56.0 * scale, 24.0 * scale),
    }
}

pub fn hit(panel: &MusicPanel, layout: &Layout, x: f32, y: f32) -> MusicHit {
    if !layout.panel.contains(x, y) {
        return MusicHit::Outside;
    }
    if layout.close.contains(x, y) {
        return MusicHit::Close;
    }
    for (rect, index, _) in &layout.tabs {
        if rect.contains(x, y) {
            return MusicHit::Tab(*index);
        }
    }
    if layout.search.contains(x, y) {
        return MusicHit::Search;
    }
    for (rect, index) in &panel.rows {
        if rect.contains(x, y) {
            return MusicHit::Row(*index);
        }
    }
    if layout.previous.contains(x, y) {
        return MusicHit::Previous;
    }
    if layout.play.contains(x, y) {
        return MusicHit::PlayPause;
    }
    if layout.next.contains(x, y) {
        return MusicHit::Next;
    }
    if layout.progress.contains(x, y) {
        return MusicHit::Seek(wave_pick(layout.progress, x));
    }
    if layout.fav.contains(x, y) {
        return MusicHit::Fav;
    }
    if layout.shuffle.contains(x, y) {
        return MusicHit::Shuffle;
    }
    if layout.repeat.contains(x, y) {
        return MusicHit::Repeat;
    }
    MusicHit::Chrome
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn fit(text: &TextEngine, value: &str, px: f32, max_width: f32) -> String {
    if text.measure(value, 0, px) <= max_width {
        return value.to_string();
    }
    let mut out = String::new();
    for ch in value.chars() {
        if text.measure(&format!("{out}{ch}…"), 0, px) > max_width {
            break;
        }
        out.push(ch);
    }
    format!("{out}…")
}

fn button(
    scene: &mut Scene,
    rect: Rect,
    theme: &Theme,
    scale: f32,
    primary: bool,
) {
    scene.push_solid(
        rect,
        rect.h * 0.5,
        if primary {
            theme.roles.primary
        } else {
            theme.roles.container_high.with_alpha(0.7)
        },
    );
    let _ = scale;
}

fn label(
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    rect: Rect,
    value: &str,
    px: f32,
    fg: Color,
) {
    quads.clear();
    let width = text.measure(value, 1, px);
    text.layout(
        value,
        1,
        px,
        rect.x + (rect.w - width) * 0.5,
        rect.y + rect.h * 0.5 + px * 0.36,
        fg,
        quads,
    );
    scene.push_text(quads, Some(rect));
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &mut MusicPanel,
    media: &Media,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    time: f32,
    wave: bool,
) {
    if !panel.open {
        return;
    }
    let lyrics_text = if !media.lyrics.is_empty() {
        media.lyrics.as_str()
    } else {
        panel.lyrics.as_str()
    };
    let layout = layout_for_lyrics(screen, scale, !lyrics_text.is_empty());
    let shown_progress = if panel.scrubbing {
        panel.scrub_value
    } else {
        media.progress
    };
    let rect = layout.panel;
    let corner = (26.0 * scale).max(12.0);
    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        28.0 * scale,
    );
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.surface, 0.94));

    quads.clear();
    text.layout(
        "Music",
        1,
        16.0 * scale,
        rect.x + 20.0 * scale,
        rect.y + 32.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(rect));
    scene.push_solid(
        layout.close,
        layout.close.h * 0.5,
        theme.roles.container_high.with_alpha(0.65),
    );
    label(text, quads, scene, layout.close, "×", 14.0 * scale, theme.roles.on_surface);

    for (tab, index, name) in &layout.tabs {
        let active = panel.tab == *index && panel.drill.is_none();
        button(scene, *tab, theme, scale, false);
        if active {
            scene.push_solid(*tab, tab.h * 0.5, theme.roles.primary);
        }
        label(
            text,
            quads,
            scene,
            *tab,
            name,
            11.5 * scale,
            if active {
                theme.roles.on_primary
            } else {
                theme.roles.on_surface
            },
        );
    }
    button(scene, layout.search, theme, scale, false);
    quads.clear();
    text.layout(
        if panel.filter.is_empty() {
            "Search music"
        } else {
            &panel.filter
        },
        0,
        11.5 * scale,
        layout.search.x + 12.0 * scale,
        layout.search.y + layout.search.h * 0.5 + 4.0 * scale,
        if panel.filter.is_empty() {
            theme.roles.on_surface_variant
        } else {
            theme.roles.on_surface
        },
        quads,
    );
    scene.push_text(quads, Some(layout.search));

    // Library rows.
    scene.push_solid(
        layout.library,
        16.0 * scale,
        theme.roles.surface.with_alpha(0.45),
    );
    panel.rows.clear();
    let row_h = 38.0 * scale;
    let rows_fit = ((layout.library.h - 12.0 * scale) / row_h).floor().max(1.0) as usize;
    let start = panel.selected.saturating_sub(rows_fit.saturating_sub(1));
    let mut y = layout.library.y + 6.0 * scale;
    for (index, row) in panel
        .visible_rows
        .iter()
        .enumerate()
        .skip(start)
        .take(rows_fit)
    {
        let line = Rect::new(
            layout.library.x + 6.0 * scale,
            y,
            layout.library.w - 12.0 * scale,
            row_h - 3.0 * scale,
        );
        panel.rows.push((line, index));
        if panel.selected == index {
            scene.push_solid(line, 10.0 * scale, theme.roles.primary.with_alpha(0.2));
        }
        quads.clear();
        match row {
            MusicRow::Track(track_index) => {
                let Some(track) = panel.track_list.get(*track_index) else {
                    continue;
                };
                let fav = panel.is_fav(&track.path);
                text.layout(
                    &fit(text, &track.title, 11.5 * scale, line.w - 190.0 * scale),
                    0,
                    11.5 * scale,
                    line.x + 12.0 * scale,
                    line.y + 16.0 * scale,
                    theme.roles.on_surface,
                    quads,
                );
                text.layout(
                    &fit(
                        text,
                        &format!("{} · {}", track.artist, track.album),
                        9.5 * scale,
                        line.w - 190.0 * scale,
                    ),
                    0,
                    9.5 * scale,
                    line.x + 12.0 * scale,
                    line.y + 30.0 * scale,
                    theme.roles.on_surface_variant,
                    quads,
                );
                if fav {
                    text.layout(
                        "♥",
                        0,
                        11.0 * scale,
                        line.right() - 24.0 * scale,
                        line.y + line.h * 0.5 + 4.0 * scale,
                        theme.roles.primary,
                        quads,
                    );
                }
            }
            MusicRow::Group { name, count, .. } => {
                text.layout(
                    &fit(text, name, 12.0 * scale, line.w - 120.0 * scale),
                    0,
                    12.0 * scale,
                    line.x + 12.0 * scale,
                    line.y + line.h * 0.5 + 4.0 * scale,
                    theme.roles.on_surface,
                    quads,
                );
                let count = format!("{count}");
                let width = text.measure(&count, 0, 10.0 * scale);
                text.layout(
                    &count,
                    0,
                    10.0 * scale,
                    line.right() - width - 12.0 * scale,
                    line.y + line.h * 0.5 + 4.0 * scale,
                    theme.roles.on_surface_variant,
                    quads,
                );
            }
            MusicRow::Back => {
                text.layout(
                    "< All",
                    0,
                    11.0 * scale,
                    line.x + 12.0 * scale,
                    line.y + line.h * 0.5 + 4.0 * scale,
                    theme.roles.primary,
                    quads,
                );
            }
        }
        scene.push_text(quads, Some(line));
        y += row_h;
    }
    if panel.visible_rows.is_empty() {
        quads.clear();
        text.layout(
            if panel.track_list.is_empty() {
                "No music in ~/Music"
            } else {
                "No matching tracks"
            },
            0,
            11.0 * scale,
            layout.library.x + 16.0 * scale,
            layout.library.y + 28.0 * scale,
            theme.roles.on_surface_variant,
            quads,
        );
        scene.push_text(quads, Some(layout.library));
    }

    // Player side.
    scene.push_solid(
        layout.player,
        18.0 * scale,
        theme.roles.container_low.with_alpha(0.5),
    );
    scene.push_solid(
        layout.cover,
        18.0 * scale,
        theme.roles.primary_container.with_alpha(0.8),
    );
    if let Some(cover) = &panel.cover {
        scene.push_image(layout.cover, 18.0 * scale, cover.clone());
    } else {
        let cover_letter = media
            .title
            .chars()
            .chain(media.artist.chars())
            .find(|c| c.is_alphanumeric())
            .unwrap_or('♪');
        quads.clear();
        let letter = cover_letter.to_string();
        let px = 74.0 * scale;
        let width = text.measure(&letter, 1, px);
        text.layout(
            &letter,
            1,
            px,
            layout.cover.x + (layout.cover.w - width) * 0.5,
            layout.cover.y + layout.cover.h * 0.5 + px * 0.35,
            theme.roles.on_primary_container,
            quads,
        );
        scene.push_text(quads, Some(layout.cover));
    }

    let (title, artist) = if media.is_empty() {
        panel
            .selected_track()
            .map(|t| (t.title.clone(), t.artist.clone()))
            .unwrap_or_else(|| (
                "Nothing playing".into(),
                "Pick a track from the library".into(),
            ))
    } else {
        (media.title.clone(), media.artist.clone())
    };
    quads.clear();
    text.layout(
        &fit(text, &title, 16.0 * scale, layout.player.w - 32.0 * scale),
        1,
        16.0 * scale,
        layout.player.x + 16.0 * scale,
        layout.cover.bottom() + 26.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        &fit(text, &artist, 11.0 * scale, layout.player.w - 32.0 * scale),
        1,
        11.0 * scale,
        layout.player.x + 16.0 * scale,
        layout.cover.bottom() + 45.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(layout.player));

    let bar = if wave {
        layout.progress
    } else {
        Rect::new(
            layout.progress.x,
            layout.progress.y + layout.progress.h * 0.5 - 8.0 * scale,
            layout.progress.w,
            16.0 * scale,
        )
    };
    if wave {
        paint_wave(
            scene,
            bar,
            shown_progress,
            media.playing,
            time,
            theme,
            scale,
            panel.wave_amp,
            panel.scrubbing,
        );
    } else {
        crate::widgets::slider(scene, bar, shown_progress, theme, scale);
    }
    let position_s = if panel.scrubbing && media.length > 0.0 {
        panel.scrub_value as f64 * media.length
    } else {
        media.position
    };
    quads.clear();
    text.layout(
        &clock(position_s),
        0,
        9.5 * scale,
        bar.x,
        bar.bottom() + 14.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    let length = clock(media.length);
    let width = text.measure(&length, 0, 9.5 * scale);
    text.layout(
        &length,
        0,
        9.5 * scale,
        bar.right() - width,
        bar.bottom() + 14.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(layout.player));

    let vis = layout.visualizer;
    let count = 24;
    let gap = 3.0 * scale;
    let bar_w = ((vis.w - gap * (count - 1) as f32) / count as f32).max(2.0);
    for index in 0..count {
        let phase = time * 2.4 + index as f32 * 0.7;
        let energy = (phase.sin() * 0.5 + 0.5) * (phase * 0.37).cos().abs();
        let height =
            (vis.h * (0.18 + energy * if media.playing { 0.82 } else { 0.10 })).clamp(2.0, vis.h);
        scene.push_solid(
            Rect::new(vis.x + index as f32 * (bar_w + gap), vis.bottom() - height, bar_w, height),
            bar_w * 0.5,
            if media.playing {
                theme.roles.primary.with_alpha(0.9)
            } else {
                theme.roles.on_surface_variant.with_alpha(0.35)
            },
        );
    }

    for (button_rect, label_text, primary) in [
        (layout.previous, "Prev", false),
        (layout.play, if media.playing { "Pause" } else { "Play" }, true),
        (layout.next, "Next", false),
    ] {
        button(scene, button_rect, theme, scale, primary);
        label(
            text,
            quads,
            scene,
            button_rect,
            label_text,
            11.5 * scale,
            if primary {
                theme.roles.on_primary
            } else {
                theme.roles.on_surface
            },
        );
    }

    let selected_fav = panel
        .selected_track()
        .map(|t| panel.is_fav(&t.path))
        .unwrap_or(false);
    for (button_rect, name, active) in [
        (layout.fav, "Fav", selected_fav),
        (layout.shuffle, "Shuffle", false),
        (layout.repeat, "Repeat", false),
    ] {
        scene.push_solid(
            button_rect,
            button_rect.h * 0.5,
            if active {
                theme.roles.primary.with_alpha(0.35)
            } else {
                theme.roles.container_high.with_alpha(0.6)
            },
        );
        label(
            text,
            quads,
            scene,
            button_rect,
            name,
            8.5 * scale,
            if active {
                theme.roles.primary
            } else {
                theme.roles.on_surface_variant
            },
        );
    }

    if !lyrics_text.is_empty() {
        let ly = Rect::new(
            layout.player.x + 16.0 * scale,
            layout.cover.bottom() + 58.0 * scale,
            layout.player.w - 32.0 * scale,
            (layout.progress.y - layout.cover.bottom() - 72.0 * scale).max(0.0),
        );
        let mut ly_y = ly.y;
        quads.clear();
        for line in lyrics_text.lines().take(7) {
            if ly_y > ly.bottom() - 4.0 * scale {
                break;
            }
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            text.layout(
                &fit(text, line, 10.0 * scale, ly.w),
                0,
                10.0 * scale,
                ly.x,
                ly_y + 10.0 * scale,
                theme.roles.on_surface_variant,
                quads,
            );
            ly_y += 15.0 * scale;
        }
        scene.push_text(quads, Some(ly));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_inside_the_panel_and_do_not_overlap() {
        let layout = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
        for rect in [
            layout.close,
            layout.previous,
            layout.play,
            layout.next,
            layout.search,
            layout.library,
            layout.player,
        ] {
            assert!(rect.x >= layout.panel.x && rect.right() <= layout.panel.right() + 0.1);
            assert!(rect.y >= layout.panel.y && rect.bottom() <= layout.panel.bottom() + 0.1);
        }
        assert!(!layout.previous.contains(layout.play.x, layout.play.y));
        let panel = MusicPanel::default();
        assert_eq!(
            hit(&panel, &layout, layout.play.x + 4.0, layout.play.y + 4.0),
            MusicHit::PlayPause
        );
        assert_eq!(hit(&panel, &layout, 1.0, 1.0), MusicHit::Outside);
    }

    #[test]
    fn clock_never_prints_negative_time() {
        assert_eq!(clock(-5.0), "0:00");
        assert_eq!(clock(125.0), "2:05");
    }

    #[test]
    fn id3_and_flac_tags_are_read() {
        let mut id3 = b"ID3\x03\x00\x00\x00\x00\x00\x30".to_vec();
        let mut frame = |id: &[u8; 4], text: &[u8]| {
            id3.extend_from_slice(id);
            id3.extend_from_slice(&(text.len() as u32).to_be_bytes());
            id3.extend_from_slice(&[0, 0]);
            id3.extend_from_slice(text);
        };
        frame(b"TIT2", b"\x03Song");
        frame(b"TPE1", b"\x03Artist");
        frame(b"TALB", b"\x03Album");
        let tags = parse_id3(&id3).unwrap();
        assert_eq!(tags, ("Song".into(), "Artist".into(), "Album".into()));

        let vendor = b"leafy";
        let comments = b"TITLE=Flac Song\0ARTIST=Flac Artist\0ALBUM=Flac Album";
        let mut block = Vec::new();
        block.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        block.extend_from_slice(vendor);
        block.extend_from_slice(&3u32.to_le_bytes());
        for part in comments.split(|b| *b == 0) {
            block.extend_from_slice(&(part.len() as u32).to_le_bytes());
            block.extend_from_slice(part);
        }
        let mut flac = b"fLaC".to_vec();
        flac.push(0x84);
        flac.extend_from_slice(&(block.len() as u32).to_be_bytes()[1..]);
        flac.extend_from_slice(&block);
        let tags = parse_flac(&flac).unwrap();
        assert_eq!(tags, ("Flac Song".into(), "Flac Artist".into(), "Flac Album".into()));
    }

    #[test]
    fn sidecar_lrc_is_parsed_without_timestamps() {
        let dir = std::env::temp_dir().join(format!("leafy-lrc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let track = dir.join("song.mp3");
        std::fs::write(&track, b"").unwrap();
        std::fs::write(
            dir.join("song.lrc"),
            "[ar:Artist]\n[00:01.20]First line\n[00:04.50]Second line\n",
        )
        .unwrap();
        assert_eq!(sidecar_lyrics(&track), "First line\nSecond line");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filenames_become_clean_titles() {
        assert_eq!(
            split_track_name("01 -I must be leaving"),
            (String::new(), "I must be leaving".into())
        );
        assert_eq!(
            split_track_name("BLACKPINK - Shut Down"),
            ("BLACKPINK".into(), "Shut Down".into())
        );
        assert_eq!(
            split_track_name("16 - Epilogue"),
            (String::new(), "Epilogue".into())
        );
    }

    #[test]
    fn library_groups_and_favourites() {
        let mut panel = MusicPanel::default();
        panel.scanned = true;
        panel.track_list = vec![
            Track {
                path: PathBuf::from("/m/a.mp3"),
                title: "Alpha".into(),
                artist: "One".into(),
                album: "Record".into(),
            },
            Track {
                path: PathBuf::from("/m/b.mp3"),
                title: "Beta".into(),
                artist: "Two".into(),
                album: "Record".into(),
            },
        ];
        panel.set_tab(1);
        assert!(matches!(
            panel.visible_rows.first(),
            Some(MusicRow::Group { count: 2, .. })
        ));
        panel.set_drill(1, "Record".into());
        assert_eq!(panel.visible_rows.len(), 3);
        panel.selected = 1;
        assert_eq!(
            panel.activate_selected(),
            Some(PathBuf::from("/m/a.mp3"))
        );
    }
}
