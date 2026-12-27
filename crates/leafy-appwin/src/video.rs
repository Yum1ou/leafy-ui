//! Films from links (yt-dlp) and a converter (ffmpeg), as Glitter's Video.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Browse, Browsed, Hits, Line, Out, Scroll, Task};
use crate::textedit::clipboard_get;
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use leafy_core::layout::Rect;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::Duration;

/// (name, yt-dlp format, sound format)
const QUALITIES: [(&str, &str, &str); 9] = [
    ("Best", "bv*+ba/b", ""),
    ("2160p", "bv*[height<=2160]+ba/b[height<=2160]", ""),
    ("1440p", "bv*[height<=1440]+ba/b[height<=1440]", ""),
    ("1080p", "bv*[height<=1080]+ba/b[height<=1080]", ""),
    ("720p", "bv*[height<=720]+ba/b[height<=720]", ""),
    ("480p", "bv*[height<=480]+ba/b[height<=480]", ""),
    ("MP3", "ba/b", "mp3"),
    ("M4A", "ba/b", "m4a"),
    ("Opus", "ba/b", "opus"),
];
const BOXES: [&str; 3] = ["mp4", "mkv", "webm"];

const PRESETS: [&str; 6] = ["H.265, small file", "H.264, plays anywhere", "AV1, smallest", "Quick 720p", "Sound only (MP3)", "Change the container only"];
const FORMATS: [&str; 8] = ["mkv", "mp4", "webm", "mov", "mp3", "m4a", "flac", "opus"];
const CODECS: [(&str, &str); 5] = [("h265", "H.265"), ("h264", "H.264"), ("av1", "AV1"), ("vp9", "VP9"), ("copy", "Copy as is")];
const ENCODERS: [(&str, &str); 3] = [("cpu", "Processor"), ("vaapi", "Intel/AMD graphics"), ("nvenc", "NVIDIA graphics")];
const SPEEDS: [(&str, &str); 3] = [("fast", "Fast"), ("medium", "Medium"), ("slow", "Slow, smaller")];
const HEIGHTS: [i32; 6] = [0, 2160, 1440, 1080, 720, 480];
const RATES: [i32; 5] = [0, 60, 30, 25, 24];
const SOUNDS: [(&str, &str); 5] = [("copy", "Copy as is"), ("aac", "AAC"), ("opus", "Opus"), ("mp3", "MP3"), ("flac", "FLAC")];
const BITRATES: [i32; 5] = [96, 128, 192, 256, 320];

#[derive(Clone, Copy, PartialEq, Debug)]
enum State {
    /// Being looked at.
    Asking,
    Ready,
    Queued,
    Running,
    Done,
    Failed,
}

struct Film {
    url: String,
    title: String,
    about: String,
    quality: usize,
    state: State,
    part: f32,
    note: String,
    file: Option<PathBuf>,
    info: Option<Receiver<Result<J, String>>>,
    task: Option<Task>,
}

struct Clip {
    path: PathBuf,
    about: String,
    seconds: f64,
    /// Names of the sound tracks, and the one to keep.
    tracks: Vec<String>,
    track: usize,
    state: State,
    part: f32,
    note: String,
    out: PathBuf,
    info: Option<Receiver<Option<J>>>,
    task: Option<Task>,
}

#[derive(Clone, PartialEq, Debug)]
struct Settings {
    format: usize,
    codec: usize,
    encoder: usize,
    quality: i32,
    speed: usize,
    height: usize,
    rate: usize,
    ten_bit: bool,
    sound: usize,
    bitrate: usize,
    all_tracks: bool,
    subtitles: bool,
}

impl Settings {
    fn preset(n: usize) -> Settings {
        let mut s = Settings { format: 0, codec: 0, encoder: 0, quality: 24, speed: 1, height: 0, rate: 0, ten_bit: false, sound: 0, bitrate: 2, all_tracks: false, subtitles: true };
        match n {
            1 => (s.format, s.sound) = (1, 1),
            2 => (s.sound, s.bitrate) = (2, 1),
            3 => (s.format, s.speed, s.height, s.sound, s.bitrate) = (1, 0, 4, 1, 1),
            4 => (s.format, s.sound, s.bitrate) = (4, 3, 4),
            _ => {}
        }
        s.set_codec([0, 1, 2, 1, 0, 4][n]);
        if n == 3 {
            s.quality = 26;
        }
        s
    }

    fn set_codec(&mut self, c: usize) {
        self.codec = c;
        self.quality = [24, 21, 32, 33, self.quality][c];
        // VP9 belongs in WebM (or MKV), the rest not in it.
        match (CODECS[c].0, FORMATS[self.format]) {
            ("vp9", "mp4" | "mov") => self.format = 2,
            ("h265" | "h264", "webm") => self.format = 0,
            _ => {}
        }
    }

    fn sound_only(&self) -> bool {
        self.format >= 4
    }
}

