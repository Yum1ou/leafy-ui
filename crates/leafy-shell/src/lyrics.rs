//! Song lyrics: reading them and showing them.
//!
//! Reading understands three kinds of file, told apart by what is in them:
//!
//! * **plain text** – one lyric per line, blank lines between verses;
//! * **LRC** – every line starts with a stamp, `[mm:ss.xx]`. Several stamps in
//!   front of one line repeat it (a chorus), `[offset:±ms]` shifts the whole
//!   file, and other `[tag:value]` lines (title, artist, …) are dropped;
//! * **enhanced LRC** – a line also carries a stamp in front of every word or
//!   syllable, `[00:12.00]<00:12.00>Hel<00:12.30>lo <00:12.60>world`. That is
//!   what lets the view light a line up word by word.
//!
//! Showing is [`LyricsView`]: the lines are centred and wrapped, the one being
//! sung sits in the middle and is bright, the rest fade and blur towards the
//! top and bottom edge, and the highlight sweeps through the sung line word by
//! word: each letter rises and swells as the voice passes, and glows longer on
//! a note that is held. A file that times only whole lines gets its words timed
//! by their syllables. Everything that moves is a spring, so it glides.

use leafy_core::spring::{lerp, smoothstep};
use crate::iconfont::{self, glyph};
use leafy_core::config::IconWeight;
use leafy_core::layout::Rect;
use leafy_core::spring::{Spring, SpringState};
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

// ===========================================================================
// Reading
// ===========================================================================

/// One sung word, or syllable. `text` keeps its own spaces, so the words of a
/// line concatenate back into the line.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Line {
    /// Seconds into the song. Always 0 for plain text.
    pub start: f64,
    /// When the next line starts (or a guess, for the last one).
    pub end: f64,
    /// Empty for a gap: a stamp with nothing after it, which in LRC marks the
    /// end of the line before it, and in plain text a blank line between verses.
    pub text: String,
    /// Per-word timing; empty when the file only times whole lines.
    pub words: Vec<Word>,
}

