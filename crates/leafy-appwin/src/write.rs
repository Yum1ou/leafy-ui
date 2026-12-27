//! Writer: documents on real pages, `.docx`, Markdown and plain text, and
//! PDF out of all of them (`docs.rs` knows how).

use crate::app::{sym, App, Cursor, Cx, Ev, Key, Ui, BTN_LEFT, BTN_RIGHT};
use crate::docs::{self, Doc, Kind, List, Look, Pages, Para, Pic, Pos};
use crate::kit::{self, Browse, Browsed, Hits, Popup};
use crate::office::{self, Face};
use crate::pdfout::jpeg_size;
use crate::textedit::{clipboard_get, clipboard_set, find_all, TextEdit};
use crate::ui::{self, glyph};
use leafy_core::i18n::{counted, t};
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::{png, Corners, TextEngine};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

const GAP: f32 = 18.0;

pub mod g {
    pub const BOLD: char = '\u{e5be}';
    pub const ITALIC: char = '\u{e5c0}';
    pub const UNDER: char = '\u{e5c4}';
    pub const STRIKE: char = '\u{e5c2}';
    pub const LETTERS: char = '\u{e6ee}';
    pub const MARK: char = '\u{ec76}';
    pub const ALIGN: [char; 4] = ['\u{e484}', '\u{e480}', '\u{e486}', '\u{e482}'];
    pub const DOTS: char = '\u{e2f2}';
    pub const NUMBERS: char = '\u{e2f6}';
    pub const TABLE: char = '\u{e476}';
    pub const BREAK: char = '\u{e704}';
    pub const PDF: char = '\u{e702}';
    pub const SAVE: char = '\u{e248}';
    pub const OPEN: char = '\u{e256}';
    pub const UNDO: char = '\u{e08a}';
    pub const REDO: char = '\u{e08c}';
    pub const MOON: char = '\u{e330}';
    pub const SUN: char = '\u{e472}';
    pub const DOWN: char = '\u{e136}';
}