/// ffmpeg's arguments before and after `-i FILE`, without the output.
fn arguments(s: &Settings, tracks: usize, track: usize, libaom: bool) -> (Vec<String>, Vec<String>) {
    let mut pre: Vec<String> = Vec::new();
    let mut a: Vec<String> = Vec::new();
    let mut add = |l: &[&str]| a.extend(l.iter().map(|v| v.to_string()));
    let (format, codec, encoder) = (FORMATS[s.format], CODECS[s.codec].0, ENCODERS[s.encoder].0);
    let rate = format!("{}k", BITRATES[s.bitrate]);
    let one = format!("0:a:{}", track.min(tracks.saturating_sub(1)));
    let q = s.quality.to_string();
    if s.sound_only() {
        add(&["-vn", "-map", &one, "-c:a"]);
        match format {
            "mp3" => add(&["libmp3lame", "-b:a", &rate]),
            "m4a" => add(&["aac", "-b:a", &rate]),
            "opus" => add(&["libopus", "-b:a", &rate]),
            _ => add(&["flac"]),
        }
        add(&["-map_metadata", "0"]);
        return (pre, a);
    }
    add(&["-map", "0:v:0"]);
    if tracks > 0 {
        add(&["-map", if s.all_tracks { "0:a" } else { &one }]);
    }
    let subs = s.subtitles && format != "webm";
    add(if subs { &["-map", "0:s?"] } else { &["-sn"] });
    add(&["-map_metadata", "0"]);
    let mut filters: Vec<String> = Vec::new();
    if codec != "copy" {
        if s.height > 0 {
            filters.push(format!("scale=-2:'min({},ih)'", HEIGHTS[s.height]));
        }
        if s.rate > 0 {
            filters.push(format!("fps={}", RATES[s.rate]));
        }
    }
    let depth = if s.ten_bit { "yuv420p10le" } else { "yuv420p" };
    let speed = SPEEDS[s.speed].0;
    match (codec, encoder) {
        ("copy", _) => add(&["-c:v", "copy"]),
        ("vp9", _) => add(&["-c:v", "libvpx-vp9", "-crf", &q, "-b:v", "0", "-row-mt", "1", "-deadline", "good", "-cpu-used", ["4", "2", "1"][s.speed]]),
        (c, "vaapi") => {
            pre = vec!["-vaapi_device".into(), "/dev/dri/renderD128".into()];
            filters.extend(["format=nv12".into(), "hwupload".into()]);
            add(&["-c:v", if c == "h265" { "hevc_vaapi" } else if c == "h264" { "h264_vaapi" } else { "av1_vaapi" }, "-qp", &q]);
        }
        (c, "nvenc") => {
            add(&["-c:v", if c == "h265" { "hevc_nvenc" } else if c == "h264" { "h264_nvenc" } else { "av1_nvenc" }, "-preset", "p5", "-rc", "vbr", "-cq", &q, "-b:v", "0"]);
            if s.ten_bit && c != "h264" {
                add(&["-pix_fmt", "p010le"]);
            }
        }
        ("h265", _) => {
            add(&["-c:v", "libx265", "-crf", &q, "-preset", speed, "-x265-params", "log-level=error"]);
            if matches!(format, "mp4" | "mov") {
                add(&["-tag:v", "hvc1"]);
            }
            add(&["-pix_fmt", depth]);
        }
        ("h264", _) => add(&["-c:v", "libx264", "-crf", &q, "-preset", speed, "-pix_fmt", depth]),
        _ if libaom => add(&["-c:v", "libaom-av1", "-crf", &q, "-b:v", "0", "-cpu-used", ["8", "6", "3"][s.speed]]),
        _ => add(&["-c:v", "libsvtav1", "-crf", &q, "-preset", ["10", "7", "4"][s.speed], "-pix_fmt", depth]),
    }
    if !filters.is_empty() {
        add(&["-vf", &filters.join(",")]);
    }
    if tracks > 0 {
        match SOUNDS[s.sound].0 {
            "copy" => add(&["-c:a", "copy"]),
            "aac" => add(&["-c:a", "aac", "-b:a", &rate]),
            "opus" => add(&["-c:a", "libopus", "-b:a", &rate]),
            "mp3" => add(&["-c:a", "libmp3lame", "-b:a", &rate]),
            _ => add(&["-c:a", "flac"]),
        }
    }
    if subs {
        add(&["-c:s", if format == "mkv" { "copy" } else { "mov_text" }]);
    }
    if matches!(format, "mp4" | "mov") {
        add(&["-movflags", "+faststart"]);
    }
    (pre, a)
}

/// What ffprobe said: a line about the file, its length, its sound tracks.
fn describe(j: &J) -> Option<(String, f64, Vec<String>)> {
    let streams = j.get("streams")?.arr()?;
    let get = |s: &J, k: &str| s.get(k).and_then(J::str).unwrap_or("").to_string();
    let num = |s: Option<&J>| s.and_then(|v| v.num().or_else(|| v.str()?.parse().ok())).unwrap_or(0.0);
    let cover = |s: &J| s.get("disposition").and_then(|d| d.get("attached_pic")).and_then(J::num).unwrap_or(0.0) > 0.0;
    let video = streams.iter().find(|s| get(s, "codec_type") == "video" && !cover(s));
    let tracks: Vec<String> = streams
        .iter()
        .filter(|s| get(s, "codec_type") == "audio")
        .map(|s| {
            let tag = |k| s.get("tags").map(|t| get(t, k)).unwrap_or_default();
            let ch = num(s.get("channels"));
            [tag("language"), tag("title"), get(s, "codec_name"), if ch > 0.0 { format!("{ch}ch") } else { String::new() }].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" ")
        })
        .collect();
    if video.is_none() && tracks.is_empty() {
        return None;
    }
    let format = j.get("format")?;
    let mut about = match video {
        Some(v) => {
            let fps = get(v, "r_frame_rate");
            let fps = fps.split_once('/').and_then(|(a, b)| Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok()?)).filter(|f| f.is_finite() && *f > 0.0);
            format!("{} {}×{}{}", get(v, "codec_name"), num(v.get("width")), num(v.get("height")), fps.map_or(String::new(), |f| format!(" {f:.0} fps")))
        }
        None => t("sound only").to_string(),
    };
    let seconds = num(format.get("duration"));
    about += &format!(" · {} · {}", kit::clock(seconds), size(num(format.get("size"))));
    Some((about, seconds, tracks))
}

fn size(b: f64) -> String {
    if b > 1e9 { format!("{:.2} GB", b / 1e9) } else if b > 1e6 { format!("{:.1} MB", b / 1e6) } else { format!("{:.0} KB", b / 1e3) }
}

fn is_link(s: &str) -> bool {
    (s.starts_with("https://") || s.starts_with("http://")) && !s.contains(char::is_whitespace) && s.len() > 10
}

/// A film's title as a file name.
fn file_name(title: &str) -> String {
    let s: String = title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).collect();
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    let s = s.trim_start_matches(['.', ' ']).to_string();
    if s.is_empty() { t("film").into() } else { s }
}

#[derive(Clone, PartialEq, Debug)]
enum Hit {
    Tab(usize),
    Store,
    Add,
    Paste,
    TakeClip,
    LeaveClip,
    Quality(usize),
    Box(usize),
    Folder,
    All,
    FilmQuality(usize, usize),
    FilmGet(usize),
    FilmShow(usize),
    FilmDrop(usize),
    Files,
    ClearDone,
    Convert,
    ClipDrop(usize),
    ClipShow(usize),
    ClipTrack(usize, usize),
    Preset(usize),
    Format(usize),
    Codec(usize),
    Encoder(usize),
    Crf,
    Speed(usize),
    Height(usize),
    Rate(usize),
    Sound(usize),
    Bitrate(usize),
    TenBit,
    AllTracks,
    Subtitles,
}