impl Line {
    pub fn is_gap(&self) -> bool {
        self.text.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Lyrics {
    pub lines: Vec<Line>,
    /// Every line has a time, so one of them can be "the current line".
    pub synced: bool,
    /// At least one line has per-word times.
    pub word_synced: bool,
}

/// A lyrics file is a few kilobytes, so anything with more lines than this is
/// not lyrics and must not cost frame time.
const MAX_LINES: usize = 3000;

/// A gap at least this long (seconds) is an instrumental break and is shown as
/// three dots that fill up as it passes.
pub const INTERLUDE_MIN: f64 = 4.0;

impl Lyrics {
    /// Nothing to show: no file, or only gaps.
    pub fn is_empty(&self) -> bool {
        self.lines.iter().all(Line::is_gap)
    }

    /// The line being sung at `time`: the last one that has started. `None`
    /// before the first line, and for plain text, which has no clock.
    pub fn active(&self, time: f64) -> Option<usize> {
        if !self.synced {
            return None;
        }
        self.lines.partition_point(|l| l.start <= time).checked_sub(1)
    }

    /// A gap long enough to be drawn as the three-dot interlude.
    pub fn is_interlude(&self, index: usize) -> bool {
        self.synced
            && self
                .lines
                .get(index)
                .is_some_and(|l| l.is_gap() && l.end - l.start >= INTERLUDE_MIN)
    }

    pub fn parse(source: &str) -> Lyrics {
        let source = source.trim_start_matches('\u{feff}');
        let mut offset = 0.0f64;
        let mut entries: Vec<Entry> = Vec::new();
        let mut plain: Vec<String> = Vec::new();

        for raw in source.lines().take(MAX_LINES) {
            let parsed = parse_line(raw);
            if let Some(ms) = parsed.offset_ms {
                offset = ms / 1000.0;
            }
            let text = parsed.text();
            let mut starts = parsed.starts.clone();
            if starts.is_empty() {
                // Word stamps alone (`<00:12.00>Hello <00:12.50>world`) time a
                // line too.
                if let Some((Some(t), _)) = parsed.segments.first() {
                    starts.push(*t);
                }
            }
            if starts.is_empty() {
                // Metadata lines and labels have no text and no time: drop them.
                // A truly blank line is kept as a paragraph break.
                if raw.trim().is_empty() || !text.is_empty() {
                    plain.push(text);
                }
                continue;
            }
            for start in starts {
                entries.push(Entry {
                    start,
                    text: text.clone(),
                    segments: parsed.segments.clone(),
                    closing: parsed.closing,
                });
            }
        }

        if entries.is_empty() {
            return Lyrics {
                lines: plain_lines(plain),
                synced: false,
                word_synced: false,
            };
        }

        // `[offset:+500]` makes the lyrics appear 500 ms sooner.
        let shift = |t: f64| (t - offset).max(0.0);
        entries.sort_by(|a, b| a.start.total_cmp(&b.start));
        let mut lines = Vec::with_capacity(entries.len());
        let mut word_synced = false;
        for (i, entry) in entries.iter().enumerate() {
            let start = shift(entry.start);
            let chars = entry.text.chars().count() as f64;
            let end = match entries.get(i + 1).map(|next| shift(next.start)) {
                Some(next) => next.max(start),
                None => start + (chars * 0.12).max(2.5),
            };
            let words = entry.words(start, end, &shift);
            word_synced |= !words.is_empty();
            lines.push(Line {
                start,
                end,
                text: entry.text.clone(),
                words,
            });
        }
        Lyrics {
            lines,
            synced: true,
            word_synced,
        }
    }
}

/// Plain text: keep the order, collapse blank lines into single paragraph
/// breaks, and drop breaks at either end.
fn plain_lines(raw: Vec<String>) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut pending_break = false;
    for text in raw {
        if text.is_empty() {
            pending_break = !lines.is_empty();
            continue;
        }
        if pending_break {
            lines.push(Line::default());
            pending_break = false;
        }
        lines.push(Line {
            text,
            ..Line::default()
        });
    }
    lines
}

/// One timed line as read from the file, before its end is known.
struct Entry {
    start: f64,
    text: String,
    /// Text pieces with the stamp that opens each; the first may have none.
    segments: Vec<(Option<f64>, String)>,
    /// A stamp after the last piece: when the last word ends.
    closing: Option<f64>,
}

impl Entry {
    /// Per-word timing, or nothing when no word carries a stamp.
    fn words(&self, start: f64, end: f64, shift: &dyn Fn(f64) -> f64) -> Vec<Word> {
        if self.text.is_empty() || !self.segments.iter().any(|(t, _)| t.is_some()) {
            return Vec::new();
        }
        let mut words: Vec<Word> = Vec::with_capacity(self.segments.len());
        let mut previous = start;
        for (stamp, text) in &self.segments {
            let at = stamp.map(shift).unwrap_or(start).max(previous);
            words.push(Word {
                start: at,
                end: at,
                text: text.clone(),
            });
            previous = at;
        }
        for k in 0..words.len() {
            words[k].end = match words.get(k + 1) {
                Some(next) => next.start,
                None => {
                    // The last word ends at its closing stamp, or after a time
                    // that fits its length: never stretched over a long pause.
                    let guess = words[k].start + (words[k].text.chars().count() as f64 * 0.25).clamp(0.5, 2.5);
                    match self.closing {
                        Some(t) => shift(t),
                        None => guess.min(end.max(words[k].start)),
                    }
                }
            }
            .max(words[k].start);
        }
        words
    }
}

struct Parsed {
    /// Stamps in front of the line (`[..]`): the line is shown at each of them.
    starts: Vec<f64>,
    /// Text pieces with the stamp that opens each.
    segments: Vec<(Option<f64>, String)>,
    /// A stamp with nothing after it: where the last word ends.
    closing: Option<f64>,
    offset_ms: Option<f64>,
}

impl Parsed {
    fn text(&self) -> String {
        self.segments.iter().map(|(_, s)| s.as_str()).collect()
    }
}

/// `mm:ss`, `mm:ss.xx`, `mm:ss,xx` or `mm:ss:xx` → seconds. Anything with a
/// letter in it (`ar:Artist`) is not a stamp.
fn parse_time(tag: &str) -> Option<f64> {
    let (minutes, rest) = tag.trim().split_once(':')?;
    let (seconds, fraction) = match rest.split_once(|c| c == '.' || c == ',' || c == ':') {
        Some((s, f)) => (s, Some(f)),
        None => (rest, None),
    };
    let digits = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(minutes, 4) || !digits(seconds, 2) {
        return None;
    }
    let mut value = minutes.parse::<f64>().ok()? * 60.0 + seconds.parse::<f64>().ok()?;
    if let Some(fraction) = fraction {
        if !digits(fraction, 3) {
            return None;
        }
        value += fraction.parse::<f64>().ok()? / 10f64.powi(fraction.len() as i32);
    }
    Some(value)
}

/// `v1: text` – the voice label some enhanced files put in front of a line.
fn strip_speaker(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 3 && (bytes[0] == b'v' || bytes[0] == b'V') {
        let digits = bytes[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 && bytes.get(1 + digits) == Some(&b':') {
            return s[digits + 2..].trim_start();
        }
    }
    s
}

fn parse_line(raw: &str) -> Parsed {
    let mut rest = raw.trim();
    let mut starts = Vec::new();
    let mut offset_ms = None;
    while rest.starts_with('[') {
        let Some(close) = rest.find(']') else { break };
        let inner = &rest[1..close];
        if let Some(t) = parse_time(inner) {
            starts.push(t);
        } else if let Some((key, value)) = inner.split_once(':') {
            if key.trim().eq_ignore_ascii_case("offset") {
                offset_ms = value.trim().parse::<f64>().ok();
            }
        }
        // Whatever else stands in front of a line ("[Chorus]") is a label, not
        // something to sing.
        rest = rest[close + 1..].trim_start();
    }
    let rest = strip_speaker(rest);

    // Cut the rest at the word stamps, in either bracket style.
    let mut segments: Vec<(Option<f64>, String)> = Vec::new();
    let mut open: Option<f64> = None;
    let mut buf = String::new();
    let mut after_stamp = false;
    let mut piece = 0;
    let mut i = 0;
    while i < rest.len() {
        let c = rest[i..].chars().next().unwrap_or(' ');
        if c == '<' || c == '[' {
            let closer = if c == '<' { '>' } else { ']' };
            if let Some(len) = rest[i + 1..].find(closer) {
                if let Some(t) = parse_time(&rest[i + 1..i + 1 + len]) {
                    buf.push_str(&rest[piece..i]);
                    flush(&mut segments, &mut buf, open);
                    open = Some(t);
                    after_stamp = true;
                    i += len + 2;
                    piece = i;
                    continue;
                }
            }
        }
        i += c.len_utf8();
    }
    buf.push_str(&rest[piece..]);
    if !buf.trim().is_empty() {
        after_stamp = false;
    }
    let closing = if buf.trim().is_empty() && after_stamp { open } else { None };
    flush(&mut segments, &mut buf, open);

    // One space between words, none at the ends, across segment borders too.
    let mut previous_space = true;
    for (_, text) in segments.iter_mut() {
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            if ch.is_whitespace() {
                if !previous_space {
                    out.push(' ');
                    previous_space = true;
                }
            } else {
                out.push(ch);
                previous_space = false;
            }
        }
        *text = out;
    }
    if let Some((_, last)) = segments.iter_mut().rev().find(|(_, s)| !s.is_empty()) {
        while last.ends_with(' ') {
            last.pop();
        }
    }
    segments.retain(|(_, s)| !s.is_empty());

    Parsed {
        starts,
        segments,
        closing,
        offset_ms,
    }
}

/// Close the piece being collected: text with a word is a segment, a bare
/// space belongs to the word before it.
fn flush(segments: &mut Vec<(Option<f64>, String)>, buf: &mut String, open: Option<f64>) {
    if buf.trim().is_empty() {
        if let Some(last) = segments.last_mut() {
            last.1.push_str(buf);
        }
    } else {
        segments.push((open, std::mem::take(buf)));
    }
    buf.clear();
}

// ===========================================================================
// Showing
// ===========================================================================

const FACE: u8 = crate::fonts::BOLD;
/// Font size, in units (×scale).
const FONT: f32 = 24.0;
/// Space kept free at either side of a line.
const SIDE: f32 = 16.0;
/// Height of the fade-and-blur zone at the top and the bottom edge.
const FADE: f32 = 64.0;
/// How bright a line that is not being sung is, and how big.
const DIM: f32 = 0.42;
const SMALL: f32 = 0.88;
/// How far a sung letter rises, and how much the one being sung swells, in ems.
const LIFT: f32 = 0.075;
const SWELL: f32 = 0.05;
/// Seconds without the wheel before the view finds the current line again.
const RESUME_AFTER: f32 = 2.5;
/// Blur radii that exist, in pixels. A line's blur is anywhere between them and
/// is drawn as the two nearest, cross-faded.
const LEVELS: [u8; 8] = [0, 1, 2, 4, 6, 8, 10, 12];
/// Stiffness of the line springs (critically damped: no bounce).
const LINE_STIFFNESS: f32 = 190.0;
const FOCUS: Spring = Spring::new(420.0, 1.0);
const CALM: Spring = Spring::new(110.0, 1.0);

/// The strongest blur drawn at this scale, one of [`LEVELS`].
fn max_blur(unit: f32) -> f32 {
    let want = (6.0 * unit).round();
    LEVELS
        .iter()
        .rev()
        .find(|&&l| l as f32 <= want)
        .copied()
        .unwrap_or(2) as f32
}

/// The two blur levels either side of `blur` pixels and how far between them
/// it is (0 = all the lower one).
fn blur_between(blur: f32) -> (u8, u8, f32) {
    let blur = blur.max(0.0);
    let mut lower = LEVELS[0];
    for &level in &LEVELS {
        if level as f32 <= blur {
            lower = level;
        }
    }
    let upper = LEVELS.iter().copied().find(|&l| l > lower).unwrap_or(lower);
    if upper == lower {
        return (lower, upper, 0.0);
    }
    (lower, upper, ((blur - lower as f32) / (upper - lower) as f32).clamp(0.0, 1.0))
}

/// One wrapped row of a line.
struct Row {
    text: String,
    /// Advance width, without the space the wrap broke at.
    width: f32,
    /// `(x from the row's left edge, time)`, both non-decreasing: where the
    /// highlight is at each moment. Between two knots it moves evenly.
    knots: Vec<(f32, f64)>,
}

impl Row {
    /// How far across the row (from its left edge) the highlight has got.
    fn sweep(&self, time: f64) -> f32 {
        let knots = &self.knots;
        let (Some(first), Some(last)) = (knots.first(), knots.last()) else {
            return 0.0;
        };
        if time <= first.1 {
            return first.0;
        }
        for pair in knots.windows(2) {
            let ((x0, t0), (x1, t1)) = (pair[0], pair[1]);
            if time < t1 {
                if t1 <= t0 {
                    return x1;
                }
                return x0 + (x1 - x0) * ((time - t0) / (t1 - t0)) as f32;
            }
        }
        last.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Text,
    /// Three dots for an instrumental break.
    Interlude,
    /// Blank space between verses (plain text) or a gap too short to draw.
    Spacer,
}

struct Block {
    kind: Kind,
    rows: Vec<Row>,
    /// Where the block starts in the whole text, from the top of line 0.
    top: f32,
    height: f32,
}

/// Every line wrapped to a width, and where each sits in the whole text.
struct Metrics {
    key: (i32, u16),
    blocks: Vec<Block>,
    total: f32,
    pitch: f32,
    px: f32,
}

/// One character with the time span in which it is sung.
struct Atom {
    ch: char,
    advance: f32,
    from: f64,
    to: f64,
}

impl Metrics {
    fn build(lyrics: &Lyrics, key: (i32, u16), max_width: f32, px: f32, advance: &dyn Fn(char) -> f32) -> Metrics {
        let pitch = (px * 1.3).round();
        let gap = (px * 0.55).round();
        let mut blocks = Vec::with_capacity(lyrics.lines.len());
        let mut top = 0.0f32;
        let mut total = 0.0f32;
        for (index, line) in lyrics.lines.iter().enumerate() {
            let (kind, rows, height) = if line.is_gap() {
                if lyrics.is_interlude(index) {
                    (Kind::Interlude, Vec::new(), pitch)
                } else if lyrics.synced {
                    (Kind::Spacer, Vec::new(), 0.0)
                } else {
                    (Kind::Spacer, Vec::new(), (pitch * 0.6).round())
                }
            } else {
                // Whole-line stamps get their words' times guessed. Either way
                // the sweep is one function of time.
                let tokens: Vec<(&str, f64, f64)> = if line.words.is_empty() {
                    guess_words(line)
                } else {
                    line.words.iter().map(|w| (w.text.as_str(), w.start, w.end)).collect()
                };
                let rows = wrap(&tokens, max_width, advance);
                let height = rows.len() as f32 * pitch;
                (Kind::Text, rows, height)
            };
            blocks.push(Block { kind, rows, top, height });
            if height > 0.0 {
                total = top + height;
                top += height + gap;
            }
        }
        Metrics {
            key,
            blocks,
            total,
            pitch,
            px,
        }
    }

