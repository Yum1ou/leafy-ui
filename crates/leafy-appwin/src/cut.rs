//! The film editor (Glitter's Cut): clips one after another, pictures and
//! films laid over them, titles and three lanes of sound, everything made by
//! one ffmpeg graph: the picture under the marker, playing in the window, a
//! quick look (mpv) and the export.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::cast::Encoder;
use crate::kit::{self, Browse, Browsed, Hits, Line, Out, Scroll, Task, FILMS, PICTURES, SOUNDS};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::png::Image;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const FILTERS: [(&str, &str, &str); 10] = [
    ("", "None", ""),
    ("bw", "Black and white", "hue=s=0"),
    ("sepia", "Sepia", "colorchannelmixer=.393:.769:.189:0:.349:.686:.168:0:.272:.534:.131"),
    ("vivid", "Vivid", "eq=saturation=1.5:contrast=1.1"),
    ("cool", "Cool", "colorbalance=rs=-.12:bs=.15"),
    ("warm", "Warm", "colorbalance=rs=.15:bs=-.12"),
    ("blur", "Blur", "boxblur=6:2"),
    ("vignette", "Vignette", "vignette=PI/4"),
    ("sharp", "Sharpen", "unsharp=5:5:1.2"),
    ("negative", "Negative", "negate"),
];
/// ffmpeg's xfade names.
const JOINS: [(&str, &str); 13] = [
    ("", "None"),
    ("fade", "Fade"),
    ("dissolve", "Dissolve"),
    ("fadeblack", "Through black"),
    ("slideleft", "Slide left"),
    ("slideright", "Slide right"),
    ("slideup", "Slide up"),
    ("wipeleft", "Wipe left"),
    ("wiperight", "Wipe right"),
    ("circleopen", "Circle"),
    ("radial", "Clock hand"),
    ("pixelize", "Pixels"),
    ("zoomin", "Zoom"),
];
const SPEEDS: [f64; 7] = [0.25, 0.5, 1.0, 1.25, 1.5, 2.0, 4.0];
const CROPS: [(&str, f64); 6] = [("None", 0.0), ("1:1", 1.0), ("9:16", 9.0 / 16.0), ("16:9", 16.0 / 9.0), ("4:3", 4.0 / 3.0), ("3:4", 0.75)];
const SIZES: [(&str, u32, u32); 6] = [("1080p", 1920, 1080), ("720p", 1280, 720), ("4K", 3840, 2160), ("1080×1920", 1080, 1920), ("1:1", 1080, 1080), ("4:3", 1440, 1080)];
const RATES: [u32; 5] = [24, 25, 30, 50, 60];
const CODECS: [(&str, &str); 4] = [("h264", "H.264"), ("h265", "H.265"), ("vp9", "VP9"), ("av1", "AV1")];
const INKS: [(&str, &str); 7] = [("#ffffff", "White"), ("#000000", "Black"), ("#ffd60a", "Yellow"), ("#ff453a", "Red"), ("#30d158", "Green"), ("#64d2ff", "Blue"), ("#ff9ff3", "Pink")];

#[derive(Clone, Debug, PartialEq)]
struct Clip {
    src: PathBuf,
    from: f64,
    to: f64,
    speed: f64,
    vol: f64,
    mute: bool,
    filter: usize,
    bright: f64,
    contrast: f64,
    sat: f64,
    rot: u32,
    flip_h: bool,
    flip_v: bool,
    /// Part of the picture shown: x, y, w, h (0…1).
    crop: [f64; 4],
    fade_in: f64,
    fade_out: f64,
    join: usize,
    join_len: f64,
    image: bool,
    sound: bool,
    /// Of the file.
    len: f64,
    w: u32,
    h: u32,
}

impl Clip {
    fn dur(&self) -> f64 {
        ((self.to - self.from) / self.speed.max(0.1)).max(0.05)
    }
}

/// A film or picture laid over the main one.
#[derive(Clone, Debug, PartialEq)]
struct Over {
    src: PathBuf,
    start: f64,
    from: f64,
    dur: f64,
    /// Where (0…1, as titles) and how wide, of the whole width.
    x: f64,
    y: f64,
    size: f64,
    opacity: f64,
    /// Which of [`KEYS`] is seen through.
    key: usize,
    vol: f64,
    mute: bool,
    fade_in: f64,
    fade_out: f64,
    image: bool,
    sound: bool,
    len: f64,
    w: u32,
    h: u32,
}

const KEYS: [(&str, &str); 3] = [("", "None"), ("0x00d000", "Green"), ("0x0020e0", "Blue")];