pub struct Video {
    tab: usize,
    link: Line,
    films: Vec<Film>,
    clips: Vec<Clip>,
    quality: usize,
    container: usize,
    folder: PathBuf,
    /// A link seen on the clipboard, and those already answered.
    offer: Option<String>,
    seen: Vec<String>,
    looked: Option<Receiver<Option<String>>>,
    set: Settings,
    converting: bool,
    libaom: bool,
    encoders: Option<Receiver<String>>,
    /// Which of `ENCODERS` this ffmpeg has.
    usable: [bool; 3],
    browse: Option<(Browse, bool)>,
    hits: Hits<Hit>,
    scroll: Scroll,
    side: Scroll,
    sliding: Option<Rect>,
    /// Is this window the one in use (asks the clipboard only then).
    near: bool,
    asked: std::time::Instant,
}

impl Video {
    pub fn new(files: Vec<PathBuf>) -> Video {
        let mut v = Video {
            tab: 0,
            link: Line::new("", "Paste a link to a film and press Enter", '\u{e2e2}'),
            films: Vec::new(),
            clips: Vec::new(),
            quality: 0,
            container: 0,
            folder: leafy_core::paths::user_dir("VIDEOS", "Videos"),
            offer: None,
            seen: Vec::new(),
            looked: None,
            set: Settings::preset(0),
            converting: false,
            libaom: false,
            encoders: Some(kit::background(|| kit::capture(Command::new("ffmpeg").args(["-hide_banner", "-encoders"]), 10).unwrap_or_default())),
            usable: [true, false, false],
            browse: None,
            hits: Hits::new(),
            scroll: Scroll::default(),
            side: Scroll::default(),
            sliding: None,
            near: true,
            asked: std::time::Instant::now(),
        };
        v.link.focused = true;
        if !files.is_empty() {
            v.tab = 1;
            files.into_iter().for_each(|f| v.add_file(f));
        }
        v
    }

    fn add_link(&mut self, url: &str) -> bool {
        let url = url.trim();
        if !is_link(url) || self.films.iter().any(|f| f.url == url && f.state != State::Failed) {
            return false;
        }
        let ask = url.to_string();
        let info = kit::background(move || {
            let out = Command::new("yt-dlp").args(["-J", "--no-playlist", "--no-warnings", "--"]).arg(&ask).stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
            json::parse(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("").chars().take(200).collect())
        });
        self.films.push(Film { url: url.into(), title: url.into(), about: String::new(), quality: self.quality, state: State::Asking, part: 0.0, note: t("Asking about the film…").into(), file: None, info: Some(info), task: None });
        true
    }

    fn add_file(&mut self, path: PathBuf) {
        if self.clips.iter().any(|c| c.path == path) {
            return;
        }
        let p = path.clone();
        let info = kit::background(move || json::parse(&kit::capture(Command::new("ffprobe").args(["-v", "error", "-show_format", "-show_streams", "-of", "json"]).arg(&p), 30)?));
        self.clips.push(Clip { path, about: String::new(), seconds: 0.0, tracks: Vec::new(), track: 0, state: State::Asking, part: 0.0, note: String::new(), out: PathBuf::new(), info: Some(info), task: None });
    }

    /// Two downloads at a time, one conversion.
    fn pump(&mut self) {
        let mut running = self.films.iter().filter(|f| f.state == State::Running).count();
        for f in self.films.iter_mut().filter(|f| f.state == State::Queued) {
            if running >= 2 {
                break;
            }
            let _ = std::fs::create_dir_all(&self.folder);
            let q = QUALITIES[f.quality];
            let out = format!("{}/{}.%(ext)s", self.folder.display().to_string().replace('%', "%%"), file_name(&f.title).replace('%', "%%"));
            let mut cmd = Command::new("yt-dlp");
            cmd.args(["--newline", "--no-playlist", "--color", "never", "--embed-metadata", "-o", &out, "-f", q.1, "--progress-template", "download:%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s"]);
            if q.2.is_empty() {
                cmd.args(["--merge-output-format", BOXES[self.container]]);
            } else {
                cmd.args(["-x", "--audio-format", q.2, "--audio-quality", "0"]);
            }
            cmd.arg("--").arg(&f.url);
            match Task::start(&mut cmd) {
                Ok(task) => {
                    (f.task, f.state, f.part, f.note) = (Some(task), State::Running, 0.0, t("Starting…").into());
                    running += 1;
                }
                Err(e) => (f.state, f.note) = (State::Failed, e.to_string()),
            }
        }
        if !self.converting || self.clips.iter().any(|c| c.state == State::Running) {
            return;
        }
        let Some(c) = self.clips.iter_mut().find(|c| c.state == State::Ready) else {
            self.converting = false;
            return;
        };
        let set = &self.set;
        let ext = FORMATS[set.format];
        let dir = c.path.parent().unwrap_or(Path::new("/")).join(t("converted"));
        let _ = std::fs::create_dir_all(&dir);
        let stem = c.path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tag = if set.sound_only() { String::new() } else { format!("_{}", CODECS[set.codec].0) };
        c.out = leafy_core::fsio::free_copy_path(&dir, &format!("{stem}{tag}.{ext}"));
        if set.sound_only() && c.tracks.is_empty() {
            (c.state, c.note) = (State::Failed, t("This film has no sound").into());
            return;
        }
        let (pre, args) = arguments(set, c.tracks.len(), c.track, self.libaom);
        let mut cmd = Command::new("nice");
        cmd.args(["-n", "10", "ffmpeg", "-hide_banner", "-nostdin", "-v", "error", "-y", "-progress", "pipe:1"]).args(pre).arg("-i").arg(&c.path).args(args).arg(&c.out);
        match Task::start(&mut cmd) {
            Ok(task) => (c.task, c.state, c.part, c.note) = (Some(task), State::Running, 0.0, t("Starting…").into()),
            Err(e) => (c.state, c.note) = (State::Failed, e.to_string()),
        }
    }