    fn centre(&self, index: usize) -> f32 {
        let block = &self.blocks[index];
        block.top + block.height * 0.5
    }

    /// First and last block that take up room.
    fn span(&self) -> (usize, usize) {
        let first = self.blocks.iter().position(|b| b.height > 0.0).unwrap_or(0);
        let last = self.blocks.iter().rposition(|b| b.height > 0.0).unwrap_or(0);
        (first, last)
    }
}

/// Syllables of a word, near enough: runs of vowels, and every character of a
/// script that writes in syllables.
fn syllables(word: &str) -> f64 {
    let mut n = 0;
    let mut in_vowel = false;
    for c in word.chars() {
        let wide = matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xac00..=0xd7af);
        let vowel = "aeiouyąęóáéíúàèìòùâêîôûäöüåøæœãõěůýаеёиоуыэюя".contains(c.to_lowercase().next().unwrap_or(c));
        if wide || (vowel && !in_vowel) {
            n += 1;
        }
        in_vowel = vowel;
    }
    f64::from(n.max(1))
}

/// Times for the words of a line that only says when it starts and ends: in
/// proportion to their syllables, at a singing pace, never past the next line.
fn guess_words(line: &Line) -> Vec<(&str, f64, f64)> {
    let words: Vec<&str> = line.text.split_inclusive(' ').collect();
    // A comma or a full stop is a breath.
    let weight = |w: &str| syllables(w) + if w.trim_end().ends_with([',', '.', '!', '?', ';', ':']) { 0.6 } else { 0.0 };
    let total: f64 = words.iter().map(|w| weight(w)).sum::<f64>().max(1.0);
    let length = ((line.end - line.start) * 0.92).clamp(0.0, total * 0.42);
    let mut at = line.start;
    words
        .into_iter()
        .map(|w| {
            let from = at;
            at += length * weight(w) / total;
            (w, from, at)
        })
        .collect()
}

/// Wrap `tokens` (text with the time it is sung from and to) into rows no
/// wider than `max_width`, breaking at spaces and only inside a word when the
/// word alone is wider than a row.
fn wrap(tokens: &[(&str, f64, f64)], max_width: f32, advance: &dyn Fn(char) -> f32) -> Vec<Row> {
    // Each character is sung over a share of its token's time that matches its
    // share of the token's width, so the highlight moves at an even speed.
    let mut atoms: Vec<Atom> = Vec::new();
    for &(text, from, to) in tokens {
        let advances: Vec<f32> = text.chars().map(advance).collect();
        let total: f32 = advances.iter().sum();
        let mut used = 0.0f32;
        for (ch, adv) in text.chars().zip(advances) {
            let (a, b) = if total > 0.0 {
                (used / total, (used + adv) / total)
            } else {
                (0.0, 1.0)
            };
            atoms.push(Atom {
                ch,
                advance: adv,
                from: from + (to - from) * a as f64,
                to: from + (to - from) * b as f64,
            });
            used += adv;
        }
    }

    let mut rows = Vec::new();
    let mut start = 0usize;
    let mut width = 0.0f32;
    let mut last_break: Option<usize> = None;
    let mut i = 0usize;
    while i < atoms.len() {
        let atom = &atoms[i];
        if atom.ch != ' ' && width + atom.advance > max_width && i > start {
            let cut = last_break.filter(|&b| b > start).unwrap_or(i);
            rows.push(row_of(&atoms[start..cut]));
            start = cut;
            width = atoms[start..i].iter().map(|a| a.advance).sum();
            last_break = None;
            continue;
        }
        width += atom.advance;
        if atom.ch == ' ' {
            last_break = Some(i + 1);
        }
        i += 1;
    }
    if start < atoms.len() {
        rows.push(row_of(&atoms[start..]));
    }
    if rows.is_empty() {
        rows.push(row_of(&[]));
    }
    rows
}

fn row_of(atoms: &[Atom]) -> Row {
    let mut end = atoms.len();
    while end > 0 && atoms[end - 1].ch == ' ' {
        end -= 1;
    }
    let mut start = 0;
    while start < end && atoms[start].ch == ' ' {
        start += 1;
    }
    let atoms = &atoms[start..end];
    let mut text = String::with_capacity(atoms.len());
    let mut knots: Vec<(f32, f64)> = Vec::with_capacity(atoms.len() * 2);
    let mut x = 0.0f32;
    let mut latest = f64::NEG_INFINITY;
    for atom in atoms {
        text.push(atom.ch);
        let from = atom.from.max(latest);
        let to = atom.to.max(from);
        knots.push((x, from));
        x += atom.advance;
        knots.push((x, to));
        latest = to;
    }
    Row { text, width: x, knots }
}

/// How one line moves: its position (centre, relative to the middle of the
/// view) and how much "being sung" it has.
#[derive(Clone, Copy)]
struct Motion {
    pos: SpringState,
    spring: Spring,
    focus: SpringState,
}

impl Default for Motion {
    fn default() -> Self {
        Motion {
            pos: SpringState::at(0.0),
            spring: Spring::new(LINE_STIFFNESS, 1.0),
            focus: SpringState::at(0.0),
        }
    }
}

/// The lyrics of the playing song and everything about showing them. Time
/// passes in [`tick`](Self::tick); [`paint`](Self::paint) only reads.
pub struct LyricsView {
    lyrics: Lyrics,
    metrics: Option<Metrics>,
    motion: Vec<Motion>,
    active: Option<usize>,
    /// Smoothed playback position in seconds.
    clock: f64,
    clock_ready: bool,
    /// How far the user has scrolled away from the current line (pixels).
    manual: f32,
    manual_idle: f32,
    /// 1 while the user is scrolling: lines go sharp and bright so they can read.
    calm: SpringState,
    /// How much the note being sung is held (0 = quick words), eased.
    held: f32,
    /// Place everything at once (first show), instead of gliding there.
    snap: bool,
    area: Rect,
    unit: f32,
    hits: Vec<(Rect, usize)>,
    scratch: Vec<TextQuad>,
    out: Vec<TextQuad>,
}

impl Default for LyricsView {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsView {
    pub fn new() -> Self {
        LyricsView {
            lyrics: Lyrics::default(),
            metrics: None,
            motion: Vec::new(),
            active: None,
            clock: 0.0,
            clock_ready: false,
            manual: 0.0,
            manual_idle: 0.0,
            calm: SpringState::at(0.0),
            held: 0.0,
            snap: true,
            area: Rect::new(0.0, 0.0, 0.0, 0.0),
            unit: 1.0,
            hits: Vec::new(),
            scratch: Vec::new(),
            out: Vec::new(),
        }
    }