pub const KINDS: [&str; 6] = ["Text", "Title", "Heading 1", "Heading 2", "Heading 3", "Quote"];
pub const FACES: [&str; 3] = ["Sans", "Serif", "Mono"];
pub const SIZES: [&str; 14] = ["8", "9", "10", "11", "12", "14", "16", "18", "20", "24", "28", "36", "48", "72"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Do {
    New,
    Open,
    Save,
    SaveAs,
    Pdf,
    Undo,
    Redo,
    Bold,
    Italic,
    Under,
    Strike,
    Inks(bool),
    Ink(bool, Option<Color>),
    Align(u8),
    Bullets(List),
    Pick(u8),
    Kind(Kind),
    Face(Face),
    Size(u8),
    Picture,
    Table,
    Break,
    Row(bool, bool),
    Paper,
    Zoom(i8),
    Copy,
    Cut,
    Paste,
    All,
    Next(bool),
    CloseFind,
    Grip,
}

pub struct Writer {
    pub doc: Doc,
    pages: Pages,
    stale: bool,
    path: Option<PathBuf>,
    pub at: Pos,
    pub from: Pos,
    /// The look chosen for what is typed next.
    next: Option<Look>,
    goal: Option<f32>,
    undo: Vec<(Doc, Pos)>,
    redo: Vec<(Doc, Pos)>,
    /// Where the last typed letter ended: more of them are one step.
    typing: Option<Pos>,
    dirty: bool,
    zoom: f32,
    scroll: f32,
    view: Rect,
    scale: f32,
    hits: Hits<Do>,
    popup: Option<Popup<Do>>,
    browse: Option<(Browse, u8)>,
    find: Option<TextEdit>,
    find_at: Rect,
    drag: bool,
    grip: Option<(f32, f32)>,
    clicks: (u8, Option<Instant>, (f32, f32)),
    reveal: bool,
    taken: Option<(String, Vec<Para>)>,
    shown: HashMap<*const Vec<u8>, Option<Arc<png::Image>>>,
    status: Option<(String, Instant)>,
    white: bool,
    words: usize,
}

fn unsaved() -> PathBuf {
    leafy_core::paths::data_dir().join("write-unsaved.docx")
}

/// A picture out of its file's bytes.
pub fn decode(data: &[u8]) -> Option<png::Image> {
    if let Some(i) = png::decode_png(data) {
        return Some(i);
    }
    let f = std::env::temp_dir().join(format!("leafy-pic-{}-{:p}", std::process::id(), data.as_ptr()));
    std::fs::write(&f, data).ok()?;
    let i = png::load_image(&f);
    let _ = std::fs::remove_file(&f);
    i
}

/// PNG or JPEG bytes of any picture file, and its size.
pub fn picture_file(p: &Path) -> Option<(Vec<u8>, f32, f32)> {
    let d = std::fs::read(p).ok()?;
    if let Some((w, h, _)) = jpeg_size(&d) {
        return Some((d, w as f32, h as f32));
    }
    if let Some(i) = png::decode_png(&d) {
        return Some((d, i.width as f32, i.height as f32));
    }
    let i = png::load_image(p)?;
    Some((png::encode_png(i.width, i.height, &i.rgba), i.width as f32, i.height as f32))
}

impl Writer {
    /// Only the words of `doc`: a shape's text being written.
    pub fn on(doc: Doc) -> Writer {
        Writer {
            doc,
            pages: Pages::default(),
            stale: true,
            path: None,
            at: (0, 0),
            from: (0, 0),
            next: None,
            goal: None,
            undo: Vec::new(),
            redo: Vec::new(),
            typing: None,
            dirty: false,
            zoom: 1.0,
            scroll: 0.0,
            view: Rect::default(),
            scale: 1.0,
            hits: Hits::new(),
            popup: None,
            browse: None,
            find: None,
            find_at: Rect::default(),
            drag: false,
            grip: None,
            clicks: (0, None, (0.0, 0.0)),
            reveal: false,
            taken: None,
            shown: HashMap::new(),
            status: None,
            white: false,
            words: 0,
        }
    }

    pub fn new(file: Option<PathBuf>) -> Writer {
        let mut w = Writer::on(Doc::default());
        match file {
            Some(f) => w.open(&f),
            None if !cfg!(test) => {
                if let Some(d) = std::fs::read(unsaved()).ok().and_then(|z| docs::open_docx(&z)) {
                    w.doc = d;
                    w.dirty = true;
                    w.say(t("Restored unsaved changes").into());
                }
            }
            None => {}
        }
        w
    }

    fn say(&mut self, s: String) {
        self.status = Some((s, Instant::now()));
    }

    fn is(p: &Path, exts: &[&str]) -> bool {
        p.extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
    }

    fn open(&mut self, p: &Path) {
        let doc = if !p.exists() {
            Some(Doc::default())
        } else {
            std::fs::read(p).ok().and_then(|b| if Self::is(p, &["docx", "docm", "dotx"]) { docs::open_docx(&b) } else { String::from_utf8(b).ok().map(|s| docs::read_text(&s, Self::is(p, &["md", "markdown"]))) })
        };
        let Some(doc) = doc else { return self.say(format!("{}: {}", t("Cannot open"), p.display())) };
        (self.doc, self.path, self.dirty, self.stale) = (doc, Some(p.to_path_buf()), false, true);
        (self.at, self.from, self.scroll, self.next, self.typing) = ((0, 0), (0, 0), 0.0, None, None);
        self.undo.clear();
        self.redo.clear();
        self.shown.clear();
    }

    fn save(&mut self, p: PathBuf) {
        let plain = Self::is(&p, &["md", "markdown", "txt"]);
        let p = if plain || Self::is(&p, &["docx"]) { p } else { p.with_extension("docx") };
        let done = if plain { leafy_core::fsio::save(&p, docs::write_text(&self.doc, !Self::is(&p, &["txt"])).as_bytes()) } else { docs::save_docx(&self.doc, &p) };
        match done {
            Ok(()) => {
                self.say(t("Saved").into());
                (self.path, self.dirty) = (Some(p), false);
                let _ = std::fs::remove_file(unsaved());
            }
            Err(e) => self.say(format!("{}: {e}", t("Not saved"))),
        }
    }

    fn fresh(&mut self, text: &mut TextEngine) {
        if self.stale {
            self.pages = Pages::new(&self.doc, text, std::mem::take(&mut self.pages));
            self.words = self.doc.paras.iter().map(|p| p.text.split_whitespace().count()).sum();
            self.stale = false;
        }
    }

    pub fn sel(&self) -> (Pos, Pos) {
        (self.at.min(self.from), self.at.max(self.from))
    }

    fn step(&mut self) {
        self.undo.push((self.doc.clone(), self.at));
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = None;
        (self.dirty, self.stale, self.reveal, self.goal) = (true, true, true, None);
    }

    pub fn back(&mut self, redo: bool) {
        let Some((doc, at)) = (if redo { &mut self.redo } else { &mut self.undo }).pop() else { return };
        let old = (std::mem::replace(&mut self.doc, doc), self.at);
        if redo { &mut self.undo } else { &mut self.redo }.push(old);
        self.go(at, false);
        (self.stale, self.dirty) = (true, true);
    }

    /// The caret to `at`, kept inside the text.
    pub fn go(&mut self, at: Pos, more: bool) {
        let i = at.0.min(self.doc.paras.len() - 1);
        let text = &self.doc.paras[i].text;
        let mut b = if at.0 > i { text.len() } else { at.1.min(text.len()) };
        while !text.is_char_boundary(b) {
            b -= 1;
        }
        self.at = (i, b);
        if !more {
            self.from = self.at;
        }
        (self.next, self.typing, self.reveal, self.goal) = (None, None, true, None);
    }

    pub fn look(&self) -> Look {
        let (a, b) = self.sel();
        self.next.unwrap_or_else(|| self.doc.paras[a.0].look(if a == b { a.1 } else { a.1 + 1 }))
    }

    fn typed(&mut self, s: &str) {
        let look = self.look();
        let (a, b) = self.sel();
        let more = a == b && self.typing == Some(a) && !s.starts_with([' ', '\n']);
        if more {
            (self.dirty, self.stale, self.reveal, self.goal) = (true, true, true, None);
        } else {
            self.step();
        }
        let a = if a == b { a } else { self.doc.delete(a, b) };
        // `- `, `1. ` and `# ` at the start make a list or a heading.
        if s == " " && self.doc.paras[a.0].kind == Kind::Body && self.doc.paras[a.0].list == List::No && self.doc.paras[a.0].spot.is_none() {
            let before = self.doc.paras[a.0].text[..a.1].to_string();
            let as_what = match before.as_str() {
                "-" | "*" => Some((Kind::Body, List::Dots)),
                "1." | "1)" => Some((Kind::Body, List::Numbers)),
                "#" => Some((Kind::H1, List::No)),
                "##" => Some((Kind::H2, List::No)),
                "###" => Some((Kind::H3, List::No)),
                _ => None,
            };
            if let Some((kind, list)) = as_what {
                let p = self.doc.para(a.0);
                p.remove(0..a.1);
                if kind != Kind::Body {
                    p.set_kind(kind);
                }
                p.list = list;
                return self.go((a.0, 0), false);
            }
        }
        let end = self.doc.insert(a, s, look);
        (self.at, self.from) = (end, end);
        self.typing = Some(end);
        self.next = Some(look);
    }

    /// The place one letter (or word) before or after.
    pub fn near(&self, at: Pos, back: bool, word: bool) -> Pos {
        let text = &self.doc.paras[at.0].text;
        if back && at.1 == 0 {
            return if at.0 == 0 { at } else { (at.0 - 1, self.doc.paras[at.0 - 1].text.len()) };
        }
        if !back && at.1 == text.len() {
            return if at.0 + 1 == self.doc.paras.len() { at } else { (at.0 + 1, 0) };
        }
        let part = if back { &text[..at.1] } else { &text[at.1..] };
        let size = |c: char| c.len_utf8();
        let n: usize = if !word {
            if back { part.chars().next_back().map_or(0, size) } else { part.chars().next().map_or(0, size) }
        } else if back {
            let gap: usize = part.chars().rev().take_while(|c| !c.is_alphanumeric()).map(size).sum();
            gap + part[..part.len() - gap].chars().rev().take_while(|c| c.is_alphanumeric()).map(size).sum::<usize>()
        } else {
            let w: usize = part.chars().take_while(|c| c.is_alphanumeric()).map(size).sum();
            w + part[w..].chars().take_while(|c| !c.is_alphanumeric()).map(size).sum::<usize>()
        };
        (at.0, if back { at.1 - n } else { at.1 + n })
    }

    fn vertical(&mut self, text: &mut TextEngine, by: i32, more: bool) {
        self.fresh(text);
        let line = self.pages.line_of(self.at);
        let here = &self.pages.lines[line];
        let x = self.goal.unwrap_or_else(|| self.pages.start(&self.doc, line).0 + self.pages.x_of(&self.doc, text, line, self.at.1));
        // In a table: the cell above or below, not beside.
        let (page, y, room) = (here.page, here.y, here.room);
        let mut to = line as i64;
        loop {
            to += by.signum() as i64;
            let Some(l) = usize::try_from(to).ok().and_then(|i| self.pages.lines.get(i)) else { break };
            let beside = l.page == page && (l.y - y).abs() < 0.5 || self.doc.paras[l.para].spot.is_some() && !(l.x - 1.0..l.x + l.room + 11.0).contains(&x) && l.room < room + 1.0;
            if !beside {
                break;
            }
        }
        let steps = by.unsigned_abs() as i64 - 1;
        let to = to + steps * by.signum() as i64;
        if to < 0 {
            return self.go((0, 0), more);
        }
        if to as usize >= self.pages.lines.len() {
            return self.go(self.doc.end(), more);
        }
        let i = self.pages.at_x(&self.doc, text, to as usize, x);
        self.go((self.pages.lines[to as usize].para, i), more);
        self.goal = Some(x);
    }

    fn restyle(&mut self, f: impl Fn(&mut Look)) {
        let (a, b) = self.sel();
        if a == b {
            let mut l = self.look();
            f(&mut l);
            if self.doc.paras[a.0].text.is_empty() {
                self.step();
                self.doc.para(a.0).style(0..0, |x| *x = l);
            }
            self.next = Some(l);
            return;
        }
        self.step();
        for i in a.0..=b.0 {
            let (x, y) = (if i == a.0 { a.1 } else { 0 }, if i == b.0 { b.1 } else { self.doc.paras[i].text.len() });
            if x < y || self.doc.paras[i].text.is_empty() {
                self.doc.para(i).style(x..y, &f);
            }
        }
    }

    fn reshape(&mut self, f: impl Fn(&mut Para)) {
        self.step();
        let (a, b) = self.sel();
        for i in a.0..=b.0 {
            f(self.doc.para(i));
        }
    }

    fn folder(&self) -> PathBuf {
        self.path.as_ref().and_then(|p| p.parent()).map_or_else(|| leafy_core::paths::user_dir("DOCUMENTS", "Documents"), Path::to_path_buf)
    }

    fn name(&self, ext: &str) -> String {
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned());
        format!("{}.{ext}", stem.unwrap_or_else(|| {
            // A new one is called by its first words.
            let first: String = self.doc.paras.iter().map(|p| p.text.trim()).find(|t| !t.is_empty()).unwrap_or(t("Document")).chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).take(40).collect();
            first.trim().to_string()
        }))
    }

    fn add_picture(&mut self, p: &Path) {
        let Some((data, w, h)) = picture_file(p) else { return self.say(format!("{}: {}", t("Cannot open"), p.display())) };
        self.step();
        let room = self.doc.size.0 - self.doc.margin[0] - self.doc.margin[2];
        let k = (room / (w * 0.75)).min(1.0) * 0.75;
        let mut at = self.at.0;
        while self.doc.paras[at].spot.is_some() && at + 1 < self.doc.paras.len() {
            at += 1;
        }
        let pic = Para { pic: Some(Pic { data: Arc::new(data), w: w * k, h: h * k }), align: 1, ..Para::default() };
        let i = if self.doc.paras[at].text.is_empty() && self.doc.paras[at].spot.is_none() { at } else { at + 1 };
        self.doc.paras.insert(i, Rc::new(pic));
        if i + 1 == self.doc.paras.len() {
            self.doc.paras.push(Rc::default());
        }
        self.go((i + 1, 0), false);
    }

    pub fn act(&mut self, text: &mut TextEngine, d: Do) {
        let l = self.look();
        let here = self.doc.paras[self.at.0].clone();
        match d {
            Do::New => {
                self.step();
                (self.doc, self.path, self.dirty) = (Doc::default(), None, false);
                self.go((0, 0), false);
            }
            Do::Open => self.browse = Some((Browse::open("Open a document", &self.folder(), vec!["docx", "docm", "dotx", "md", "markdown", "txt"]), 0)),
            Do::Save => match self.path.clone() {
                Some(p) => self.save(p),
                None => self.act(text, Do::SaveAs),
            },
            Do::SaveAs => self.browse = Some((Browse::save("Save as", &self.folder(), &self.name("docx")), 1)),
            Do::Pdf => self.browse = Some((Browse::save("Save as PDF", &self.folder(), &self.name("pdf")), 2)),
            Do::Picture => self.browse = Some((Browse::open("Insert a picture", &leafy_core::paths::user_dir("PICTURES", "Pictures"), vec!["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "avif", "heic", "tiff"]), 3)),
            Do::Undo => self.back(false),
            Do::Redo => self.back(true),
            Do::Bold => self.restyle(|x| x.bold = !l.bold),
            Do::Italic => self.restyle(|x| x.italic = !l.italic),
            Do::Under => self.restyle(|x| x.under = !l.under),
            Do::Strike => self.restyle(|x| x.strike = !l.strike),
            Do::Ink(mark, c) => self.restyle(|x| if mark { x.mark = c } else { x.ink = c }),
            Do::Align(a) => self.reshape(|p| p.align = a),
            Do::Bullets(b) => self.reshape(|p| if p.spot.is_none() { p.list = if here.list == b { List::No } else { b } }),
            Do::Kind(k) => self.reshape(|p| p.set_kind(k)),
            Do::Face(f) => self.restyle(|x| x.face = f),
            Do::Size(i) => {
                let v = SIZES[i as usize].parse().unwrap_or(11.0);
                self.restyle(|x| x.size = v);
            }
            Do::Table => {
                self.step();
                let mut at = self.at.0;
                if let Some((r, _, _)) = self.doc.table(at) {
                    at = r.end;
                }
                self.doc.add_table(at, 3, 3);
                self.go((at + 1, 0), false);
            }
            Do::Row(row, add) => {
                self.step();
                if let Some(i) = self.doc.reshape(self.at.0, row, add) {
                    self.go((i, 0), false);
                }
            }
            Do::Break if here.spot.is_none() => {
                self.step();
                let at = self.doc.enter(self.at);
                self.doc.para(at.0).fresh = true;
                self.go(at, false);
            }
            Do::Break => {}
            Do::Paper => self.white = !self.white,
            Do::Zoom(z) => self.zoom = if z == 0 { 1.0 } else { (self.zoom * 1.15f32.powi(z as i32)).clamp(0.4, 4.0) },
            Do::Copy | Do::Cut => {
                let (a, b) = self.sel();
                if a == b {
                    return;
                }
                let words = self.doc.words(a, b);
                if !cfg!(test) {
                    clipboard_set(&words);
                }
                self.taken = Some((words, self.doc.copy(a, b)));
                if d == Do::Cut {
                    self.step();
                    let at = self.doc.delete(a, b);
                    self.go(at, false);
                }
            }
            Do::Paste => self.paste(clipboard_get()),
            Do::All => {
                self.go((0, 0), false);
                self.go(self.doc.end(), true);
                self.reveal = false;
            }
            Do::Next(back) => self.search(back),
            Do::CloseFind => self.find = None,
            Do::Inks(_) | Do::Pick(_) | Do::Grip => {}
        }
    }

    pub fn paste(&mut self, words: Option<String>) {
        let ours = self.taken.clone().filter(|k| words.as_ref().is_none_or(|w| w.replace('\r', "") == k.0));
        if ours.is_none() && words.is_none() {
            return;
        }
        let look = self.look();
        self.step();
        let (a, b) = self.sel();
        let at = if a == b { a } else { self.doc.delete(a, b) };
        let end = match (ours, words) {
            (Some((_, p)), _) => self.doc.paste(at, &p),
            (_, Some(w)) => self.doc.insert(at, &w.replace('\r', ""), look),
            _ => at,
        };
        self.go(end, false);
    }

    fn search(&mut self, back: bool) {
        let Some(what) = self.find.as_ref().map(|f| f.text.clone()).filter(|f| !f.is_empty()) else { return };
        let all: Vec<(Pos, Pos)> = self.doc.paras.iter().enumerate().flat_map(|(i, p)| find_all(&p.text, &what, false).into_iter().map(move |(a, b)| ((i, a), (i, b)))).collect();
        let (a, b) = self.sel();
        let hit = if back { all.iter().rev().find(|h| h.1 <= a).or(all.last()) } else { all.iter().find(|h| h.0 >= b).or(all.first()) };
        match hit {
            Some(&(a, b)) => {
                self.go(a, false);
                self.go(b, true);
            }
            None => self.say(t("Nothing found").into()),
        }
    }

    pub fn key(&mut self, cx: &mut Cx, k: &Key) {
        cx.redraw();
        if let Some(f) = self.find.as_mut() {
            match k.sym {
                sym::ESCAPE => self.find = None,
                sym::RETURN | sym::KP_ENTER | sym::F3 => self.search(k.shift),
                _ => {
                    f.key(cx.text, k);
                }
            }
            return;
        }
        let here = self.doc.paras[self.at.0].clone();
        let (a, b) = self.sel();
        match k.sym {
            sym::LEFT | sym::RIGHT => {
                let back = k.sym == sym::LEFT;
                let to = if a != b && !k.shift && !k.ctrl { if back { a } else { b } } else { self.near(self.at, back, k.ctrl) };
                self.go(to, k.shift);
            }
            sym::UP => self.vertical(cx.text, -1, k.shift),
            sym::DOWN => self.vertical(cx.text, 1, k.shift),
            sym::PAGE_UP => self.vertical(cx.text, -25, k.shift),
            sym::PAGE_DOWN => self.vertical(cx.text, 25, k.shift),
            sym::HOME if k.ctrl => self.go((0, 0), k.shift),
            sym::END if k.ctrl => self.go(self.doc.end(), k.shift),
            sym::HOME | sym::END => {
                self.fresh(cx.text);
                let line = self.pages.line_of(self.at);
                let l = &self.pages.lines[line];
                let i = if k.sym == sym::HOME { l.line().range.start } else {
                    let r = l.line().range.clone();
                    if l.n + 1 < l.line.len() { r.start + here.text[r].trim_end().len() } else { r.end }
                };
                self.go((self.at.0, i), k.shift);
            }
            sym::BACKSPACE | sym::DELETE => {
                let back = k.sym == sym::BACKSPACE;
                if a != b {
                    self.step();
                    let at = self.doc.delete(a, b);
                    return self.go(at, false);
                }
                // At a list's start: out of the list first.
                if back && a.1 == 0 && (here.list != List::No || here.level > 0) {
                    return self.reshape(|p| (p.list, p.level) = (List::No, 0));
                }
                if back && a.1 == 0 && here.fresh {
                    return self.reshape(|p| p.fresh = false);
                }
                let to = self.near(self.at, back, k.ctrl);
                let (a, b) = (to.min(self.at), to.max(self.at));
                if a == b || (a.0 != b.0 && (self.doc.paras[a.0].spot.is_some() || self.doc.paras[b.0].spot.is_some())) {
                    return;
                }
                self.step();
                if self.doc.paras[a.0].pic.is_some() && a.0 != b.0 {
                    // The picture goes, not the line after it.
                    self.doc.paras.remove(a.0);
                    return self.go((a.0, 0), false);
                }
                let at = self.doc.delete(a, b);
                self.go(at, false);
            }
            sym::RETURN | sym::KP_ENTER if k.ctrl => self.act(cx.text, Do::Break),
            sym::RETURN | sym::KP_ENTER => {
                if here.list != List::No && here.text.is_empty() {
                    return self.reshape(|p| (p.list, p.level) = (List::No, 0));
                }
                if k.shift && here.spot.is_none() {
                    let l = self.look();
                    self.step();
                    let at = if a == b { a } else { self.doc.delete(a, b) };
                    self.doc.para(at.0).insert(at.1, "\n", l);
                    return self.go((at.0, at.1 + 1), false);
                }
                self.typed("\n");
            }
            sym::TAB => {
                if let Some((r, _, _)) = self.doc.table(self.at.0) {
                    let to = if k.shift { self.at.0.saturating_sub(1).max(r.start) } else { self.at.0 + 1 };
                    if to >= r.end && !k.shift {
                        self.act(cx.text, Do::Row(true, true));
                        return self.go((self.at.0 + 1, 0), false);
                    }
                    self.go((to, 0), false);
                    return self.go((to, usize::MAX), true);
                }
                if here.list != List::No || a != b || self.at.1 == 0 {
                    return self.reshape(|p| p.level = if k.shift { p.level.saturating_sub(1) } else { (p.level + 1).min(8) });
                }
                self.typed("\t");
            }
            sym::ESCAPE => self.from = self.at,
            c if k.ctrl => {
                let d = match char::from_u32(c).map(|c| c.to_ascii_lowercase()) {
                    Some('b') => Do::Bold,
                    Some('i') => Do::Italic,
                    Some('u') => Do::Under,
                    Some('a') => Do::All,
                    Some('c') => Do::Copy,
                    Some('x') => Do::Cut,
                    Some('v') => Do::Paste,
                    Some('z') if k.shift => Do::Redo,
                    Some('z') => Do::Undo,
                    Some('y') => Do::Redo,
                    Some('s') if k.shift => Do::SaveAs,
                    Some('s') => Do::Save,
                    Some('o') => Do::Open,
                    Some('n') => Do::New,
                    Some('p') => Do::Pdf,
                    Some('l') => Do::Align(0),
                    Some('e') => Do::Align(1),
                    Some('r') => Do::Align(2),
                    Some('j') => Do::Align(3),
                    Some('+' | '=') => Do::Zoom(1),
                    Some('-') => Do::Zoom(-1),
                    Some('0') => Do::Zoom(0),
                    Some('f') => {
                        let start = if a.0 == b.0 { self.doc.words(a, b) } else { String::new() };
                        let mut f = TextEdit::new(&start, false);
                        f.select_all();
                        self.find = Some(f);
                        return;
                    }
                    _ => return,
                };
                self.act(cx.text, d);
            }
            _ if !k.text.is_empty() && !k.alt && !k.text.chars().any(char::is_control) => self.typed(&k.text),
            _ => {}
        }
    }

    /// Pixels in one point.
    fn unit(&self) -> f32 {
        self.zoom * self.scale * 96.0 / 72.0
    }

    /// Where page `i` is in the window.
    fn page(&self, i: usize) -> Rect {
        let u = self.unit();
        let (w, h) = (self.doc.size.0 * u, self.doc.size.1 * u);
        let x = self.view.x + ((self.view.w - w) * 0.5).max(-(w - self.view.w).max(0.0) * 0.5);
        Rect::new(x.round(), (self.view.y + (GAP * self.scale) + i as f32 * (h + GAP * self.scale) - self.scroll).round(), w, h)
    }

    fn tall(&self) -> f32 {
        self.pages.count as f32 * (self.doc.size.1 * self.unit() + GAP * self.scale) + GAP * self.scale
    }

    fn scroll_to(&mut self, y: f32) {
        self.scroll = y.clamp(0.0, (self.tall() - self.view.h).max(0.0));
    }

    /// The place in the text under a point of the window.
    fn at_point(&mut self, text: &mut TextEngine, x: f32, y: f32) -> Pos {
        self.fresh(text);
        let u = self.unit();
        let page = (0..self.pages.count).find(|i| y < self.page(*i).bottom() + GAP * 0.5 * self.scale).unwrap_or(self.pages.count - 1);
        let r = self.page(page);
        let (px, py) = ((x - r.x) / u, (y - r.y) / u);
        let line = self.pages.line_at(page, px, py);
        let i = self.pages.at_x(&self.doc, text, line, px);
        (self.pages.lines[line].para, i)
    }

    fn reveal_caret(&mut self, text: &mut TextEngine) {
        let _ = text;
        let l = &self.pages.lines[self.pages.line_of(self.at)];
        let (page, y, h) = (l.page, l.y, l.line().h);
        let u = self.unit();
        let (top, pad) = (self.page(page).y + y * u, 24.0 * self.scale);
        let bottom = top + h * u;
        if top < self.view.y + pad {
            self.scroll_to(self.scroll - (self.view.y + pad - top));
        } else if bottom > self.view.bottom() - pad {
            self.scroll_to(self.scroll + bottom - self.view.bottom() + pad);
        }
    }

    fn picture(&mut self, pic: &Pic) -> Option<Arc<png::Image>> {
        self.shown
            .entry(Arc::as_ptr(&pic.data))
            .or_insert_with(|| {
                decode(&pic.data).map(|i| {
                    // As sharp as the page can show, no more.
                    let k = (1800.0 / i.width.max(i.height) as f32).min(1.0);
                    let (w, h) = (((i.width as f32 * k) as u32).max(1), ((i.height as f32 * k) as u32).max(1));
                    Arc::new(if k < 1.0 { png::resize_cover(&i, w, h) } else { i })
                })
            })
            .clone()
    }

    fn paint_tools(&mut self, ui: &mut Ui, area: Rect) -> f32 {
        let s = ui.scale;
        let l = self.look();
        let p = self.doc.paras[self.at.0].clone();
        let (h, left) = (36.0 * s, area.x + 14.0 * s);
        let (mut x, mut y) = (left, area.y + 10.0 * s);
        type B = (char, &'static str, bool, bool, Do);
        let groups: [&[B]; 5] = [
            &[(glyph::FILE, "New", false, true, Do::New), (g::OPEN, "Open", false, true, Do::Open), (g::SAVE, "Save", false, true, Do::Save), (g::PDF, "Save as PDF", false, true, Do::Pdf), (g::UNDO, "Undo", false, !self.undo.is_empty(), Do::Undo), (g::REDO, "Redo", false, !self.redo.is_empty(), Do::Redo)],
            &[(g::BOLD, "Bold", l.bold, true, Do::Bold), (g::ITALIC, "Italic", l.italic, true, Do::Italic), (g::UNDER, "Underline", l.under, true, Do::Under), (g::STRIKE, "Strikethrough", l.strike, true, Do::Strike), (g::LETTERS, "Text colour", l.ink.is_some(), true, Do::Inks(false)), (g::MARK, "Highlight", l.mark.is_some(), true, Do::Inks(true))],
            &[(g::ALIGN[0], "Left", p.align == 0, true, Do::Align(0)), (g::ALIGN[1], "Centre", p.align == 1, true, Do::Align(1)), (g::ALIGN[2], "Right", p.align == 2, true, Do::Align(2)), (g::ALIGN[3], "Both edges", p.align == 3, true, Do::Align(3))],
            &[(g::DOTS, "Bullets", p.list == List::Dots, true, Do::Bullets(List::Dots)), (g::NUMBERS, "Numbering", p.list == List::Numbers, true, Do::Bullets(List::Numbers))],
            &[(glyph::IMAGE, "Insert a picture", false, true, Do::Picture), (g::TABLE, "Insert a table", p.spot.is_some(), true, Do::Table), (g::BREAK, "New page", false, p.spot.is_none(), Do::Break), (if self.white { g::MOON } else { g::SUN }, "White paper", self.white, true, Do::Paper)],
        ];
        // What the paragraph is, the font and its size.
        let size = format!("{}", (l.size * 10.0).round() / 10.0);
        let pills = [t(KINDS[p.kind as usize]).to_string(), FACES[l.face as usize].to_string(), size];
        let widths: Vec<f32> = pills.iter().map(|p| kit::text_width(ui, p, ui::BOLD, 13.0) + 48.0 * s).collect();
        for (i, list) in groups.iter().enumerate() {
            if i == 1 {
                for (n, (text, w)) in pills.iter().zip(&widths).enumerate() {
                    if x + w > area.right() - 14.0 * s {
                        (x, y) = (left, y + h + 8.0 * s);
                    }
                    let r = Rect::new(x, y, *w, h);
                    pill(ui, &format!("write:pill{n}"), r, text, n == 0, n == 2, true);
                    self.hits.add(r, Do::Pick(n as u8));
                    x += w + 3.0 * s;
                }
                x += 7.0 * s;
            }
            let w = ui::tools_w(ui, h, list.len());
            if x > left && x + w > area.right() - 14.0 * s {
                (x, y) = (left, y + h + 8.0 * s);
            }
            let tools: Vec<ui::Tool> = list.iter().map(|b| (b.0, t(b.1), b.2, b.3)).collect();
            for (r, b) in ui::tools(ui, &format!("write:{i}"), x, y, h, &tools).into_iter().zip(*list) {
                self.hits.add(r, b.4);
            }
            x += w + 10.0 * s;
        }
        y + h + 10.0 * s
    }

    fn paint_page(&mut self, ui: &mut Ui, n: usize) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let u = self.unit();
        let r = self.page(n);
        let (paper, ink) = if self.white { (Color::WHITE, Color::rgb(20, 20, 24)) } else { (c.surface.mix(c.container, 0.6).with_alpha(1.0), c.on_surface) };
        ui.scene.push_shadow_off(r, 3.0 * s, 6.0 * s, Color::BLACK.with_alpha(0.3), 14.0 * s);
        ui.scene.push_solid(r, 6.0 * s, paper);
        for cell in self.pages.cells.iter().filter(|c| c.0 == n) {
            let q = Rect::new((r.x + cell.1 * u).round(), (r.y + cell.2 * u).round(), cell.3 * u, cell.4 * u);
            let line = ink.with_alpha(0.3);
            let one = s.max(1.0);
            for e in [Rect::new(q.x, q.y, q.w + one, one), Rect::new(q.x, q.bottom().round(), q.w + one, one), Rect::new(q.x, q.y, one, q.h), Rect::new(q.right().round(), q.y, one, q.h)] {
                ui.scene.push_solid(e, 0.0, line);
            }
        }
        let (a, b) = self.sel();
        let caret = self.pages.line_of(self.at);
        let from = self.pages.lines.partition_point(|l| l.page < n);
        let to = self.pages.lines.partition_point(|l| l.page <= n);
        for i in from..to {
            let l = self.pages.lines[i].clone();
            let (top, high) = (r.y + l.y * u, l.line().h * u);
            if top > self.view.bottom() || top + high < self.view.y {
                continue;
            }
            let p = self.doc.paras[l.para].clone();
            let (x0, gap) = self.pages.start(&self.doc, i);
            let range = l.line().range.clone();
            let chosen = a != b && (l.para, range.end) >= a && (l.para, range.start) <= b;
            if let Some(pic) = &p.pic {
                let q = Rect::new(r.x + x0 * u, top, l.line().w * u, high);
                match self.picture(pic) {
                    Some(i) => drop(ui.scene.push_image(q, 0.0, i)),
                    None => ui.scene.push_solid(q, 6.0 * s, c.container_highest),
                }
                if self.at.0 == l.para || chosen {
                    let k = 2.0 * s;
                    ui.scene.push_ring_corners(Rect::new(q.x - k, q.y - k, q.w + 2.0 * k, q.h + 2.0 * k), Corners::uniform(4.0 * s), q, Corners::uniform(0.0), c.primary);
                    let dot = Rect::new(q.right() - 7.0 * s, q.bottom() - 7.0 * s, 14.0 * s, 14.0 * s);
                    ui.scene.push_solid(dot, 7.0 * s, c.primary);
                    self.hits.add(dot, Do::Grip);
                }
                continue;
            }
            if chosen {
                let from = if a.0 == l.para { a.1.max(range.start) } else { range.start };
                let to = if b.0 == l.para { b.1.min(range.end) } else { range.end };
                let xa = self.pages.x_of(&self.doc, ui.text, i, from);
                let mut xb = self.pages.x_of(&self.doc, ui.text, i, to);
                if b.0 > l.para && to == p.text.len() {
                    xb += 4.0;
                }
                if xb > xa {
                    ui.scene.push_solid(Rect::new(r.x + (x0 + xa) * u, top, (xb - xa) * u, high), 3.0 * s, c.primary.with_alpha(0.35));
                }
            }
            let base = top + l.line().base * u;
            let seen = |i: Color| match () {
                // Black ink on dark paper, and the other way round.
                _ if self.white || (i.luminance() - paper.luminance()).abs() > 0.2 => i,
                _ => i.mix(ink, 0.55),
            };
            if l.n == 0 && p.list != List::No {
                let k = p.look(0);
                let f = office::font(ui.text, k.face, false, false);
                self.text(ui, &self.pages.marks[l.para].clone(), f, k.size * u, r.x + (l.x - p.step() * 0.8) * u, base, k.ink.map_or(ink, seen));
            }
            if l.n == 0 && p.kind == Kind::Quote {
                let all: f32 = l.line.iter().map(|l| l.h).sum::<f32>() * u;
                ui.scene.push_solid(Rect::new(r.x + (l.x - 12.0) * u, top, 3.0 * s, all.min(r.bottom() - top)), 1.5 * s, c.primary);
            }
            for q in &l.line().pieces {
                let k = q.look;
                let f = office::font(ui.text, k.face, k.bold, k.italic);
                let (xa, xb) = (self.pages.x_of(&self.doc, ui.text, i, q.range.start), self.pages.x_of(&self.doc, ui.text, i, q.range.end));
                let col = match (k.ink, k.mark) {
                    (Some(i), None) => seen(i),
                    (Some(i), Some(_)) => i,
                    (None, Some(m)) => if m.luminance() > 0.35 { Color::rgb(20, 20, 24) } else { Color::WHITE },
                    _ => ink,
                };
                if let Some(m) = k.mark {
                    ui.scene.push_solid(Rect::new(r.x + (x0 + xa) * u, top, (xb - xa) * u, high), 2.0 * s, m);
                }
                let mut from = q.range.start;
                for part in p.text[q.range.clone()].split_inclusive(|c| c == '\t' || (gap > 0.0 && c == ' ')) {
                    let words = part.trim_end_matches('\t');
                    if !words.trim().is_empty() {
                        let at = self.pages.x_of(&self.doc, ui.text, i, from);
                        self.text(ui, words, f, k.size * u, r.x + (x0 + at) * u, base, col);
                    }
                    from += part.len();
                }
                let thick = (k.size * 0.06 * u).max(1.0);
                for (on, dy) in [(k.under, 0.12), (k.strike, -0.28)] {
                    if on {
                        ui.scene.push_solid(Rect::new(r.x + (x0 + xa) * u, (base + k.size * dy * u).round(), (xb - xa) * u, thick), 0.0, col);
                    }
                }
            }
            if i == caret && self.browse.is_none() && self.find.is_none() {
                let x = r.x + (x0 + self.pages.x_of(&self.doc, ui.text, i, self.at.1)) * u;
                ui.scene.push_solid(Rect::new((x - s).round(), top + 1.0 * s, 2.0 * s, high - 2.0 * s), 1.0 * s, c.primary);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(&self, ui: &mut Ui, s: &str, font: u8, px: f32, x: f32, base: f32, c: Color) {
        office::words(ui, s, font, px, x, base, c, self.view);
    }
}

impl App for Writer {
    fn app_id(&self) -> &'static str {
        "leafy-write"
    }
    fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        format!("{}{}", if self.dirty { "• " } else { "" }, name.map_or_else(|| t("Writer").to_string(), |n| format!("{n} — {}", t("Writer"))))
    }
    fn size(&self) -> (u32, u32) {
        (1180, 800)
    }
    fn takes_files(&self) -> bool {
        true
    }
    fn holds_menu(&self) -> bool {
        true
    }
    fn wakeup(&self) -> Option<Duration> {
        self.status.as_ref().map(|_| Duration::from_secs(1))
    }
    fn poll(&mut self) -> bool {
        let old = self.status.as_ref().is_some_and(|s| s.1.elapsed() > Duration::from_secs(4));
        if old {
            self.status = None;
        }
        old
    }
    fn animating(&self) -> bool {
        self.popup.as_ref().is_some_and(Popup::moving)
    }
    fn closing(&mut self) {
        if self.dirty && !cfg!(test) {
            let _ = docs::save_docx(&self.doc, &unsaved());
        }
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        self.scale = s;
        let c = ui.theme.roles.clone();
        let top = self.paint_tools(ui, area);
        let foot = 44.0 * s;
        self.view = Rect::new(area.x, top, area.w, area.bottom() - foot - top);
        self.fresh(ui.text);
        // A narrow window shows the whole width of a page.
        if std::mem::take(&mut self.reveal) {
            self.reveal_caret(ui.text);
        }
        self.scroll_to(self.scroll);
        let start = ui.scene.cmds.len();
        for n in 0..self.pages.count {
            let r = self.page(n);
            if r.y < self.view.bottom() && r.bottom() > self.view.y {
                self.paint_page(ui, n);
            }
        }
        ui.scene.clip_from(start, self.view);
        if self.tall() > self.view.h {
            let h = (self.view.h * self.view.h / self.tall()).max(28.0 * s);
            let y = self.view.y + (self.view.h - h) * self.scroll / (self.tall() - self.view.h);
            ui.scene.push_solid(Rect::new(area.right() - 7.0 * s, y, 3.0 * s, h), 1.5 * s, c.on_surface_variant.with_alpha(0.4));
        }
        if let Some(f) = self.find.as_mut() {
            let r = Rect::new(area.right() - 354.0 * s, self.view.y + 6.0 * s, 330.0 * s, 44.0 * s);
            ui::menu_shadow(ui, r, 22.0 * s);
            ui::pane(ui.scene, ui.theme, r, Corners::uniform(22.0 * s), c.container_high);
            let inner = ui::field_in(ui, "write:find", Rect::new(r.x + 4.0 * s, r.y + 4.0 * s, r.w - 120.0 * s, 36.0 * s), glyph::MAGNIFYING_GLASS, true, Corners::uniform(18.0 * s));
            self.find_at = inner;
            f.paint(inner, ui::REGULAR, 14.0 * s, c.on_surface, t("Find"), true, ui.theme, ui.text, ui.quads, ui.scene, s);
            for (i, (ch, d)) in [(glyph::CARET_UP, Do::Next(true)), (g::DOWN, Do::Next(false)), (glyph::X, Do::CloseFind)].into_iter().enumerate() {
                let q = Rect::new(r.right() - 112.0 * s + i as f32 * 36.0 * s, r.y + 5.0 * s, 34.0 * s, 34.0 * s);
                ui::icon_button(ui, &format!("write:find{i}"), q, ch, false, true);
                self.hits.add(q, d);
            }
        }
        let y = area.bottom() - 38.0 * s;
        let mut x = area.right() - 14.0 * s - 32.0 * s;
        let zoom = format!("{:.0}%", self.zoom * 100.0);
        let zw = 52.0 * s;
        for (id, ch, d) in [("in", glyph::PLUS, Do::Zoom(1)), ("out", glyph::MINUS, Do::Zoom(-1))] {
            let r = Rect::new(x, y, 32.0 * s, 32.0 * s);
            ui::icon_button(ui, &format!("write:zoom{id}"), r, ch, false, true);
            self.hits.add(r, d);
            x -= 32.0 * s + zw;
        }
        let zr = Rect::new(area.right() - 14.0 * s - 32.0 * s - zw, y, zw, 32.0 * s);
        ui::label_centered(ui, &zoom, ui::BOLD, 13.0, zr, c.on_surface);
        self.hits.add(zr, Do::Zoom(0));
        let page = self.pages.lines[self.pages.line_of(self.at)].page + 1;
        let info = match &self.status {
            Some((s, _)) => s.clone(),
            None => format!("{} {page}/{}   {}", t("Page"), self.pages.count, counted(self.words, ["word", "words"], ["słowo", "słowa", "słów"])),
        };
        let info = ui::fit(ui, &info, ui::REGULAR, 13.0, zr.x - area.x - 70.0 * s);
        ui::label(ui, &info, ui::REGULAR, 13.0, area.x + 18.0 * s, y + 16.0 * s, c.on_surface_variant, area);
        if let Some(p) = self.popup.as_mut() {
            p.paint(ui, area);
        }
        if let Some((b, _)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if let Some((b, what)) = self.browse.as_mut() {
            let what = *what;
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    match what {
                        0 => self.open(&p),
                        1 => self.save(p),
                        2 => {
                            self.fresh(cx.text);
                            let pdf = self.pages.pdf(&self.doc, cx.text);
                            match leafy_core::fsio::save(&p.with_extension("pdf"), &pdf) {
                                Ok(()) => self.say(t("Saved").into()),
                                Err(e) => self.say(format!("{}: {e}", t("Not saved"))),
                            }
                        }
                        _ => self.add_picture(&p),
                    }
                }
            }
            return;
        }
        if let Some(p) = self.popup.as_mut() {
            match p.event(cx, ev) {
                kit::Chosen::No => {}
                kit::Chosen::Close => self.popup = None,
                kit::Chosen::This(d) => {
                    self.popup = None;
                    self.act(cx.text, d);
                }
            }
            return;
        }
        let s = cx.scale;
        match ev {
            Ev::Move(x, y) => {
                if let Some((from, w)) = self.grip {
                    let u = self.unit();
                    let room = self.doc.size.0 - self.doc.margin[0] - self.doc.margin[2];
                    // (Centred pictures grow to both sides.)
                    let both = if self.doc.paras[self.at.0].align == 1 { 2.0 } else { 1.0 };
                    let new = (w + (x - from) / u * both).clamp(20.0, room);
                    let at = self.at.0;
                    if let Some(p) = self.doc.para(at).pic.as_mut() {
                        (p.w, p.h) = (new, p.h * new / p.w);
                    }
                    self.stale = true;
                    cx.redraw();
                } else if self.drag {
                    // Past the edge: the page comes along.
                    let over = (*y - self.view.bottom()).max(0.0) - (self.view.y - *y).max(0.0);
                    if over != 0.0 {
                        self.scroll_to(self.scroll + over * 0.4);
                    }
                    let to = self.at_point(cx.text, *x, *y);
                    if to != self.at {
                        self.go(to, true);
                        self.reveal = false;
                    }
                    cx.redraw();
                } else {
                    cx.cursor = match self.hits.at(*x, *y) {
                        Some(Do::Grip) => Cursor::Grab,
                        Some(_) => Cursor::Pointer,
                        None if self.view.contains(*x, *y) => Cursor::Text,
                        None => Cursor::Default,
                    };
                    cx.redraw();
                }
            }
            Ev::Down { x, y, button } => {
                let (x, y) = (*x, *y);
                cx.redraw();
                if *button == BTN_LEFT {
                    if let Some(d) = self.hits.at(x, y) {
                        match d {
                            Do::Grip => {
                                let w = self.doc.paras[self.at.0].pic.as_ref().map_or(0.0, |p| p.w);
                                self.step();
                                self.grip = Some((x, w));
                            }
                            Do::Inks(mark) => {
                                let mut p = Popup::colors(x, y + 26.0 * s, if mark { MARKS.iter().map(|c| (*c, Do::Ink(true, Some(*c)))).collect() } else { office::INKS.iter().map(|c| (*c, Do::Ink(false, Some(*c)))).collect() });
                                p.rows.push((glyph::X, "No colour", Do::Ink(mark, None)));
                                self.popup = Some(p);
                            }
                            Do::Pick(n) => {
                                let blank = ' ';
                                let rows = match n {
                                    0 => KINDS.iter().zip(Kind::ALL).map(|(n, k)| (blank, *n, Do::Kind(k))).collect(),
                                    1 => FACES.iter().zip(Face::ALL).map(|(n, f)| (blank, *n, Do::Face(f))).collect(),
                                    _ => SIZES.iter().enumerate().map(|(i, n)| (blank, *n, Do::Size(i as u8))).collect(),
                                };
                                let r = self.hits.rect(|d| *d == Do::Pick(n)).unwrap_or(Rect::new(x, y, 0.0, 0.0));
                                self.popup = Some(Popup::new(r.x, r.bottom() + 4.0 * s, rows));
                            }
                            Do::Table if self.doc.paras[self.at.0].spot.is_some() => {
                                self.popup = Some(Popup::new(x, y + 20.0 * s, table_rows()));
                            }
                            d => self.act(cx.text, d),
                        }
                        return;
                    }
                }
                if let Some(f) = self.find.as_mut() {
                    if self.find_at.contains(x, y) {
                        f.press(cx.text, x, y, cx.shift, false);
                        return;
                    }
                    self.find = None;
                }
                if !self.view.contains(x, y) {
                    return;
                }
                let at = self.at_point(cx.text, x, y);
                if *button == BTN_RIGHT {
                    let (a, b) = self.sel();
                    if a == b || at < a || at > b {
                        self.go(at, false);
                    }
                    let mut rows = vec![(glyph::SCISSORS, "Cut", Do::Cut), (glyph::COPY, "Copy", Do::Copy), (glyph::CLIPBOARD, "Paste", Do::Paste), (glyph::MAGNIFYING_GLASS, "Select all", Do::All)];
                    if self.doc.paras[self.at.0].spot.is_some() {
                        rows.extend(table_rows());
                    }
                    self.popup = Some(Popup::new(x, y, rows));
                    return;
                }
                if *button != BTN_LEFT {
                    return;
                }
                let near = self.clicks.1.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) && (self.clicks.2 .0 - x).hypot(self.clicks.2 .1 - y) < 6.0 * s;
                self.clicks = (if near { self.clicks.0 % 3 + 1 } else { 1 }, Some(Instant::now()), (x, y));
                match self.clicks.0 {
                    2 => {
                        let text = &self.doc.paras[at.0].text;
                        let a = at.1 - text[..at.1].chars().rev().take_while(|c| c.is_alphanumeric()).map(char::len_utf8).sum::<usize>();
                        let b = at.1 + text[at.1..].chars().take_while(|c| c.is_alphanumeric()).map(char::len_utf8).sum::<usize>();
                        self.go((at.0, a), false);
                        self.go((at.0, b), true);
                    }
                    3 => {
                        self.go((at.0, 0), false);
                        self.go((at.0, usize::MAX), true);
                    }
                    _ => {
                        self.go(at, cx.shift);
                        self.drag = true;
                    }
                }
                self.reveal = false;
            }
            Ev::Up { .. } => {
                (self.drag, self.grip) = (false, None);
                cx.redraw();
            }
            Ev::Scroll { x, y, dy, .. } if self.view.contains(*x, *y) => {
                if cx.ctrl {
                    let k = self.zoom;
                    self.zoom = (self.zoom * 1.1f32.powf(-dy)).clamp(0.4, 4.0);
                    self.scroll_to((self.scroll + y - self.view.y) * self.zoom / k - (y - self.view.y));
                } else {
                    self.scroll_to(self.scroll + dy * 48.0 * s);
                }
                cx.redraw();
            }
            Ev::Drop { files, .. } => {
                for f in files {
                    if Self::is(f, &["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg"]) {
                        self.add_picture(f);
                    } else {
                        self.open(f);
                    }
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
    }
}

/// A button that opens a list: one of a joined row.
pub fn pill(ui: &mut Ui, id: &str, r: Rect, text: &str, first: bool, last: bool, on: bool) -> bool {
    let s = ui.scale;
    let hov = if on { ui.hover_mix(id, r) } else { 0.0 };
    let c = ui.theme.roles.clone();
    let k = |end: bool| if end { r.h * 0.5 } else { 6.0 * s };
    ui::pane(ui.scene, ui.theme, r, Corners { tl: k(first), bl: k(first), tr: k(last), br: k(last) }, ui.theme.control().mix(c.container_highest, hov));
    let a = if on { 1.0 } else { 0.4 };
    ui::label(ui, text, ui::BOLD, 13.0, r.x + 14.0 * s, r.y + r.h * 0.5, c.on_surface.with_alpha(a), r);
    ui::icon(ui, Rect::new(r.right() - 28.0 * s, r.y, 20.0 * s, r.h), g::DOWN, 13.0, c.on_surface_variant.with_alpha(a));
    on
}

fn table_rows() -> Vec<(char, &'static str, Do)> {
    vec![(glyph::PLUS, "Add a row", Do::Row(true, true)), (glyph::PLUS, "Add a column", Do::Row(false, true)), (glyph::TRASH, "Remove the row", Do::Row(true, false)), (glyph::TRASH, "Remove the column", Do::Row(false, false))]
}

/// Pale ones, to write on.
pub const MARKS: [Color; 7] = [Color::rgb(255, 240, 100), Color::rgb(255, 205, 130), Color::rgb(250, 180, 200), Color::rgb(215, 190, 255), Color::rgb(180, 200, 255), Color::rgb(160, 235, 245), Color::rgb(170, 240, 170)];

#[cfg(test)]
mod tests {
    use super::*;

    fn write(w: &mut Writer, s: &str) {
        for c in s.chars() {
            w.typed(&c.to_string());
        }
    }

    #[test]
    fn typing_makes_lists_and_headings_and_undoes_by_words() {
        let mut w = Writer::new(None);
        write(&mut w, "# Hej\nala ma\n- raz\ndwa");
        let k: Vec<_> = w.doc.paras.iter().map(|p| (p.kind, p.list, p.text.as_str())).collect();
        assert_eq!(k, [(Kind::H1, List::No, "Hej"), (Kind::Body, List::No, "ala ma"), (Kind::Body, List::Dots, "raz"), (Kind::Body, List::Dots, "dwa")]);
        w.back(false);
        assert_eq!(w.doc.paras.len(), 3);
        w.back(true);
        assert_eq!(w.doc.paras[3].text, "dwa");
    }

    #[test]
    fn styles_apply_to_the_selection_or_to_what_comes() {
        let mut w = Writer::new(None);
        let mut t = TextEngine::new(256);
        leafy_shell::fonts::load_defaults(&mut t);
        write(&mut w, "ala ma kota");
        w.go((0, 4), false);
        w.go((0, 6), true);
        w.act(&mut t, Do::Bold);
        assert!(w.doc.paras[0].look(5).bold && !w.doc.paras[0].look(8).bold);
        w.act(&mut t, Do::Copy);
        w.go((0, 11), false);
        w.act(&mut t, Do::Italic);
        write(&mut w, " i");
        assert!(w.doc.paras[0].look(13).italic);
        let words = w.taken.as_ref().map(|k| k.0.clone());
        w.paste(words);
        assert_eq!(w.doc.paras[0].text, "ala ma kota ima");
        assert!(w.doc.paras[0].look(15).bold);
        w.act(&mut t, Do::Table);
        assert_eq!(w.doc.table(w.at.0).map(|t| (t.1, t.2)), Some((3, 3)));
        w.vertical(&mut t, 1, false);
        assert_eq!(w.doc.paras[w.at.0].spot.map(|s| (s.row, s.col)), Some((1, 0)));
        assert_eq!(w.near((0, 6), true, true), (0, 4));
    }
}