    fn stop(&mut self) {
        self.converting = false;
        for c in self.clips.iter_mut().filter(|c| c.state == State::Running) {
            c.task = None;
            // Half a film is no film.
            let _ = std::fs::remove_file(&c.out);
            (c.state, c.part, c.note) = (State::Ready, 0.0, t("Stopped").into());
        }
    }

    fn act(&mut self, h: Hit) {
        match h {
            Hit::Tab(i) => {
                self.tab = i;
                self.scroll.at = 0.0;
            }
            Hit::Store => drop(crate::app::session_request("app store")),
            Hit::Add => {
                let all = self.link.text().to_string();
                let any = all.split_whitespace().filter(|l| self.add_link(l)).count() > 0;
                if any {
                    self.link.edit.set("");
                }
            }
            Hit::Paste => {
                for l in clipboard_get().unwrap_or_default().split_whitespace() {
                    self.add_link(l);
                    self.seen.push(l.into());
                }
                self.offer = None;
            }
            Hit::TakeClip | Hit::LeaveClip => {
                if let Some(u) = self.offer.take() {
                    if h == Hit::TakeClip {
                        self.add_link(&u);
                    }
                    self.seen.push(u);
                }
            }
            Hit::Quality(i) => self.quality = i,
            Hit::Box(i) => self.container = i,
            Hit::Folder => self.browse = Some((Browse::open("Where to save films", &self.folder, Vec::new()), true)),
            Hit::Files => self.browse = Some((Browse::open("Add a film or sound", &self.folder, [kit::FILMS, kit::SOUNDS].concat()), false)),
            Hit::All => self.films.iter_mut().filter(|f| f.state == State::Ready).for_each(|f| (f.state, f.note) = (State::Queued, t("Waiting its turn").into())),
            Hit::FilmQuality(i, _) => self.films[i].quality = (self.films[i].quality + 1) % QUALITIES.len(),
            Hit::FilmGet(i) => (self.films[i].state, self.films[i].note) = (State::Queued, t("Waiting its turn").into()),
            Hit::FilmShow(i) => crate::app::open_path(self.films[i].file.as_deref().and_then(Path::parent).unwrap_or(&self.folder)),
            Hit::FilmDrop(i) => {
                self.films.remove(i);
            }
            Hit::ClearDone => self.clips.retain(|c| c.state != State::Done),
            Hit::Convert if self.converting => self.stop(),
            Hit::Convert => {
                self.clips.iter_mut().filter(|c| c.state == State::Failed && c.seconds > 0.0).for_each(|c| c.state = State::Ready);
                self.converting = true;
            }
            Hit::ClipDrop(i) => {
                let c = self.clips.remove(i);
                if c.state == State::Running {
                    drop(c.task);
                    let _ = std::fs::remove_file(&c.out);
                }
            }
            Hit::ClipShow(i) => crate::app::open_path(self.clips[i].out.parent().unwrap_or(Path::new("/"))),
            Hit::ClipTrack(i, k) => self.clips[i].track = k,
            Hit::Preset(i) => self.set = Settings::preset(i),
            Hit::Format(i) => {
                self.set.format = i;
                if FORMATS[i] == "webm" && matches!(CODECS[self.set.codec].0, "h265" | "h264") {
                    self.set.set_codec(3);
                    self.set.format = 2;
                }
                if FORMATS[i] == "webm" && self.set.sound != 0 {
                    self.set.sound = 2;
                }
            }
            Hit::Codec(i) => self.set.set_codec(i),
            Hit::Encoder(i) => self.set.encoder = i,
            Hit::Speed(i) => self.set.speed = i,
            Hit::Height(i) => self.set.height = i,
            Hit::Rate(i) => self.set.rate = i,
            Hit::Sound(i) => self.set.sound = i,
            Hit::Bitrate(i) => self.set.bitrate = i,
            Hit::TenBit => self.set.ten_bit = !self.set.ten_bit,
            Hit::AllTracks => self.set.all_tracks = !self.set.all_tracks,
            Hit::Subtitles => self.set.subtitles = !self.set.subtitles,
            Hit::Crf => {}
        }
        self.pump();
    }

    fn slide(&mut self, r: Rect, x: f32) {
        // Right is better, which is a lower number.
        self.set.quality = (45.0 - ((x - r.x) / r.w).clamp(0.0, 1.0) * 33.0).round() as i32;
    }