    /// Show other lyrics (a new song). Everything starts from scratch.
    pub fn set(&mut self, lyrics: Lyrics) {
        self.lyrics = lyrics;
        self.metrics = None;
        self.motion.clear();
        self.active = None;
        self.manual = 0.0;
        self.manual_idle = 0.0;
        self.calm = SpringState::at(0.0);
        self.snap = true;
        self.hits.clear();
    }

    pub fn lyrics(&self) -> &Lyrics {
        &self.lyrics
    }

    pub fn has_lyrics(&self) -> bool {
        !self.lyrics.is_empty()
    }

    /// The view is hidden: forget where everything was, so that the next time
    /// it opens it is already in the right place instead of scrolling there.
    pub fn sleep(&mut self) {
        self.snap = true;
        self.clock_ready = false;
        self.manual = 0.0;
        self.hits.clear();
    }

    /// Something is still moving, or time is passing in a way that shows.
    pub fn is_moving(&self) -> bool {
        self.calm.is_moving()
            || self.manual.abs() > 0.01
            || self.motion.iter().any(|m| m.pos.is_moving() || m.focus.is_moving())
    }

    /// The song position the highlight is at now.
    pub fn clock(&self) -> f64 {
        self.clock
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    /// Advance by `dt` seconds. `position` is where the player says the song
    /// is; the view keeps its own smooth clock and only follows that.
    pub fn tick(&mut self, dt: f32, playing: bool, position: f64) {
        let dt = dt.clamp(0.0, 0.1);
        let off = position - self.clock;
        if !self.clock_ready || !playing || off.abs() > 1.0 {
            self.clock = position;
            self.clock_ready = true;
        } else {
            self.clock += dt as f64;
            // The player's position arrives in jerks; pull gently towards it.
            self.clock += (position - self.clock) * (1.0 - (-(dt as f64) * 5.0).exp());
        }
        self.active = self.lyrics.active(self.clock);

        let scrolled = self.lyrics.synced && self.manual.abs() > 0.01;
        if scrolled {
            self.manual_idle += dt;
            if self.manual_idle >= RESUME_AFTER {
                self.manual = 0.0;
            }
        }
        self.calm.set_target(if scrolled && self.manual.abs() > 0.01 { 1.0 } else { 0.0 });
        self.retarget();
        for motion in &mut self.motion {
            motion.pos.update(motion.spring, dt);
            motion.focus.update(FOCUS, dt);
        }
        self.calm.update(CALM, dt);
        let held = if playing { self.hold_now() } else { 0.0 };
        self.held += (held - self.held) * (1.0 - (-dt * if held > self.held { 5.0 } else { 3.5 }).exp());
    }

    /// 0 while words fly by, towards 1 when the highlight crawls: a long note.
    fn hold_now(&self) -> f32 {
        let (Some(m), Some(i)) = (&self.metrics, self.active) else { return 0.0 };
        let Some(block) = m.blocks.get(i) else { return 0.0 };
        for row in &block.rows {
            let (Some(first), Some(last)) = (row.knots.first(), row.knots.last()) else { continue };
            if self.clock >= first.1 && self.clock < last.1 {
                let ems = (row.sweep(self.clock + 0.06) - row.sweep(self.clock - 0.06)) / 0.12 / m.px;
                // Standing still is a pause between words, not a note.
                return if ems < 0.05 { 0.0 } else { (1.0 - (ems - 0.6) / 3.0).clamp(0.0, 1.0) };
            }
        }
        0.0
    }

    /// Scroll by `delta` pixels (positive = towards later lines).
    pub fn scroll(&mut self, delta: f32) {
        let (lo, hi) = self.manual_range();
        self.manual = (self.manual + delta).clamp(lo, hi);
        self.manual_idle = 0.0;
    }

    /// The line under (x, y) as painted last, if lines can be jumped to.
    pub fn line_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.lyrics.synced {
            return None;
        }
        self.hits
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .map(|&(_, index)| index)
    }

    /// Seconds into the song at which line `index` starts.
    pub fn start_of(&self, index: usize) -> Option<f64> {
        self.lyrics.lines.get(index).map(|l| l.start)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.area.contains(x, y)
    }

    fn fade(&self) -> f32 {
        FADE * self.unit
    }

    /// The block everything is centred on: the line being sung, or the one
    /// before a short gap, or the first line.
    fn anchor(&self) -> usize {
        let Some(m) = &self.metrics else { return 0 };
        let (first, _) = m.span();
        if !self.lyrics.synced {
            return first;
        }
        match self.active {
            None => first,
            Some(i) if m.blocks.get(i).is_some_and(|b| b.height > 0.0) => i,
            Some(i) => (0..i.min(m.blocks.len()))
                .rev()
                .find(|&j| m.blocks[j].height > 0.0)
                .unwrap_or(first),
        }
    }

    /// How far the user may scroll away from where the view would be.
    fn manual_range(&self) -> (f32, f32) {
        let Some(m) = &self.metrics else { return (0.0, 0.0) };
        let (first, last) = m.span();
        if self.lyrics.synced {
            let anchor = m.centre(self.anchor());
            (m.centre(first) - anchor, m.centre(last) - anchor)
        } else {
            let room = (self.area.h - 2.0 * self.fade()).max(1.0);
            if m.total <= room {
                // Short text: keep it in the middle, nothing to scroll.
                let middle = -(room - m.total) * 0.5;
                (middle, middle)
            } else {
                (0.0, m.total - room)
            }
        }
    }

    /// Point every line's spring at the place it should be now.
    fn retarget(&mut self) {
        let snap = self.snap;
        let (lo, hi) = self.manual_range();
        let anchor = self.anchor();
        let Some(m) = self.metrics.as_ref() else { return };
        if m.blocks.is_empty() || self.motion.len() != m.blocks.len() {
            return;
        }
        let manual = self.manual.clamp(lo, hi);
        let synced = self.lyrics.synced;
        let reference = if synced {
            m.centre(anchor) + manual
        } else {
            self.area.h * 0.5 - FADE * self.unit + manual
        };
        let scrolling = manual.abs() > 0.5;
        for (i, motion) in self.motion.iter_mut().enumerate() {
            let target = m.centre(i) - reference;
            if snap {
                motion.pos.reset_to(target);
            } else if (motion.pos.target() - target).abs() > 0.01 {
                // Lines below the current one follow a little later, so the
                // text pours upward instead of sliding as one sheet.
                let lag = if synced && !scrolling && i > anchor {
                    (i - anchor).min(8) as f32
                } else {
                    0.0
                };
                motion.spring = Spring::new(LINE_STIFFNESS / (1.0 + 0.16 * lag), 1.0);
                motion.pos.set_target(target);
            }
            let focus = if self.active == Some(i) { 1.0 } else { 0.0 };
            if snap {
                motion.focus.reset_to(focus);
            } else {
                motion.focus.set_target(focus);
            }
        }
        self.snap = false;
    }