#[derive(Clone, Debug, PartialEq)]
struct Title {
    text: String,
    start: f64,
    dur: f64,
    x: f64,
    y: f64,
    size: f64,
    ink: String,
    plate: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct Sound {
    src: PathBuf,
    start: f64,
    from: f64,
    dur: f64,
    vol: f64,
    fade_in: f64,
    fade_out: f64,
    lane: usize,
    len: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct Film {
    w: u32,
    h: u32,
    fps: u32,
    codec: usize,
    crf: u32,
    name: String,
    clips: Vec<Clip>,
    overs: Vec<Over>,
    titles: Vec<Title>,
    sounds: Vec<Sound>,
}

/// What ffprobe says of a file.
#[derive(Clone, Debug, PartialEq)]
struct Media {
    path: PathBuf,
    len: f64,
    picture: bool,
    sound: bool,
    image: bool,
    w: u32,
    h: u32,
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn ext_in(p: &Path, list: &[&str]) -> bool {
    p.extension().is_some_and(|x| list.contains(&x.to_string_lossy().to_lowercase().as_str()))
}

fn probe(path: &Path) -> Option<Media> {
    let out = kit::capture(Command::new("ffprobe").args(["-v", "error", "-show_format", "-show_streams", "-of", "json"]).arg(path), 30)?;
    let j = json::parse(&out)?;
    let mut m = Media { path: path.into(), len: 0.0, picture: false, sound: false, image: ext_in(path, PICTURES), w: 0, h: 0 };
    for s in j.get("streams")?.arr()? {
        let n = |k: &str| s.get(k).and_then(J::num).unwrap_or(0.0);
        let cover = s.get("disposition").and_then(|d| d.get("attached_pic")).and_then(J::num) == Some(1.0);
        match s.get("codec_type").and_then(J::str) {
            Some("video") if !m.picture && !cover => (m.picture, m.w, m.h) = (true, n("width") as u32, n("height") as u32),
            Some("audio") => m.sound = true,
            _ => {}
        }
    }
    m.len = j.get("format").and_then(|f| f.get("duration")).and_then(J::str).and_then(|d| d.parse().ok()).unwrap_or(0.0);
    if m.image {
        (m.len, m.sound) = (5.0, false);
    }
    ((m.picture || m.sound) && m.len > 0.0).then_some(m)
}

// -------------------------------------------------------------------- film

impl Film {
    fn new() -> Film {
        Film { w: 1920, h: 1080, fps: 30, codec: 0, crf: 21, name: t("film").into(), clips: Vec::new(), overs: Vec::new(), titles: Vec::new(), sounds: Vec::new() }
    }

    /// How long clip `i` overlaps the one before.
    fn overlap(&self, i: usize) -> f64 {
        if i == 0 || i >= self.clips.len() || self.clips[i].join == 0 {
            return 0.0;
        }
        self.clips[i].join_len.min(self.clips[i].dur() - 0.05).min(self.clips[i - 1].dur() - 0.05).max(0.0)
    }

    fn start(&self, i: usize) -> f64 {
        (0..i).map(|k| self.clips[k].dur()).sum::<f64>() - (1..=i).map(|k| self.overlap(k)).sum::<f64>()
    }

    fn len(&self) -> f64 {
        match self.clips.len() {
            0 => 0.0,
            n => self.start(n - 1) + self.clips[n - 1].dur(),
        }
    }

    fn clip_at(&self, at: f64) -> Option<usize> {
        (0..self.clips.len()).rev().find(|&i| at >= self.start(i))
    }

    /// Glitter's project file.
    fn to_json(&self) -> String {
        let n = |v: f64| J::Num((v * 1000.0).round() / 1000.0);
        let path = |p: &Path| J::s(p.to_string_lossy());
        let clips = self.clips.iter().map(|c| {
            J::obj_from([
                ("src", path(&c.src)),
                ("name", J::s(name_of(&c.src))),
                ("in", n(c.from)),
                ("out", n(c.to)),
                ("speed", n(c.speed)),
                ("vol", n(c.vol)),
                ("mute", J::Bool(c.mute)),
                ("filter", J::s(FILTERS[c.filter].0)),
                ("bright", n(c.bright)),
                ("contrast", n(c.contrast)),
                ("sat", n(c.sat)),
                ("rot", n(c.rot as f64)),
                ("flipH", J::Bool(c.flip_h)),
                ("flipV", J::Bool(c.flip_v)),
                ("crop", J::obj_from([("x", n(c.crop[0])), ("y", n(c.crop[1])), ("w", n(c.crop[2])), ("h", n(c.crop[3]))])),
                ("fadeIn", n(c.fade_in)),
                ("fadeOut", n(c.fade_out)),
                ("trans", if c.join == 0 { J::Null } else { J::obj_from([("type", J::s(JOINS[c.join].0)), ("dur", n(c.join_len))]) }),
                ("isImg", J::Bool(c.image)),
                ("hasA", J::Bool(c.sound)),
                ("srcDur", n(c.len)),
                ("sw", n(c.w as f64)),
                ("sh", n(c.h as f64)),
            ])
        });
        let overs = self.overs.iter().map(|a| {
            J::obj_from([
                ("src", path(&a.src)),
                ("start", n(a.start)),
                ("in", n(a.from)),
                ("dur", n(a.dur)),
                ("x", n(a.x)),
                ("y", n(a.y)),
                ("size", n(a.size)),
                ("opacity", n(a.opacity)),
                ("key", J::s(KEYS[a.key].0)),
                ("vol", n(a.vol)),
                ("mute", J::Bool(a.mute)),
                ("fadeIn", n(a.fade_in)),
                ("fadeOut", n(a.fade_out)),
                ("isImg", J::Bool(a.image)),
                ("hasA", J::Bool(a.sound)),
                ("srcDur", n(a.len)),
                ("sw", n(a.w as f64)),
                ("sh", n(a.h as f64)),
            ])
        });
        let titles = self.titles.iter().map(|x| {
            J::obj_from([
                ("text", J::s(x.text.clone())),
                ("start", n(x.start)),
                ("dur", n(x.dur)),
                ("x", n(x.x)),
                ("y", n(x.y)),
                ("size", n(x.size)),
                ("color", J::s(x.ink.clone())),
                ("box", J::Bool(x.plate)),
            ])
        });
        let sounds = self.sounds.iter().map(|a| {
            J::obj_from([
                ("src", path(&a.src)),
                ("name", J::s(name_of(&a.src))),
                ("start", n(a.start)),
                ("in", n(a.from)),
                ("dur", n(a.dur)),
                ("vol", n(a.vol)),
                ("fadeIn", n(a.fade_in)),
                ("fadeOut", n(a.fade_out)),
                ("lane", n(a.lane as f64)),
                ("srcDur", n(a.len)),
            ])
        });
        J::obj_from([
            ("w", n(self.w as f64)),
            ("h", n(self.h as f64)),
            ("fps", n(self.fps as f64)),
            ("codec", J::s(CODECS[self.codec].0)),
            ("crf", n(self.crf as f64)),
            ("name", J::s(self.name.clone())),
            ("video", J::Arr(clips.collect())),
            ("over", J::Arr(overs.collect())),
            ("text", J::Arr(titles.collect())),
            ("audio", J::Arr(sounds.collect())),
        ])
        .to_json()
    }

    fn from_json(text: &str) -> Option<Film> {
        let j = json::parse(text)?;
        let n = |j: &J, k: &str, d: f64| j.get(k).and_then(J::num).filter(|v| v.is_finite()).unwrap_or(d);
        let b = |j: &J, k: &str| j.get(k).and_then(J::bool).unwrap_or(false);
        let st = |j: &J, k: &str| j.get(k).and_then(J::str).unwrap_or("").to_string();
        let list = |k: &str| j.get(k).and_then(J::arr).cloned();
        let clips = list("video")?;
        let clips = clips.iter().map(|c| {
            let crop = c.get("crop").cloned().unwrap_or(J::Null);
            let join = c.get("trans").cloned().unwrap_or(J::Null);
            Clip {
                src: st(c, "src").into(),
                from: n(c, "in", 0.0).max(0.0),
                to: n(c, "out", 1.0),
                speed: n(c, "speed", 1.0).clamp(0.1, 10.0),
                vol: n(c, "vol", 1.0).clamp(0.0, 4.0),
                mute: b(c, "mute"),
                filter: FILTERS.iter().position(|f| f.0 == st(c, "filter")).unwrap_or(0),
                bright: n(c, "bright", 0.0),
                contrast: n(c, "contrast", 1.0),
                sat: n(c, "sat", 1.0),
                rot: n(c, "rot", 0.0).max(0.0) as u32 / 90 * 90 % 360,
                flip_h: b(c, "flipH"),
                flip_v: b(c, "flipV"),
                crop: [n(&crop, "x", 0.0), n(&crop, "y", 0.0), n(&crop, "w", 1.0), n(&crop, "h", 1.0)],
                fade_in: n(c, "fadeIn", 0.0),
                fade_out: n(c, "fadeOut", 0.0),
                join: JOINS.iter().position(|x| x.0 == st(&join, "type")).unwrap_or(0),
                join_len: n(&join, "dur", 0.5),
                image: b(c, "isImg"),
                sound: b(c, "hasA"),
                len: n(c, "srcDur", 3600.0),
                w: n(c, "sw", 0.0) as u32,
                h: n(c, "sh", 0.0) as u32,
            }
        });
        let overs = list("over").unwrap_or_default();
        let overs = overs.iter().map(|a| Over {
            src: st(a, "src").into(),
            start: n(a, "start", 0.0).max(0.0),
            from: n(a, "in", 0.0).max(0.0),
            dur: n(a, "dur", 1.0).max(0.1),
            x: n(a, "x", 0.95).clamp(0.0, 1.0),
            y: n(a, "y", 0.95).clamp(0.0, 1.0),
            size: n(a, "size", 0.35).clamp(0.05, 1.0),
            opacity: n(a, "opacity", 1.0).clamp(0.0, 1.0),
            key: KEYS.iter().position(|k| k.0 == st(a, "key")).unwrap_or(0),
            vol: n(a, "vol", 1.0).clamp(0.0, 4.0),
            mute: b(a, "mute"),
            fade_in: n(a, "fadeIn", 0.0),
            fade_out: n(a, "fadeOut", 0.0),
            image: b(a, "isImg"),
            sound: b(a, "hasA"),
            len: n(a, "srcDur", 3600.0),
            w: n(a, "sw", 16.0) as u32,
            h: n(a, "sh", 9.0) as u32,
        });
        let titles = list("text").unwrap_or_default();
        let titles = titles.iter().map(|x| Title {
            text: st(x, "text"),
            start: n(x, "start", 0.0),
            dur: n(x, "dur", 3.0),
            x: n(x, "x", 0.5),
            y: n(x, "y", 0.8),
            size: n(x, "size", 0.07),
            ink: Color::from_hex(&st(x, "color")).unwrap_or(Color::WHITE).to_hex(),
            plate: b(x, "box"),
        });
        let sounds = list("audio").unwrap_or_default();
        let sounds = sounds.iter().map(|a| Sound {
            src: st(a, "src").into(),
            start: n(a, "start", 0.0),
            from: n(a, "in", 0.0),
            dur: n(a, "dur", 1.0),
            vol: n(a, "vol", 1.0),
            fade_in: n(a, "fadeIn", 0.0),
            fade_out: n(a, "fadeOut", 0.0),
            lane: (n(a, "lane", 0.0).max(0.0) as usize).min(2),
            len: n(a, "srcDur", 3600.0),
        });
        Some(Film {
            w: (n(&j, "w", 1920.0).clamp(16.0, 8192.0) as u32) / 2 * 2,
            h: (n(&j, "h", 1080.0).clamp(16.0, 8192.0) as u32) / 2 * 2,
            fps: n(&j, "fps", 30.0).clamp(1.0, 240.0) as u32,
            codec: CODECS.iter().position(|c| c.0 == st(&j, "codec")).unwrap_or(0),
            crf: n(&j, "crf", 21.0).clamp(0.0, 51.0) as u32,
            name: Some(st(&j, "name")).filter(|s| !s.is_empty()).unwrap_or_else(|| t("film").into()),
            clips: clips.collect(),
            overs: overs.collect(),
            titles: titles.collect(),
            sounds: sounds.collect(),
        })
    }

    /// The rest of the film from `at` on, as a film of its own.
    fn tail(&self, at: f64) -> Film {
        let mut f = self.clone();
        let Some(i) = self.clip_at(at) else { return f };
        let into = (at - self.start(i)).clamp(0.0, (self.clips[i].dur() - 0.05).max(0.0));
        f.clips.drain(..i);
        let c = &mut f.clips[0];
        c.from += into * c.speed;
        (c.join, c.fade_in) = (0, if into > 0.0 { 0.0 } else { c.fade_in });
        // (start, place in the file, length, fade in) of what began before.
        let cut = |start: &mut f64, from: &mut f64, dur: &mut f64, fade: &mut f64| {
            *start -= at;
            if *start < 0.0 {
                (*from, *dur, *fade) = (*from - *start, *dur + *start, 0.0);
                *start = 0.0;
            }
            *dur > 0.05
        };
        f.overs.retain_mut(|x| cut(&mut x.start, &mut x.from, &mut x.dur, &mut x.fade_in));
        f.sounds.retain_mut(|x| cut(&mut x.start, &mut x.from, &mut x.dur, &mut x.fade_in));
        f.titles.retain_mut(|x| cut(&mut x.start, &mut 0.0, &mut x.dur, &mut 0.0));
        f
    }

    /// ffmpeg's inputs and filter graph, ending in `[vout]` (and `[aout]`
    /// for a whole film). `at`: only the picture at that moment.
    fn graph(&self, w: u32, h: u32, at: Option<f64>, dir: &Path) -> (Vec<String>, String) {
        let mut ins: Vec<String> = Vec::new();
        let mut fc: Vec<String> = Vec::new();
        let picked = at.and_then(|a| self.clip_at(a));
        let shift = picked.map_or(0.0, |i| self.start(i));
        let mut durs = Vec::new();
        let used: Vec<Clip> = match (at, picked) {
            (Some(a), Some(i)) => {
                let mut c = self.clips[i].clone();
                c.from += (a - shift).clamp(0.0, (c.dur() - 0.05).max(0.0)) * c.speed;
                c.to = c.from + 0.5 * c.speed;
                (c.join, c.fade_in, c.fade_out) = (0, 0.0, 0.0);
                vec![c]
            }
            _ => self.clips.clone(),
        };
        for (i, c) in used.iter().enumerate() {
            let d = c.dur();
            let mut ch: Vec<String> = Vec::new();
            if c.image {
                ins.extend(["-loop".into(), "1".into(), "-t".into(), format!("{:.3}", d + 0.1)]);
                ch.push(format!("trim=duration={d:.4}"));
            } else {
                // Reading starts near the first picture needed.
                ins.extend(["-ss".into(), format!("{:.3}", c.from)]);
                ch.push(format!("trim=end={:.4}", c.to - c.from));
            }
            ins.extend(["-i".into(), c.src.to_string_lossy().into_owned()]);
            ch.push(format!("setpts=(PTS-STARTPTS)/{:.4}", c.speed));
            let [x, y, cw, chh] = c.crop;
            if cw < 0.999 || chh < 0.999 {
                let (cw, chh) = (cw.clamp(0.05, 1.0), chh.clamp(0.05, 1.0));
                let (x, y) = (x.clamp(0.0, 1.0 - cw), y.clamp(0.0, 1.0 - chh));
                ch.push(format!("crop=trunc(iw*{cw:.5}/2)*2:trunc(ih*{chh:.5}/2)*2:trunc(iw*{x:.5}/2)*2:trunc(ih*{y:.5}/2)*2"));
            }
            match c.rot {
                90 => ch.push("transpose=1".into()),
                180 => ch.push("hflip,vflip".into()),
                270 => ch.push("transpose=2".into()),
                _ => {}
            }
            if c.flip_h {
                ch.push("hflip".into());
            }
            if c.flip_v {
                ch.push("vflip".into());
            }
            if c.bright.abs() > 0.005 || (c.contrast - 1.0).abs() > 0.005 || (c.sat - 1.0).abs() > 0.005 {
                ch.push(format!("eq=brightness={:.3}:contrast={:.3}:saturation={:.3}", c.bright, c.contrast, c.sat));
            }
            if c.filter > 0 {
                ch.push(FILTERS[c.filter].2.into());
            }
            ch.push(format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black,setsar=1,fps={},format=yuv420p,settb=AVTB", self.fps));
            let (fi, fo) = (c.fade_in.min(d), c.fade_out.min(d));
            if fi > 0.0 {
                ch.push(format!("fade=t=in:st=0:d={fi:.3}"));
            }
            if fo > 0.0 {
                ch.push(format!("fade=t=out:st={:.3}:d={fo:.3}", d - fo));
            }
            fc.push(format!("[{i}:v]{}[v{i}]", ch.join(",")));
            if at.is_none() {
                if c.sound && !c.image {
                    let mut ac = vec![format!("atrim=end={:.4}", c.to - c.from), "asetpts=PTS-STARTPTS".into()];
                    let mut sp = c.speed;
                    while sp > 2.0 {
                        ac.push("atempo=2.0".into());
                        sp /= 2.0;
                    }
                    while sp < 0.5 {
                        ac.push("atempo=0.5".into());
                        sp /= 0.5;
                    }
                    if (sp - 1.0).abs() > 0.01 {
                        ac.push(format!("atempo={sp:.4}"));
                    }
                    ac.push(format!("volume={:.3},aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo", if c.mute { 0.0 } else { c.vol }));
                    if fi > 0.0 {
                        ac.push(format!("afade=t=in:st=0:d={fi:.3}"));
                    }
                    if fo > 0.0 {
                        ac.push(format!("afade=t=out:st={:.3}:d={fo:.3}", d - fo));
                    }
                    ac.push(format!("apad=whole_dur={d:.4},atrim=0:{d:.4}"));
                    fc.push(format!("[{i}:a]{}[a{i}]", ac.join(",")));
                } else {
                    fc.push(format!("anullsrc=r=48000:cl=stereo,atrim=0:{d:.4},asetpts=PTS-STARTPTS[a{i}]"));
                }
            }
            durs.push(d);
        }

        let (mut v, mut a) = ("[v0]".to_string(), "[a0]".to_string());
        let mut total = durs.first().copied().unwrap_or(0.0);
        for k in 1..durs.len() {
            let td = self.overlap(k);
            if td > 0.05 {
                fc.push(format!("{v}[v{k}]xfade=transition={}:duration={td:.3}:offset={:.3}[xv{k}]", JOINS[used[k].join].0, total - td));
                fc.push(format!("{a}[a{k}]acrossfade=d={td:.3}[xa{k}]"));
                total += durs[k] - td;
            } else {
                fc.push(format!("{v}[v{k}]concat=n=2:v=1:a=0,settb=AVTB[xv{k}]"));
                fc.push(format!("{a}[a{k}]concat=n=2:v=0:a=1[xa{k}]"));
                total += durs[k];
            }
            (v, a) = (format!("[xv{k}]"), format!("[xa{k}]"));
        }

        // Laid over: each one its own input, moved to its time.
        let mut idx = used.len();
        let mut heard = Vec::new();
        for (j, o) in self.overs.iter().enumerate().filter(|(_, o)| o.src.exists()) {
            let (skip, d, when) = match at {
                Some(a) if a < o.start || a >= o.start + o.dur => continue,
                Some(a) => (a - o.start, 0.5, 0.0),
                None => (0.0, o.dur, o.start),
            };
            if o.image {
                ins.extend(["-loop".into(), "1".into(), "-t".into(), format!("{:.3}", d + 0.1)]);
            } else {
                ins.extend(["-ss".into(), format!("{:.3}", o.from + skip)]);
            }
            ins.extend(["-i".into(), o.src.to_string_lossy().into_owned()]);
            let ow = ((o.size * w as f64) as u32 / 2 * 2).max(2);
            let mut ch = format!("[{idx}:v]trim=duration={d:.4},setpts=PTS-STARTPTS,scale={ow}:-2,setsar=1,fps={}", self.fps);
            if o.key > 0 {
                ch.push_str(&format!(",chromakey={}:0.16:0.07,despill=type={}", KEYS[o.key].0, if o.key == 1 { "green" } else { "blue" }));
            }
            ch.push_str(",format=yuva420p");
            if o.opacity < 0.995 {
                ch.push_str(&format!(",colorchannelmixer=aa={:.3}", o.opacity));
            }
            if at.is_none() {
                let (fi, fo) = (o.fade_in.min(d), o.fade_out.min(d));
                if fi > 0.0 {
                    ch.push_str(&format!(",fade=t=in:st=0:d={fi:.3}:alpha=1"));
                }
                if fo > 0.0 {
                    ch.push_str(&format!(",fade=t=out:st={:.3}:d={fo:.3}:alpha=1", d - fo));
                }
            }
            fc.push(format!("{ch},setpts=PTS+{when:.4}/TB[o{j}]"));
            fc.push(format!("{v}[o{j}]overlay=x=(W-w)*{:.4}:y=(H-h)*{:.4}:eof_action=pass:enable='between(t,{when:.3},{:.3})',format=yuv420p[ov{j}]", o.x, o.y, when + d));
            v = format!("[ov{j}]");
            if at.is_none() && o.sound && !o.image && !o.mute {
                heard.push((idx, o.dur, o.vol, o.fade_in, o.fade_out, o.start));
            }
            idx += 1;
        }

        for (j, x) in self.titles.iter().enumerate().filter(|(_, x)| !x.text.trim().is_empty()) {
            let when = match at {
                Some(a) if a < x.start || a > x.start + x.dur => continue,
                Some(_) => "1".to_string(),
                None => format!("between(t,{:.3},{:.3})", x.start, x.start + x.dur),
            };
            // The text through a file: nothing in it is taken for a filter.
            let file = dir.join(format!("t{j}.txt"));
            let _ = std::fs::write(&file, &x.text);
            let size = ((x.size * h as f64) as u32).max(8);
            let plate = if x.plate { format!(":box=1:boxcolor=black@0.55:boxborderw={}", (size / 4).max(6)) } else { String::new() };
            fc.push(format!(
                "{v}drawtext=textfile='{}':expansion=none:fontsize={size}:fontcolor=0x{}:x=(w-tw)*{:.4}:y=(h-th)*{:.4}{plate}:shadowcolor=black@0.6:shadowx=2:shadowy=2:enable='{when}'[tv{j}]",
                file.display(),
                x.ink.trim_start_matches('#'),
                x.x,
                x.y
            ));
            v = format!("[tv{j}]");
        }
        fc.push(format!("{v}null[vout]"));

        if at.is_none() {
            let mut mix = vec![a];
            for s in self.sounds.iter().filter(|s| s.src.exists()) {
                ins.extend(["-ss".into(), format!("{:.3}", s.from), "-i".into(), s.src.to_string_lossy().into_owned()]);
                heard.push((idx, s.dur, s.vol, s.fade_in, s.fade_out, s.start));
                idx += 1;
            }
            for (k, (idx, dur, vol, fade_in, fade_out, start)) in heard.into_iter().enumerate() {
                let d = dur.max(0.05);
                let mut ac = vec![format!("atrim=end={d:.4},asetpts=PTS-STARTPTS,aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo,volume={vol:.3}")];
                if fade_in > 0.0 {
                    ac.push(format!("afade=t=in:st=0:d={:.3}", fade_in.min(d)));
                }
                if fade_out > 0.0 {
                    let f = fade_out.min(d);
                    ac.push(format!("afade=t=out:st={:.3}:d={f:.3}", d - f));
                }
                let ms = (start.max(0.0) * 1000.0) as u64;
                ac.push(format!("adelay={ms}|{ms}"));
                fc.push(format!("[{idx}:a]{}[ea{k}]", ac.join(",")));
                mix.push(format!("[ea{k}]"));
            }
            if mix.len() > 1 {
                fc.push(format!("{}amix=inputs={}:duration=first:normalize=0:dropout_transition=0[aout]", mix.concat(), mix.len()));
            } else {
                fc.push(format!("{}anull[aout]", mix[0]));
            }
        }
        (ins, fc.join(";"))
    }

    fn ext(&self) -> &'static str {
        match CODECS[self.codec].0 {
            "vp9" => "webm",
            "av1" => "mkv",
            _ => "mp4",
        }
    }

    /// The whole film into `out`; `quick`: half the size, fast. `by`: the
    /// graphics card makes H.264 and H.265 much faster.
    fn render(&self, out: &Path, quick: bool, dir: &Path, by: Encoder) -> Command {
        let (w, h) = if quick { (self.w / 4 * 2, self.h / 4 * 2) } else { (self.w, self.h) };
        let (ins, mut fc) = self.graph(w, h, None, dir);
        let mut c = Command::new("ffmpeg");
        c.args(["-hide_banner", "-loglevel", "error", "-y", "-nostdin", "-progress", "pipe:1", "-nostats"]);
        let codec = CODECS[self.codec].0;
        let card = (by != Encoder::Cpu && !quick && self.codec < 2).then(|| by.args(codec == "h265"));
        if let Some((pre, filter, _)) = &card {
            c.args(pre);
            fc = fc.replace("null[vout]", &format!("{filter}[vout]"));
        }
        c.args(ins);
        c.args(["-filter_complex", &fc, "-map", "[vout]", "-map", "[aout]"]);
        let crf = |plus: u32| (self.crf + plus).to_string();
        match (quick, codec) {
            _ if card.is_some() => {
                let (_, _, codec_args) = card.unwrap();
                c.args(codec_args).args(by.quality(self.crf + 1)).args(["-c:a", "aac", "-b:a", "192k"]);
                if codec == "h265" {
                    c.args(["-tag:v", "hvc1"]);
                }
                &mut c
            }
            (true, _) => c.args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "30", "-c:a", "aac", "-b:a", "96k"]),
            (_, "h265") => c.args(["-c:v", "libx265", "-preset", "medium", "-crf", &crf(0), "-tag:v", "hvc1", "-c:a", "aac", "-b:a", "192k"]),
            (_, "av1") => c.args(["-c:v", "libsvtav1", "-crf", &crf(10), "-preset", "8", "-c:a", "libopus", "-b:a", "160k"]),
            (_, "vp9") => c.args(["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", &crf(8), "-row-mt", "1", "-c:a", "libopus", "-b:a", "160k"]),
            _ => c.args(["-c:v", "libx264", "-preset", "medium", "-crf", &crf(0), "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k"]),
        };
        if out.extension().is_some_and(|x| x == "mp4") {
            c.args(["-movflags", "+faststart"]);
        }
        c.args(["-t", &format!("{:.3}", self.len())]).arg(out);
        c
    }

    /// The picture at `at`, `w` pixels wide.
    fn frame(&self, at: f64, w: u32, dir: &Path) -> Option<Image> {
        let w = w.max(32) / 2 * 2;
        let h = ((w as f64 * self.h as f64 / self.w as f64) as u32).max(2) / 2 * 2;
        let (ins, fc) = self.graph(w, h, Some(at), dir);
        raw(Command::new("ffmpeg").args(["-v", "error", "-nostdin"]).args(ins).args(["-filter_complex", &fc, "-map", "[vout]"]), w, h)
    }
}

/// One picture from ffmpeg, as plain pixels.
fn raw(c: &mut Command, w: u32, h: u32) -> Option<Image> {
    let out = c.args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    (out.stdout.len() == (w * h * 4) as usize).then_some(Image { width: w, height: h, rgba: out.stdout })
}

/// The film playing in the window: one ffmpeg makes pictures (to us, shown by
/// the clock) and sound (straight to `pw-cat`).
struct Playing {
    ffmpeg: std::process::Child,
    sound: Option<std::process::Child>,
    from: f64,
    /// The picture to be shown now, and its time.
    now: Arc<Mutex<Option<(Image, f64)>>>,
    over: Arc<AtomicBool>,
}

impl Playing {
    fn start(film: &Film, at: f64, w: u32, dir: &Path) -> std::io::Result<Playing> {
        use std::io::Read;
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
        }
        let mut film = film.tail(at);
        film.fps = film.fps.min(30);
        let fps = film.fps;
        let w = w.clamp(64, 960) / 2 * 2;
        let h = ((w as f64 * film.h as f64 / film.w as f64) as u32).max(2) / 2 * 2;
        let (ins, fc) = film.graph(w, h, None, dir);
        // Tests make no sound.
        let mut sound = if cfg!(test) {
            None
        } else {
            Command::new("pw-cat").args(["-p", "-a", "--format", "s16", "--channels", "2", "--rate", "48000", "--latency", "40ms", "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()
        };
        let pipe = sound.as_mut().and_then(|s| s.stdin.take());
        let mut c = Command::new("ffmpeg");
        c.args(["-v", "error", "-nostdin", "-y"]).args(ins).args(["-filter_complex", &fc]);
        let len = format!("{:.3}", film.len());
        c.args(["-map", "[vout]", "-t", &len, "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1", "-map", "[aout]", "-t", &len, "-f", "s16le", "-ar", "48000", "-ac", "2"]);
        match &pipe {
            Some(p) => {
                let fd = p.as_raw_fd();
                c.arg(format!("pipe:{fd}"));
                // SAFETY: a plain fcntl; the descriptor stays open in ffmpeg.
                unsafe {
                    c.pre_exec(move || {
                        fcntl(fd, 2, 0);
                        Ok(())
                    });
                }
            }
            None => drop(c.arg("/dev/null")),
        }
        let mut ffmpeg = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        drop(pipe);
        let mut out = ffmpeg.stdout.take().unwrap();
        let now = Arc::new(Mutex::new(None));
        let over = Arc::new(AtomicBool::new(false));
        // A few pictures ready, so that a slow one is not seen.
        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(8);
        std::thread::spawn(move || loop {
            let mut px = vec![0u8; (w * h * 4) as usize];
            if out.read_exact(&mut px).is_err() || tx.send(px).is_err() {
                break;
            }
        });
        let (show, end) = (now.clone(), over.clone());
        std::thread::spawn(move || {
            let mut began: Option<Instant> = None;
            for (n, rgba) in rx.iter().enumerate() {
                let time = n as f64 / fps as f64;
                let due = *began.get_or_insert_with(Instant::now) + Duration::from_secs_f64(time);
                match due.checked_duration_since(Instant::now()) {
                    Some(d) => std::thread::sleep(d),
                    // Too slow for this computer: the sound waits as well.
                    None if due.elapsed() > Duration::from_millis(80) => began = began.map(|b| b + due.elapsed()),
                    None => {}
                }
                *show.lock().unwrap() = Some((Image { width: w, height: h, rgba }, at + time));
            }
            end.store(true, Ordering::Relaxed);
        });
        Ok(Playing { ffmpeg, sound, from: at, now, over })
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        for c in [Some(&mut self.ffmpeg), self.sound.as_mut()].into_iter().flatten() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Loudness of a file's sound, this many a second.
const WAVE: usize = 25;

fn waveform(p: &Path) -> Vec<u8> {
    use std::io::Read;
    let c = Command::new("nice").args(["ffmpeg", "-v", "error", "-nostdin", "-i"]).arg(p).args(["-vn", "-ac", "1", "-ar", "4000", "-f", "s8", "-"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let Ok(mut c) = c else { return Vec::new() };
    let mut out = Vec::new();
    let mut buf = [0u8; 4000 / WAVE];
    let mut pipe = std::io::BufReader::new(c.stdout.take().unwrap());
    while pipe.read_exact(&mut buf).is_ok() {
        out.push(buf.iter().map(|b| (*b as i8).unsigned_abs()).max().unwrap_or(0));
    }
    let _ = c.wait();
    // A quiet recording is drawn as tall as a loud one.
    let top = out.iter().max().copied().unwrap_or(0).max(8) as u32;
    out.iter_mut().for_each(|v| *v = (*v as u32 * 127 / top) as u8);
    out
}

const THUMB: (u32, u32) = (128, 72);

fn thumbnail(p: &Path, image: bool) -> Option<Image> {
    let (w, h) = THUMB;
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin"]);
    if !image {
        c.args(["-ss", "0.5"]);
    }
    raw(c.arg("-i").arg(p).args(["-vf", &format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")]), w, h)
}

// ------------------------------------------------------------------ window

#[derive(Clone, Copy, PartialEq, Debug)]
enum Sel {
    None,
    Clip(usize),
    Over(usize),
    Title(usize),
    Sound(usize),
}

/// A property slider.
#[derive(Clone, Copy, PartialEq, Debug)]
enum P {
    From,
    To,
    Vol,
    Bright,
    Contrast,
    Sat,
    CropW,
    CropH,
    CropX,
    CropY,
    FadeIn,
    FadeOut,
    JoinLen,
    Size,
    Opacity,
    X,
    Y,
    Start,
    Dur,
    Crf,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Undo,
    Redo,
    Import,
    AddTitle,
    Split,
    Copy,
    Delete,
    New,
    Open,
    Save,
    Look,
    Export,
    Tab(usize),
    BinAdd(usize),
    BinSound(usize),
    BinOver(usize),
    Play,
    Snap,
    Card,
    Corner(usize),
    Key(usize),
    /// The picture: what is chosen is moved on it.
    View,
    First,
    Back,
    Forth,
    Last,
    Fit,
    Zoom,
    Earlier,
    Later,
    Speed(usize),
    Mute,
    Filter(usize),
    Rot(usize),
    FlipH,
    FlipV,
    Crop(usize),
    Join(usize),
    Ink(usize),
    Plate,
    Lane(usize),
    Frame(usize),
    Rate(usize),
    Codec(usize),
    Slide(P),
    Ruler,
    Pick(Sel),
    /// Its left or right edge.
    Edge(Sel, bool),
}

enum Drag {
    Slide(P),
    Zoom,
    Marker,
    /// Moving: where in it the pointer is (seconds), it has moved.
    Move(Sel, f64, bool),
    Edge(Sel, bool),
    /// On the picture: pointer and place at the start.
    Place((f32, f32), (f64, f64)),
}

enum Asking {
    Import,
    Open,
    Save,
}

struct Export {
    task: Task,
    out: PathBuf,
    part: PathBuf,
    quick: bool,
    done: f32,
    error: String,
}

pub struct Cut {
    film: Film,
    undo: Vec<Film>,
    redo: Vec<Film>,
    /// The film at the last undo step.
    before: Film,
    bin: Vec<Media>,
    probing: Vec<Receiver<Result<Media, PathBuf>>>,
    thumbs: HashMap<PathBuf, Option<Arc<Image>>>,
    thumbing: Option<Receiver<(PathBuf, Option<Image>)>>,
    sel: Sel,
    marker: f64,
    /// Pixels (logical) per second, and seconds scrolled off the left.
    zoom: f32,
    off: f64,
    /// Zoom follows the film until it is set by hand.
    fit: bool,
    picture: Option<Arc<Image>>,
    framing: Option<Receiver<Option<Image>>>,
    playing: Option<Playing>,
    /// Of the last frame.
    scale: f32,
    /// Where the picture is painted.
    shown: Rect,
    waves: HashMap<PathBuf, Arc<Vec<u8>>>,
    waving: Option<Receiver<(PathBuf, Vec<u8>)>>,
    /// What a moved edge sticks to now.
    stuck: Option<f64>,
    prefs: leafy_core::appset::Mine,
    snap: bool,
    card: bool,
    encoder: Option<Encoder>,
    finding: Option<Receiver<Encoder>>,
    /// Export as soon as it is known what the graphics card can do.
    waits: bool,
    /// The picture is stale since.
    stale: Option<Instant>,
    view_w: u32,
    export: Option<Export>,
    line: Line,
    browse: Option<(Asking, Browse)>,
    note: Option<(String, Instant)>,
    unsaved: Option<Instant>,
    tab: usize,
    tracks: Rect,
    drag: Option<Drag>,
    hits: Hits<Hit>,
    panel: Scroll,
    list: Scroll,
    dir: PathBuf,
}

fn session_file() -> PathBuf {
    leafy_core::paths::data_dir().join("cut.json")
}

fn stamp(s: f64) -> String {
    let s = s.max(0.0);
    format!("{}:{:04.1}", (s / 60.0) as u32, (s % 60.0 * 10.0).floor() / 10.0)
}

impl Cut {
    pub fn new(files: Vec<PathBuf>) -> Cut {
        let read = |p: &Path| std::fs::read_to_string(p).ok().and_then(|t| Film::from_json(&t));
        let project = files.iter().find(|f| ext_in(f, &["json"])).and_then(|f| read(f));
        let film = project.or_else(|| read(&session_file())).unwrap_or_else(Film::new);
        let base = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("leafy-cut-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let prefs = kit::mine();
        let mut c = Cut {
            before: film.clone(),
            film: Film::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            bin: Vec::new(),
            probing: Vec::new(),
            thumbs: HashMap::new(),
            thumbing: None,
            sel: Sel::None,
            marker: 0.0,
            zoom: 40.0,
            off: 0.0,
            fit: true,
            picture: None,
            framing: None,
            playing: None,
            shown: Rect::default(),
            scale: 1.0,
            waves: HashMap::new(),
            waving: None,
            stuck: None,
            snap: prefs.on("cut_snap"),
            card: prefs.on("cut_card"),
            prefs,
            encoder: None,
            finding: None,
            waits: false,
            stale: Some(Instant::now()),
            view_w: 640,
            export: None,
            line: Line::new("", "", glyph::PENCIL),
            browse: None,
            note: None,
            unsaved: None,
            tab: 0,
            tracks: Rect::default(),
            drag: None,
            hits: Hits::new(),
            panel: Scroll::default(),
            list: Scroll::default(),
            dir,
        };
        c.load(film);
        for f in files.into_iter().filter(|f| !ext_in(f, &["json"])) {
            c.import(f);
        }
        c
    }

    fn load(&mut self, film: Film) {
        self.film = film;
        self.before = self.film.clone();
        (self.undo, self.redo) = (Vec::new(), Vec::new());
        let files: Vec<PathBuf> = self.film.clips.iter().map(|c| c.src.clone()).chain(self.film.sounds.iter().map(|s| s.src.clone())).chain(self.film.overs.iter().map(|s| s.src.clone())).collect();
        for f in files {
            self.import(f);
        }
        self.pick(Sel::None);
        (self.marker, self.fit, self.stale) = (0.0, true, Some(Instant::now()));
    }

    fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    fn start_of(&self, sel: Sel) -> f64 {
        match sel {
            Sel::Title(i) => self.film.titles[i].start,
            Sel::Sound(i) => self.film.sounds[i].start,
            Sel::Over(i) => self.film.overs[i].start,
            Sel::Clip(i) => self.film.start(i),
            Sel::None => 0.0,
        }
    }

    fn play(&mut self, on: bool) {
        self.playing = None;
        if !on || self.film.clips.is_empty() {
            self.stale = Some(Instant::now());
            return;
        }
        if let Some(gone) = self.film.clips.iter().find(|c| !c.src.exists()) {
            let name = name_of(&gone.src);
            return self.say(format!("{}{name}", t("Missing file: ")));
        }
        if self.marker > self.film.len() - 0.1 {
            self.marker = 0.0;
        }
        match Playing::start(&self.film, self.marker, self.view_w, &self.dir) {
            Ok(p) => self.playing = Some(p),
            Err(e) => self.say(format!("ffmpeg: {e}")),
        }
    }

    /// `at`, or the edge or marker it nearly touches.
    fn stick(&self, at: f64, but: Sel) -> Option<f64> {
        if !self.snap {
            return None;
        }
        let f = &self.film;
        let mut all = vec![0.0, self.marker, f.len()];
        all.extend((0..f.clips.len()).filter(|i| but != Sel::Clip(*i)).flat_map(|i| [f.start(i), f.start(i) + f.clips[i].dur()]));
        all.extend(f.overs.iter().enumerate().filter(|(i, _)| but != Sel::Over(*i)).flat_map(|(_, x)| [x.start, x.start + x.dur]));
        all.extend(f.titles.iter().enumerate().filter(|(i, _)| but != Sel::Title(*i)).flat_map(|(_, x)| [x.start, x.start + x.dur]));
        all.extend(f.sounds.iter().enumerate().filter(|(i, _)| but != Sel::Sound(*i)).flat_map(|(_, x)| [x.start, x.start + x.dur]));
        all.into_iter().filter(|x| (x - at).abs() < (8.0 / self.zoom) as f64).min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
    }

    /// Where something `dur` long starts when dropped at `start`.
    fn stick_block(&mut self, start: f64, dur: f64, sel: Sel) -> f64 {
        let (a, b) = (self.stick(start, sel), self.stick(start + dur, sel));
        let far = |x: Option<f64>, y: f64| x.map_or(f64::MAX, |x| (x - y).abs());
        self.stuck = if far(a, start) <= far(b, start + dur) { a } else { b };
        if self.stuck.is_none() {
            return start.max(0.0);
        }
        (if self.stuck == a { a.unwrap() } else { b.unwrap() - dur }).max(0.0)
    }

    /// The film changed (not in the middle of a drag).
    fn touch(&mut self) {
        self.playing = None;
        self.stale.get_or_insert_with(Instant::now);
        self.unsaved = Some(Instant::now());
        if self.drag.is_none() && self.before != self.film {
            self.undo.push(std::mem::replace(&mut self.before, self.film.clone()));
            self.redo.clear();
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
        }
        self.marker = self.marker.clamp(0.0, self.film.len().max(0.0));
    }

    fn step_back(&mut self, forth: bool) {
        let (from, to) = if forth { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        if let Some(f) = from.pop() {
            to.push(std::mem::replace(&mut self.film, f.clone()));
            self.before = f;
            self.pick(Sel::None);
            self.stale = Some(Instant::now());
            self.unsaved = self.stale;
        }
    }

    fn import(&mut self, path: PathBuf) {
        if self.bin.iter().any(|m| m.path == path) {
            return;
        }
        self.probing.push(kit::background(move || probe(&path).ok_or(path)));
    }

    /// Select, and put its text in the field.
    fn pick(&mut self, sel: Sel) {
        self.sel = sel;
        let (text, hint) = match sel {
            Sel::Title(i) => (self.film.titles[i].text.clone(), "Text"),
            _ => (self.film.name.clone(), "File name"),
        };
        self.line = Line::new(&text, hint, glyph::PENCIL);
        self.panel.at = 0.0;
        if sel != Sel::None {
            self.tab = 1;
        }
    }

    fn add(&mut self, m: &Media, as_sound: bool) {
        if as_sound || !m.picture {
            // The first lane that is free there.
            let at = self.marker;
            let busy = |l: usize| self.film.sounds.iter().any(|s| s.lane == l && s.start < at + m.len && s.start + s.dur > at);
            let lane = (0..3).find(|l| !busy(*l)).unwrap_or(0);
            self.film.sounds.push(Sound { src: m.path.clone(), start: at, from: 0.0, dur: m.len, vol: 1.0, fade_in: 0.0, fade_out: 0.0, lane, len: m.len });
            self.pick(Sel::Sound(self.film.sounds.len() - 1));
        } else {
            // The first film sets the shape of the whole.
            if self.film.clips.is_empty() && !m.image && m.w > 15 && m.h > 15 {
                (self.film.w, self.film.h) = (m.w / 2 * 2, m.h / 2 * 2);
            }
            self.film.clips.push(Clip {
                src: m.path.clone(),
                from: 0.0,
                to: m.len,
                speed: 1.0,
                vol: 1.0,
                mute: false,
                filter: 0,
                bright: 0.0,
                contrast: 1.0,
                sat: 1.0,
                rot: 0,
                flip_h: false,
                flip_v: false,
                crop: [0.0, 0.0, 1.0, 1.0],
                fade_in: 0.0,
                fade_out: 0.0,
                join: 0,
                join_len: 0.5,
                image: m.image,
                sound: m.sound,
                len: if m.image { 3600.0 } else { m.len },
                w: m.w,
                h: m.h,
            });
            self.pick(Sel::Clip(self.film.clips.len() - 1));
        }
        self.touch();
    }

    fn add_over(&mut self, m: &Media) {
        let dur = if m.image { 5.0 } else { m.len };
        self.film.overs.push(Over {
            src: m.path.clone(),
            start: self.marker,
            from: 0.0,
            dur,
            x: 0.95,
            y: 0.95,
            size: 0.35,
            opacity: 1.0,
            key: 0,
            vol: 1.0,
            mute: false,
            fade_in: 0.0,
            fade_out: 0.0,
            image: m.image,
            sound: m.sound,
            len: if m.image { 3600.0 } else { m.len },
            w: m.w,
            h: m.h,
        });
        self.pick(Sel::Over(self.film.overs.len() - 1));
        self.touch();
    }

    fn split(&mut self) {
        let at = self.marker;
        match self.sel {
            Sel::Over(i) => {
                let x = &mut self.film.overs[i];
                let d = at - x.start;
                if d > 0.05 && d < x.dur - 0.05 {
                    let rest = Over { start: at, from: x.from + d, dur: x.dur - d, fade_in: 0.0, ..x.clone() };
                    (x.dur, x.fade_out) = (d, 0.0);
                    self.film.overs.insert(i + 1, rest);
                    return self.touch();
                }
            }
            Sel::Title(i) => {
                let x = &mut self.film.titles[i];
                let d = at - x.start;
                if d > 0.05 && d < x.dur - 0.05 {
                    let rest = Title { start: at, dur: x.dur - d, ..x.clone() };
                    x.dur = d;
                    self.film.titles.insert(i + 1, rest);
                    return self.touch();
                }
            }
            Sel::Sound(i) => {
                let x = &mut self.film.sounds[i];
                let d = at - x.start;
                if d > 0.05 && d < x.dur - 0.05 {
                    let rest = Sound { start: at, from: x.from + d, dur: x.dur - d, fade_in: 0.0, ..x.clone() };
                    (x.dur, x.fade_out) = (d, 0.0);
                    self.film.sounds.insert(i + 1, rest);
                    return self.touch();
                }
            }
            _ => {
                if let Some(i) = self.film.clip_at(at) {
                    let d = at - self.film.start(i);
                    let c = &mut self.film.clips[i];
                    if d > 0.05 && d < c.dur() - 0.05 {
                        let mid = c.from + d * c.speed;
                        let rest = Clip { from: mid, join: 0, fade_in: 0.0, ..c.clone() };
                        (c.to, c.fade_out) = (mid, 0.0);
                        self.film.clips.insert(i + 1, rest);
                        self.pick(Sel::Clip(i + 1));
                        return self.touch();
                    }
                }
            }
        }
        self.say(t("Put the marker inside a clip"));
    }

    fn delete(&mut self) {
        match self.sel {
            Sel::Clip(i) => drop(self.film.clips.remove(i)),
            Sel::Over(i) => drop(self.film.overs.remove(i)),
            Sel::Title(i) => drop(self.film.titles.remove(i)),
            Sel::Sound(i) => drop(self.film.sounds.remove(i)),
            Sel::None => return,
        }
        self.pick(Sel::None);
        self.touch();
    }

    fn copy(&mut self) {
        match self.sel {
            Sel::Clip(i) => {
                let c = Clip { join: 0, ..self.film.clips[i].clone() };
                self.film.clips.insert(i + 1, c);
                self.pick(Sel::Clip(i + 1));
            }
            Sel::Title(i) => {
                let x = self.film.titles[i].clone();
                self.film.titles.push(Title { start: x.start + x.dur, ..x });
                self.pick(Sel::Title(self.film.titles.len() - 1));
            }
            Sel::Sound(i) => {
                let x = self.film.sounds[i].clone();
                self.film.sounds.push(Sound { start: x.start + x.dur, ..x });
                self.pick(Sel::Sound(self.film.sounds.len() - 1));
            }
            Sel::Over(i) => {
                let x = self.film.overs[i].clone();
                self.film.overs.push(Over { start: x.start + x.dur, ..x });
                self.pick(Sel::Over(self.film.overs.len() - 1));
            }
            Sel::None => {}
        }
        self.touch();
    }

    fn shift(&mut self, by: isize) {
        if let Sel::Clip(i) = self.sel {
            let j = i as isize + by;
            if j >= 0 && (j as usize) < self.film.clips.len() {
                self.film.clips.swap(i, j as usize);
                self.sel = Sel::Clip(j as usize);
                self.touch();
            }
        }
    }

    /// Title, range, unit and decimals of a slider.
    fn range(&self, p: P) -> (&'static str, f64, f64, &'static str, usize) {
        let end = self.film.len();
        let (image, len, crop) = match self.sel {
            Sel::Clip(i) => (self.film.clips[i].image, self.film.clips[i].len, self.film.clips[i].crop),
            Sel::Sound(i) => (false, self.film.sounds[i].len, [0.0; 4]),
            Sel::Over(i) => (self.film.overs[i].image, self.film.overs[i].len, [0.0; 4]),
            _ => (false, 1.0, [0.0; 4]),
        };
        match p {
            P::From => ("Start in the file", 0.0, len.max(0.2), " s", 1),
            P::To if image => ("Shown for", 0.2, 30.0, " s", 1),
            P::To => ("End in the file", 0.1, len.max(0.2), " s", 1),
            P::Vol => ("Loudness", 0.0, 2.0, "", 2),
            P::Bright => ("Brightness", -0.5, 0.5, "", 2),
            P::Contrast => ("Contrast", 0.5, 2.0, "", 2),
            P::Sat => ("Saturation", 0.0, 3.0, "", 2),
            P::CropW => ("Width of the cut", 0.1, 1.0, "", 2),
            P::CropH => ("Height of the cut", 0.1, 1.0, "", 2),
            P::CropX => ("Cut: across", 0.0, (1.0 - crop[2]).max(0.001), "", 2),
            P::CropY => ("Cut: down", 0.0, (1.0 - crop[3]).max(0.001), "", 2),
            P::FadeIn => ("Fade in", 0.0, 5.0, " s", 1),
            P::FadeOut => ("Fade out", 0.0, 5.0, " s", 1),
            P::JoinLen => ("Length of the transition", 0.2, 2.0, " s", 1),
            P::Size if matches!(self.sel, Sel::Over(_)) => ("Size", 0.05, 1.0, "", 2),
            P::Size => ("Size", 0.02, 0.3, "", 2),
            P::Opacity => ("Opacity", 0.0, 1.0, "", 2),
            P::X => ("Place across", 0.0, 1.0, "", 2),
            P::Y => ("Place down", 0.0, 1.0, "", 2),
            P::Start => ("Starts at", 0.0, (end + 5.0).max(10.0), " s", 1),
            P::Dur => ("Length", 0.1, if matches!(self.sel, Sel::Sound(_) | Sel::Over(_)) && !image { len } else { 30.0 }, " s", 1),
            P::Crf => ("Quality (lower is better)", 14.0, 32.0, "", 0),
        }
    }

    fn slot(&mut self, p: P) -> Option<&mut f64> {
        Some(match self.sel {
            Sel::Clip(i) => {
                let c = &mut self.film.clips[i];
                match p {
                    P::From => &mut c.from,
                    P::To => &mut c.to,
                    P::Vol => &mut c.vol,
                    P::Bright => &mut c.bright,
                    P::Contrast => &mut c.contrast,
                    P::Sat => &mut c.sat,
                    P::CropX => &mut c.crop[0],
                    P::CropY => &mut c.crop[1],
                    P::CropW => &mut c.crop[2],
                    P::CropH => &mut c.crop[3],
                    P::FadeIn => &mut c.fade_in,
                    P::FadeOut => &mut c.fade_out,
                    P::JoinLen => &mut c.join_len,
                    _ => return None,
                }
            }
            Sel::Over(i) => {
                let x = &mut self.film.overs[i];
                match p {
                    P::Size => &mut x.size,
                    P::Opacity => &mut x.opacity,
                    P::X => &mut x.x,
                    P::Y => &mut x.y,
                    P::Vol => &mut x.vol,
                    P::FadeIn => &mut x.fade_in,
                    P::FadeOut => &mut x.fade_out,
                    P::Start => &mut x.start,
                    P::From => &mut x.from,
                    P::Dur => &mut x.dur,
                    _ => return None,
                }
            }
            Sel::Title(i) => {
                let x = &mut self.film.titles[i];
                match p {
                    P::Size => &mut x.size,
                    P::X => &mut x.x,
                    P::Y => &mut x.y,
                    P::Start => &mut x.start,
                    P::Dur => &mut x.dur,
                    _ => return None,
                }
            }
            Sel::Sound(i) => {
                let x = &mut self.film.sounds[i];
                match p {
                    P::Vol => &mut x.vol,
                    P::FadeIn => &mut x.fade_in,
                    P::FadeOut => &mut x.fade_out,
                    P::Start => &mut x.start,
                    P::From => &mut x.from,
                    P::Dur => &mut x.dur,
                    _ => return None,
                }
            }
            Sel::None => return None,
        })
    }

    /// Keep what depends on each other in order.
    fn settle(&mut self) {
        match self.sel {
            Sel::Clip(i) => {
                let c = &mut self.film.clips[i];
                c.to = c.to.clamp(0.1, c.len.max(0.1));
                c.from = c.from.clamp(0.0, c.to - 0.1);
                c.crop[0] = c.crop[0].min(1.0 - c.crop[2]).max(0.0);
                c.crop[1] = c.crop[1].min(1.0 - c.crop[3]).max(0.0);
            }
            Sel::Title(i) => {
                let x = &mut self.film.titles[i];
                (x.start, x.dur) = (x.start.max(0.0), x.dur.max(0.1));
            }
            Sel::Over(i) => {
                let x = &mut self.film.overs[i];
                x.from = x.from.clamp(0.0, (x.len - 0.1).max(0.0));
                x.dur = x.dur.clamp(0.1, (x.len - x.from).max(0.1));
                x.start = x.start.max(0.0);
            }
            Sel::Sound(i) => {
                let x = &mut self.film.sounds[i];
                x.from = x.from.clamp(0.0, (x.len - 0.1).max(0.0));
                x.dur = x.dur.clamp(0.1, (x.len - x.from).max(0.1));
                x.start = x.start.max(0.0);
            }
            Sel::None => {}
        }
    }

    fn slide(&mut self, p: P, x: f32) {
        let Some(r) = self.hits.rect(|h| *h == Hit::Slide(p)) else { return };
        let f = ((x - r.x) / r.w).clamp(0.0, 1.0) as f64;
        let (_, lo, hi, _, dec) = self.range(p);
        let k = 10f64.powi(dec as i32);
        let v = ((lo + f * (hi - lo)) * k).round() / k;
        if p == P::Crf {
            self.film.crf = v as u32;
        } else if let Some(s) = self.slot(p) {
            *s = v.min(hi);
        }
        self.settle();
        self.touch();
    }

    fn start_export(&mut self, quick: bool) {
        self.playing = None;
        if self.film.clips.is_empty() {
            return self.say(t("Put a clip on the timeline first"));
        }
        if let Some(gone) = self.film.clips.iter().find(|c| !c.src.exists()) {
            let name = name_of(&gone.src);
            return self.say(format!("{}{name}", t("Missing file: ")));
        }
        if self.card && !quick && self.film.codec < 2 && self.encoder.is_none() {
            self.waits = true;
            return self.say(t("Checking the graphics card…"));
        }
        let ext = self.film.ext();
        let (out, part) = if quick {
            let p = self.dir.join("look.mp4");
            (p.clone(), p)
        } else {
            let folder = leafy_core::paths::home().join("Videos").join(t("Editor"));
            if let Err(e) = std::fs::create_dir_all(&folder) {
                return self.say(e.to_string());
            }
            let name: String = self.film.name.chars().map(|c| if "/\\:*?\"<>|\n".contains(c) { ' ' } else { c }).collect();
            let name = Some(name.trim().trim_start_matches('.')).filter(|n| !n.is_empty()).unwrap_or("film").to_string();
            let out = (1..).map(|n| folder.join(if n == 1 { format!("{name}.{ext}") } else { format!("{name} {n}.{ext}") })).find(|p| !p.exists()).unwrap();
            (out.clone(), folder.join(format!(".{name}.part.{ext}")))
        };
        match Task::start(&mut self.film.render(&part, quick, &self.dir, self.encoder.filter(|_| self.card).unwrap_or(Encoder::Cpu))) {
            Ok(task) => self.export = Some(Export { task, out, part, quick, done: 0.0, error: String::new() }),
            Err(e) => self.say(format!("ffmpeg: {e}")),
        }
    }

    fn stop_export(&mut self) {
        if let Some(e) = self.export.take() {
            let part = e.part.clone();
            drop(e);
            let _ = std::fs::remove_file(part);
            self.say(t("Export stopped"));
        }
    }

    fn ask(&mut self, what: Asking) {
        let home = leafy_core::paths::home();
        let folder = leafy_core::paths::data_dir().join("films");
        let b = match what {
            Asking::Import => {
                let from = self.bin.last().and_then(|m| m.path.parent().map(Path::to_path_buf)).unwrap_or(home.join("Videos"));
                Browse::open("Import a film, picture or sound", &from, [FILMS, PICTURES, SOUNDS].concat())
            }
            Asking::Open => Browse::open("Open a project", &folder, vec!["json"]),
            Asking::Save => {
                let _ = std::fs::create_dir_all(&folder);
                Browse::save("Save the project", &folder, &format!("{}.json", self.film.name))
            }
        };
        self.browse = Some((what, b));
    }

    fn act(&mut self, h: Hit) {
        match h {
            Hit::Import => return self.ask(Asking::Import),
            Hit::Open => return self.ask(Asking::Open),
            Hit::Save => return self.ask(Asking::Save),
            Hit::AddTitle => {
                self.film.titles.push(Title { text: t("Your text").into(), start: self.marker, dur: 3.0, x: 0.5, y: 0.85, size: 0.07, ink: "#ffffff".into(), plate: false });
                self.pick(Sel::Title(self.film.titles.len() - 1));
            }
            Hit::Split => return self.split(),
            Hit::Copy => return self.copy(),
            Hit::Undo => return self.step_back(false),
            Hit::Redo => return self.step_back(true),
            Hit::Delete => return self.delete(),
            Hit::New => {
                // Undo brings the old one back.
                self.film = Film { w: self.film.w, h: self.film.h, fps: self.film.fps, codec: self.film.codec, crf: self.film.crf, ..Film::new() };
                self.pick(Sel::None);
                self.say(t("A new project. Ctrl+Z brings the old one back."));
            }
            Hit::Look if self.export.is_none() => return self.start_export(true),
            Hit::Export => {
                return match &self.export {
                    Some(e) if !e.quick => self.stop_export(),
                    Some(_) => {}
                    None => self.start_export(false),
                }
            }
            Hit::Tab(i) => self.tab = i,
            Hit::BinAdd(i) => {
                let m = self.bin[i].clone();
                self.add(&m, false);
            }
            Hit::BinSound(i) => {
                let m = self.bin[i].clone();
                self.add(&m, true);
            }
            Hit::BinOver(i) => {
                let m = self.bin[i].clone();
                return self.add_over(&m);
            }
            Hit::Play => return self.play(self.playing.is_none()),
            Hit::Snap | Hit::Card => {
                let on = if h == Hit::Snap { &mut self.snap } else { &mut self.card };
                *on = !*on;
                return;
            }
            Hit::Corner(k) => {
                if let Sel::Over(i) = self.sel {
                    let x = &mut self.film.overs[i];
                    let (a, b) = (0.03, 0.97);
                    let size = if x.size > 0.95 { 0.35 } else { x.size };
                    (x.x, x.y, x.size) = [(a, a, size), (b, a, size), (0.5, 0.5, size), (a, b, size), (b, b, size), (0.5, 0.5, 1.0)][k];
                }
            }
            Hit::Key(k) => {
                if let Sel::Over(i) = self.sel {
                    self.film.overs[i].key = k;
                }
            }
            Hit::Mute if matches!(self.sel, Sel::Over(_)) => {
                if let Sel::Over(i) = self.sel {
                    self.film.overs[i].mute = !self.film.overs[i].mute;
                }
            }
            Hit::First => return self.go(0.0),
            Hit::Last => return self.go(self.film.len()),
            Hit::Back => return self.go(self.marker - 1.0 / self.film.fps as f64),
            Hit::Forth => return self.go(self.marker + 1.0 / self.film.fps as f64),
            Hit::Fit => self.fit = true,
            Hit::Earlier => return self.shift(-1),
            Hit::Later => return self.shift(1),
            Hit::Frame(i) => (self.film.w, self.film.h) = (SIZES[i].1, SIZES[i].2),
            Hit::Rate(i) => self.film.fps = RATES[i],
            Hit::Codec(i) => self.film.codec = i,
            Hit::Ink(i) => {
                if let Sel::Title(x) = self.sel {
                    self.film.titles[x].ink = INKS[i].0.into();
                }
            }
            Hit::Plate => {
                if let Sel::Title(x) = self.sel {
                    self.film.titles[x].plate = !self.film.titles[x].plate;
                }
            }
            Hit::Lane(l) => {
                if let Sel::Sound(x) = self.sel {
                    self.film.sounds[x].lane = l;
                }
            }
            _ => {
                let Sel::Clip(i) = self.sel else { return };
                let c = &mut self.film.clips[i];
                match h {
                    Hit::Speed(k) => c.speed = SPEEDS[k],
                    Hit::Mute => c.mute = !c.mute,
                    Hit::Filter(k) => c.filter = k,
                    Hit::Rot(k) => c.rot = k as u32 * 90,
                    Hit::FlipH => c.flip_h = !c.flip_h,
                    Hit::FlipV => c.flip_v = !c.flip_v,
                    Hit::Join(k) => c.join = k,
                    Hit::Crop(k) => {
                        let (want, have) = (CROPS[k].1, c.w as f64 / c.h.max(1) as f64);
                        let (w, h) = if want == 0.0 || have == 0.0 { (1.0, 1.0) } else if have > want { (want / have, 1.0) } else { (1.0, have / want) };
                        c.crop = [(1.0 - w) / 2.0, (1.0 - h) / 2.0, w, h];
                    }
                    _ => {}
                }
            }
        }
        self.touch();
    }

    fn go(&mut self, at: f64) {
        self.playing = None;
        self.marker = at.clamp(0.0, self.film.len());
        self.stale.get_or_insert_with(Instant::now);
    }

    fn time_at(&self, x: f32, s: f32) -> f64 {
        ((x - self.tracks.x) / (self.zoom * s)) as f64 + self.off
    }

    /// Trim or move what is held.
    fn dragged(&mut self, x: f32, y: f32, s: f32) {
        let at = self.time_at(x, s);
        match self.drag {
            Some(Drag::Slide(p)) => self.slide(p, x),
            Some(Drag::Zoom) => {
                if let Some(r) = self.hits.rect(|h| *h == Hit::Zoom) {
                    let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
                    self.zoom = 4.0 * 80f32.powf(f);
                    self.fit = false;
                    // The marker stays in sight.
                    self.off = (self.marker - (self.tracks.w / (self.zoom * s)) as f64 / 2.0).max(0.0);
                }
            }
            Some(Drag::Marker) => self.go(at),
            Some(Drag::Edge(sel, right)) => {
                // Edges stick to the marker and to one another.
                self.stuck = self.stick(at, sel);
                let at = self.stuck.unwrap_or(at);
                match sel {
                    Sel::Clip(i) => {
                        let start = self.film.start(i);
                        let c = &mut self.film.clips[i];
                        if right {
                            c.to = c.from + (at - start) * c.speed;
                        } else {
                            c.from += (at - start) * c.speed;
                        }
                    }
                    Sel::Title(i) => {
                        let x = &mut self.film.titles[i];
                        let end = x.start + x.dur;
                        if right {
                            x.dur = at - x.start;
                        } else {
                            x.start = at.clamp(0.0, end - 0.1);
                            x.dur = end - x.start;
                        }
                    }
                    Sel::Over(i) => {
                        let x = &mut self.film.overs[i];
                        if right {
                            x.dur = at - x.start;
                        } else {
                            // A picture has no beginning to run out of.
                            let back = if x.image { x.start } else { x.from.min(x.start) };
                            let by = (at - x.start).clamp(-back, x.dur - 0.1);
                            (x.start, x.from, x.dur) = (x.start + by, if x.image { 0.0 } else { x.from + by }, x.dur - by);
                        }
                    }
                    Sel::Sound(i) => {
                        let x = &mut self.film.sounds[i];
                        if right {
                            x.dur = at - x.start;
                        } else {
                            let by = (at - x.start).clamp(-x.from.min(x.start), x.dur - 0.1);
                            (x.start, x.from, x.dur) = (x.start + by, x.from + by, x.dur - by);
                        }
                    }
                    Sel::None => {}
                }
                self.settle();
                self.touch();
            }
            Some(Drag::Move(sel, grip, _)) => {
                match sel {
                    // Past the middle of a neighbour: they change places.
                    Sel::Clip(i) => {
                        let mid = |k: usize| self.film.start(k) + self.film.clips[k].dur() / 2.0;
                        let j = if i > 0 && at < mid(i - 1) { i - 1 } else if i + 1 < self.film.clips.len() && at > mid(i + 1) { i + 1 } else { return };
                        self.film.clips.swap(i, j);
                        self.sel = Sel::Clip(j);
                        self.drag = Some(Drag::Move(self.sel, grip, true));
                    }
                    Sel::Title(i) => self.film.titles[i].start = self.stick_block(at - grip, self.film.titles[i].dur, sel),
                    Sel::Over(i) => self.film.overs[i].start = self.stick_block(at - grip, self.film.overs[i].dur, sel),
                    Sel::Sound(i) => {
                        let lane = ((y - self.lane_y(0, s)) / (34.0 * s)).floor().clamp(0.0, 2.0) as usize;
                        self.film.sounds[i].start = self.stick_block(at - grip, self.film.sounds[i].dur, sel);
                        self.film.sounds[i].lane = lane;
                    }
                    Sel::None => {}
                }
                self.touch();
            }
            Some(Drag::Place(from, was)) => {
                let (w, h) = self.over_size();
                let v = self.shown;
                // A place is a share of the room left beside it.
                let to = |d: f32, whole: f32, own: f32, was: f64| if whole - own < 2.0 { was } else { (was + (d / (whole - own)) as f64).clamp(0.0, 1.0) };
                let (nx, ny) = (to(x - from.0, v.w, w, was.0), to(y - from.1, v.h, h, was.1));
                match self.sel {
                    Sel::Over(i) => (self.film.overs[i].x, self.film.overs[i].y) = (nx, ny),
                    Sel::Title(i) => (self.film.titles[i].x, self.film.titles[i].y) = (nx, ny),
                    _ => {}
                }
                self.touch();
            }
            None => {}
        }
    }

    /// Size on the picture of the chosen thing laid over it.
    fn over_size(&self) -> (f32, f32) {
        match self.sel {
            Sel::Over(i) => {
                let o = &self.film.overs[i];
                let w = self.shown.w * o.size as f32;
                (w, w * o.h.max(1) as f32 / o.w.max(1) as f32)
            }
            _ => (0.0, 0.0),
        }
    }

    fn lane_y(&self, lane: usize, s: f32) -> f32 {
        self.tracks.y + (24.0 + 56.0 + 34.0 * 2.0 + 34.0 * lane as f32) * s
    }

    fn paint_bin(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let start = ui.scene.cmds.len();
        if self.bin.is_empty() {
            let text = if self.probing.is_empty() { t("Import films, pictures and music, then put them on the timeline.") } else { t("Reading…") };
            let text = text.to_string();
            crate::video::lines(ui, &text, Rect::new(r.x + 8.0 * s, r.y + 8.0 * s, r.w - 16.0 * s, r.h), 13.0);
        }
        let mut y = r.y - self.list.at;
        for i in 0..self.bin.len() {
            let m = self.bin[i].clone();
            let row = Rect::new(r.x, y, r.w, 84.0 * s);
            ui::pane(ui.scene, ui.theme, row, ui::row_corners(i, self.bin.len(), 20.0 * s, 6.0 * s), ui.theme.card());
            let pic = Rect::new(row.x + 8.0 * s, row.y + 8.0 * s, 64.0 * s, 36.0 * s);
            match self.thumbs.get(&m.path) {
                Some(Some(img)) => drop(ui.scene.push_image(pic, 8.0 * s, img.clone())),
                _ => {
                    ui.scene.push_solid(pic, 8.0 * s, c.container_highest);
                    ui::icon(ui, pic, if m.picture { '\u{e792}' } else { glyph::MUSIC_NOTE }, 18.0, c.on_surface_variant);
                }
            }
            let tx = pic.right() + 10.0 * s;
            let name = ui::fit(ui, &name_of(&m.path), ui::BOLD, 13.0, row.right() - tx - 10.0 * s);
            ui::label(ui, &name, ui::BOLD, 13.0, tx, row.y + 17.0 * s, c.on_surface, r);
            let about = if m.image { format!("{}×{}", m.w, m.h) } else { stamp(m.len) };
            ui::label(ui, &about, ui::REGULAR, 11.0, tx, row.y + 35.0 * s, c.on_surface_variant, r);
            let mut x = row.x + 5.0 * s;
            if m.picture {
                let b = kit::chip(ui, &format!("bin{i}"), x, row.y + 48.0 * s, t("+ Film"), false);
                self.hits.add_in(b, r, Hit::BinAdd(i));
                let b = kit::chip(ui, &format!("bino{i}"), b.right() + 4.0 * s, row.y + 48.0 * s, t("+ On top"), false);
                self.hits.add_in(b, r, Hit::BinOver(i));
                x = b.right() + 4.0 * s;
            }
            if m.sound && m.picture {
                let b = Rect::new(x, row.y + 48.0 * s, 32.0 * s, 32.0 * s);
                ui::icon_button(ui, &format!("bins{i}"), b, glyph::MUSIC_NOTE, false, true);
                self.hits.add_in(b, r, Hit::BinSound(i));
            } else if m.sound {
                let b = kit::chip(ui, &format!("bins{i}"), x, row.y + 48.0 * s, t("+ Sound"), false);
                self.hits.add_in(b, r, Hit::BinSound(i));
            }
            y += 87.0 * s;
        }
        let height = y + self.list.at - r.y;
        ui.scene.clip_from(start, r);
        self.list.fit(r, height);
        self.list.bar(ui);
    }

    fn paint_props(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let start = ui.scene.cmds.len();
        let a = Rect::new(r.x, r.y, r.w - 8.0 * s, r.h);
        let mut y = a.y - self.panel.at;
        let head = |ui: &mut Ui, y: &mut f32, text: &str| {
            let text = ui::fit(ui, text, ui::BOLD, 14.0, a.w);
            ui::label(ui, &text, ui::BOLD, 14.0, a.x, *y + 12.0 * s, c.on_surface, a);
            *y += 32.0 * s;
        };
        let tr = |v: &[&'static str]| v.iter().map(|x| t(x)).collect::<Vec<&str>>();
        let mut hits = std::mem::replace(&mut self.hits, Hits::new());
        let slides = |cut: &mut Cut, ui: &mut Ui, hits: &mut Hits<Hit>, y: &mut f32, list: &[P]| {
            for p in list {
                let (name, lo, hi, unit, dec) = cut.range(*p);
                let v = if *p == P::Crf { cut.film.crf as f64 } else { cut.slot(*p).map_or(0.0, |v| *v) };
                let track = kit::slider(ui, a, *y, t(name), &format!("{v:.dec$}{unit}"), ((v - lo) / (hi - lo)).clamp(0.0, 1.0) as f32);
                hits.add_in(track, r, Hit::Slide(*p));
                *y += 52.0 * s;
            }
        };
        match self.sel {
            Sel::Clip(i) => {
                let k = self.film.clips[i].clone();
                head(ui, &mut y, &name_of(&k.src));
                if self.film.clips.len() > 1 {
                    y = kit::chips(ui, &mut hits, "order", a, y, "", &[t("Earlier"), t("Later")], None, |n| if n == 0 { Hit::Earlier } else { Hit::Later });
                }
                if !k.image {
                    let names: Vec<String> = SPEEDS.iter().map(|v| format!("{v}×")).collect();
                    y = kit::chips(ui, &mut hits, "speed", a, y, t("Speed"), &names.iter().map(String::as_str).collect::<Vec<_>>(), SPEEDS.iter().position(|v| *v == k.speed), Hit::Speed);
                    slides(self, ui, &mut hits, &mut y, &[P::From]);
                }
                slides(self, ui, &mut hits, &mut y, &[P::To]);
                if k.sound {
                    y = kit::chips(ui, &mut hits, "mute", a, y, "", &[t("Mute the clip")], k.mute.then_some(0), |_| Hit::Mute);
                    if !k.mute {
                        slides(self, ui, &mut hits, &mut y, &[P::Vol]);
                    }
                }
                y = kit::chips(ui, &mut hits, "filter", a, y, t("Filter"), &tr(&FILTERS.map(|f| f.1)), Some(k.filter), Hit::Filter);
                slides(self, ui, &mut hits, &mut y, &[P::Bright, P::Contrast, P::Sat]);
                y = kit::chips(ui, &mut hits, "rot", a, y, t("Rotation"), &["0°", "90°", "180°", "270°"], Some(k.rot as usize / 90), Hit::Rot);
                for (n, (text, on, h)) in [(t("Flip horizontally"), k.flip_h, Hit::FlipH), (t("Flip vertically"), k.flip_v, Hit::FlipV)].into_iter().enumerate() {
                    y = kit::chips(ui, &mut hits, &format!("flip{n}"), a, y, "", &[text], on.then_some(0), |_| h) - 8.0 * s;
                }
                y += 8.0 * s;
                y = kit::chips(ui, &mut hits, "crop", a, y, t("Cut the picture to"), &tr(&CROPS.map(|x| x.0)), None, Hit::Crop);
                let mut list = vec![P::CropW, P::CropH];
                if k.crop[2] < 0.999 {
                    list.push(P::CropX);
                }
                if k.crop[3] < 0.999 {
                    list.push(P::CropY);
                }
                list.extend([P::FadeIn, P::FadeOut]);
                slides(self, ui, &mut hits, &mut y, &list);
                if i > 0 {
                    y = kit::chips(ui, &mut hits, "join", a, y, t("Transition from the clip before"), &tr(&JOINS.map(|j| j.1)), Some(k.join), Hit::Join);
                    if k.join > 0 {
                        slides(self, ui, &mut hits, &mut y, &[P::JoinLen]);
                    }
                }
            }
            Sel::Title(i) => {
                let x = self.film.titles[i].clone();
                head(ui, &mut y, t("Caption"));
                self.line.paint(ui, "line", Rect::new(a.x, y, a.w, 44.0 * s));
                y += 58.0 * s;
                slides(self, ui, &mut hits, &mut y, &[P::Size, P::X, P::Y]);
                y = kit::chips(ui, &mut hits, "ink", a, y, t("Colour"), &tr(&INKS.map(|j| j.1)), INKS.iter().position(|j| j.0 == x.ink), Hit::Ink);
                y = kit::chips(ui, &mut hits, "plate", a, y, "", &[t("Dark plate under the text")], x.plate.then_some(0), |_| Hit::Plate);
                slides(self, ui, &mut hits, &mut y, &[P::Start, P::Dur]);
            }
            Sel::Over(i) => {
                let x = self.film.overs[i].clone();
                head(ui, &mut y, &name_of(&x.src));
                y = kit::chips(ui, &mut hits, "corner", a, y, t("Place"), &tr(&["Top left", "Top right", "Middle", "Bottom left", "Bottom right", "Whole picture"]), None, Hit::Corner);
                slides(self, ui, &mut hits, &mut y, &[P::Size, P::X, P::Y, P::Opacity]);
                y = kit::chips(ui, &mut hits, "key", a, y, t("Colour seen through (green screen)"), &tr(&KEYS.map(|k| k.1)), Some(x.key), Hit::Key);
                if x.sound {
                    y = kit::chips(ui, &mut hits, "mute", a, y, "", &[t("Mute the clip")], x.mute.then_some(0), |_| Hit::Mute);
                    if !x.mute {
                        slides(self, ui, &mut hits, &mut y, &[P::Vol]);
                    }
                }
                slides(self, ui, &mut hits, &mut y, &[P::FadeIn, P::FadeOut, P::Start]);
                if !x.image {
                    slides(self, ui, &mut hits, &mut y, &[P::From]);
                }
                slides(self, ui, &mut hits, &mut y, &[P::Dur]);
            }
            Sel::Sound(i) => {
                let x = self.film.sounds[i].clone();
                head(ui, &mut y, &name_of(&x.src));
                slides(self, ui, &mut hits, &mut y, &[P::Vol, P::FadeIn, P::FadeOut, P::Start, P::From, P::Dur]);
                y = kit::chips(ui, &mut hits, "lane", a, y, t("Lane"), &["1", "2", "3"], Some(x.lane), Hit::Lane);
            }
            Sel::None => {
                head(ui, &mut y, t("Project and export"));
                let size = (self.film.w, self.film.h);
                let here = SIZES.iter().position(|x| (x.1, x.2) == size);
                let title = if here.is_none() { format!("{}: {}×{}", t("Resolution"), size.0, size.1) } else { t("Resolution").to_string() };
                y = kit::chips(ui, &mut hits, "size", a, y, &title, &SIZES.map(|x| x.0), here, Hit::Frame);
                let names: Vec<String> = RATES.iter().map(|v| v.to_string()).collect();
                y = kit::chips(ui, &mut hits, "fps", a, y, t("Frames per second"), &names.iter().map(String::as_str).collect::<Vec<_>>(), RATES.iter().position(|v| *v == self.film.fps), Hit::Rate);
                y = kit::chips(ui, &mut hits, "codec", a, y, t("Codec"), &CODECS.map(|x| x.1), Some(self.film.codec), Hit::Codec);
                slides(self, ui, &mut hits, &mut y, &[P::Crf]);
                if self.film.codec < 2 {
                    y = kit::chips(ui, &mut hits, "card", a, y, "", &[t("Export on the graphics card (faster)")], self.card.then_some(0), |_| Hit::Card);
                }
                y = kit::chips(ui, &mut hits, "snap", a, y, "", &[t("Edges stick to one another")], self.snap.then_some(0), |_| Hit::Snap);
                ui::label(ui, t("File name (saved in Videos/Editor)"), ui::REGULAR, 12.0, a.x, y + 8.0 * s, c.on_surface_variant, a);
                y += 22.0 * s;
                self.line.paint(ui, "line", Rect::new(a.x, y, a.w, 44.0 * s));
                y += 58.0 * s;
                y = crate::video::lines(ui, t("Space plays. S splits at the marker, Del removes, T adds a title, arrows move by a frame (with Shift: a second), Ctrl+Z undoes. Drag the edges of a clip to trim it."), Rect::new(a.x, y, a.w, 300.0 * s), 12.0);
            }
        }
        self.hits = hits;
        let height = y + self.panel.at - r.y + 8.0 * s;
        ui.scene.clip_from(start, r);
        self.panel.fit(r, height);
        self.panel.bar(ui);
    }

    /// One block of the timeline, with its edges to pull.
    #[allow(clippy::too_many_arguments)]
    fn block(&mut self, ui: &mut Ui, y: f32, h: f32, start: f64, dur: f64, text: &str, sel: Sel, base: Color, pic: Option<Arc<Image>>, wave: Option<(&Path, f64, f64)>) {
        let s = ui.scale;
        let k = self.zoom * s;
        let tr = self.tracks;
        let r = Rect::new(tr.x + ((start - self.off) as f32) * k, y, (dur as f32 * k - 2.0 * s).max(4.0 * s), h);
        if r.right() < tr.x || r.x > tr.right() {
            return;
        }
        let on = self.sel == sel;
        let c = ui.theme.roles.clone();
        let from = ui.scene.cmds.len();
        if on {
            ui.scene.push_solid(r, 11.0 * s, c.primary);
        }
        let g = if on { 2.0 * s } else { 0.0 };
        let d = Rect::new(r.x + g, r.y + g, (r.w - 2.0 * g).max(1.0), r.h - 2.0 * g);
        ui.scene.push_solid(d, 9.0 * s, base);
        let mut x = d.x + 8.0 * s;
        if let Some(img) = pic.filter(|_| d.w > 60.0 * s) {
            let w = d.h * THUMB.0 as f32 / THUMB.1 as f32;
            let w = w.min(d.w);
            ui.scene.push_image(Rect::new(d.x, d.y, w, d.h), 9.0 * s, img);
            x = d.x + w + 8.0 * s;
        }
        // How loud it is, along its length.
        if let Some((w, from, speed)) = wave.and_then(|(p, f, s)| Some((self.waves.get(p)?.clone(), f, s))) {
            let (a, b) = (x.max(tr.x).max(d.x), d.right().min(tr.right()));
            let (step, tall) = (3.0 * s, (d.h * 0.5).min(18.0 * s));
            let ink = ui.theme.roles.on_primary.with_alpha(0.28);
            let mut at = a;
            while at + 2.0 * s < b {
                let time = |x: f32| ((((x - r.x) / k) as f64 * speed + from) * WAVE as f64) as usize;
                let (i, j) = (time(at).min(w.len()), (time(at + step) + 1).min(w.len()));
                let v = w[i.min(j)..j].iter().max().copied().unwrap_or(0) as f32 / 127.0;
                if v > 0.02 {
                    ui.scene.push_solid(Rect::new(at, d.bottom() - tall * v - 1.0 * s, 2.0 * s, tall * v), s, ink);
                }
                at += step;
            }
        }
        // The name stays in sight while the block runs off the left.
        let x = x.max(tr.x + 6.0 * s);
        let room = d.right() - x - 6.0 * s;
        if room > 20.0 * s {
            let text = ui::fit(ui, text, ui::BOLD, 11.0, room);
            ui::label(ui, &text, ui::BOLD, 11.0, x, d.y + (d.h * 0.5).min(16.0 * s), ui.theme.roles.on_primary, tr);
        }
        ui.scene.clip_from(from, tr);
        self.hits.add_in(r, tr, Hit::Pick(sel));
        let e = (10.0 * s).min(r.w * 0.3);
        self.hits.add_in(Rect::new(r.x, r.y, e, r.h), tr, Hit::Edge(sel, false));
        self.hits.add_in(Rect::new(r.right() - e, r.y, e, r.h), tr, Hit::Edge(sel, true));
    }

    fn paint_timeline(&mut self, ui: &mut Ui, card: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
        // Steps, time, zoom.
        let mut x = card.x + 12.0 * s;
        let y = card.y + 8.0 * s;
        let play = if self.playing.is_some() { glyph::PAUSE } else { glyph::PLAY };
        let has = !self.film.clips.is_empty();
        let some = self.sel != Sel::None;
        let r = Rect::new(x, y, 46.0 * s, 32.0 * s);
        ui::pill_button(ui, "roll", r, None, "", has);
        ui::icon(ui, r, play, 17.0, if has { c.on_primary } else { c.on_surface.with_alpha(0.35) });
        self.hits.add(r, Hit::Play);
        x = r.right() + 8.0 * s;
        let steps = [(glyph::SKIP_BACK, t("To the start"), false, has), ('\u{e138}', t("A frame back"), false, has), ('\u{e13a}', t("A frame on"), false, has), (glyph::SKIP_FORWARD, t("To the end"), false, has)];
        let edits = [('\u{eae0}', t("Split"), false, has), ('\u{e48a}', t("Caption"), false, true), (leafy_apps::icon::COPY, t("Duplicate"), false, some), (leafy_apps::icon::TRASH, t("Delete"), false, some)];
        for (r, hit) in ui::tools(ui, "steps", x, y, 32.0 * s, &steps).into_iter().zip([Hit::First, Hit::Back, Hit::Forth, Hit::Last]) {
            self.hits.add(r, hit);
        }
        x += ui::tools_w(ui, 32.0 * s, 4) + 8.0 * s;
        for (r, (hit, on)) in ui::tools(ui, "edits", x, y, 32.0 * s, &edits).into_iter().zip([(Hit::Split, has), (Hit::AddTitle, true), (Hit::Copy, some), (Hit::Delete, some)]) {
            if on {
                self.hits.add(r, hit);
            }
        }
        x += ui::tools_w(ui, 32.0 * s, 4) + 4.0 * s;
        let time = format!("{} / {}", stamp(self.marker), stamp(self.film.len()));
        let x = ui::label(ui, &time, ui::BOLD, 13.0, x + 8.0 * s, y + 16.0 * s, c.on_surface, card) + 14.0 * s;
        let fw = kit::text_width(ui, t("Fit"), ui::BOLD, 13.0) + 24.0 * s;
        let r = kit::chip(ui, "fit", card.right() - 12.0 * s - fw, y, t("Fit"), self.fit);
        self.hits.add(r, Hit::Fit);
        let zw = (r.x - x - 12.0 * s).min(180.0 * s);
        if zw > 50.0 * s {
            let z = Rect::new(r.x - zw - 10.0 * s, y + 6.0 * s, zw, 20.0 * s);
            leafy_shell::widgets::slider(ui.scene, z, ((self.zoom / 4.0).ln() / 80f32.ln()).clamp(0.0, 1.0), ui.theme, s);
            self.hits.add(z, Hit::Zoom);
        }

        let names_w = if card.w > 700.0 * s { 72.0 * s } else { 30.0 * s };
        self.tracks = Rect::new(card.x + 12.0 * s + names_w, y + 40.0 * s, card.w - 24.0 * s - names_w, (24.0 + 56.0 + 34.0 * 5.0) * s);
        let tr = self.tracks;
        let len = self.film.sounds.iter().map(|x| x.start + x.dur).chain(self.film.titles.iter().map(|x| x.start + x.dur)).chain(self.film.overs.iter().map(|x| x.start + x.dur)).fold(self.film.len(), f64::max);
        if self.fit && self.drag.is_none() {
            self.zoom = ((tr.w / s - 20.0) / len.max(1.0) as f32).clamp(1.0, 320.0);
            self.off = 0.0;
        }
        let span = (tr.w / (self.zoom * s)) as f64;
        self.off = self.off.clamp(0.0, (len + 2.0 - span).max(0.0));

        // Lanes and their names.
        let rows = [("Film", glyph::IMAGES, 24.0, 52.0), ("On top", glyph::COPY, 80.0, 30.0), ("Titles", '\u{e48a}', 114.0, 30.0), ("Sound 1", glyph::MUSIC_NOTE, 148.0, 30.0), ("Sound 2", glyph::MUSIC_NOTE, 182.0, 30.0), ("Sound 3", glyph::MUSIC_NOTE, 216.0, 30.0)];
        for (name, ch, dy, h) in rows {
            let r = Rect::new(tr.x, tr.y + dy * s, tr.w, h * s);
            ui.scene.push_solid(r, 9.0 * s, c.on_surface.with_alpha(0.05));
            if names_w > 50.0 * s {
                ui::label(ui, t(name), ui::REGULAR, 11.0, card.x + 14.0 * s, r.y + r.h * 0.5, c.on_surface_variant, card);
            } else {
                ui::icon(ui, Rect::new(card.x + 10.0 * s, r.y, 22.0 * s, r.h), ch, 15.0, c.on_surface_variant);
            }
        }
        // Ruler: a label at least every 60u.
        self.hits.add(tr, Hit::Ruler);
        let every = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0].into_iter().find(|e| *e as f32 * self.zoom >= 60.0).unwrap_or(3600.0);
        let mut at = (self.off / every).floor() * every;
        while at < self.off + span {
            let x = tr.x + ((at - self.off) as f32) * self.zoom * s;
            if x >= tr.x {
                ui.scene.push_solid(Rect::new(x, tr.y + 14.0 * s, s, 8.0 * s), 0.0, c.on_surface_variant.with_alpha(0.5));
                let text = if every < 1.0 { stamp(at) } else { kit::clock(at) };
                ui::label(ui, &text, ui::REGULAR, 10.0, x + 4.0 * s, tr.y + 9.0 * s, c.on_surface_variant, tr);
            }
            at += every;
        }
        for i in 0..self.film.clips.len() {
            let k = &self.film.clips[i];
            let (d, src) = (k.dur() - self.film.overlap(i + 1), k.src.clone());
            let (from, speed, loud) = (k.from, k.speed, k.sound && !k.mute);
            let mut text = name_of(&src);
            if k.speed != 1.0 {
                text = format!("{}×  {text}", k.speed);
            }
            let pic = self.thumbs.get(&src).cloned().flatten();
            let base = if src.exists() { ui::tint(ui.theme, 0) } else { c.error };
            self.block(ui, tr.y + 24.0 * s, 52.0 * s, self.film.start(i), d, &text, Sel::Clip(i), base, pic, loud.then_some((src.as_path(), from, speed)));
            // Where the pictures blend.
            let o = self.film.overlap(i);
            if o > 0.0 {
                let x = tr.x + ((self.film.start(i) - self.off) as f32) * self.zoom * s;
                let r = Rect::new(x - 8.0 * s, tr.y + 42.0 * s, 16.0 * s, 16.0 * s);
                if r.x > tr.x && r.right() < tr.right() {
                    ui.scene.push_solid(r, 5.0 * s, c.primary);
                    ui::icon(ui, r, glyph::SHUFFLE, 10.0, c.on_primary);
                }
            }
        }
        for i in 0..self.film.overs.len() {
            let x = self.film.overs[i].clone();
            let pic = self.thumbs.get(&x.src).cloned().flatten();
            let wave = (x.sound && !x.mute).then_some((x.src.as_path(), x.from, 1.0));
            self.block(ui, tr.y + 80.0 * s, 30.0 * s, x.start, x.dur, &name_of(&x.src), Sel::Over(i), ui::tint(ui.theme, 2), pic, wave);
        }
        for i in 0..self.film.titles.len() {
            let x = self.film.titles[i].clone();
            self.block(ui, tr.y + 114.0 * s, 30.0 * s, x.start, x.dur, &x.text, Sel::Title(i), ui::tint(ui.theme, 1), None, None);
        }
        for i in 0..self.film.sounds.len() {
            let x = self.film.sounds[i].clone();
            let y = self.lane_y(x.lane, s);
            self.block(ui, y, 30.0 * s, x.start, x.dur, &name_of(&x.src), Sel::Sound(i), ui::tint(ui.theme, 3), None, Some((x.src.as_path(), x.from, 1.0)));
        }
        if let Some(at) = self.stuck.filter(|_| self.drag.is_some()) {
            let x = tr.x + ((at - self.off) as f32) * self.zoom * s;
            ui.scene.push_solid(Rect::new(x - 0.75 * s, tr.y + 22.0 * s, 1.5 * s, tr.h - 22.0 * s), 0.0, c.tertiary);
        }
        let x = tr.x + ((self.marker - self.off) as f32) * self.zoom * s;
        if x >= tr.x - s && x <= tr.right() {
            ui.scene.push_solid(Rect::new(x - s, tr.y + 4.0 * s, 2.0 * s, tr.h - 4.0 * s), s, c.error);
            ui.scene.push_solid(Rect::new(x - 5.0 * s, tr.y, 10.0 * s, 12.0 * s), 4.0 * s, c.error);
        }
    }
}

impl App for Cut {
    fn app_id(&self) -> &'static str {
        "leafy-cut"
    }
    fn title(&self) -> String {
        t("Film editor").into()
    }
    fn size(&self) -> (u32, u32) {
        (1200, 800)
    }
    fn min_size(&self) -> (u32, u32) {
        (520, 640)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        self.scale = s;
        let c = ui.theme.roles.clone();
        let pad = 12.0 * s;
        let g = 10.0 * s;
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad);

        // --- what concerns the whole film; cutting is by the timeline
        let export = match &self.export {
            Some(e) if !e.quick => format!("{} {:.0}%", t("Cancel"), e.done * 100.0),
            _ => t("Export").to_string(),
        };
        let look = match &self.export {
            Some(e) if e.quick => format!("{:.0}%", e.done * 100.0),
            _ => t("Quick look").to_string(),
        };
        let h = 40.0 * s;
        let has = !self.film.clips.is_empty();
        let empty = self.bin.is_empty() && self.probing.is_empty();
        let pill = |ui: &Ui, text: &str, icon: bool| kit::text_width(ui, text, ui::BOLD, 14.0) + if icon { 60.0 } else { 36.0 } * s;
        let mut x = a.x;
        let mut y = a.y;
        let r = Rect::new(x, y, pill(ui, t("Import"), true), h);
        ui::pill_button(ui, "import", r, Some(glyph::PLUS), t("Import"), empty);
        self.hits.add(r, Hit::Import);
        x = r.right() + 10.0 * s;
        let (can, again) = (!self.undo.is_empty() || self.before != self.film, !self.redo.is_empty());
        let file = [('\u{e230}', t("New"), false, true), ('\u{e256}', t("Open…"), false, true), ('\u{e248}', t("Save…"), false, true)];
        let back = [(glyph::UNDO, t("Undo"), false, can), ('\u{e036}', t("Redo"), false, again)];
        for (r, hit) in ui::tools(ui, "file", x, y, h, &file).into_iter().zip([Hit::New, Hit::Open, Hit::Save]) {
            self.hits.add(r, hit);
        }
        x += ui::tools_w(ui, h, 3) + 10.0 * s;
        for (r, (hit, on)) in ui::tools(ui, "back", x, y, h, &back).into_iter().zip([(Hit::Undo, can), (Hit::Redo, again)]) {
            if on {
                self.hits.add(r, hit);
            }
        }
        x += ui::tools_w(ui, h, 2) + 10.0 * s;
        let (ew, lw) = (pill(ui, &export, false), pill(ui, &look, false));
        if x + ew + lw + 6.0 * s > a.right() {
            y += h + 6.0 * s;
        }
        let er = Rect::new(a.right() - ew, y, ew, h);
        let lr = Rect::new(er.x - 6.0 * s - lw, y, lw, h);
        let from = ui.scene.cmds.len();
        ui::pill_button(ui, "look", lr, None, &look, false);
        ui::pill_button(ui, "export", er, None, &export, has);
        if has {
            self.hits.add(lr, Hit::Look);
            self.hits.add(er, Hit::Export);
        } else {
            ui.scene.fade_from(from, 0.45);
        }
        let top = y + h + g;

        // --- timeline at the bottom
        let line_h = (48.0 + 24.0 + 56.0 + 34.0 * 5.0 + 8.0) * s;
        let line = Rect::new(a.x, a.bottom() - line_h, a.w, line_h);
        let mid = Rect::new(a.x, top, a.w, line.y - g - top);

        // --- files | picture | properties; narrow: picture over a panel
        let (view, bin, props) = if a.w >= 900.0 * s {
            let (l, r) = (230.0 * s, 290.0 * s);
            let bin = Rect::new(mid.x, mid.y, l, mid.h);
            let props = Rect::new(mid.right() - r, mid.y, r, mid.h);
            (Rect::new(bin.right() + g, mid.y, props.x - bin.right() - 2.0 * g, mid.h), Some(bin), Some(props))
        } else {
            let h = (mid.w * self.film.h as f32 / self.film.w as f32).min(mid.h * 0.38);
            let below = Rect::new(mid.x, mid.y + h + g, mid.w, mid.h - h - g);
            let tabs = Rect::new(below.x, below.y, below.w, 36.0 * s);
            for (i, r) in ui::segmented(ui, "tab", tabs, &[(t("Files"), glyph::IMAGES), (t("Properties"), glyph::PENCIL)], self.tab).into_iter().enumerate() {
                self.hits.add(r, Hit::Tab(i));
            }
            let body = Rect::new(below.x, tabs.bottom() + 6.0 * s, below.w, below.h - 42.0 * s);
            let view = Rect::new(mid.x, mid.y, mid.w, h);
            if self.tab == 0 { (view, Some(body), None) } else { (view, None, Some(body)) }
        };
        let inner = |r: Rect| Rect::new(r.x + 12.0 * s, r.y + 10.0 * s, r.w - 24.0 * s, r.h - 20.0 * s);
        for r in [bin, props].into_iter().flatten() {
            ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
        }
        match bin {
            Some(r) => self.paint_bin(ui, inner(r)),
            None => self.list.fit(Rect::default(), 0.0),
        }
        match props {
            Some(r) => self.paint_props(ui, inner(r)),
            None => self.panel.fit(Rect::default(), 0.0),
        }

        // --- the picture
        let k = (view.w / self.film.w as f32).min(view.h / self.film.h as f32);
        // Even whole pixels, as ffmpeg makes them: a playing picture is then
        // copied, not scaled again.
        let w = ((self.film.w as f32 * k) as u32).max(2) / 2 * 2;
        let (w, h) = (w as f32, (((w as f64 * self.film.h as f64 / self.film.w as f64) as u32).max(2) / 2 * 2) as f32);
        let shown = Rect::new((view.x + (view.w - w) * 0.5).round(), (view.y + (view.h - h) * 0.5).round(), w, h);
        let want = (w as u32).clamp(64, 1280);
        if want != self.view_w {
            self.view_w = want;
            self.stale.get_or_insert_with(Instant::now);
        }
        ui.scene.push_solid(shown, 16.0 * s, Color::BLACK);
        match &self.picture {
            Some(img) if !self.film.clips.is_empty() => drop(ui.scene.push_image(shown, 16.0 * s, img.clone())),
            _ if self.film.clips.is_empty() => {
                let text = ui::fit(ui, t("Import a file and put it on the timeline"), ui::REGULAR, 14.0, w - 20.0 * s);
                ui::label_centered(ui, &text, ui::REGULAR, 14.0, shown, Color::WHITE.with_alpha(0.7));
            }
            _ => {}
        }

        self.shown = shown;
        self.hits.add(shown, Hit::View);
        if let Sel::Over(i) = self.sel {
            let o = &self.film.overs[i];
            if self.playing.is_none() && (o.start..o.start + o.dur).contains(&self.marker) {
                let (w, h) = self.over_size();
                let r = Rect::new(shown.x + (shown.w - w) * o.x as f32, shown.y + (shown.h - h) * o.y as f32, w, h);
                let at = ui.scene.cmds.len();
                let b = 2.0 * s;
                for r in [Rect::new(r.x, r.y, r.w, b), Rect::new(r.x, r.bottom() - b, r.w, b), Rect::new(r.x, r.y, b, r.h), Rect::new(r.right() - b, r.y, b, r.h)] {
                    ui.scene.push_solid(r, 0.0, c.primary);
                }
                ui.scene.clip_from(at, shown);
            }
        }

        self.paint_timeline(ui, line);

        if let Some((text, _)) = self.note.clone() {
            let text = ui::fit(ui, &text, ui::BOLD, 13.0, a.w - 60.0 * s);
            let w = kit::text_width(ui, &text, ui::BOLD, 13.0) + 36.0 * s;
            let r = Rect::new(a.x + (a.w - w) * 0.5, line.y - 50.0 * s, w, 38.0 * s);
            ui.scene.push_solid(r, r.h * 0.5, c.inverse_surface);
            ui::label_centered(ui, &text, ui::BOLD, 13.0, r, c.inverse_on_surface);
        }
        if let Some((_, b)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        cx.redraw();
        if let Some((_, b)) = self.browse.as_mut() {
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => match self.browse.take().map(|b| b.0) {
                    Some(Asking::Import) => self.import(p),
                    Some(Asking::Open) => match std::fs::read_to_string(&p).ok().and_then(|t| Film::from_json(&t)) {
                        Some(f) => {
                            self.load(f);
                            self.unsaved = Some(Instant::now());
                        }
                        None => self.say(t("This project cannot be read")),
                    },
                    Some(Asking::Save) => {
                        let p = if ext_in(&p, &["json"]) { p } else { PathBuf::from(format!("{}.json", p.display())) };
                        match leafy_core::fsio::save(&p, self.film.to_json().as_bytes()) {
                            Ok(()) => self.say(format!("{}{}", t("Saved: "), name_of(&p))),
                            Err(e) => self.say(e.to_string()),
                        }
                    }
                    None => {}
                },
            }
            return;
        }
        let s = cx.scale;
        // Wheel over the timeline: along it; with Ctrl: zoom at the pointer.
        if let Ev::Scroll { x, y, dx, dy } = ev {
            if self.tracks.contains(*x, *y) {
                if cx.ctrl {
                    let at = self.time_at(*x, s);
                    self.zoom = (self.zoom * 1.2f32.powf(-dy)).clamp(1.0, 320.0);
                    self.fit = false;
                    self.off = (at - ((*x - self.tracks.x) / (self.zoom * s)) as f64).max(0.0);
                } else {
                    self.fit = false;
                    self.off = (self.off + ((dx + dy) * 60.0 / self.zoom) as f64).max(0.0);
                }
                return;
            }
        }
        if self.drag.is_none() {
            // A slider under the finger is meant, not scrolling.
            let on_slider = matches!(ev, Ev::Down { x, y, .. } if matches!(self.hits.at(*x, *y), Some(Hit::Slide(_))));
            if !on_slider && (self.panel.event(cx, ev) | self.list.event(cx, ev)) {
                return;
            }
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                self.line.press(cx, *x, *y);
                match self.hits.at(*x, *y) {
                    Some(Hit::Slide(p)) => self.drag = Some(Drag::Slide(p)),
                    Some(Hit::Zoom) => self.drag = Some(Drag::Zoom),
                    Some(Hit::Ruler) => self.drag = Some(Drag::Marker),
                    Some(Hit::View) => {
                        let was = match self.sel {
                            Sel::Over(i) => (self.film.overs[i].x, self.film.overs[i].y),
                            Sel::Title(i) => (self.film.titles[i].x, self.film.titles[i].y),
                            _ => return,
                        };
                        self.drag = Some(Drag::Place((*x, *y), was));
                        return;
                    }
                    Some(Hit::Edge(sel, right)) => {
                        self.pick(sel);
                        self.drag = Some(Drag::Edge(sel, right));
                        return;
                    }
                    Some(Hit::Pick(sel)) => {
                        self.pick(sel);
                        let start = self.start_of(sel);
                        self.drag = Some(Drag::Move(sel, self.time_at(*x, s) - start, false));
                        return;
                    }
                    _ => return,
                }
                self.dragged(*x, *y, s);
            }
            Ev::Move(x, y) => {
                // A click that trembles is not a move.
                if let Some(Drag::Move(sel, grip, false)) = self.drag {
                    let start = self.start_of(sel);
                    let lane = matches!(sel, Sel::Sound(i) if (*y - self.lane_y(self.film.sounds[i].lane, s) - 15.0 * s).abs() > 20.0 * s);
                    if ((self.time_at(*x, s) - start - grip) as f32 * self.zoom).abs() < 6.0 && !lane {
                        return;
                    }
                    self.drag = Some(Drag::Move(sel, grip, true));
                }
                if self.drag.is_some() {
                    self.dragged(*x, *y, s);
                }
            }
            Ev::Up { x, y, .. } => {
                self.stuck = None;
                match self.drag.take() {
                    // Just clicked: the marker goes there.
                    Some(Drag::Move(_, _, false)) => self.go(self.time_at(*x, s)),
                    Some(_) => self.touch(),
                    None if self.panel.dragged() || self.list.dragged() => {}
                    None => match self.hits.at(*x, *y) {
                        Some(Hit::View) => self.play(self.playing.is_none()),
                        Some(h) => self.act(h),
                        None => self.pick(Sel::None),
                    },
                }
            }
            Ev::Key(k) => {
                if self.line.focused {
                    if matches!(k.sym, sym::ESCAPE | sym::RETURN | sym::KP_ENTER) {
                        self.line.focused = false;
                    } else if self.line.key(cx, k) {
                        let text = self.line.text().to_string();
                        match self.sel {
                            Sel::Title(i) => self.film.titles[i].text = text,
                            _ => self.film.name = text,
                        }
                        self.touch();
                    }
                    return;
                }
                let step = if k.shift { 1.0 } else { 1.0 / self.film.fps as f64 };
                match k.sym {
                    sym::LEFT => self.go(self.marker - step),
                    sym::RIGHT => self.go(self.marker + step),
                    sym::HOME => self.go(0.0),
                    sym::END => self.go(self.film.len()),
                    sym::DELETE => self.delete(),
                    sym::ESCAPE => self.pick(Sel::None),
                    _ if k.ctrl => match char::from_u32(k.sym | 0x20) {
                        Some('z') => self.step_back(k.shift),
                        Some('y') => self.step_back(true),
                        Some('d') => self.copy(),
                        Some('s') => self.ask(Asking::Save),
                        Some('o') => self.ask(Asking::Open),
                        _ => {}
                    },
                    _ => match k.text.to_lowercase().as_str() {
                        " " => self.play(self.playing.is_none()),
                        "s" => self.split(),
                        "t" => self.act(Hit::AddTitle),
                        _ => {}
                    },
                }
            }
            _ => {}
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        let busy = self.export.is_some() || !self.probing.is_empty() || self.framing.is_some() || self.stale.is_some() || self.thumbing.is_some() || self.waving.is_some() || self.finding.is_some();
        if self.playing.is_some() {
            return Some(Duration::from_millis(12));
        }
        let soon = self.note.is_some() || self.unsaved.is_some();
        if busy { Some(Duration::from_millis(40)) } else { soon.then_some(Duration::from_millis(500)) }
    }

    fn poll(&mut self) -> bool {
        let mut new = false;
        let mut found = Vec::new();
        self.probing.retain(|r| match r.try_recv() {
            Ok(m) => {
                found.push(m);
                false
            }
            Err(e) => e == std::sync::mpsc::TryRecvError::Empty,
        });
        for m in found {
            match m {
                Ok(m) if !self.bin.iter().any(|b| b.path == m.path) => self.bin.push(m),
                Ok(_) => {}
                Err(p) => self.say(format!("{}{}", t("Cannot read: "), name_of(&p))),
            }
            new = true;
        }
        if let Some((p, img)) = self.thumbing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.thumbs.insert(p, img.map(Arc::new));
            self.thumbing = None;
            new = true;
        }
        if self.thumbing.is_none() {
            if let Some(m) = self.bin.iter().find(|m| m.picture && !self.thumbs.contains_key(&m.path)) {
                let (p, image) = (m.path.clone(), m.image);
                self.thumbing = Some(kit::background(move || {
                    let i = thumbnail(&p, image);
                    (p, i)
                }));
            }
        }
        if let Some((p, w)) = self.waving.as_ref().and_then(|r| r.try_recv().ok()) {
            self.waves.insert(p, Arc::new(w));
            self.waving = None;
            new = true;
        }
        if self.waving.is_none() && !cfg!(test) {
            let f = &self.film;
            let all = f.sounds.iter().map(|x| &x.src).chain(f.overs.iter().filter(|x| x.sound).map(|x| &x.src)).chain(f.clips.iter().filter(|x| x.sound).map(|x| &x.src));
            if let Some(p) = all.into_iter().find(|p| !self.waves.contains_key(*p)).cloned() {
                self.waving = Some(kit::background(move || {
                    let w = waveform(&p);
                    (p, w)
                }));
            }
        }
        if let Some(e) = self.finding.as_ref().and_then(|r| r.try_recv().ok()) {
            (self.encoder, self.finding) = (Some(e), None);
            if std::mem::take(&mut self.waits) {
                self.note = None;
                self.start_export(false);
            }
            new = true;
        }
        if self.card && self.encoder.is_none() && self.finding.is_none() {
            self.finding = Some(kit::background(Encoder::find));
        }
        if let Some(p) = &self.playing {
            let (got, over) = (p.now.lock().unwrap().take(), p.over.load(Ordering::Relaxed));
            if let Some((img, at)) = got {
                self.picture = Some(Arc::new(img));
                self.marker = at.min(self.film.len());
                // The view follows.
                let span = (self.tracks.w / (self.zoom * self.scale)) as f64;
                if at > self.off + span * 0.97 || at < self.off {
                    self.off = (at - span * 0.05).max(0.0);
                }
                new = true;
            }
            if over {
                // Nothing at all came: say so.
                if self.marker <= p.from && self.film.len() - p.from > 0.3 {
                    self.say(t("It did not work"));
                }
                self.playing = None;
                self.stale = Some(Instant::now());
                new = true;
            }
        }
        if let Some(f) = self.framing.as_ref().and_then(|r| r.try_recv().ok()) {
            self.framing = None;
            if self.playing.is_none() {
                self.picture = f.map(Arc::new);
            }
            new = true;
        }
        if self.framing.is_none() && self.playing.is_none() && self.stale.is_some_and(|s| s.elapsed() > Duration::from_millis(60)) {
            self.stale = None;
            if !self.film.clips.is_empty() {
                let (film, at, w, dir) = (self.film.clone(), self.marker.min(self.film.len() - 0.01), self.view_w, self.dir.clone());
                self.framing = Some(kit::background(move || film.frame(at, w, &dir)));
            }
        }
        let total = self.film.len();
        let mut ended = None;
        if let Some(e) = self.export.as_mut() {
            while let Some(o) = e.task.next() {
                match o {
                    Out::Line(l) => {
                        if let Some(v) = l.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                            e.done = (v / 1e6 / total.max(0.1)).clamp(0.0, 1.0) as f32;
                            new = true;
                        } else if !l.contains('=') || l.contains(' ') {
                            e.error = l;
                        }
                    }
                    Out::End(code) => ended = Some(code),
                }
            }
        }
        if let (Some(code), Some(_)) = (ended, &self.export) {
            let e = self.export.take().unwrap();
            new = true;
            if code != 0 {
                let _ = std::fs::remove_file(&e.part);
                self.say(format!("{}: {}", t("Export failed"), e.error));
            } else if e.quick {
                let started = Command::new("mpv").args(["--force-window=yes", "--"]).arg(&e.out).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
                match started {
                    // Reaped when it ends.
                    Ok(mut c) => drop(std::thread::spawn(move || c.wait())),
                    Err(_) => crate::app::open_path(&e.out),
                }
            } else {
                match std::fs::rename(&e.part, &e.out) {
                    Ok(()) => self.say(format!("{}{}", t("Saved: "), e.out.display())),
                    Err(err) => self.say(err.to_string()),
                }
            }
        }
        if self.note.as_ref().is_some_and(|n| n.1.elapsed() > Duration::from_secs(5)) {
            self.note = None;
            new = true;
        }
        if self.unsaved.is_some_and(|u| u.elapsed() > Duration::from_millis(1500)) {
            self.keep();
        }
        new
    }

    fn closing(&mut self) {
        use leafy_core::appset::Change::On;
        kit::keep(&self.prefs, &[("cut_snap", On(self.snap)), ("cut_card", On(self.card))]);
        self.playing = None;
        self.stop_export();
        if self.unsaved.is_some() {
            self.keep();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Cut {
    fn keep(&mut self) {
        self.unsaved = None;
        let _ = std::fs::create_dir_all(leafy_core::paths::data_dir());
        let _ = leafy_core::fsio::save(&session_file(), self.film.to_json().as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(src: &Path, len: f64) -> Clip {
        let m = Film::from_json(&format!("{{\"video\":[{{\"src\":\"{}\",\"in\":0,\"out\":{len},\"srcDur\":{len},\"hasA\":true,\"sw\":160,\"sh\":90}}]}}", src.display())).unwrap();
        m.clips[0].clone()
    }

    #[test]
    fn transitions_shorten_the_film() {
        let mut f = Film::new();
        f.clips = vec![clip(Path::new("/a"), 4.0), clip(Path::new("/b"), 4.0), clip(Path::new("/c"), 4.0)];
        assert_eq!(f.len(), 12.0);
        (f.clips[1].join, f.clips[1].join_len) = (1, 1.0);
        assert_eq!((f.start(1), f.start(2), f.len()), (3.0, 7.0, 11.0));
        f.clips[2].speed = 2.0;
        assert_eq!(f.len(), 9.0);
        assert_eq!(f.clip_at(7.5), Some(2));
        assert_eq!(Film::from_json(&f.to_json()), Some(f));
    }

    #[test]
    fn a_film_is_really_made() {
        if !kit::has("ffmpeg") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("leafy-cut-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a b'c.mp4");
        let ok = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=red:s=160x90:r=25:d=2", "-f", "lavfi", "-i", "sine=d=2", "-c:v", "libx264", "-preset", "ultrafast", "-shortest"])
            .arg(&src)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let m = probe(&src).unwrap();
        assert!(m.picture && m.sound && !m.image && (m.w, m.h) == (160, 90));
        let mut f = Film { w: 160, h: 90, ..Film::new() };
        // Joined, cut hard, blended; every property in use.
        f.clips = vec![clip(&src, 2.0), clip(&src, 2.0), clip(&src, 2.0)];
        f.clips[1].speed = 4.0;
        f.clips[1].rot = 90;
        f.clips[1].crop = [0.1, 0.1, 0.5, 0.5];
        (f.clips[2].join, f.clips[2].join_len) = (1, 0.3);
        (f.clips[2].filter, f.clips[2].bright, f.clips[2].fade_out) = (1, 0.1, 0.5);
        f.titles.push(Title { text: "50% it's: [ok]; %{n}".into(), start: 0.0, dur: 1.0, x: 0.5, y: 0.5, size: 0.2, ink: "#ffffff".into(), plate: true });
        f.sounds.push(Sound { src: src.clone(), start: 0.5, from: 0.5, dur: 1.0, vol: 0.5, fade_in: 0.2, fade_out: 0.2, lane: 0, len: 2.0 });
        let img = f.frame(1.5, 160, &dir).expect("a picture");
        let p = &img.rgba[..3];
        assert!(p[0] > 200 && p[1] < 60, "red at the corner: {p:?}");
        // The last clip is black and white.
        let img = f.frame(3.5, 160, &dir).expect("a picture");
        assert!(img.rgba[0].abs_diff(img.rgba[1]) < 12);
        let out = dir.join("out.mp4");
        // In a corner of the picture, and seen through where it is green.
        f.overs.push(Over { src: src.clone(), start: 1.0, from: 0.5, dur: 1.0, x: 1.0, y: 1.0, size: 0.4, opacity: 1.0, key: 0, vol: 0.5, mute: false, fade_in: 0.2, fade_out: 0.2, image: false, sound: true, len: 2.0, w: 160, h: 90 });
        assert_eq!(Film::from_json(&f.to_json()).unwrap().overs, f.overs);
        f.clips[0].filter = 9;
        let img = f.frame(1.5, 160, &dir).expect("a picture");
        let px = |x: usize, y: usize| &img.rgba[(y * 160 + x) * 4..][..3];
        assert!(px(5, 5)[0] < 60 && px(150, 80)[0] > 200, "{:?} {:?}", px(5, 5), px(150, 80));
        // Played from the middle: the pictures come in time, then it ends.
        let p = Playing::start(&f, 1.0, 160, &dir).unwrap();
        let (since, mut last, mut n) = (Instant::now(), 0.0, 0);
        while !p.over.load(Ordering::Relaxed) && since.elapsed() < Duration::from_secs(20) {
            if let Some((i, at)) = p.now.lock().unwrap().take() {
                assert!(i.width == 160 && at >= last && at >= 1.0);
                (last, n) = (at, n + 1);
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        assert!(n > 20 && (last - f.len()).abs() < 0.2, "{n} pictures, last at {last} of {}", f.len());
        drop(p);
        assert_eq!(f.tail(1.5).start(1), 0.5);
        let o = f.render(&out, false, &dir, Encoder::Cpu).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let made = probe(&out).unwrap();
        assert!((made.len - f.len()).abs() < 0.15, "{} for {}", made.len, f.len());
        assert!(made.sound && made.w == 160);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