    fn paint_downloads(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let mut y = area.y;
        let mut right = area.right();
        for (hit, label, filled) in [(Hit::Add, t("Add"), true), (Hit::Paste, t("Paste"), false)] {
            let w = kit::text_width(ui, label, ui::BOLD, 14.0) + 36.0 * s;
            let r = Rect::new(right - w, y, w, 44.0 * s);
            ui::pill_button(ui, label, r, None, label, filled);
            self.hits.add(r, hit);
            right -= w + 8.0 * s;
        }
        self.link.paint(ui, "link", Rect::new(area.x, y, right - area.x, 44.0 * s));
        y += 54.0 * s;
        if let Some(u) = &self.offer {
            let r = Rect::new(area.x, y, area.w, 44.0 * s);
            ui.scene.push_solid(r, 16.0 * s, c.primary_container);
            let mut right = r.right() - 8.0 * s;
            for (hit, label) in [(Hit::LeaveClip, t("Skip")), (Hit::TakeClip, t("Add"))] {
                let w = kit::text_width(ui, label, ui::BOLD, 13.0) + 24.0 * s;
                let b = kit::chip(ui, &format!("offer{label}"), right - w, y + 6.0 * s, label, hit == Hit::TakeClip);
                self.hits.add(b, hit);
                right -= w + 6.0 * s;
            }
            let text = ui::fit(ui, &format!("{}{u}", t("Link on the clipboard: ")), ui::REGULAR, 13.0, right - r.x - 24.0 * s);
            ui::label(ui, &text, ui::REGULAR, 13.0, r.x + 16.0 * s, r.y + r.h * 0.5, c.on_primary_container, r);
            y += 54.0 * s;
        }
        let options = Rect::new(area.x, area.y, area.w, area.h);
        let names: Vec<&str> = QUALITIES.iter().map(|q| t(q.0)).collect();
        y = kit::chips(ui, &mut self.hits, "quality", options, y, t("Quality of new links"), &names, Some(self.quality), Hit::Quality) - 4.0 * s;
        let mut x = area.x;
        for (i, b) in BOXES.iter().enumerate() {
            let r = kit::chip(ui, &format!("box{i}"), x, y, &b.to_uppercase(), self.container == i);
            self.hits.add(r, Hit::Box(i));
            x = r.right() + 6.0 * s;
        }
        let home = leafy_core::paths::home();
        let dir = self.folder.strip_prefix(&home).map_or(self.folder.display().to_string(), |p| format!("~/{}", p.display()));
        let dir = ui::fit(ui, &dir, ui::BOLD, 13.0, (area.right() - x - 60.0 * s).max(40.0 * s));
        let r = kit::chip(ui, "folder", x + 8.0 * s, y, &dir, false);
        self.hits.add(r, Hit::Folder);
        y += 44.0 * s;
        let ready = self.films.iter().filter(|f| f.state == State::Ready).count();
        if ready > 1 {
            let r = Rect::new(area.x, y, area.w, 40.0 * s);
            ui::pill_button(ui, "all", r, Some(glyph::DOWNLOAD), t("Download all"), true);
            self.hits.add(r, Hit::All);
            y += 50.0 * s;
        }
        let list = Rect::new(area.x, y, area.w, area.bottom() - y);
        if self.films.is_empty() {
            let help = t("Paste a link (YouTube and hundreds of other sites). You can change the quality before anything downloads, and keep adding links meanwhile.");
            lines(ui, help, list, 14.0);
            return;
        }
        let row = 84.0 * s;
        self.scroll.fit(list, self.films.len() as f32 * (row + 4.0 * s));
        let start = ui.scene.cmds.len();
        let n = self.films.len();
        for (i, f) in self.films.iter().enumerate() {
            let r = Rect::new(list.x, list.y + i as f32 * (row + 4.0 * s) - self.scroll.at, list.w, row);
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            let mut right = card(ui, r, i, n, f.state, f.part);
            let mut button = |ui: &mut Ui, ic: char, hit: Hit, on: bool| {
                let b = Rect::new(right - 38.0 * s, r.y + (r.h - 38.0 * s) * 0.5, 38.0 * s, 38.0 * s);
                ui::icon_button(ui, &format!("{hit:?}"), b, ic, on, true);
                self.hits.add_in(b, list, hit);
                right -= 44.0 * s;
            };
            button(ui, glyph::X, Hit::FilmDrop(i), false);
            match f.state {
                State::Ready | State::Failed => button(ui, glyph::DOWNLOAD, Hit::FilmGet(i), true),
                State::Done => button(ui, glyph::FOLDER, Hit::FilmShow(i), false),
                _ => {}
            }
            if matches!(f.state, State::Ready | State::Failed) {
                let q = t(QUALITIES[f.quality].0);
                let w = kit::text_width(ui, q, ui::BOLD, 13.0) + 24.0 * s;
                right -= w - 32.0 * s;
                let b = kit::chip(ui, &format!("fq{i}"), right - 4.0 * s, r.y + (r.h - 32.0 * s) * 0.5, q, false);
                self.hits.add_in(b, list, Hit::FilmQuality(i, 0));
            }
            let sub = [f.about.as_str(), f.note.as_str()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  ");
            two_lines(ui, r, right, &f.title, &sub, f.state == State::Failed, list);
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);
    }

    fn paint_converter(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let wide = area.w > 620.0 * s;
        let left = if wide { Rect::new(area.x, area.y, (area.w - 16.0 * s) * 0.52, area.h) } else { Rect::new(area.x, area.y, area.w, area.h * 0.42) };
        let side = if wide { Rect::new(left.right() + 16.0 * s, area.y, area.right() - left.right() - 16.0 * s, area.h) } else { Rect::new(area.x, left.bottom() + 12.0 * s, area.w, area.h * 0.58 - 12.0 * s) };
        let mut x = left.x;
        for (hit, ic, label, filled) in [(Hit::Files, glyph::PLUS, t("Add files"), self.clips.is_empty()), (Hit::ClearDone, glyph::CHECK, t("Clear done"), false)] {
            if hit == Hit::ClearDone && !self.clips.iter().any(|c| c.state == State::Done) {
                continue;
            }
            let w = kit::text_width(ui, label, ui::BOLD, 14.0) + 62.0 * s;
            let r = Rect::new(x, left.y, w, 40.0 * s);
            ui::pill_button(ui, label, r, Some(ic), label, filled);
            self.hits.add(r, hit);
            x += w + 8.0 * s;
        }
        let go = Rect::new(left.x, left.bottom() - 46.0 * s, left.w, 46.0 * s);
        let list = Rect::new(left.x, left.y + 50.0 * s, left.w, go.y - left.y - 60.0 * s);
        if self.clips.is_empty() {
            lines(ui, t("Add films or sound files. The converted copies go to a folder next to them; the originals stay as they are."), list, 14.0);
        } else {
            ui::pill_button(ui, "go", go, Some(if self.converting { '\u{e46c}' } else { glyph::PLAY }), t(if self.converting { "Stop" } else { "Convert all" }), true);
            self.hits.add(go, Hit::Convert);
        }
        let row = |c: &Clip| if c.tracks.len() > 1 { 122.0 * s } else { 84.0 * s };
        self.scroll.fit(list, self.clips.iter().map(|c| row(c) + 4.0 * s).sum());
        let start = ui.scene.cmds.len();
        let n = self.clips.len();
        let mut y = list.y - self.scroll.at;
        for (i, f) in self.clips.iter().enumerate() {
            let r = Rect::new(list.x, y, list.w, row(f));
            y += r.h + 4.0 * s;
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            let mut right = card(ui, r, i, n, f.state, f.part);
            for (ic, hit) in [(glyph::X, Hit::ClipDrop(i)), (glyph::FOLDER, Hit::ClipShow(i))] {
                if ic == glyph::FOLDER && f.state != State::Done {
                    continue;
                }
                let b = Rect::new(right - 38.0 * s, r.y + 23.0 * s, 38.0 * s, 38.0 * s);
                ui::icon_button(ui, &format!("{hit:?}"), b, ic, false, true);
                self.hits.add_in(b, list, hit);
                right -= 44.0 * s;
            }
            let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let sub = [f.about.as_str(), f.note.as_str()].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  ");
            two_lines(ui, Rect::new(r.x, r.y, r.w, 84.0 * s), right, &name, &sub, f.state == State::Failed, list);
            if f.tracks.len() > 1 {
                let mut x = r.x + 18.0 * s;
                for (k, name) in f.tracks.iter().enumerate() {
                    let name = format!("{}: {name}", k + 1);
                    if x + 60.0 * s > r.right() {
                        break;
                    }
                    let b = kit::chip(ui, &format!("tr{i}:{k}"), x, r.y + 78.0 * s, &name, f.track == k);
                    self.hits.add_in(b, list, Hit::ClipTrack(i, k));
                    x = b.right() + 6.0 * s;
                }
            }
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);

        ui::pane(ui.scene, ui.theme, side, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
        let a = Rect::new(side.x + 16.0 * s, side.y + 16.0 * s, side.w - 32.0 * s, side.h - 32.0 * s);
        let start = ui.scene.cmds.len();
        let mut y = a.y - self.side.at;
        let set = self.set.clone();
        let hits = &mut self.hits;
        let presets: Vec<&str> = PRESETS.iter().map(|p| t(p)).collect();
        let on = (0..PRESETS.len()).find(|i| Settings::preset(*i) == set);
        y = kit::chips(ui, hits, "preset", a, y, t("Quick choices"), &presets, on, Hit::Preset);
        let formats: Vec<String> = FORMATS.iter().map(|f| f.to_uppercase()).collect();
        let formats: Vec<&str> = formats.iter().map(String::as_str).collect();
        y = kit::chips(ui, hits, "format", a, y, t("Format"), &formats, Some(set.format), Hit::Format);
        let names = |l: &[(&str, &'static str)]| l.iter().map(|p| t(p.1)).collect::<Vec<&str>>();
        if !set.sound_only() {
            y = kit::chips(ui, hits, "codec", a, y, t("Video codec"), &names(&CODECS), Some(set.codec), Hit::Codec);
            if CODECS[set.codec].0 != "copy" {
                if CODECS[set.codec].0 != "vp9" && (self.usable[1] || self.usable[2]) {
                    let found: Vec<usize> = (0..3).filter(|i| self.usable[*i]).collect();
                    let labels: Vec<&str> = found.iter().map(|i| t(ENCODERS[*i].1)).collect();
                    y = kit::chips(ui, hits, "enc", a, y, t("Encoded by"), &labels, found.iter().position(|i| *i == set.encoder), |i| Hit::Encoder(found[i]));
                }
                let track = kit::slider(ui, a, y, t("Quality"), &format!("CRF {}", set.quality), (45 - set.quality) as f32 / 33.0);
                hits.add_in(track, a, Hit::Crf);
                y += 58.0 * s;
                if set.encoder == 0 || CODECS[set.codec].0 == "vp9" {
                    y = kit::chips(ui, hits, "speed", a, y, t("Speed"), &names(&SPEEDS), Some(set.speed), Hit::Speed);
                }
                let sizes: Vec<String> = HEIGHTS.iter().map(|h| if *h == 0 { t("Original").into() } else { format!("{h}p") }).collect();
                y = kit::chips(ui, hits, "height", a, y, t("Resolution"), &sizes.iter().map(String::as_str).collect::<Vec<_>>(), Some(set.height), Hit::Height);
                let rates: Vec<String> = RATES.iter().map(|h| if *h == 0 { t("Original").into() } else { h.to_string() }).collect();
                y = kit::chips(ui, hits, "rate", a, y, t("Frames a second"), &rates.iter().map(String::as_str).collect::<Vec<_>>(), Some(set.rate), Hit::Rate);
            }
            y = kit::chips(ui, hits, "sound", a, y, t("Sound"), &names(&SOUNDS), Some(set.sound), Hit::Sound);
        }
        let lossless = if set.sound_only() { FORMATS[set.format] == "flac" } else { matches!(SOUNDS[set.sound].0, "copy" | "flac") };
        if !lossless {
            let rates: Vec<String> = BITRATES.iter().map(|b| format!("{b} kb/s")).collect();
            y = kit::chips(ui, hits, "bitrate", a, y, t("Sound quality"), &rates.iter().map(String::as_str).collect::<Vec<_>>(), Some(set.bitrate), Hit::Bitrate);
        }
        if !set.sound_only() {
            for (hit, name, on) in [(Hit::Subtitles, "Keep subtitles", set.subtitles), (Hit::AllTracks, "Keep all sound tracks", set.all_tracks), (Hit::TenBit, "10-bit colour", set.ten_bit)] {
                let r = kit::chip(ui, name, a.x, y, t(name), on);
                hits.add_in(r, a, hit);
                y += 38.0 * s;
            }
        }
        let height = y + self.side.at - a.y;
        crate::ui::clip_page(ui, start, a);
        self.side.fit(a, height);
        self.side.bar(ui);
    }
}

/// Wrapped text at the top of `r`.
pub fn lines(ui: &mut Ui, text: &str, r: Rect, px: f32) -> f32 {
    let s = ui.scale;
    let color = ui.theme.roles.on_surface_variant;
    let mut y = r.y + px * s;
    for l in leafy_shell::notify::wrap_lines(ui.text, text, ui::REGULAR, px * s, r.w, 12) {
        ui::label(ui, &l, ui::REGULAR, px, r.x, y, color, r);
        y += px * 1.45 * s;
    }
    y
}

/// A row's card and progress; returns where its buttons end.
fn card(ui: &mut Ui, r: Rect, i: usize, n: usize, state: State, part: f32) -> f32 {
    let s = ui.scale;
    let c = ui.theme.roles.clone();
    ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 22.0 * s, 8.0 * s), ui.theme.card());
    if state == State::Running {
        kit::bar(ui, Rect::new(r.x + 18.0 * s, r.bottom() - 14.0 * s, r.w - 36.0 * s, 5.0 * s), part, c.primary);
    }
    r.right() - 14.0 * s
}

fn two_lines(ui: &mut Ui, r: Rect, right: f32, title: &str, sub: &str, bad: bool, clip: Rect) {
    let s = ui.scale;
    let c = ui.theme.roles.clone();
    let max = (right - r.x - 26.0 * s).max(0.0);
    let title = ui::fit(ui, title, ui::BOLD, 15.0, max);
    let sub = ui::fit(ui, sub, ui::REGULAR, 12.0, max);
    ui::label(ui, &title, ui::BOLD, 15.0, r.x + 18.0 * s, r.y + 30.0 * s, c.on_surface, clip);
    ui::label(ui, &sub, ui::REGULAR, 12.0, r.x + 18.0 * s, r.y + 52.0 * s, if bad { c.error } else { c.on_surface_variant }, clip);
}

impl App for Video {
    fn app_id(&self) -> &'static str {
        "leafy-video"
    }
    fn title(&self) -> String {
        t("Video").into()
    }
    fn size(&self) -> (u32, u32) {
        (960, 720)
    }

    fn paint(&mut self, ui: &mut Ui, mut area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let pad = 16.0 * s;
        for (i, r) in ui::nav_bar(ui, &mut area, &[(t("Download"), glyph::DOWNLOAD), (t("Convert"), glyph::ROTATE)], self.tab).into_iter().enumerate() {
            self.hits.add(r, Hit::Tab(i));
        }
        let body = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - pad);
        let missing = if self.tab == 0 && !kit::has("yt-dlp") { Some("yt-dlp") } else if !kit::has("ffmpeg") { Some("ffmpeg") } else { None };
        match missing {
            Some(tool) => {
                let text = t("This needs the {} package. You can install it in Store.").replace("{}", tool);
                let y = lines(ui, &text, body, 15.0);
                let r = Rect::new(body.x, y + 6.0 * s, 200.0 * s, 42.0 * s);
                ui::pill_button(ui, "store", r, None, t("Open Store"), true);
                self.hits.add(r, Hit::Store);
            }
            None if self.tab == 0 => self.paint_downloads(ui, body),
            None => self.paint_converter(ui, body),
        }
        if let Some((b, _)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if let Some((b, folder)) = self.browse.as_mut() {
            let folder = *folder;
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    if folder { self.folder = p } else { self.add_file(p) }
                }
            }
            return;
        }
        self.near = !matches!(ev, Ev::Leave);
        if let (Some(r), Ev::Move(x, _)) = (self.sliding, ev) {
            self.slide(r, *x);
            return cx.redraw();
        }
        if self.scroll.event(cx, ev) || (self.tab == 1 && self.side.event(cx, ev)) {
            return;
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if self.tab == 0 {
                    self.link.press(cx, *x, *y);
                }
                if self.hits.at(*x, *y) == Some(Hit::Crf) {
                    self.sliding = self.hits.rect(|h| *h == Hit::Crf);
                    if let Some(r) = self.sliding {
                        self.slide(r, *x);
                    }
                }
            }
            Ev::Up { x, y, .. } => {
                if self.sliding.take().is_none() && !self.scroll.dragged() && !self.side.dragged() {
                    if let Some(h) = self.hits.at(*x, *y) {
                        self.act(h);
                    }
                }
            }
            Ev::Key(k) if self.tab == 0 => {
                if matches!(k.sym, sym::RETURN | sym::KP_ENTER) {
                    self.act(Hit::Add);
                } else {
                    self.link.key(cx, k);
                }
            }
            _ => {}
        }
        cx.redraw();
    }

    fn wakeup(&self) -> Option<Duration> {
        let busy = self.encoders.is_some() || self.films.iter().any(|f| f.info.is_some() || f.task.is_some()) || self.clips.iter().any(|c| c.info.is_some() || c.task.is_some());
        if busy || self.looked.is_some() {
            Some(Duration::from_millis(200))
        } else if self.tab == 0 && self.near && kit::has("yt-dlp") {
            Some(Duration::from_secs(2))
        } else {
            None
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(list) = self.encoders.as_ref().and_then(|r| r.try_recv().ok()) {
            self.encoders = None;
            self.libaom = !list.contains("libsvtav1") && list.contains("libaom-av1");
            self.usable = [true, list.contains("hevc_vaapi") && Path::new("/dev/dri/renderD128").exists(), list.contains("hevc_nvenc") && Path::new("/dev/nvidia0").exists()];
            changed = true;
        }
        // A link copied elsewhere is offered, once.
        if let Some(got) = self.looked.as_ref().and_then(|r| r.try_recv().ok()) {
            self.looked = None;
            let link = got.map(|s| s.trim().to_string()).filter(|s| is_link(s) && !self.seen.contains(s) && !self.films.iter().any(|f| f.url == *s));
            changed |= link != self.offer;
            self.offer = link;
        } else if self.looked.is_none() && self.tab == 0 && self.near && self.asked.elapsed() > Duration::from_millis(1900) {
            self.asked = std::time::Instant::now();
            self.looked = Some(kit::background(clipboard_get));
        }
        for f in &mut self.films {
            if let Some(got) = f.info.as_ref().and_then(|r| r.try_recv().ok()) {
                changed = true;
                f.info = None;
                match got {
                    Ok(j) => {
                        let s = |k: &str| j.get(k).and_then(J::str).unwrap_or("").to_string();
                        if !s("title").is_empty() {
                            f.title = s("title");
                        }
                        let who = if s("uploader").is_empty() { s("channel") } else { s("uploader") };
                        let long = j.get("duration").and_then(J::num).map(kit::clock).unwrap_or_default();
                        f.about = [who, long].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join("  ·  ");
                        (f.state, f.note) = (State::Ready, String::new());
                    }
                    Err(e) => (f.state, f.note) = (State::Failed, if e.is_empty() { t("This link leads to no film").into() } else { e }),
                }
            }
            while let Some(o) = f.task.as_mut().and_then(Task::next) {
                changed = true;
                match o {
                    Out::Line(l) => film_line(f, &l),
                    Out::End(0) => (f.state, f.part, f.note, f.task) = (State::Done, 1.0, t("Done").into(), None),
                    Out::End(_) => {
                        f.task = None;
                        f.state = State::Failed;
                        if !f.note.starts_with("ERROR") {
                            f.note = t("The download failed").into();
                        }
                    }
                }
            }
        }
        for c in &mut self.clips {
            if let Some(got) = c.info.as_ref().and_then(|r| r.try_recv().ok()) {
                changed = true;
                c.info = None;
                match got.as_ref().and_then(describe) {
                    Some((about, seconds, tracks)) => (c.about, c.seconds, c.tracks, c.state) = (about, seconds, tracks, State::Ready),
                    None => (c.state, c.note) = (State::Failed, t("Not a film or sound").into()),
                }
            }
            while let Some(o) = c.task.as_mut().and_then(Task::next) {
                changed = true;
                match o {
                    Out::Line(l) => match l.split_once('=') {
                        Some(("out_time_us", v)) => c.part = (v.trim().parse::<f64>().unwrap_or(0.0) / 1e6 / c.seconds.max(0.1)).clamp(0.0, 1.0) as f32,
                        Some(("speed", v)) => c.note = format!("{:.0}%  ·  {}{}", c.part * 100.0, t("speed "), v.trim()),
                        Some((k, _)) if k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {}
                        _ => c.note = l.chars().take(200).collect(),
                    },
                    Out::End(code) => {
                        c.task = None;
                        if code == 0 {
                            let len = std::fs::metadata(&c.out).map_or(0, |m| m.len());
                            (c.state, c.part, c.note) = (State::Done, 1.0, format!("{}: {}", t("Done"), size(len as f64)));
                        } else {
                            let _ = std::fs::remove_file(&c.out);
                            c.state = State::Failed;
                            if c.note.contains(t("speed ")) || c.note == t("Starting…") {
                                c.note = t("The conversion failed").into();
                            }
                        }
                    }
                }
            }
        }
        if changed {
            self.pump();
        }
        changed
    }
}