    /// Wrap the lines if the width or the type size changed.
    fn prepare(&mut self, text: &TextEngine, area: Rect, unit: f32) {
        self.area = area;
        self.unit = unit;
        let px = (FONT * unit).round().max(8.0);
        let max_width = (area.w - 2.0 * SIDE * unit).max(40.0);
        let key = (max_width.round() as i32, px as u16);
        if self.metrics.as_ref().is_some_and(|m| m.key == key) {
            return;
        }
        let advance = |c: char| text.glyph_metrics(FACE, c, px).map_or(0.0, |g| g.4);
        let metrics = Metrics::build(&self.lyrics, key, max_width, px, &advance);
        self.motion = vec![Motion::default(); metrics.blocks.len()];
        self.metrics = Some(metrics);
        self.snap = true;
        self.retarget();
    }

    /// Draw into `area`. `opacity` is the show/hide transition (0..1).
    pub fn paint(
        &mut self,
        scene: &mut Scene,
        text: &mut TextEngine,
        area: Rect,
        unit: f32,
        opacity: f32,
        theme: &Theme,
        icons: IconWeight,
    ) {
        self.hits.clear();
        self.area = area;
        self.unit = unit;
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.004 || area.w < 8.0 || area.h < 8.0 {
            return;
        }
        if self.lyrics.is_empty() {
            self.paint_empty(scene, text, area, unit, opacity, theme, icons);
            return;
        }
        self.prepare(text, area, unit);

        let Self {
            lyrics,
            metrics,
            motion,
            calm,
            clock,
            scratch,
            out,
            hits,
            held,
            ..
        } = self;
        let Some(m) = metrics.as_ref() else { return };
        if motion.len() != m.blocks.len() {
            return;
        }
        let colour = theme.roles.on_surface;
        let synced = lyrics.synced;
        let middle = area.y + area.h * 0.5;
        let fade = FADE * unit;
        let blur_limit = max_blur(unit);
        let calm = calm.position.clamp(0.0, 1.0);
        let feather = (m.px * 0.55).max(4.0);
        let bright_rest = lerp(DIM, 0.88, calm);

        for (index, block) in m.blocks.iter().enumerate() {
            if block.height <= 0.0 {
                continue;
            }
            let state = &motion[index];
            let top = middle + state.pos.position - block.height * 0.5;
            if top > area.bottom() || top + block.height < area.y {
                continue;
            }
            let focus = if synced { state.focus.position.clamp(0.0, 1.0) } else { 0.0 };
            let (rest, sung) = if synced {
                (bright_rest, lerp(bright_rest, 1.0, focus))
            } else {
                (0.92, 0.92)
            };
            let mut seen = 0.0f32;

            match block.kind {
                Kind::Text => {
                    for (r, row) in block.rows.iter().enumerate() {
                        let row_top = top + r as f32 * m.pitch;
                        // 0 at the edge of the view, 1 once clear of the fade.
                        let edge = ((row_top - area.y).min(area.bottom() - (row_top + m.pitch)) / fade).clamp(0.0, 1.0);
                        let mask = smoothstep(0.0, 1.0, edge);
                        seen = seen.max(mask);
                        let alpha = opacity * mask;
                        if alpha < 0.01 {
                            continue;
                        }
                        // Blur grows with the distance from the middle, and is
                        // gone from the line being sung and while scrolling.
                        let away = ((row_top + m.pitch * 0.5 - middle).abs() / (area.h * 0.5)).min(1.6);
                        let from = if synced { 0.12 } else { 0.62 };
                        let blur = smoothstep(from, 1.0, away) * blur_limit * (1.0 - 0.8 * calm) * (1.0 - focus);
                        let left = (area.x + (area.w - row.width) * 0.5).round();
                        let baseline = (row_top + m.pitch * 0.5 + m.px * 0.36).round();
                        let sweep = if synced && sung - rest > 0.01 {
                            Some(left + row.sweep(*clock))
                        } else {
                            None
                        };
                        let style = Style {
                            colour,
                            sung,
                            rest,
                            sweep,
                            feather,
                        };
                        let shape = Shape {
                            em: m.px,
                            focus,
                            sweep: sweep.unwrap_or(left - m.px * 4.0),
                            swell: SWELL + 0.09 * *held,
                            size: if synced { lerp(lerp(SMALL, 0.94, calm), 1.0, focus) } else { 1.0 },
                            centre: (area.x + area.w * 0.5, row_top + m.pitch * 0.5),
                        };
                        if let Some(x) = sweep.filter(|x| *x > left + 1.0 && focus > 0.05) {
                            // Light around the voice, trailing off behind it.
                            scratch.clear();
                            text.layout_blurred(&row.text, FACE, m.px, left, baseline, colour, blur_limit as u8, scratch);
                            out.clear();
                            for quad in scratch.iter() {
                                let behind = (x - quad.x - quad.w * 0.5) / m.px;
                                let near = if behind > 0.0 { (-behind / 2.4).exp() } else { smoothstep(-0.9, 0.0, behind) };
                                let glow = near * focus * (0.22 + 0.7 * *held) * alpha;
                                if glow > 0.01 {
                                    let mut quad = *quad;
                                    quad.color = theme.roles.primary.mix(colour, 0.35).with_alpha(glow.min(1.0));
                                    let middle = quad.x + quad.w * 0.5;
                                    shape.bend(&mut quad, middle);
                                    out.push(quad);
                                }
                            }
                            scene.push_text(out, Some(area));
                        }
                        let (lower, upper, mix) = blur_between(blur);
                        let mut layers = [(lower, 1.0 - mix), (upper, mix)];
                        if upper == lower {
                            layers[1].1 = 0.0;
                            layers[0].1 = 1.0;
                        }
                        for (level, weight) in layers {
                            if weight < 0.02 {
                                continue;
                            }
                            scratch.clear();
                            text.layout_blurred(&row.text, FACE, m.px, left, baseline, colour, level, scratch);
                            out.clear();
                            for quad in scratch.iter() {
                                let first = out.len();
                                emit(quad, &style, alpha * weight, out);
                                let centre = quad.x + quad.w * 0.5;
                                for piece in &mut out[first..] {
                                    shape.bend(piece, centre);
                                }
                            }
                            scene.push_text(out, Some(area));
                        }
                    }
                }
                Kind::Interlude => {
                    let edge = ((top - area.y).min(area.bottom() - (top + block.height)) / fade).clamp(0.0, 1.0);
                    let mask = smoothstep(0.0, 1.0, edge);
                    seen = mask;
                    let line = &lyrics.lines[index];
                    let span = (line.end - line.start).max(0.001);
                    let progress = ((*clock - line.start) / span).clamp(0.0, 1.0) as f32;
                    // They breathe, and draw together just before the voice.
                    let leaving = smoothstep(0.0, 0.7, (line.end - *clock) as f32);
                    let breath = 1.0 + 0.16 * ((*clock - line.start) * 2.4).sin() as f32;
                    let size = (8.0 * unit * breath * lerp(0.3, 1.0, leaving) * lerp(0.6, 1.0, focus)).max(2.0);
                    let step = 17.0 * unit * lerp(0.35, 1.0, leaving);
                    let first = area.x + (area.w - (step * 2.0 + size)) * 0.5;
                    let y = top + block.height * 0.5 - size * 0.5;
                    for dot in 0..3 {
                        let filled = (progress * 3.0 - dot as f32).clamp(0.0, 1.0);
                        let a = lerp(0.28, 0.95, smoothstep(0.0, 1.0, filled)) * opacity * mask;
                        if a >= 0.01 {
                            scene.push_solid(
                                Rect::new(first + dot as f32 * step, y, size, size),
                                size * 0.5,
                                colour.with_alpha(a),
                            );
                        }
                    }
                }
                Kind::Spacer => {}
            }

            if synced && block.kind == Kind::Text && seen > 0.3 {
                let rect = Rect::new(area.x, top, area.w, block.height).intersection(area);
                if !rect.is_empty() {
                    hits.push((rect, index));
                }
            }
        }
    }