fn film_line(f: &mut Film, l: &str) {
    if let Some(p) = l.strip_prefix("download:") {
        progress(f, p);
    } else if l.contains('|') && l.split('|').next().is_some_and(|p| p.trim().ends_with('%')) {
        progress(f, l);
    } else if let Some(p) = l.strip_prefix("[download] Destination: ") {
        f.file = Some(PathBuf::from(p.trim()));
    } else if l.starts_with("[Merger]") || l.starts_with("[ExtractAudio]") || l.starts_with("[VideoRemuxer]") {
        f.note = t("Putting it together…").into();
        if let Some(p) = l.split('"').nth(1) {
            f.file = Some(PathBuf::from(p));
        }
    } else if l.contains("ERROR") {
        f.note = l.chars().take(220).collect();
    }
}

fn progress(f: &mut Film, p: &str) {
    let mut p = p.split('|').map(str::trim);
    if let Some(v) = p.next().and_then(|v| v.trim_end_matches('%').trim().parse::<f32>().ok()) {
        f.part = v / 100.0;
    }
    let speed = p.next().unwrap_or("").to_string();
    let left = p.next().filter(|v| !v.is_empty() && *v != "NA").map_or(String::new(), |v| format!("  ·  {}{v}", t("left: ")));
    f.note = format!("{:.0}%  ·  {speed}{left}", f.part * 100.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_follow_the_settings() {
        let join = |s: &Settings| arguments(s, 2, 1, false).1.join(" ");
        let a = join(&Settings::preset(1));
        assert!(a.contains("-c:v libx264 -crf 21 -preset medium") && a.contains("-map 0:a:1") && a.contains("+faststart") && a.contains("mov_text"), "{a}");
        assert!(join(&Settings::preset(3)).contains("scale=-2:'min(720,ih)'"));
        assert_eq!(join(&Settings::preset(4)), "-vn -map 0:a:1 -c:a libmp3lame -b:a 320k -map_metadata 0");
        assert!(join(&Settings::preset(5)).contains("-c:v copy"));
        let mut s = Settings::preset(0);
        s.encoder = 1;
        let (pre, a) = arguments(&s, 0, 0, false);
        assert_eq!(pre[0], "-vaapi_device");
        assert!(a.join(" ").contains("format=nv12,hwupload") && !a.join(" ").contains("0:a"));
        let mut s = Settings::preset(1);
        s.set_codec(3);
        assert_eq!(FORMATS[s.format], "webm");
    }

    #[test]
    fn progress_and_names_are_read() {
        let mut f = Film { url: String::new(), title: String::new(), about: String::new(), quality: 0, state: State::Running, part: 0.0, note: String::new(), file: None, info: None, task: None };
        film_line(&mut f, " 42.5%| 3.1MiB/s|00:12");
        assert!((f.part - 0.425).abs() < 1e-4 && f.note.contains("00:12"));
        film_line(&mut f, "[Merger] Merging formats into \"/x/a b.mp4\"");
        assert_eq!(f.file, Some(PathBuf::from("/x/a b.mp4")));
        assert_eq!((file_name("a/b: \"c\"\n?"), file_name("../../x"), file_name("//")), ("a b c".into(), "x".into(), "film".into()));
        assert!(is_link("https://a.b/c") && !is_link("https://a b/c d") && !is_link("ftp://a.b/cdefgh"));
    }

    #[test]
    fn a_real_file_is_probed_and_converted() {
        if !kit::has("ffmpeg") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("leafy-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.mkv");
        let ok = Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=d=1:s=160x120:r=10", "-f", "lavfi", "-i", "sine=d=1", "-c:v", "libx264"]).arg(&src).status().unwrap();
        assert!(ok.success());
        let mut v = Video::new(vec![src]);
        v.set = Settings::preset(3);
        let mut started = false;
        for _ in 0..600 {
            v.poll();
            if v.clips[0].state == State::Ready && !started {
                started = true;
                assert!(v.clips[0].about.contains("h264 160×120 10 fps"), "{}", v.clips[0].about);
                v.act(Hit::Convert);
            }
            if matches!(v.clips[0].state, State::Done | State::Failed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let c = &v.clips[0];
        assert_eq!(c.state, State::Done, "{}", c.note);
        assert!(c.out.ends_with("converted/a_h264.mp4") && c.out.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