    /// "No lyrics": one centred message instead of a blank card.
    fn paint_empty(
        &mut self,
        scene: &mut Scene,
        text: &mut TextEngine,
        area: Rect,
        u: f32,
        opacity: f32,
        theme: &Theme,
        icons: IconWeight,
    ) {
        let r = &theme.roles;
        let cx = area.x + area.w * 0.5;
        let cy = area.y + area.h * 0.40;
        let disc = 72.0 * u;
        scene.push_solid(
            Rect::new(cx - disc * 0.5, cy - disc * 0.5, disc, disc),
            disc * 0.5,
            r.container_highest.with_alpha(0.9 * opacity),
        );
        let mark = 32.0 * u;
        iconfont::draw(
            scene,
            text,
            Rect::new(cx - mark * 0.5, cy - mark * 0.5, mark, mark),
            glyph::QUOTES,
            iconfont::stroke_weight(icons),
            r.on_surface_variant.with_alpha(opacity),
        );
        for (line, face, px, offset, colour) in [
            ("No lyrics for this song", 1u8, 18.0 * u, disc * 0.5 + 34.0 * u, r.on_surface),
            (
                "Put a .lrc file next to it, with the same name",
                0u8,
                13.5 * u,
                disc * 0.5 + 60.0 * u,
                r.on_surface_variant,
            ),
        ] {
            let width = text.measure(line, face, px);
            self.scratch.clear();
            text.layout(
                line,
                face,
                px,
                (cx - width * 0.5).round(),
                (cy + offset).round(),
                colour.with_alpha(opacity),
                &mut self.scratch,
            );
            scene.push_text(&self.scratch, Some(area));
        }
    }
}

/// The sung line alone, for a bar: the letters rise and glow with the voice as
/// in the player, and the lines change places through a blur.
pub fn paint_bar(scene: &mut Scene, text: &mut TextEngine, area: Rect, unit: f32, lyrics: &Lyrics, time: f64, colour: Color, light: Color, icons: IconWeight) {
    let Some(mut now) = lyrics.active(time) else { return };
    // A short breath is no break: the line stays.
    while now > 0 && lyrics.lines[now].is_gap() && !lyrics.is_interlude(now) {
        now -= 1;
    }
    let px = (FONT * 0.66 * unit).round().max(8.0);
    let come = 1.0 - (1.0 - ((time - lyrics.lines[now].start) / 0.42).clamp(0.0, 1.0) as f32).powi(3);
    let mut scratch = Vec::new();
    let mut out: Vec<TextQuad> = Vec::new();
    // The one before leaves upwards while this one comes from below.
    let before = (come < 1.0 && now > 0).then(|| (0..now).rev().find(|&i| !lyrics.lines[i].is_gap() || lyrics.is_interlude(i))).flatten();
    for (index, focus, shift) in before.map(|i| (i, 1.0 - come, -come)).into_iter().chain([(now, come, 1.0 - come)]) {
        let line = &lyrics.lines[index];
        let middle = area.y + area.h * 0.5 + shift * area.h * 0.55;
        if line.is_gap() {
            let d = 16.0 * unit;
            crate::iconfont::draw(scene, text, Rect::new(area.x + (area.w - d) * 0.5, middle - d * 0.5, d, d), crate::iconfont::glyph::MUSIC_NOTES, icons, colour.with_alpha(0.7 * focus));
            continue;
        }
        let tokens: Vec<(&str, f64, f64)> = if line.words.is_empty() { guess_words(line) } else { line.words.iter().map(|w| (w.text.as_str(), w.start, w.end)).collect() };
        let row = {
            let advance = |c: char| text.glyph_metrics(FACE, c, px).map_or(0.0, |g| g.4);
            wrap(&tokens, f32::INFINITY, &advance).swap_remove(0)
        };
        let sweep = row.sweep(time);
        // One too long for the room moves along with the voice.
        let left = if row.width <= area.w { area.x + (area.w - row.width) * 0.5 } else { area.x - (sweep - area.w * 0.55).clamp(0.0, row.width - area.w) };
        let baseline = (middle + px * 0.36).round();
        let edge = 22.0 * unit;
        let (more_left, more_right) = (left < area.x - 0.5, left + row.width > area.right() + 0.5);
        let seen = |x: f32| {
            let l = if more_left { ((x - area.x) / edge).clamp(0.0, 1.0) } else { 1.0 };
            let r = if more_right { ((area.right() - x) / edge).clamp(0.0, 1.0) } else { 1.0 };
            l * r
        };
        let x = left + sweep;
        let shape = Shape { em: px, focus, sweep: x, swell: SWELL, size: lerp(SMALL, 1.0, focus), centre: (area.x + area.w * 0.5, middle) };
        let limit = max_blur(unit);
        if sweep > 1.0 {
            text.layout_blurred(&row.text, FACE, px, left.round(), baseline, colour, limit as u8, &mut scratch);
            for quad in &scratch {
                let letter = quad.x + quad.w * 0.5;
                let behind = (x - letter) / px;
                let near = if behind > 0.0 { (-behind / 2.4).exp() } else { smoothstep(-0.9, 0.0, behind) };
                let glow = near * focus * 0.45 * seen(letter);
                if glow > 0.01 {
                    let mut quad = *quad;
                    quad.color = light.with_alpha(glow);
                    shape.bend(&mut quad, letter);
                    out.push(quad);
                }
            }
            scene.push_text(&out, Some(area));
        }
        let style = Style { colour, sung: 1.0, rest: 0.5, sweep: Some(x), feather: (px * 0.55).max(4.0) };
        let (lower, upper, mix) = blur_between((1.0 - focus) * limit);
        for (level, weight) in [(lower, 1.0 - mix), (upper, mix)] {
            if weight < 0.02 {
                continue;
            }
            scratch.clear();
            out.clear();
            text.layout_blurred(&row.text, FACE, px, left.round(), baseline, colour, level, &mut scratch);
            for quad in &scratch {
                let first = out.len();
                let letter = quad.x + quad.w * 0.5;
                emit(quad, &style, focus * weight * seen(letter), &mut out);
                out[first..].iter_mut().for_each(|piece| shape.bend(piece, letter));
            }
            scene.push_text(&out, Some(area));
        }
        out.clear();
        scratch.clear();
    }
}

/// How one row is coloured: `sung` and `rest` are the brightness of the part
/// the highlight has passed and the part it has not, and `sweep` is where it
/// has reached (absolute x), with a soft edge `feather` wide each side.
struct Style {
    colour: Color,
    sung: f32,
    rest: f32,
    sweep: Option<f32>,
    feather: f32,
}

/// Where the letters of a row go once laid out: the whole row at its size, and
/// each letter lifted and swollen by how far the voice is past it.
struct Shape {
    em: f32,
    focus: f32,
    sweep: f32,
    swell: f32,
    size: f32,
    centre: (f32, f32),
}

impl Shape {
    /// `letter` is the middle of the glyph `quad` is (a part of).
    fn bend(&self, quad: &mut TextQuad, letter: f32) {
        let past = (self.sweep - letter) / self.em;
        let up = smoothstep(-0.35, 0.85, past) * self.focus * LIFT * self.em;
        // Grows as the voice comes, settles back behind it.
        let near = if past < 0.35 { smoothstep(-0.7, 0.35, past) } else { 1.0 - smoothstep(0.35, 2.2, past) };
        let k = 1.0 + near * self.focus * self.swell;
        let foot = self.centre.1 + self.em * 0.36;
        quad.x = letter + (quad.x - letter) * k;
        quad.y = foot + (quad.y - foot) * k - up;
        quad.w *= k;
        quad.h *= k;
        if self.size != 1.0 {
            quad.x = self.centre.0 + (quad.x - self.centre.0) * self.size;
            quad.y = self.centre.1 + (quad.y - self.centre.1) * self.size;
            quad.w *= self.size;
            quad.h *= self.size;
        }
    }
}

/// Add `quad` to `out`, coloured by where it is relative to the highlight. The
/// glyphs the soft edge crosses are cut into 2 px strips with a brightness
/// ramp, so the highlight moves smoothly through a letter instead of lighting
/// it up all at once. Strips are cut on whole pixels (so no texel is resampled)
/// while their brightness follows the exact position.
fn emit(quad: &TextQuad, style: &Style, layer: f32, out: &mut Vec<TextQuad>) {
    let mut put = |mut piece: TextQuad, brightness: f32| {
        let alpha = brightness * layer;
        if alpha >= 0.004 {
            piece.color = style.colour.with_alpha(alpha);
            out.push(piece);
        }
    };
    let Some(x) = style.sweep else {
        put(*quad, style.rest);
        return;
    };
    let (low, high) = (x - style.feather, x + style.feather);
    let right = quad.x + quad.w;
    if right <= low {
        put(*quad, style.sung);
        return;
    }
    if quad.x >= high {
        put(*quad, style.rest);
        return;
    }
    let (from, to) = (low.floor(), high.ceil());
    if let Some(piece) = quad.slice(quad.x, from) {
        put(piece, style.sung);
    }
    let mut a = from.max(quad.x.floor());
    let end = to.min(right);
    while a < end {
        let b = (a + 2.0).min(end);
        let t = smoothstep(0.0, 1.0, ((a + b) * 0.5 - low) / (high - low));
        if let Some(piece) = quad.slice(a, b) {
            put(piece, lerp(style.sung, style.rest, t));
        }
        a = b;
    }
    if let Some(piece) = quad.slice(to, right) {
        put(piece, style.rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(lyrics: &Lyrics) -> Vec<(f64, f64, &str)> {
        lyrics.lines.iter().map(|l| (l.start, l.end, l.text.as_str())).collect()
    }

    #[test]
    fn stamps_read_in_every_common_spelling() {
        assert_eq!(parse_time("00:12.34"), Some(12.34));
        assert_eq!(parse_time("01:02"), Some(62.0));
        assert_eq!(parse_time("1:02.5"), Some(62.5));
        assert_eq!(parse_time("00:12,340"), Some(12.34));
        assert_eq!(parse_time("02:03:50"), Some(123.5));
        assert_eq!(parse_time(" 00:07.00 "), Some(7.0));
        assert_eq!(parse_time("100:00.00"), Some(6000.0));
        for bad in ["", "ar:Artist", "00:1x", "12", "00:12.", "00:12.1234", ":12", "00:123", "-1:00"] {
            assert_eq!(parse_time(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn plain_text_keeps_order_and_paragraph_breaks_only() {
        let l = Lyrics::parse("\n\n[Verse 1]\nFirst line\nSecond   line\n\n\n[Chorus]\nSing it\n\n");
        assert!(!l.synced && !l.word_synced);
        let texts: Vec<&str> = l.lines.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["First line", "Second line", "", "Sing it"]);
        assert!(l.lines[2].is_gap(), "one break between the verses, none at the ends");
        assert_eq!(l.active(10.0), None, "plain text has no current line");
        assert!(!l.is_empty());
    }

    #[test]
    fn lrc_lines_get_times_and_each_ends_where_the_next_starts() {
        let l = Lyrics::parse(
            "[ti:Some Song]\n[ar:Someone]\n[00:12.34]Hello world\r\n[00:15.5]Next one\n[01:02]Last\n",
        );
        assert!(l.synced && !l.word_synced);
        let got = secs(&l);
        assert_eq!(got.len(), 3, "metadata lines are not lyrics");
        assert_eq!(got[0], (12.34, 15.5, "Hello world"));
        assert_eq!(got[1], (15.5, 62.0, "Next one"));
        assert_eq!(got[2].0, 62.0);
        assert!(got[2].1 > 62.0, "the last line still gets an end");
        assert!(l.lines.iter().all(|x| x.words.is_empty()));
    }

    #[test]
    fn several_stamps_repeat_a_line_and_the_file_is_sorted() {
        let l = Lyrics::parse("[00:50.00][00:10.00]Chorus\n[00:30.00]Verse\n");
        let got = secs(&l);
        assert_eq!(
            got.iter().map(|g| (g.0, g.2)).collect::<Vec<_>>(),
            [(10.0, "Chorus"), (30.0, "Verse"), (50.0, "Chorus")]
        );
        assert_eq!(l.active(9.9), None);
        assert_eq!(l.active(10.0), Some(0));
        assert_eq!(l.active(29.99), Some(0));
        assert_eq!(l.active(30.0), Some(1));
        assert_eq!(l.active(9999.0), Some(2));
    }

    #[test]
    fn a_positive_offset_shows_lyrics_sooner_and_never_before_zero() {
        let l = Lyrics::parse("[offset:+500]\n[00:01.00]A\n[00:00.20]B\n[00:03.00]C");
        let starts: Vec<f64> = l.lines.iter().map(|x| x.start).collect();
        assert_eq!(starts, [0.0, 0.5, 2.5]);
        let late = Lyrics::parse("[offset:-1000]\n[00:01.00]A");
        assert_eq!(late.lines[0].start, 2.0);
    }

    #[test]
    fn enhanced_lines_carry_a_time_for_every_word() {
        let l = Lyrics::parse("[00:12.00]<00:12.00>Hel<00:12.30>lo <00:12.60>wor<00:13.00>ld<00:13.40>\n[00:20.00]Plain line");
        assert!(l.synced && l.word_synced);
        let line = &l.lines[0];
        assert_eq!(line.text, "Hello world");
        let got: Vec<(f64, f64, &str)> = line.words.iter().map(|w| (w.start, w.end, w.text.as_str())).collect();
        assert_eq!(
            got,
            [(12.0, 12.3, "Hel"), (12.3, 12.6, "lo "), (12.6, 13.0, "wor"), (13.0, 13.4, "ld")]
        );
        assert!(l.lines[1].words.is_empty(), "a line without word stamps is timed as a whole");
        // The words always spell the line.
        let spelled: String = line.words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(spelled, line.text);
    }

    #[test]
    fn the_last_word_is_not_stretched_over_a_long_pause() {
        let l = Lyrics::parse("[00:10.00]<00:10.00>Hello <00:10.50>there\n[00:40.00]Later");
        let words = &l.lines[0].words;
        assert_eq!(words[0].end, 10.5);
        assert!(words[1].end > 10.5 && words[1].end <= 13.0, "ends at {}", words[1].end);
        assert!(l.lines[0].end >= 40.0);
    }

    #[test]
    fn word_stamps_alone_time_a_line_and_voice_labels_are_dropped() {
        let l = Lyrics::parse("<00:05.00>One <00:06.00>two\n[00:09.00]v1: <00:09.00>Three <00:09.50>four");
        assert!(l.synced && l.word_synced);
        assert_eq!(l.lines[0].start, 5.0);
        assert_eq!(l.lines[0].text, "One two");
        assert_eq!(l.lines[1].text, "Three four");
        assert_eq!(l.lines[1].words[1].start, 9.5);
    }

    #[test]
    fn brackets_that_are_not_stamps_stay_in_the_text() {
        let l = Lyrics::parse("[00:01.00]Hey hey [x2] I <3 you\n[00:05.00][Chorus] la la");
        assert_eq!(l.lines[0].text, "Hey hey [x2] I <3 you");
        assert_eq!(l.lines[1].text, "la la");
        // Square-bracket stamps inside a line also time words.
        let w = Lyrics::parse("[00:01.00]one [00:01.50]two");
        assert_eq!(w.lines[0].words.len(), 2);
        assert_eq!(w.lines[0].words[1].start, 1.5);
    }

    #[test]
    fn a_bare_stamp_is_a_gap_and_a_long_one_is_an_interlude() {
        let l = Lyrics::parse("[00:00.00]\n[00:12.00]First\n[00:15.00]\n[00:16.00]Second\n[00:30.00]\n[00:40.00]Third");
        assert!(l.lines[0].is_gap() && l.is_interlude(0), "12 s of intro");
        assert!(l.lines[2].is_gap() && !l.is_interlude(2), "a 1 s breath is not drawn");
        assert!(l.lines[4].is_gap() && l.is_interlude(4), "10 s break");
        assert!(!l.is_interlude(1), "text is never an interlude");
        assert!(!l.is_empty());
        assert!(Lyrics::parse("[00:00.00]\n[00:05.00]").is_empty());
    }

    #[test]
    fn odd_input_is_harmless() {
        assert!(Lyrics::parse("").is_empty());
        assert!(Lyrics::parse("\u{feff}\r\n\r\n").is_empty());
        assert!(Lyrics::parse("[ar:x]\n[ti:y]\n[offset:100]").is_empty());
        let l = Lyrics::parse("[00:01.00]ok\n[broken\n[00:02.00");
        assert_eq!(l.lines.iter().filter(|x| !x.is_gap()).count(), 1);
        let huge = "[00:01.00]x\n".repeat(MAX_LINES * 2);
        assert!(Lyrics::parse(&huge).lines.len() <= MAX_LINES);
        // Non-ASCII text and multi-byte characters next to stamps.
        let l = Lyrics::parse("[00:01.00]<00:01.00>Zażółć <00:01.50>gęślą jaźń");
        assert_eq!(l.lines[0].text, "Zażółć gęślą jaźń");
        assert_eq!(l.lines[0].words.len(), 2);
    }

    fn fixed(_: char) -> f32 {
        10.0
    }

    #[test]
    fn lines_wrap_at_spaces_and_never_run_past_the_width() {
        let tokens = [("the quick brown fox jumps", 0.0, 0.0)];
        let rows = wrap(&tokens, 105.0, &fixed);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["the quick", "brown fox", "jumps"]);
        for row in &rows {
            assert!(row.width <= 105.0, "{} is {}", row.text, row.width);
            assert_eq!(row.width, row.text.chars().count() as f32 * 10.0);
            assert!(!row.text.starts_with(' ') && !row.text.ends_with(' '));
        }
        // A word wider than a row is cut by characters instead of overflowing.
        let rows = wrap(&[("abcdefghijklmnop", 0.0, 0.0)], 50.0, &fixed);
        let texts: Vec<&str> = rows.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["abcde", "fghij", "klmno", "p"]);
        // Nothing to say is still one (empty) row, so a block has a height.
        assert_eq!(wrap(&[], 50.0, &fixed).len(), 1);
    }

    #[test]
    fn the_highlight_moves_evenly_through_a_word_and_waits_between_words() {
        // "ab " sung 10..11, then a pause, then "cd" sung 12..14.
        let tokens = [("ab ", 10.0, 11.0), ("cd", 12.0, 14.0)];
        let rows = wrap(&tokens, 1000.0, &fixed);
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.sweep(9.0), 0.0, "nothing before the first word");
        assert_eq!(row.sweep(10.0), 0.0);
        assert!((row.sweep(10.5) - 15.0).abs() < 1e-3, "halfway through 'ab '");
        assert!((row.sweep(11.0) - 30.0).abs() < 1e-3, "whole of 'ab ' sung");
        assert!((row.sweep(11.9) - 30.0).abs() < 1e-3, "waits in the pause");
        assert!((row.sweep(13.0) - 40.0).abs() < 1e-3, "halfway through 'cd'");
        assert_eq!(row.sweep(99.0), row.width);
        // Never moves backwards.
        let mut last = -1.0;
        for step in 0..400 {
            let x = row.sweep(9.0 + step as f64 * 0.0125);
            assert!(x >= last, "went back at step {step}");
            last = x;
        }
        // A line timed only as a whole is lit all at once when it starts.
        let whole = &wrap(&[("hello there", 5.0, 5.0)], 1000.0, &fixed)[0];
        assert_eq!(whole.sweep(4.99), 0.0);
        assert_eq!(whole.sweep(5.01), whole.width);
    }

    #[test]
    fn a_sung_line_split_over_rows_lights_row_by_row() {
        let rows = wrap(&[("aaaa bbbb cccc", 0.0, 12.0)], 90.0, &fixed);
        assert_eq!(rows.len(), 2, "{:?}", rows.iter().map(|r| &r.text).collect::<Vec<_>>());
        // Row one (9 of 14 chars' width incl. space) is done before row two starts.
        assert_eq!(rows[0].sweep(0.0), 0.0);
        assert!(rows[0].sweep(5.0) > 0.0 && rows[0].sweep(5.0) < rows[0].width);
        assert_eq!(rows[0].sweep(9.0 / 14.0 * 12.0 + 0.01), rows[0].width);
        assert_eq!(rows[1].sweep(3.0), 0.0, "row two waits for row one");
        assert_eq!(rows[1].sweep(12.0), rows[1].width);
    }

    #[test]
    fn a_line_without_word_times_is_sung_by_its_syllables() {
        assert_eq!([syllables("Słowo"), syllables("beautiful"), syllables("hmm"), syllables("사랑")], [2.0, 3.0, 1.0, 2.0]);
        let l = Lyrics::parse("[00:10.00]a beautiful day\n[00:12.00]x\n[00:40.00]y\n");
        let w = guess_words(&l.lines[0]);
        assert_eq!(w.len(), 3);
        assert!(w[1].2 - w[1].1 > (w[0].2 - w[0].1) * 2.0);
        assert!(w[0].1 == 10.0 && w[2].2 < 12.0 && w.windows(2).all(|p| p[0].2 == p[1].1));
        // Not stretched over the half minute of music after it.
        assert!(guess_words(&l.lines[1])[0].2 < 13.0);
    }

    #[test]
    fn blur_levels_are_chosen_between_the_two_nearest() {
        assert_eq!(blur_between(0.0), (0, 1, 0.0));
        assert_eq!(blur_between(1.0), (1, 2, 0.0));
        let (lo, hi, f) = blur_between(3.0);
        assert_eq!((lo, hi), (2, 4));
        assert!((f - 0.5).abs() < 1e-6);
        assert_eq!(blur_between(12.0), (12, 12, 0.0), "no level above the last");
        assert_eq!(blur_between(-3.0).0, 0);
        assert_eq!(max_blur(1.0), 6.0);
        assert_eq!(max_blur(2.0), 12.0);
        assert_eq!(max_blur(3.0), 12.0);
        assert!(max_blur(0.5) >= 2.0);
        assert!(LEVELS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn the_clock_follows_the_player_smoothly_and_snaps_on_a_seek() {
        let mut v = LyricsView::new();
        v.set(Lyrics::parse("[00:01.00]a\n[00:05.00]b\n[00:09.00]c"));
        v.tick(0.016, true, 2.0);
        assert_eq!(v.clock(), 2.0, "the first tick adopts the player's time");
        assert_eq!(v.active(), Some(0));
        // A poll that is a little behind does not make time jump back.
        let mut before = v.clock();
        for _ in 0..30 {
            v.tick(0.016, true, before - 0.05 + 0.016);
            assert!(v.clock() >= before - 0.01, "clock went back: {} -> {}", before, v.clock());
            before = v.clock();
        }
        // A seek (more than a second away) is followed at once.
        v.tick(0.016, true, 6.0);
        assert_eq!(v.clock(), 6.0);
        assert_eq!(v.active(), Some(1));
        // Paused: exactly the player's position.
        v.tick(0.016, false, 9.5);
        assert_eq!(v.clock(), 9.5);
        assert_eq!(v.active(), Some(2));
    }
}
