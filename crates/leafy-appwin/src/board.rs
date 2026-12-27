//! Slides (`.pptx`), the vector editor (`.svg`) and PDFs (pages that others
//! made, underneath): one window over the shapes of `canvas.rs`.

use crate::app::{sym, App, Cursor, Cx, Ev, Key, Ui, BTN_LEFT, BTN_RIGHT};
use crate::canvas::{flat, moved, words, Fill, Form, Mark, Page, Paper, Pixels, Shape, Sheet, Store, M, P};
use crate::docs::{List, Look, Pages};
use crate::kit::{self, Browse, Browsed, Hits, Line, Popup};
use crate::office::{self, Face};
use crate::pdfin::{self, Source};
use crate::pdfout::{Pdf, Seg};
use crate::textedit::{clipboard_get, clipboard_set};
use crate::ui::{self, glyph};
use crate::write::{self, picture_file, Writer};
use crate::{pptx, svg};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::png::Image;
use leafy_render::{Corners, TextEngine};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod g {
    pub use crate::write::g::*;
    pub const CURSOR: char = '\u{e1dc}';
    pub const SQUARE: char = '\u{e45e}';
    pub const SQUARES: char = '\u{e464}';
    pub const PALETTE: char = '\u{e6c8}';
    pub const RECT: char = '\u{e3f0}';
    pub const CIRCLE: char = '\u{e18a}';
    pub const TRIANGLE: char = '\u{e6d0}';
    pub const STAR: char = '\u{e46a}';
    pub const ARROW: char = '\u{e06c}';
    pub const LINE: char = '\u{e6d2}';
    pub const TEXT: char = '\u{e48a}';
    pub const PEN: char = '\u{e3ac}';
    pub const HAND: char = '\u{e6f0}';
    pub const BUCKET: char = '\u{e392}';
    pub const EDGE: char = '\u{eb42}';
    pub const DROP: char = '\u{e210}';
    pub const NONE: char = '\u{e3de}';
    pub const STACK: char = '\u{e466}';
    pub const UP: char = '\u{e066}';
    pub const DOWN_TO: char = '\u{e05c}';
    pub const LEFT: char = '\u{e062}';
    pub const MIDDLE: char = '\u{e50a}';
    pub const RIGHT: char = '\u{e510}';
    pub const BOTTOM: char = '\u{e506}';
    pub const COPY: char = '\u{e1ca}';
    pub const PATH: char = '\u{e6d4}';
    pub const LAYOUT: char = '\u{e6d6}';
    pub const ADD: char = '\u{ed4a}';
    pub const HALF: char = '\u{e18c}';
    pub const FLIP_X: char = '\u{ed6a}';
    pub const FLIP_Y: char = '\u{ed6c}';
    pub const SELECT: char = '\u{e69a}';
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Slides,
    Vector,
    Pdf,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tool {
    Move,
    Rect,
    Round,
    Ellipse,
    Triangle,
    Star,
    Arrow,
    Line,
    Pointer,
    Text,
    Pen,
    Hand,
    /// A stripe over words.
    Marker,
}

const SHAPES: [(char, &str, Tool); 6] = [(g::RECT, "Rectangle", Tool::Rect), (g::SQUARE, "Rounded rectangle", Tool::Round), (g::CIRCLE, "Ellipse", Tool::Ellipse), (g::TRIANGLE, "Triangle", Tool::Triangle), (g::STAR, "Star", Tool::Star), (g::ARROW, "Arrow", Tool::Arrow)];
const THICK: [(&str, f32); 8] = [("0.5", 0.5), ("1", 1.0), ("2", 2.0), ("3", 3.0), ("4", 4.0), ("6", 6.0), ("10", 10.0), ("16", 16.0)];
const ALPHA: [&str; 6] = ["100%", "80%", "60%", "40%", "20%", "10%"];
const SIZES: [(&str, P); 6] = [("Icon", (64.0, 64.0)), ("Square", (512.0, 512.0)), ("Screen", (1920.0, 1080.0)), ("Portrait", (1080.0, 1920.0)), ("A4", (794.0, 1123.0)), ("A4 landscape", (1123.0, 794.0))];
const MARKER: Color = Color::rgba(255, 226, 60, 110);
const LAYOUTS: [&str; 4] = ["Title", "Title and text", "Two columns", "Empty slide"];
/// Backgrounds: name, from, to.
const LOOKS: [(&str, Color, Option<Color>); 7] = [
    ("White", Color::rgb(255, 255, 255), None),
    ("Paper", Color::rgb(248, 243, 232), None),
    ("Dark", Color::rgb(24, 24, 30), None),
    ("Night", Color::rgb(16, 24, 52), Some(Color::rgb(52, 34, 92))),
    ("Sea", Color::rgb(6, 62, 92), Some(Color::rgb(16, 122, 124))),
    ("Dawn", Color::rgb(255, 226, 200), Some(Color::rgb(250, 190, 214))),
    ("Forest", Color::rgb(14, 48, 36), Some(Color::rgb(46, 104, 62))),
];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Menu {
    Shapes,
    Fill,
    Shade,
    Edge,
    Thick,
    Alpha,
    Arrange,
    Export,
    New,
    Slide,
    Looks,
    Font(u8),
    Ink,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Do {
    New(u8),
    Open,
    Save,
    SaveAs,
    Export(u8),
    Undo,
    Redo,
    Tool(Tool),
    Menu(Menu),
    Fill(Option<Color>),
    Shade(Option<Color>),
    Turn,
    Edge(Option<Color>),
    Hex(bool),
    Thick(u8),
    Alpha(u8),
    Order(bool),
    Align(u8),
    Flip(bool),
    Group(bool),
    Points,
    Outlines,
    Double,
    Delete,
    Copy,
    Cut,
    Paste,
    All,
    Text(write::Do),
    Anchor(u8),
    Picture,
    Slide(usize),
    Add(u8),
    Remove,
    Repeat,
    Look(u8),
    Play,
    Zoom(i8),
    Rotate(i32),
    Merge,
    Find,
    Next(bool),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Wait {
    Open,
    Save,
    Pdf,
    Png,
    Svg,
    Picture,
    Merge,
    One,
}

enum Drag {
    Move { from: P, old: Vec<Rc<Shape>>, moved: bool, again: Option<usize> },
    Size { hx: f32, hy: f32, old: Rc<Shape> },
    Scale { fix: P, from: P, old: Vec<Rc<Shape>> },
    Turn,
    End(bool),
    Make(P),
    Frame(P, P),
    Pan(P, P),
    Words,
    Hand(Vec<P>),
    Handle,
    Point(usize, usize),
    Slide(usize, f32),
    /// From this word on.
    Pick(usize),
}

type State = (Vec<Page>, usize);

pub struct Board {
    kind: Kind,
    /// More than one page.
    show: bool,
    pages: Vec<Page>,
    cur: usize,
    size: P,
    store: Store,
    path: Option<PathBuf>,
    dirty: bool,
    undo: Vec<State>,
    redo: Vec<State>,
    sel: Vec<usize>,
    tool: Tool,
    fill: Option<Fill>,
    edge: Option<Color>,
    thick: f32,
    drag: Option<Drag>,
    /// Points of the pen, each with where its curve leads.
    pen: Vec<(P, P)>,
    points: bool,
    guides: Vec<(bool, f32)>,
    write: Option<(usize, Writer)>,
    taken: Option<(String, Vec<Rc<Shape>>)>,
    view: Rect,
    scale: f32,
    /// 0: all of the page.
    zoom: f32,
    pan: P,
    mouse: P,
    shot: Option<Arc<Image>>,
    shot_of: (Rect, f32, P),
    thumbs: Vec<Option<Arc<Image>>>,
    list: kit::Scroll,
    hits: Hits<Do>,
    popup: Option<Popup<Do>>,
    browse: Option<(Browse, Wait)>,
    hex: Option<(Line, bool, Rect)>,
    status: Option<(String, Instant)>,
    clicks: (Option<Instant>, P),
    play: Option<Play>,
    /// Words chosen on this page: first and last.
    picked: Option<(usize, usize)>,
    find: Option<(Line, Rect)>,
    found: Option<usize>,
    /// How far the wheel went, and when it last turned a page.
    wheel: (f32, Instant),
}

struct Play {
    since: Instant,
    now: Option<Arc<Image>>,
    was: Option<Arc<Image>>,
    at: usize,
    size: (usize, usize),
}

fn exts(kind: Kind) -> Vec<&'static str> {
    match kind {
        Kind::Slides => vec!["pptx", "ppsx", "potx", "pptm"],
        Kind::Vector => vec!["svg"],
        Kind::Pdf => vec!["pdf"],
    }
}

/// The box around several.
fn around(all: &[Rc<Shape>]) -> (f32, f32, f32, f32) {
    all.iter().map(|s| s.bounds()).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))).unwrap_or_default()
}

fn slide(kind: u8, size: P) -> Vec<Rc<Shape>> {
    let (w, h) = size;
    let block = |x: f32, y: f32, bw: f32, bh: f32, s: &str, px: f32, bold: bool, align: u8, anchor: u8| Rc::new(Shape { x: w * x, y: h * y, w: w * bw, h: h * bh, text: Some(words(s, px * h / 540.0, bold, align, None)), anchor, ..Shape::default() });
    let list = |x: f32, bw: f32| {
        let mut b = block(x, 0.27, bw, 0.62, t("Text"), 24.0, false, 0, 0);
        if let Some(d) = Rc::make_mut(&mut b).text.as_mut() {
            d.para(0).list = List::Dots;
        }
        b
    };
    match kind {
        0 => vec![block(0.08, 0.26, 0.84, 0.28, t("Title"), 54.0, true, 1, 2), block(0.15, 0.56, 0.7, 0.16, t("Subtitle"), 26.0, false, 1, 0)],
        1 => vec![block(0.06, 0.07, 0.88, 0.16, t("Title"), 38.0, true, 0, 1), list(0.06, 0.88)],
        2 => vec![block(0.06, 0.07, 0.88, 0.16, t("Title"), 38.0, true, 0, 1), list(0.06, 0.42), list(0.52, 0.42)],
        _ => Vec::new(),
    }
}

impl Board {
    pub fn new(kind: Kind, file: Option<PathBuf>) -> Board {
        let show = kind != Kind::Vector;
        let size = match kind { Kind::Slides => (960.0, 540.0), Kind::Vector => (512.0, 512.0), Kind::Pdf => (595.0, 842.0) };
        let mut b = Board {
            kind,
            show,
            pages: vec![Page { shapes: if kind == Kind::Slides { slide(0, size) } else { Vec::new() }, back: show.then_some(Color::WHITE.into()), sheet: None }],
            cur: 0,
            size,
            store: Store::default(),
            path: None,
            dirty: false,
            undo: Vec::new(),
            redo: Vec::new(),
            sel: Vec::new(),
            tool: Tool::Move,
            fill: (kind != Kind::Pdf).then_some(office::INKS[8].into()),
            edge: (kind == Kind::Pdf).then_some(office::INKS[3]),
            thick: 2.0,
            drag: None,
            pen: Vec::new(),
            points: false,
            guides: Vec::new(),
            write: None,
            taken: None,
            view: Rect::default(),
            scale: 1.0,
            zoom: 0.0,
            pan: (0.0, 0.0),
            mouse: (0.0, 0.0),
            shot: None,
            shot_of: Default::default(),
            thumbs: Vec::new(),
            list: Default::default(),
            hits: Hits::new(),
            popup: None,
            browse: None,
            hex: None,
            status: None,
            clicks: (None, (0.0, 0.0)),
            play: None,
            picked: None,
            find: None,
            found: None,
            wheel: (0.0, Instant::now()),
        };
        match file {
            Some(f) => b.open(&f),
            None if !cfg!(test) => {
                if let Some(d) = b.read(&b.unsaved()) {
                    (b.pages, b.size) = d;
                    b.dirty = true;
                    b.say(t("Restored unsaved changes").into());
                }
            }
            None => {}
        }
        b
    }

    fn unsaved(&self) -> PathBuf {
        leafy_core::paths::data_dir().join(match self.kind { Kind::Slides => "show-unsaved.pptx", Kind::Vector => "vector-unsaved.svg", Kind::Pdf => "pdf-unsaved.pdf" })
    }

    fn say(&mut self, s: String) {
        self.status = Some((s, Instant::now()));
    }

    fn read(&self, p: &Path) -> Option<(Vec<Page>, P)> {
        match self.kind {
            Kind::Slides => pptx::open(&std::fs::read(p).ok()?),
            Kind::Vector => {
                let (shapes, size) = svg::read(&std::fs::read_to_string(p).ok()?)?;
                Some((vec![Page { shapes, ..Page::default() }], size))
            }
            Kind::Pdf => {
                let pages = Self::sheets(p)?;
                let size = pages[0].sheet.as_ref()?.size();
                Some((pages, size))
            }
        }
    }

    fn sheets(p: &Path) -> Option<Vec<Page>> {
        let from = Rc::new(Source::open(p)?);
        Some((0..from.sizes.len()).map(|n| Page { sheet: Some(Sheet { from: from.clone(), n, turn: 0 }), back: Some(Color::WHITE.into()), ..Page::default() }).collect())
    }

    /// The files under the pages, each once.
    fn sources(&self) -> Vec<Rc<Source>> {
        let mut out: Vec<Rc<Source>> = Vec::new();
        for s in self.pages.iter().filter_map(|p| p.sheet.as_ref()) {
            if !out.iter().any(|o| Rc::ptr_eq(o, &s.from)) {
                out.push(s.from.clone());
            }
        }
        out
    }

    fn size_of(&self, n: usize) -> P {
        self.pages[n].sheet.as_ref().map_or(self.size, Sheet::size)
    }

    /// Every page as a PDF; others' pages stay what they are, ours are drawn
    /// over them. `None`: one of the files is locked.
    fn pdf(&self, text: &mut TextEngine, only: Option<usize>) -> Option<Vec<u8>> {
        let mut out = Pdf::default();
        let files = self.sources();
        let mut put = Vec::new();
        for (n, p) in self.pages.iter().enumerate().filter(|(n, _)| only.is_none_or(|o| o == *n)) {
            let (w, h) = self.size_of(n);
            out.page(w, h);
            if let Some(f) = p.back.filter(|_| p.sheet.is_none()) {
                self.store.pdf(&mut out, &Shape { w, h, fill: Some(f), ..Shape::default() }, text, p.ink());
            }
            for s in &p.shapes {
                self.store.pdf(&mut out, s, text, p.ink());
            }
            let from = p.sheet.as_ref().and_then(|s| Some((files.iter().position(|f| Rc::ptr_eq(f, &s.from))?, s.n, s.turn)));
            put.push(pdfin::Put { from, size: (w, h), over: !p.shapes.is_empty() || p.sheet.is_none() });
        }
        if files.is_empty() {
            return Some(out.save());
        }
        let read: Vec<_> = files.iter().map(|f| f.objects()).collect::<Option<_>>()?;
        pdfin::assemble(&read.iter().collect::<Vec<_>>(), &put, out)
    }

    fn open(&mut self, p: &Path) {
        if p.exists() {
            if self.kind == Kind::Pdf && !kit::has("pdftoppm") {
                return self.say(t("PDFs need the poppler package").into());
            }
            let Some(d) = self.read(p) else { return self.say(format!("{}: {}", t("Cannot open"), p.display())) };
            (self.pages, self.size) = d;
        }
        (self.path, self.dirty, self.cur, self.zoom, self.write) = (Some(p.to_path_buf()), false, 0, 0.0, None);
        self.sel.clear();
        self.undo.clear();
        self.redo.clear();
        self.stale(true);
    }

    fn svg(&self, text: &mut TextEngine) -> String {
        let p = &self.pages[self.cur];
        svg::write(&p.shapes, self.size, p.back, text)
    }

    fn save(&mut self, text: &mut TextEngine, p: PathBuf) {
        let ext = exts(self.kind)[0];
        let p = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) { p } else { p.with_extension(ext) };
        match self.write_to(text, &p) {
            Ok(()) => {
                (self.path, self.dirty) = (Some(p), false);
                let _ = std::fs::remove_file(self.unsaved());
                self.say(t("Saved").into());
            }
            Err(e) => self.say(format!("{}: {e}", t("Not saved"))),
        }
    }

    fn write_to(&self, text: &mut TextEngine, p: &Path) -> std::io::Result<()> {
        match self.kind {
            Kind::Slides => pptx::save(&self.pages, self.size, p),
            Kind::Vector => leafy_core::fsio::save(p, self.svg(text).as_bytes()),
            Kind::Pdf => match self.pdf(text, None) {
                Some(d) => leafy_core::fsio::save(p, &d),
                None => Err(std::io::Error::other(t("The file is locked"))),
            },
        }
    }

    /// Draw anew; `all`: the small pictures of every slide too.
    fn stale(&mut self, all: bool) {
        self.shot = None;
        if all {
            self.thumbs.clear();
        }
        self.thumbs.resize(self.pages.len(), None);
        self.thumbs[self.cur] = None;
    }

    fn step(&mut self) {
        self.undo.push((self.pages.clone(), self.cur));
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
        self.stale(false);
    }

    fn back(&mut self, redo: bool) {
        self.done_writing();
        let Some(s) = (if redo { &mut self.redo } else { &mut self.undo }).pop() else { return };
        let old = (std::mem::replace(&mut self.pages, s.0), self.cur);
        if redo { &mut self.undo } else { &mut self.redo }.push(old);
        self.cur = s.1.min(self.pages.len() - 1);
        self.sel.clear();
        (self.points, self.dirty) = (false, true);
        self.stale(true);
    }

    fn all(&self) -> &[Rc<Shape>] {
        &self.pages[self.cur].shapes
    }

    fn shape(&mut self, i: usize) -> &mut Shape {
        Rc::make_mut(&mut self.pages[self.cur].shapes[i])
    }

    fn chosen(&self) -> Vec<Rc<Shape>> {
        self.sel.iter().filter_map(|i| self.all().get(*i).cloned()).collect()
    }

    /// Everything of the groups that are touched.
    fn whole(&mut self) {
        let groups: Vec<u32> = self.chosen().iter().map(|s| s.group).filter(|g| *g > 0).collect();
        for i in 0..self.all().len() {
            if groups.contains(&self.all()[i].group) && !self.sel.contains(&i) {
                self.sel.push(i);
            }
        }
        self.sel.sort_unstable();
    }

    fn each(&mut self, f: impl Fn(&mut Shape)) {
        if self.sel.is_empty() {
            return;
        }
        self.step();
        for i in self.sel.clone() {
            f(self.shape(i));
        }
    }

    /// Puts shapes on top and chooses them.
    fn put(&mut self, new: Vec<Rc<Shape>>) {
        let at = self.all().len();
        self.sel = (at..at + new.len()).collect();
        // A copied group is a group of its own.
        let top = self.all().iter().map(|s| s.group).max().unwrap_or(0);
        let page = &mut self.pages[self.cur];
        page.shapes.extend(new.into_iter().map(|mut s| {
            if s.group > 0 {
                Rc::make_mut(&mut s).group += top;
            }
            s
        }));
        self.tool = Tool::Move;
        self.shot = None;
    }

    // ------------------------------------------------------------ place

    /// Pixels in one unit, and the page's corner in the window.
    fn at(&self) -> (f32, P) {
        let v = self.view;
        let room = 28.0 * self.scale;
        let k = if self.zoom > 0.0 { self.zoom * self.scale } else { ((v.w - room * 2.0) / self.size.0).min((v.h - room * 2.0) / self.size.1).max(0.001) };
        let pan = if self.zoom > 0.0 { self.pan } else { (0.0, 0.0) };
        (k, ((v.x + (v.w - self.size.0 * k) * 0.5 + pan.0).round(), (v.y + (v.h - self.size.1 * k) * 0.5 + pan.1).round()))
    }

    fn unit(&self, x: f32, y: f32) -> P {
        let (k, o) = self.at();
        ((x - o.0) / k, (y - o.1) / k)
    }

    fn zoom_by(&mut self, f: f32, at: P) {
        let (k, _) = self.at();
        let p = self.unit(at.0, at.1);
        self.zoom = (k / self.scale * f).clamp(0.02, 64.0);
        let (k, o) = self.at();
        self.pan.0 += at.0 - (p.0 * k + o.0);
        self.pan.1 += at.1 - (p.1 * k + o.1);
        self.shot = None;
    }

    /// Moves by `d`, or a little more to line up with something.
    fn snap(&mut self, b: (f32, f32, f32, f32), mut d: P, free: bool) -> P {
        self.guides.clear();
        if free {
            return d;
        }
        let near = 6.0 * self.scale / self.at().0;
        let (mut xs, mut ys) = (vec![0.0, self.size.0 * 0.5, self.size.0], vec![0.0, self.size.1 * 0.5, self.size.1]);
        for (_, s) in self.all().iter().enumerate().filter(|(i, _)| !self.sel.contains(i)).take(200) {
            let o = s.bounds();
            xs.extend([o.0, (o.0 + o.2) * 0.5, o.2]);
            ys.extend([o.1, (o.1 + o.3) * 0.5, o.3]);
        }
        let best = |own: [f32; 3], all: &[f32]| own.iter().flat_map(|o| all.iter().map(move |a| (a - o, *a))).filter(|x| x.0.abs() < near).min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
        if let Some((by, at)) = best([b.0 + d.0, (b.0 + b.2) * 0.5 + d.0, b.2 + d.0], &xs) {
            d.0 += by;
            self.guides.push((true, at));
        }
        if let Some((by, at)) = best([b.1 + d.1, (b.1 + b.3) * 0.5 + d.1, b.3 + d.1], &ys) {
            d.1 += by;
            self.guides.push((false, at));
        }
        d
    }

    // ------------------------------------------------------------ words

    fn start_writing(&mut self, i: usize) {
        self.done_writing();
        let s = &self.all()[i];
        if s.is_line() || matches!(s.form, Form::Picture(_)) {
            return;
        }
        let new = s.fill.is_some() || s.line.is_some();
        let d = s.text.clone().unwrap_or_else(|| words("", 18.0, false, new as u8, None));
        if s.text.is_none() {
            self.step();
            let mid = new as u8;
            self.shape(i).anchor = mid;
        } else {
            self.step();
        }
        self.sel = vec![i];
        self.points = false;
        let mut w = Writer::on(d);
        let end = w.doc.end();
        w.go(end, false);
        self.write = Some((i, w));
        self.follow();
    }

    /// The shape says what the writer has.
    fn follow(&mut self) {
        if let Some((i, w)) = &self.write {
            let (i, d) = (*i, w.doc.clone());
            self.shape(i).text = Some(d);
            self.dirty = true;
            self.stale(false);
        }
    }

    fn done_writing(&mut self) {
        let Some((i, w)) = self.write.take() else { return };
        self.stale(false);
        if w.doc.end() == (0, 0) {
            let s = self.shape(i);
            s.text = None;
            if s.fill.is_none() && s.line.is_none() {
                self.pages[self.cur].shapes.remove(i);
                self.sel.clear();
            }
        }
    }

    /// How chosen words look, if there are any.
    fn look(&self) -> Option<(Look, u8, List)> {
        if let Some((_, w)) = &self.write {
            let p = &w.doc.paras[w.at.0];
            return Some((w.look(), p.align, p.list));
        }
        let d = self.sel.iter().find_map(|i| self.all().get(*i)?.text.as_ref())?;
        Some((d.paras[0].look(1), d.paras[0].align, d.paras[0].list))
    }

    fn style(&mut self, text: &mut TextEngine, d: write::Do) {
        if let Some((_, w)) = self.write.as_mut() {
            w.act(text, d);
            return self.follow();
        }
        if self.sel.iter().all(|i| self.all()[*i].text.is_none()) {
            return;
        }
        self.step();
        for i in self.sel.clone() {
            if let Some(doc) = self.shape(i).text.take() {
                let mut w = Writer::on(doc);
                w.act(text, write::Do::All);
                w.act(text, d);
                self.shape(i).text = Some(w.doc);
            }
        }
    }

    /// The place in the words of shape `i` under a point of the page.
    fn word_at(&self, text: &mut TextEngine, i: usize, p: P) -> Option<(usize, usize)> {
        let s = &self.all()[i];
        let (d, pages, dy): (_, Pages, _) = s.pages(text)?;
        let q = M::turn(-s.turn, s.mid()).at(p);
        let (x, y) = (q.0 - s.x, q.1 - s.y - dy);
        let line = pages.line_at(0, x, y);
        let b = pages.at_x(&d, text, line, x);
        Some((pages.lines[line].para, b))
    }

    // ------------------------------------------------------------ doing

    fn act(&mut self, text: &mut TextEngine, d: Do) {
        if !matches!(d, Do::Text(_) | Do::Menu(_) | Do::Anchor(_) | Do::Hex(_) | Do::Zoom(_) | Do::Save) {
            self.done_writing();
        }
        self.shot = None;
        match d {
            Do::New(n) => {
                self.step();
                self.size = match self.kind { Kind::Slides => (960.0, if n == 1 { 720.0 } else { 540.0 }), Kind::Vector => SIZES[n as usize].1, Kind::Pdf => (595.0, 842.0) };
                self.pages = vec![Page { shapes: if self.kind == Kind::Slides { slide(0, self.size) } else { Vec::new() }, back: self.show.then_some(Color::WHITE.into()), sheet: None }];
                // Another size of page: nothing to go back to.
                self.undo.clear();
                (self.cur, self.path, self.dirty, self.zoom) = (0, None, false, 0.0);
                self.sel.clear();
                self.stale(true);
            }
            Do::Open => self.browse = Some((Browse::open("Open", &self.folder(), exts(self.kind)), Wait::Open)),
            Do::Save => match self.path.clone() {
                Some(p) => self.save(text, p),
                None => self.act(text, Do::SaveAs),
            },
            Do::SaveAs => self.browse = Some((Browse::save("Save as", &self.folder(), &self.name(exts(self.kind)[0])), Wait::Save)),
            Do::Export(n) => {
                let (w, ext) = [(Wait::Pdf, "pdf"), (Wait::Png, "png"), (Wait::Svg, "svg"), (Wait::One, "pdf")][n as usize];
                self.browse = Some((Browse::save("Export", &self.folder(), &self.name(ext)), w));
            }
            Do::Picture => self.browse = Some((Browse::open("Insert a picture", &leafy_core::paths::user_dir("PICTURES", "Pictures"), vec!["png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "avif", "heic", "tiff"]), Wait::Picture)),
            Do::Undo => self.back(false),
            Do::Redo => self.back(true),
            Do::Tool(t) => {
                self.finish_pen(false);
                if t == Tool::Marker && self.picked.is_some() {
                    return self.mark();
                }
                self.picked = None;
                (self.tool, self.points) = (t, false);
                if t != Tool::Move {
                    self.sel.clear();
                }
            }
            Do::Fill(c) => {
                self.fill = c.map(Fill::from);
                let f = self.fill;
                self.each(|s| if !s.is_line() { s.fill = f });
            }
            Do::Shade(b) => {
                let old = self.fill;
                self.each(|s| if let Some(f) = s.fill.as_mut() { f.b = b });
                if let Some(f) = old {
                    self.fill = Some(Fill { b, ..f });
                }
            }
            Do::Turn => self.each(|s| if let Some(f) = s.fill.as_mut() { f.angle = (f.angle + 45.0) % 360.0 }),
            Do::Edge(c) => {
                self.edge = c;
                self.each(|s| if c.is_some() || !s.is_line() { s.line = c });
            }
            Do::Thick(i) => {
                let v = THICK[i as usize].1;
                self.thick = v;
                let edge = self.edge.unwrap_or(self.pages[self.cur].ink());
                self.each(|s| {
                    s.thick = v;
                    s.line = s.line.or(Some(edge));
                });
            }
            Do::Alpha(i) => {
                let a = ALPHA[i as usize].trim_end_matches('%').parse().unwrap_or(100.0) / 100.0;
                self.each(|s| {
                    if let Some(f) = s.fill.as_mut() {
                        (f.a, f.b) = (f.a.with_alpha(a), f.b.map(|b| b.with_alpha(a)));
                    }
                    s.line = s.line.map(|c| c.with_alpha(a));
                });
            }
            Do::Order(top) if !self.sel.is_empty() => {
                self.step();
                let all = std::mem::take(&mut self.pages[self.cur].shapes);
                let (a, b): (Vec<_>, Vec<_>) = all.into_iter().enumerate().partition(|(i, _)| self.sel.contains(i) != top);
                let (n, m) = (self.sel.len(), a.len());
                self.pages[self.cur].shapes = a.into_iter().chain(b).map(|x| x.1).collect();
                self.sel = if top { (m..m + n).collect() } else { (0..n).collect() };
            }
            Do::Align(k) if !self.sel.is_empty() => {
                // One: to the page. More: to each other.
                let b = if self.sel.len() > 1 { around(&self.chosen()) } else { (0.0, 0.0, self.size.0, self.size.1) };
                self.each(|s| {
                    let o = s.bounds();
                    match k {
                        0 => s.x += b.0 - o.0,
                        1 => s.x += (b.0 + b.2 - o.0 - o.2) * 0.5,
                        2 => s.x += b.2 - o.2,
                        3 => s.y += b.1 - o.1,
                        4 => s.y += (b.1 + b.3 - o.1 - o.3) * 0.5,
                        _ => s.y += b.3 - o.3,
                    }
                });
            }
            Do::Flip(x) if !self.sel.is_empty() => {
                let b = around(&self.chosen());
                self.each(|s| {
                    let segs = s.outline();
                    match &mut s.form {
                        Form::Line(_, fx, fy) => if x { *fx = !*fx } else { *fy = !*fy },
                        Form::Picture(_) | Form::Rect(_) | Form::Ellipse => {}
                        _ => {
                            let m = if x { M([-1.0, 0.0, 0.0, 1.0, 2.0 * s.x + s.w, 0.0]) } else { M([1.0, 0.0, 0.0, -1.0, 0.0, 2.0 * s.y + s.h]) };
                            s.form = Shape::from_path(&moved(&segs, m)).form;
                        }
                    }
                    s.turn = -s.turn;
                    if x { s.x = b.0 + b.2 - s.x - s.w } else { s.y = b.1 + b.3 - s.y - s.h }
                });
            }
            Do::Group(on) => {
                let n = if on { self.all().iter().map(|s| s.group).max().unwrap_or(0) + 1 } else { 0 };
                self.each(|s| s.group = n);
                if on && !self.sel.is_empty() {
                    // Next to each other, where the topmost is.
                    let last = self.sel[self.sel.len() - 1];
                    let all = std::mem::take(&mut self.pages[self.cur].shapes);
                    let own: Vec<_> = self.sel.iter().map(|i| all[*i].clone()).collect();
                    let mut out: Vec<_> = Vec::new();
                    for (i, s) in all.into_iter().enumerate() {
                        if i == last {
                            self.sel = (out.len()..out.len() + own.len()).collect();
                            out.extend(own.iter().cloned());
                        } else if s.group != n {
                            out.push(s);
                        }
                    }
                    self.pages[self.cur].shapes = out;
                }
            }
            Do::Points => {
                let Some(i) = self.sel.first().copied().filter(|_| self.sel.len() == 1) else { return };
                if self.points || matches!(self.all()[i].form, Form::Picture(_) | Form::Line(..)) {
                    self.points = false;
                    return;
                }
                self.step();
                let s = self.shape(i);
                let p = Shape::from_path(&moved(&s.outline(), s.matrix()));
                (s.form, s.x, s.y, s.w, s.h, s.turn) = (p.form, p.x, p.y, p.w, p.h, 0.0);
                (self.sel, self.points) = (vec![i], true);
            }
            Do::Outlines => {
                let ink = self.pages[self.cur].ink();
                let Some(i) = self.sel.iter().copied().find(|i| self.all()[*i].text.is_some()) else { return };
                let new = svg::outlines(&self.all()[i], &self.store, text, ink);
                self.step();
                let s = self.shape(i);
                s.text = None;
                if s.fill.is_none() && s.line.is_none() {
                    self.pages[self.cur].shapes.remove(i);
                }
                self.put(new);
            }
            Do::Double => {
                let new: Vec<_> = self.chosen().into_iter().map(|mut s| { let m = Rc::make_mut(&mut s); (m.x, m.y) = (m.x + 16.0, m.y + 16.0); s }).collect();
                if !new.is_empty() {
                    self.step();
                    self.put(new);
                }
            }
            Do::Delete => {
                if self.sel.is_empty() {
                    return;
                }
                self.step();
                let sel = std::mem::take(&mut self.sel);
                let mut i = 0;
                self.pages[self.cur].shapes.retain(|_| { i += 1; !sel.contains(&(i - 1)) });
                self.points = false;
            }
            Do::Copy if self.sel.is_empty() && self.picked.is_some() => {
                let s = self.picked_text();
                if !cfg!(test) {
                    clipboard_set(&s);
                }
                self.taken = None;
            }
            Do::Copy | Do::Cut => {
                let c = self.chosen();
                if c.is_empty() {
                    return;
                }
                let s = svg::write(&c, self.size, None, text);
                if !cfg!(test) {
                    clipboard_set(&s);
                }
                self.taken = Some((s, c));
                if d == Do::Cut {
                    self.act(text, Do::Delete);
                }
            }
            Do::Paste => {
                let words = if cfg!(test) { None } else { clipboard_get() };
                self.paste(words);
            }
            Do::All => self.sel = (0..self.all().len()).collect(),
            Do::Text(d) => self.style(text, d),
            Do::Anchor(a) => {
                if let Some(i) = self.write.as_ref().map(|w| w.0) {
                    self.shape(i).anchor = a;
                } else {
                    self.each(|s| s.anchor = a);
                }
            }
            Do::Slide(i) => {
                self.go_to(i);
                if self.zoom > 0.0 && self.show {
                    self.edge_to(false);
                }
            }
            Do::Add(k) => {
                self.step();
                let new = Page { shapes: slide(k, self.size), back: self.pages[self.cur].back, sheet: None };
                self.cur += 1;
                self.pages.insert(self.cur, new);
                self.thumbs.insert(self.cur, None);
                self.sel.clear();
            }
            Do::Repeat => {
                self.step();
                let new = self.pages[self.cur].clone();
                self.cur += 1;
                self.pages.insert(self.cur, new);
                self.thumbs.insert(self.cur, None);
                self.sel.clear();
            }
            Do::Remove => {
                self.step();
                self.pages.remove(self.cur);
                self.thumbs.remove(self.cur);
                if self.pages.is_empty() {
                    self.pages.push(Page { back: Some(Color::WHITE.into()), ..Page::default() });
                }
                self.cur = self.cur.min(self.pages.len() - 1);
                self.sel.clear();
                self.stale(false);
            }
            Do::Look(i) => {
                self.step();
                let (_, a, b) = LOOKS[i as usize];
                for p in &mut self.pages {
                    p.back = Some(Fill { a, b, angle: 45.0 });
                }
                self.stale(true);
            }
            Do::Play => self.play = Some(Play { since: Instant::now(), now: None, was: None, at: self.cur, size: (0, 0) }),
            // The whole page; a PDF's then as wide as the window.
            Do::Zoom(0) if self.zoom == 0.0 && self.kind == Kind::Pdf => {
                self.zoom = (self.view.w - 40.0 * self.scale) / self.size.0 / self.scale;
                self.edge_to(false);
            }
            Do::Zoom(0) => (self.zoom, self.pan) = (0.0, (0.0, 0.0)),
            Do::Rotate(by) => {
                self.step();
                let (w, h) = self.size_of(self.cur);
                let page = &mut self.pages[self.cur];
                let Some(s) = page.sheet.as_mut() else { return };
                s.turn = (s.turn + by).rem_euclid(360);
                // What is drawn over it goes along.
                for x in &mut page.shapes {
                    let x = Rc::make_mut(x);
                    let m = x.mid();
                    let to = if by == 90 { (h - m.1, m.0) } else { (m.1, w - m.0) };
                    (x.x, x.y) = (to.0 - x.w * 0.5, to.1 - x.h * 0.5);
                    x.turn = (x.turn + by as f32).rem_euclid(360.0);
                }
                self.picked = None;
            }
            Do::Merge => self.browse = Some((Browse::open("Add a PDF", &self.folder(), vec!["pdf"]), Wait::Merge)),
            Do::Find => self.find = Some((Line::new(&self.find.take().map_or(String::new(), |f| f.0.text().to_string()), "Find", glyph::MAGNIFYING_GLASS), Rect::default())),
            Do::Next(back) => self.search(back),
            Do::Zoom(z) => {
                let mid = (self.view.x + self.view.w * 0.5, self.view.y + self.view.h * 0.5);
                self.zoom_by(1.25f32.powi(z as i32), mid);
            }
            Do::Hex(edge) => self.hex = Some((Line::new("", "#RRGGBB", g::PALETTE), edge, Rect::default())),
            _ => {}
        }
    }

    fn paste(&mut self, words_: Option<String>) {
        let ours = self.taken.clone().filter(|k| words_.as_ref().is_none_or(|w| w.trim_end() == k.0.trim_end()));
        let new = match (ours, words_) {
            (Some((_, c)), _) => c,
            (_, Some(w)) if w.trim_start().starts_with("<svg") || w.trim_start().starts_with("<?xml") => svg::read(&w).map(|s| s.0).unwrap_or_default(),
            (_, Some(w)) if !w.trim().is_empty() => {
                let wide = (w.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f32 * 10.0 + 20.0).min(self.size.0 * 0.8);
                vec![Rc::new(Shape { x: (self.size.0 - wide) * 0.5, y: self.size.1 * 0.3, w: wide, h: w.lines().count() as f32 * 25.0 + 8.0, text: Some(words(w.trim_end(), 18.0, false, 0, None)), ..Shape::default() })]
            }
            _ => return,
        };
        // Not right on top of the ones copied.
        let same = |s: &Rc<Shape>| self.all().iter().any(|o| o.x == s.x && o.y == s.y && o.w == s.w);
        let by = if new.iter().any(same) { 16.0 } else { 0.0 };
        self.step();
        let new = new.into_iter().map(|mut s| { let m = Rc::make_mut(&mut s); (m.x, m.y) = (m.x + by, m.y + by); s }).collect();
        self.put(new);
        if let Some(k) = self.taken.as_mut().filter(|_| by > 0.0) {
            for s in &mut k.1 {
                let s = Rc::make_mut(s);
                (s.x, s.y) = (s.x + by, s.y + by);
            }
        }
    }

    fn menu(&mut self, m: Menu, x: f32, y: f32) {
        let _ = &self.sel;
        let b = ' ';
        let inks = |f: fn(Color) -> Do| office::INKS.iter().chain(&write::MARKS).map(|c| (*c, f(*c))).collect::<Vec<_>>();
        let plain = |rows| Popup::new(x, y, rows);
        self.popup = Some(match m {
            Menu::Shapes => plain(SHAPES.iter().map(|s| (s.0, s.1, Do::Tool(s.2))).collect()),
            Menu::Fill => {
                let mut p = Popup::colors(x, y, inks(|c| Do::Fill(Some(c))));
                p.rows = vec![(g::NONE, "No fill", Do::Fill(None)), (g::HALF, "Gradient", Do::Menu(Menu::Shade)), (g::PALETTE, "Another colour", Do::Hex(false))];
                p
            }
            Menu::Shade => {
                let mut p = Popup::colors(x, y, inks(|c| Do::Shade(Some(c))));
                p.rows = vec![(glyph::ROTATE, "Turn the gradient", Do::Turn), (g::NONE, "One colour", Do::Shade(None))];
                p
            }
            Menu::Edge => {
                let mut p = Popup::colors(x, y, inks(|c| Do::Edge(Some(c))));
                p.rows = vec![(g::NONE, "No outline", Do::Edge(None)), (g::PALETTE, "Another colour", Do::Hex(true))];
                p
            }
            Menu::Thick => plain(THICK.iter().enumerate().map(|(i, t)| (b, t.0, Do::Thick(i as u8))).collect()),
            Menu::Alpha => plain(ALPHA.iter().enumerate().map(|(i, t)| (b, *t, Do::Alpha(i as u8))).collect()),
            Menu::Arrange => plain(vec![
                (g::UP, "To the front", Do::Order(true)),
                (g::DOWN_TO, "To the back", Do::Order(false)),
                (g::LEFT, "Align left", Do::Align(0)),
                (g::MIDDLE, "Centre across", Do::Align(1)),
                (g::RIGHT, "Align right", Do::Align(2)),
                (g::UP, "Align to the top", Do::Align(3)),
                (g::HALF, "Centre up and down", Do::Align(4)),
                (g::BOTTOM, "Align to the bottom", Do::Align(5)),
                (g::FLIP_X, "Flip sideways", Do::Flip(true)),
                (g::FLIP_Y, "Flip upside down", Do::Flip(false)),
                (g::SELECT, "Group", Do::Group(true)),
                (g::SQUARES, "Ungroup", Do::Group(false)),
            ]),
            Menu::Export => {
                let mut v = vec![(g::PDF, "Save as PDF", Do::Export(0)), (glyph::IMAGE, "Save as PNG", Do::Export(1))];
                match self.kind {
                    Kind::Slides => v.push((g::PATH, "Save as SVG", Do::Export(2))),
                    Kind::Pdf => v[0] = (g::PDF, "Only this page", Do::Export(3)),
                    Kind::Vector => {}
                }
                v.push((g::SAVE, "Save as", Do::SaveAs));
                plain(v)
            }
            Menu::New if self.show => plain(vec![(g::RECT, "16:9", Do::New(0)), (g::SQUARE, "4:3", Do::New(1))]),
            Menu::New => plain(SIZES.iter().enumerate().map(|(i, s)| (glyph::FILE, s.0, Do::New(i as u8))).collect()),
            Menu::Slide if self.kind == Kind::Pdf => plain(vec![
                (glyph::ROTATE, "Turn right", Do::Rotate(90)),
                (g::UNDO, "Turn left", Do::Rotate(-90)),
                (g::OPEN, "Add a PDF", Do::Merge),
                (g::ADD, "Empty page", Do::Add(3)),
                (g::COPY, "Duplicate", Do::Repeat),
                (glyph::TRASH, "Remove the page", Do::Remove),
            ]),
            Menu::Slide => {
                let mut v: Vec<_> = LAYOUTS.iter().enumerate().map(|(i, n)| (g::LAYOUT, *n, Do::Add(i as u8))).collect();
                v.push((g::COPY, "Duplicate", Do::Repeat));
                v.push((glyph::TRASH, "Remove the slide", Do::Remove));
                plain(v)
            }
            Menu::Looks => plain(LOOKS.iter().enumerate().map(|(i, l)| (g::DROP, l.0, Do::Look(i as u8))).collect()),
            Menu::Font(0) => plain(write::FACES.iter().zip(Face::ALL).map(|(n, f)| (b, *n, Do::Text(write::Do::Face(f)))).collect()),
            Menu::Font(_) => plain(write::SIZES.iter().enumerate().skip(2).map(|(i, n)| (b, *n, Do::Text(write::Do::Size(i as u8)))).collect()),
            Menu::Ink => {
                let mut p = Popup::colors(x, y, inks(|c| Do::Text(write::Do::Ink(false, Some(c)))));
                p.rows = vec![(glyph::X, "No colour", Do::Text(write::Do::Ink(false, None)))];
                p
            }
        });
    }

    fn folder(&self) -> PathBuf {
        let own = self.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf);
        own.unwrap_or_else(|| if self.kind != Kind::Vector { leafy_core::paths::user_dir("DOCUMENTS", "Documents") } else { leafy_core::paths::user_dir("PICTURES", "Pictures") })
    }

    fn name(&self, ext: &str) -> String {
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned());
        format!("{}.{ext}", stem.unwrap_or_else(|| t(match self.kind { Kind::Slides => "Presentation", Kind::Vector => "Drawing", Kind::Pdf => "Document" }).into()))
    }

    fn export(&mut self, text: &mut TextEngine, what: Wait, p: &Path) {
        let done = match what {
            Wait::Pdf | Wait::One => match self.pdf(text, (what == Wait::One).then_some(self.cur)) {
                Some(d) => leafy_core::fsio::save(&p.with_extension("pdf"), &d),
                None => Err(std::io::Error::other(t("The file is locked"))),
            },
            Wait::Svg => leafy_core::fsio::save(&p.with_extension("svg"), self.svg(text).as_bytes()),
            _ => {
                // Small drawings twice as big: they are for screens.
                let k = (2048.0 / self.size.0.max(self.size.1)).clamp(1.0, if self.size.0 < 300.0 { 8.0 } else if self.kind == Kind::Pdf { 3.0 } else { 2.0 });
                let i = self.picture(text, self.cur, k, true);
                leafy_core::fsio::save(&p.with_extension("png"), &leafy_render::png::encode_png(i.width, i.height, &i.rgba))
            }
        };
        match done {
            Ok(()) => self.say(t("Saved").into()),
            Err(e) => self.say(format!("{}: {e}", t("Not saved"))),
        }
    }

    /// Page `n` as a picture, `k` pixels a unit; `wait` until a PDF's page
    /// is there (or else white for now).
    fn picture(&self, text: &mut TextEngine, n: usize, k: f32, wait: bool) -> Image {
        let page = &self.pages[n];
        let size = self.size_of(n);
        let mut paper = Paper::new(((size.0 * k).round() as usize).max(1), ((size.1 * k).round() as usize).max(1), Color::TRANSPARENT);
        self.ground(&mut paper, n, M::scale(k, k), text, !wait, wait);
        for s in &page.shapes {
            self.store.draw(&mut paper, s, M::scale(k, k), text, page.ink(), None);
        }
        paper.done()
    }

    fn ground(&self, paper: &mut Paper, n: usize, m: M, text: &mut TextEngine, small: bool, wait: bool) {
        let page = &self.pages[n];
        let (w, h) = self.size_of(n);
        if let Some(f) = page.back {
            self.store.draw(paper, &Shape { w, h, fill: Some(f), ..Shape::default() }, m, text, Color::BLACK, None);
        }
        if let Some(s) = &page.sheet {
            let wide = if small { 280.0 } else { s.from.sizes[s.n].0 * m.size() };
            if let Some(i) = s.from.shot(s.n, wide, small, wait) {
                paper.image(&i, m.after(s.matrix()));
            }
        }
    }

    // ------------------------------------------------------------ a PDF's words

    /// The words of page `n`, where they are seen.
    fn words(&self, n: usize) -> Vec<pdfin::Word> {
        let Some(s) = &self.pages[n].sheet else { return Vec::new() };
        let (w, h) = s.from.sizes[s.n];
        let m = s.matrix().after(M::scale(1.0 / w, 1.0 / h));
        s.from.words(s.n, |all| {
            all.iter()
                .map(|x| {
                    let (a, b) = (m.at((x.0, x.1)), m.at((x.2, x.3)));
                    (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1), x.4.clone())
                })
                .collect()
        })
    }

    /// The word at `p`, or the nearest one not `far` away.
    fn nearest(&self, p: P, far: f32) -> Option<usize> {
        let d = |w: &pdfin::Word| {
            let (x, y) = ((w.0 - p.0).max(p.0 - w.2).max(0.0), (w.1 - p.1).max(p.1 - w.3).max(0.0));
            // Beside it on its line rather than above or below.
            x + y * 4.0
        };
        self.words(self.cur).iter().enumerate().map(|(i, w)| (i, d(w))).filter(|x| x.1 <= far).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
    }

    /// Stripes over words `a` to `b`: one for each line of them.
    fn stripes(&self, a: usize, b: usize) -> Vec<(f32, f32, f32, f32)> {
        let mut out: Vec<(f32, f32, f32, f32)> = Vec::new();
        for w in self.words(self.cur).iter().take(b + 1).skip(a) {
            match out.last_mut() {
                Some(o) if (o.1 + o.3 - w.1 - w.3).abs() < (w.3 - w.1) * 0.8 && w.0 > o.0 && w.0 - o.2 < (w.3 - w.1) * 3.0 => *o = (o.0, o.1.min(w.1), o.2.max(w.2), o.3.max(w.3)),
                _ => out.push((w.0, w.1, w.2, w.3)),
            }
        }
        out
    }

    fn picked_text(&self) -> String {
        let Some((a, b)) = self.picked else { return String::new() };
        let mut out = String::new();
        let mut last: Option<(f32, f32)> = None;
        for w in self.words(self.cur).iter().take(b + 1).skip(a) {
            if let Some(l) = last {
                out.push(if (l.0 - w.1).abs() < (w.3 - w.1) * 0.7 { ' ' } else { '\n' });
            }
            out += &w.4;
            last = Some((w.1, w.3));
        }
        out
    }

    /// A marker's stripes over the chosen words.
    fn mark(&mut self) {
        let Some((a, b)) = self.picked.take() else { return };
        let all = self.stripes(a, b);
        self.step();
        let new = all.into_iter().map(|r| Rc::new(Shape { x: r.0 - 1.0, y: r.1, w: r.2 - r.0 + 2.0, h: r.3 - r.1, fill: Some(MARKER.into()), group: 1, ..Shape::default() })).collect();
        let tool = self.tool;
        self.put(new);
        self.sel.clear();
        self.tool = tool;
    }

    /// Where the text looked for is on page `n`: first and last word.
    fn hits_on(&self, n: usize) -> Vec<(usize, usize)> {
        let Some(what) = self.find.as_ref().map(|f| f.0.text().trim().to_lowercase()).filter(|w| !w.is_empty()) else { return Vec::new() };
        let mut all = String::new();
        let mut at = Vec::new();
        for (i, w) in self.words(n).iter().enumerate() {
            at.extend(std::iter::repeat_n(i, w.4.to_lowercase().len() + 1));
            all += &w.4.to_lowercase();
            all.push(' ');
        }
        all.match_indices(&what).map(|(i, m)| (at[i], at[i + m.len() - 1])).collect()
    }

    fn search(&mut self, back: bool) {
        let n = self.pages.len();
        let here = self.hits_on(self.cur).len();
        let next = match (self.found, back) { (Some(i), false) => i + 1, (Some(i), true) => i.wrapping_sub(1), (None, false) => 0, (None, true) => here.wrapping_sub(1) };
        if next < here {
            self.found = Some(next);
        } else {
            let Some((page, hits)) = (1..=n).map(|k| (self.cur + if back { n * 2 - k } else { k }) % n).map(|p| (p, self.hits_on(p).len())).find(|p| p.1 > 0) else { return self.say(t("Nothing found").into()) };
            self.go_to(page);
            self.found = Some(if back { hits - 1 } else { 0 });
        }
        // Into sight.
        let hit = self.found.and_then(|i| self.hits_on(self.cur).get(i).copied());
        if let Some(w) = hit.and_then(|h| self.words(self.cur).get(h.0).cloned()) {
            let (k, o) = self.at();
            let y = w.1 * k + o.1;
            if self.zoom > 0.0 && !(self.view.y + 60.0 * self.scale..self.view.bottom() - 60.0 * self.scale).contains(&y) {
                self.pan.1 += self.view.y + self.view.h * 0.4 - y;
            }
        }
        self.shot = None;
    }

    fn go_to(&mut self, n: usize) {
        self.cur = n.min(self.pages.len() - 1);
        self.size = self.size_of(self.cur);
        self.sel.clear();
        (self.points, self.picked, self.found, self.shot) = (false, None, None, None);
    }

    /// The page's top at the window's top (or both bottoms).
    fn edge_to(&mut self, bottom: bool) {
        let over = self.size.1 * self.zoom * self.scale - self.view.h + 36.0 * self.scale;
        self.pan.1 = if over <= 0.0 { 0.0 } else if bottom { -over * 0.5 } else { over * 0.5 };
    }

    /// Over the page with the wheel, and on to the next one.
    fn wheel(&mut self, d: f32) {
        let v = self.view;
        let (k, o) = self.at();
        let room = 18.0 * self.scale;
        let fits = self.size.1 * k <= v.h;
        let ended = fits || if d > 0.0 { o.1 + self.size.1 * k + room <= v.bottom() + 1.0 } else { o.1 - room >= v.y - 1.0 };
        if !ended {
            let mut to = self.pan.1 - d * 48.0 * self.scale;
            let over = (self.size.1 * k - v.h) * 0.5 + room;
            to = to.clamp(-over, over);
            (self.pan.1, self.wheel.0, self.shot) = (to, 0.0, None);
            return;
        }
        if self.wheel.1.elapsed() < Duration::from_millis(300) {
            return;
        }
        self.wheel.0 += d;
        if self.wheel.0.abs() < 0.9 {
            return;
        }
        let to = if d > 0.0 { self.cur + 1 } else { self.cur.wrapping_sub(1) };
        self.wheel = (0.0, Instant::now());
        if to < self.pages.len() {
            self.done_writing();
            self.go_to(to);
            if self.zoom > 0.0 {
                self.edge_to(d < 0.0);
            }
        }
    }

    fn add_picture(&mut self, p: &Path, at: Option<P>) {
        // A drawing stays one of shapes.
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
            if let Some((mut new, size)) = std::fs::read_to_string(p).ok().and_then(|s| svg::read(&s)).filter(|s| !s.0.is_empty()) {
                self.step();
                let k = (self.size.0 * 0.6 / size.0).min(self.size.1 * 0.6 / size.1).min(1.0);
                let o = at.unwrap_or(((self.size.0 - size.0 * k) * 0.5, (self.size.1 - size.1 * k) * 0.5));
                for s in &mut new {
                    let s = Rc::make_mut(s);
                    grow(s, k, (0.0, 0.0));
                    (s.x, s.y, s.group) = (s.x + o.0, s.y + o.1, 1);
                }
                return self.put(new);
            }
        }
        let Some((d, w, h)) = picture_file(p) else { return self.say(format!("{}: {}", t("Cannot open"), p.display())) };
        self.step();
        let k = (self.size.0 * 0.6 / w).min(self.size.1 * 0.7 / h).min(1.0);
        let (w, h) = (w * k, h * k);
        let o = at.map_or(((self.size.0 - w) * 0.5, (self.size.1 - h) * 0.5), |p| (p.0 - w * 0.5, p.1 - h * 0.5));
        self.put(vec![Rc::new(Shape { form: Form::Picture(Pixels(Arc::new(d))), x: o.0, y: o.1, w, h, ..Shape::default() })]);
    }

    /// The pen's path so far as segments.
    fn pen_path(&self, close: bool) -> Vec<Seg> {
        let mut out = Vec::new();
        for (i, (p, _)) in self.pen.iter().enumerate() {
            if i == 0 {
                out.push(Seg::Move(p.0, p.1));
            } else {
                out.push(join(self.pen[i - 1], self.pen[i]));
            }
        }
        if close {
            out.push(join(self.pen[self.pen.len() - 1], self.pen[0]));
            out.push(Seg::Close);
        }
        out
    }

    fn finish_pen(&mut self, close: bool) {
        if self.pen.len() > 1 {
            let segs = self.pen_path(close);
            self.step();
            let ink = self.pages[self.cur].ink();
            let s = Shape { fill: if close { self.fill } else { None }, line: if close { self.edge } else { self.edge.or(self.fill.map(|f| f.a)).or(Some(ink)) }, thick: self.thick, ..Shape::from_path(&segs) };
            self.put(vec![Rc::new(s)]);
        }
        self.pen.clear();
        self.shot = None;
    }

    /// The corners and middles to pull at, in units: `(hx, hy, where)`.
    fn handles(&self) -> Vec<(f32, f32, P)> {
        if self.write.is_some() || self.points || self.sel.is_empty() || self.tool != Tool::Move {
            return Vec::new();
        }
        if self.sel.len() > 1 {
            let b = around(&self.chosen());
            return [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|h: P| (h.0, h.1, (if h.0 < 0.0 { b.0 } else { b.2 }, if h.1 < 0.0 { b.1 } else { b.3 }))).to_vec();
        }
        let s = &self.all()[self.sel[0]];
        if s.is_line() {
            let (a, b) = s.ends();
            return vec![(-1.0, 0.0, a), (1.0, 0.0, b)];
        }
        let m = s.matrix();
        let mut v = Vec::new();
        for hy in [-1.0, 0.0, 1.0] {
            for hx in [-1.0, 0.0, 1.0] {
                if hx != 0.0 || hy != 0.0 {
                    v.push((hx, hy, m.at((s.x + s.w * (hx + 1.0) * 0.5, s.y + s.h * (hy + 1.0) * 0.5))));
                }
            }
        }
        // And one above, to turn it.
        let up = 26.0 * self.scale / self.at().0;
        v.push((0.0, 0.0, m.at((s.mid().0, s.y - up))));
        v
    }

    /// Every point of the chosen path: `(segment, which of its three)`.
    fn path_points(&self) -> Vec<(usize, usize, P)> {
        let Some(s) = self.sel.first().and_then(|i| self.all().get(*i)).filter(|_| self.points) else { return Vec::new() };
        let mut v = Vec::new();
        for (i, g) in s.outline().iter().enumerate() {
            match *g {
                Seg::Move(x, y) | Seg::Line(x, y) => v.push((i, 2, (x, y))),
                Seg::Curve(a, b, c, d, x, y) => v.extend([(i, 0, (a, b)), (i, 1, (c, d)), (i, 2, (x, y))]),
                Seg::Close => {}
            }
        }
        v
    }

    fn move_point(&mut self, seg: usize, k: usize, p: P) {
        let i = self.sel[0];
        let s = self.shape(i);
        let mut segs = s.outline();
        let was = |g: &Seg| match *g { Seg::Move(x, y) | Seg::Line(x, y) | Seg::Curve(.., x, y) => (x, y), Seg::Close => (0.0, 0.0) };
        let old = was(&segs[seg]);
        // A ring's first point is its last as well.
        let twin = if k == 2 {
            let start = segs[..=seg].iter().rposition(|g| matches!(g, Seg::Move(..))).unwrap_or(0);
            let end = segs[start..].iter().position(|g| matches!(g, Seg::Close)).map(|e| start + e - 1);
            let same = |a: usize| { let q = was(&segs[a]); (q.0 - old.0).hypot(q.1 - old.1) < 0.01 };
            if seg == start { end.filter(|e| same(*e)) } else if Some(seg) == end && same(start) { Some(start) } else { None }
        } else {
            None
        };
        let d = (p.0 - old.0, p.1 - old.1);
        for at in std::iter::once(seg).chain(twin) {
            match (&mut segs[at], k) {
                (Seg::Move(x, y) | Seg::Line(x, y), _) => (*x, *y) = p,
                (Seg::Curve(a, b, ..), 0) => (*a, *b) = p,
                (Seg::Curve(_, _, c, d, ..), 1) => (*c, *d) = p,
                (Seg::Curve(_, _, c, e, x, y), _) => {
                    (*c, *e, *x, *y) = (*c + d.0, *e + d.1, p.0, p.1);
                }
                _ => {}
            }
            // Its other handle comes along.
            if k == 2 {
                if let Some(Seg::Curve(a, b, ..)) = segs.get_mut(at + 1) {
                    (*a, *b) = (*a + d.0, *b + d.1);
                }
            }
        }
        let new = Shape::from_path(&segs);
        (s.form, s.x, s.y, s.w, s.h) = (new.form, new.x, new.y, new.w, new.h);
    }

    // ------------------------------------------------------------ mouse

    fn down(&mut self, cx: &mut Cx, x: f32, y: f32, button: u32) {
        let p = self.unit(x, y);
        let near = 9.0 * self.scale / self.at().0;
        self.shot = None;
        if button == 0x112 {
            if self.zoom == 0.0 {
                self.zoom = self.at().0 / self.scale;
            }
            self.drag = Some(Drag::Pan((x, y), self.pan));
            return;
        }
        let double = self.clicks.0.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) && (self.clicks.1 .0 - x).hypot(self.clicks.1 .1 - y) < 6.0 * self.scale;
        self.clicks = (if double { None } else { Some(Instant::now()) }, (x, y));
        let hit = |b: &Board, p: P| (0..b.all().len()).rev().find(|i| b.all()[*i].hit(p, near * 0.4));
        if button == BTN_RIGHT {
            if let Some(i) = hit(self, p).filter(|i| !self.sel.contains(i)) {
                self.done_writing();
                self.sel = vec![i];
                self.whole();
            }
            let mut v = vec![(glyph::SCISSORS, "Cut", Do::Cut), (glyph::COPY, "Copy", Do::Copy), (glyph::CLIPBOARD, "Paste", Do::Paste)];
            if !self.sel.is_empty() {
                v.extend([(g::COPY, "Duplicate", Do::Double), (glyph::TRASH, "Delete", Do::Delete), (g::STACK, "Arrange", Do::Menu(Menu::Arrange)), (g::PATH, "Edit points", Do::Points)]);
                if self.chosen().iter().any(|s| s.text.is_some()) {
                    v.push((g::PEN, "Letters to shapes", Do::Outlines));
                }
            }
            self.popup = Some(Popup::new(x, y, v));
            return;
        }
        if button != BTN_LEFT {
            return;
        }
        if let Some((i, _)) = &self.write {
            let i = *i;
            if self.all()[i].hit(p, 0.0) || { let s = &self.all()[i]; let q = M::turn(-s.turn, s.mid()).at(p); q.0 > s.x && q.0 < s.x + s.w && q.1 > s.y && q.1 < s.y + s.h } {
                if let Some(at) = self.word_at(cx.text, i, p) {
                    if let Some((_, w)) = self.write.as_mut() {
                        w.go(at, cx.shift);
                        if double {
                            let (a, b) = (w.near(at, true, true), w.near(at, false, true));
                            w.go(a, false);
                            w.go(b, true);
                        }
                    }
                    self.drag = Some(Drag::Words);
                }
                return;
            }
            self.done_writing();
        }
        match self.tool {
            Tool::Move => {
                if self.points {
                    if let Some(k) = self.path_points().iter().rev().find(|k| (k.2 .0 - p.0).hypot(k.2 .1 - p.1) < near) {
                        self.step();
                        self.drag = Some(Drag::Point(k.0, k.1));
                        return;
                    }
                }
                if let Some(h) = self.handles().iter().rev().find(|h| (h.2 .0 - p.0).hypot(h.2 .1 - p.1) < near) {
                    self.step();
                    let one = self.all()[self.sel[0]].clone();
                    self.drag = Some(if self.sel.len() > 1 {
                        let b = around(&self.chosen());
                        Drag::Scale { fix: (if h.0 < 0.0 { b.2 } else { b.0 }, if h.1 < 0.0 { b.3 } else { b.1 }), from: h.2, old: self.chosen() }
                    } else if one.is_line() {
                        Drag::End(h.0 > 0.0)
                    } else if h.0 == 0.0 && h.1 == 0.0 {
                        Drag::Turn
                    } else {
                        Drag::Size { hx: h.0, hy: h.1, old: one }
                    });
                    return;
                }
                match hit(self, p) {
                    Some(i) => {
                        if double {
                            self.sel = vec![i];
                            return if matches!(self.all()[i].form, Form::Path(_)) && !self.show { self.act(cx.text, Do::Points) } else { self.start_writing(i) };
                        }
                        let again = cx.shift && self.sel.contains(&i);
                        if !self.sel.contains(&i) {
                            if !cx.shift && !cx.ctrl {
                                self.sel.clear();
                            }
                            self.sel.push(i);
                            self.points = false;
                        }
                        self.whole();
                        if !self.sel.is_empty() {
                            self.drag = Some(Drag::Move { from: p, old: self.chosen(), moved: false, again: again.then_some(i) });
                        }
                    }
                    None => {
                        if !cx.shift {
                            self.sel.clear();
                        }
                        self.points = false;
                        self.picked = None;
                        if double {
                            self.picked = self.nearest(p, 0.0).map(|i| (i, i));
                            return;
                        }
                        self.drag = Some(self.nearest(p, 12.0).map_or(Drag::Frame(p, p), Drag::Pick));
                    }
                }
            }
            Tool::Pen => {
                if self.pen.len() > 2 && (self.pen[0].0 .0 - p.0).hypot(self.pen[0].0 .1 - p.1) < near {
                    return self.finish_pen(true);
                }
                if double {
                    return self.finish_pen(false);
                }
                self.pen.push((p, p));
                self.drag = Some(Drag::Handle);
            }
            Tool::Hand => self.drag = Some(Drag::Hand(vec![p])),
            Tool::Marker if self.nearest(p, 12.0).is_some() => {
                self.picked = None;
                self.drag = self.nearest(p, 12.0).map(Drag::Pick);
            }
            tool => {
                self.step();
                let ink = self.pages[self.cur].ink();
                let form = match tool {
                    Tool::Round => Form::Rect(0.2),
                    Tool::Ellipse => Form::Ellipse,
                    Tool::Triangle => Form::Triangle,
                    Tool::Star => Form::Star(5, 0.4),
                    Tool::Arrow => Form::Arrow,
                    Tool::Line => Form::Line(false, false, false),
                    Tool::Pointer => Form::Line(true, false, false),
                    _ => Form::Rect(0.0),
                };
                let mut s = Shape { form, x: p.0, y: p.1, w: 0.0, h: 0.0, thick: self.thick, ..Shape::default() };
                if s.is_line() {
                    s.line = self.edge.or(self.fill.map(|f| f.a)).or(Some(ink));
                } else if tool == Tool::Text {
                    s.text = Some(words("", if self.size.0 < 200.0 { 10.0 } else { 18.0 }, false, 0, None));
                } else if tool == Tool::Marker {
                    s.fill = Some(MARKER.into());
                } else {
                    (s.fill, s.line) = (self.fill, self.edge);
                    if s.fill.is_none() && s.line.is_none() {
                        s.line = Some(ink);
                    }
                }
                self.pages[self.cur].shapes.push(Rc::new(s));
                self.sel = vec![self.all().len() - 1];
                self.drag = Some(Drag::Make(p));
            }
        }
    }

    fn moved(&mut self, cx: &mut Cx, x: f32, y: f32) {
        self.mouse = self.unit(x, y);
        let p = self.mouse;
        let near = 6.0 * self.scale / self.at().0;
        if self.tool == Tool::Pen && !self.pen.is_empty() {
            self.shot = None;
        }
        let Some(mut drag) = self.drag.take() else { return };
        self.shot = None;
        match &mut drag {
            Drag::Pan(from, old) => self.pan = (old.0 + x - from.0, old.1 + y - from.1),
            Drag::Move { from, old, moved, .. } => {
                let d = (p.0 - from.0, p.1 - from.1);
                if !*moved && d.0.hypot(d.1) < near * 0.5 {
                    self.drag = Some(drag);
                    return;
                }
                if !*moved {
                    self.step();
                    *moved = true;
                }
                let d = if cx.shift { if d.0.abs() > d.1.abs() { (d.0, 0.0) } else { (0.0, d.1) } } else { d };
                let d = self.snap(around(old), d, cx.ctrl);
                for (i, o) in self.sel.clone().into_iter().zip(old.iter()) {
                    let s = self.shape(i);
                    (s.x, s.y) = (o.x + d.0, o.y + d.1);
                }
            }
            Drag::Size { hx, hy, old } => {
                let q = M::turn(-old.turn, old.mid()).at(p);
                let (mut l, mut t, mut r, mut b) = (old.x, old.y, old.x + old.w, old.y + old.h);
                if *hx > 0.0 { r = q.0.max(l + 1.0) } else if *hx < 0.0 { l = q.0.min(r - 1.0) }
                if *hy > 0.0 { b = q.1.max(t + 1.0) } else if *hy < 0.0 { t = q.1.min(b - 1.0) }
                // Pictures keep their shape; others with Shift.
                if *hx != 0.0 && *hy != 0.0 && cx.shift != matches!(old.form, Form::Picture(_)) {
                    let k = ((r - l) / old.w.max(0.01)).max((b - t) / old.h.max(0.01));
                    if *hx > 0.0 { r = l + old.w * k } else { l = r - old.w * k }
                    if *hy > 0.0 { b = t + old.h * k } else { t = b - old.h * k }
                }
                let mid = old.matrix().at(((l + r) * 0.5, (t + b) * 0.5));
                let i = self.sel[0];
                let s = self.shape(i);
                (s.w, s.h) = (r - l, b - t);
                (s.x, s.y) = (mid.0 - s.w * 0.5, mid.1 - s.h * 0.5);
            }
            Drag::Scale { fix, from, old } => {
                let k = ((p.0 - fix.0).hypot(p.1 - fix.1) / (from.0 - fix.0).hypot(from.1 - fix.1).max(0.01)).max(0.02);
                for (i, o) in self.sel.clone().into_iter().zip(old.iter()) {
                    let mut new = (**o).clone();
                    grow(&mut new, k, *fix);
                    *self.shape(i) = new;
                }
            }
            Drag::Turn => {
                let i = self.sel[0];
                let mid = self.all()[i].mid();
                let mut a = (p.1 - mid.1).atan2(p.0 - mid.0).to_degrees() + 90.0;
                let near = (a / 45.0).round() * 45.0;
                if cx.shift {
                    a = (a / 15.0).round() * 15.0;
                } else if (a - near).abs() < 3.0 {
                    a = near;
                }
                self.shape(i).turn = a.rem_euclid(360.0);
            }
            Drag::End(second) => {
                let i = self.sel[0];
                let (a, b) = self.all()[i].ends();
                let q = straight(if *second { a } else { b }, p, cx.shift);
                let s = self.shape(i);
                if *second { s.set_ends(a, q) } else { s.set_ends(q, b) }
            }
            Drag::Make(from) => {
                let i = self.sel[0];
                let tool = self.tool;
                let s = self.shape(i);
                if s.is_line() {
                    s.set_ends(*from, straight(*from, p, cx.shift));
                } else {
                    let (mut w, mut h) = (p.0 - from.0, p.1 - from.1);
                    if cx.shift && tool != Tool::Text {
                        let m = w.abs().max(h.abs());
                        (w, h) = (m * w.signum(), m * h.signum());
                    }
                    (s.x, s.y, s.w, s.h) = (from.0.min(from.0 + w), from.1.min(from.1 + h), w.abs(), h.abs());
                }
            }
            Drag::Frame(_, to) => *to = p,
            Drag::Pick(from) => {
                if let Some(i) = self.nearest(p, f32::MAX) {
                    self.picked = Some((i.min(*from), i.max(*from)));
                }
            }
            Drag::Words => {
                let i = self.write.as_ref().map_or(0, |w| w.0);
                if let Some(at) = self.word_at(cx.text, i, p) {
                    if let Some((_, w)) = self.write.as_mut() {
                        w.go(at, true);
                    }
                }
            }
            Drag::Hand(points) => {
                if points.last().is_none_or(|l| (l.0 - p.0).hypot(l.1 - p.1) * self.at().0 > 1.5 * self.scale) {
                    points.push(p);
                }
            }
            Drag::Handle => if let Some(l) = self.pen.last_mut() { l.1 = p },
            Drag::Point(seg, k) => self.move_point(*seg, *k, p),
            Drag::Slide(_, at) => *at = y,
        }
        self.drag = Some(drag);
    }

    fn up(&mut self, cx: &mut Cx) {
        self.guides.clear();
        let Some(drag) = self.drag.take() else { return };
        self.stale(false);
        match drag {
            Drag::Make(from) => {
                let i = self.sel[0];
                let tiny = 5.0 * self.scale / self.at().0;
                let tool = self.tool;
                let whole = self.size;
                let s = self.shape(i);
                if s.w < tiny && s.h < tiny {
                    // Only a click: a size of its own.
                    let k = whole.0.min(whole.1);
                    (s.w, s.h) = if tool == Tool::Text { (k * 0.5, 30.0) } else { (k * 0.25, k * 0.25) };
                    if tool != Tool::Text {
                        (s.x, s.y) = (from.0 - s.w * 0.5, from.1 - s.h * 0.5);
                    }
                }
                self.tool = Tool::Move;
                if tool == Tool::Text {
                    // (`start_writing` takes a step of its own.)
                    self.undo.pop();
                    self.start_writing(i);
                }
            }
            Drag::Pick(_) if self.tool == Tool::Marker => self.mark(),
            // Clicked once more with Shift: not chosen any longer.
            Drag::Move { moved: false, again: Some(i), .. } => {
                let group = self.all()[i].group;
                let page = &self.pages[self.cur].shapes;
                self.sel.retain(|k| *k != i && (group == 0 || page[*k].group != group));
            }
            Drag::Frame(a, b) => {
                let (l, t, r, d) = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
                for i in 0..self.all().len() {
                    let o = self.all()[i].bounds();
                    if o.0 >= l && o.1 >= t && o.2 <= r && o.3 <= d && !self.sel.contains(&i) {
                        self.sel.push(i);
                    }
                }
                self.whole();
            }
            Drag::Hand(points) if points.len() > 1 => {
                let (a, b) = (points[0], points[points.len() - 1]);
                let k = self.at().0;
                let close = points.len() > 12 && (a.0 - b.0).hypot(a.1 - b.1) * k < 10.0 * self.scale;
                // Smoothed in pixels, so that it is as fine as it was drawn.
                let px: Vec<P> = points.iter().map(|p| (p.0 * k, p.1 * k)).collect();
                let segs = moved(&svg::smooth(&px, close), M::scale(1.0 / k, 1.0 / k));
                self.step();
                let ink = self.pages[self.cur].ink();
                let line = self.edge.or(self.fill.map(|f| f.a)).or(Some(ink));
                self.put(vec![Rc::new(Shape { line, thick: self.thick, ..Shape::from_path(&segs) })]);
                self.sel.clear();
                self.tool = Tool::Hand;
            }
            Drag::Slide(from, y) => {
                let to = (0..self.pages.len()).filter_map(|i| Some((i, self.hits.rect(|d| *d == Do::Slide(i))?))).min_by(|a, b| (a.1.y + a.1.h * 0.5 - y).abs().total_cmp(&(b.1.y + b.1.h * 0.5 - y).abs())).map_or(from, |x| x.0);
                if to != from {
                    self.step();
                    let p = self.pages.remove(from);
                    self.pages.insert(to, p);
                    self.cur = to;
                    self.stale(true);
                }
            }
            _ => {}
        }
        cx.redraw();
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        cx.redraw();
        self.shot = None;
        let c = char::from_u32(k.sym).map(|c| c.to_ascii_lowercase()).filter(|_| k.ctrl);
        let d = match c {
            Some('s') if k.shift => Some(Do::SaveAs),
            Some('s') => Some(Do::Save),
            Some('o') => Some(Do::Open),
            Some('+' | '=') => Some(Do::Zoom(1)),
            Some('-') => Some(Do::Zoom(-1)),
            Some('0') => Some(Do::Zoom(0)),
            Some('f') if self.kind == Kind::Pdf => Some(Do::Find),
            _ => None,
        };
        if let Some(d) = d {
            return self.act(cx.text, d);
        }
        if let Some((_, w)) = self.write.as_mut() {
            if k.sym == sym::ESCAPE {
                return self.done_writing();
            }
            if !matches!(c, Some('n' | 'p' | 'f')) {
                w.key(cx, k);
                self.follow();
            }
            return;
        }
        let far = if k.shift { 10.0 } else { 1.0 };
        let nudge = match k.sym {
            sym::LEFT => Some((-far, 0.0)),
            sym::RIGHT => Some((far, 0.0)),
            sym::UP => Some((0.0, -far)),
            sym::DOWN => Some((0.0, far)),
            _ => None,
        };
        let d = match k.sym {
            _ if nudge.is_some() && !self.sel.is_empty() => {
                let (x, y) = nudge.unwrap_or_default();
                return self.each(|s| (s.x, s.y) = (s.x + x, s.y + y));
            }
            sym::LEFT if self.show => Do::Slide(self.cur.saturating_sub(1)),
            sym::RIGHT if self.show => Do::Slide(self.cur + 1),
            sym::HOME if self.show => Do::Slide(0),
            sym::END if self.show => Do::Slide(self.pages.len()),
            sym::UP | sym::PAGE_UP if self.show => Do::Slide(self.cur.saturating_sub(1)),
            sym::DOWN | sym::PAGE_DOWN if self.show => Do::Slide(self.cur + 1),
            sym::DELETE | sym::BACKSPACE if self.pen.is_empty() => Do::Delete,
            sym::BACKSPACE => {
                self.pen.pop();
                return;
            }
            sym::F5 if self.show => {
                if !k.shift {
                    self.act(cx.text, Do::Slide(0));
                }
                Do::Play
            }
            sym::ESCAPE | sym::RETURN | sym::KP_ENTER if !self.pen.is_empty() => return self.finish_pen(false),
            sym::ESCAPE => {
                if self.points { self.points = false } else { self.sel.clear() }
                return self.tool = Tool::Move;
            }
            sym::RETURN | sym::KP_ENTER | sym::F2 if self.sel.len() == 1 => return self.start_writing(self.sel[0]),
            sym::TAB if !self.all().is_empty() => {
                let n = self.all().len();
                let i = self.sel.first().map_or(0, |i| if k.shift { (i + n - 1) % n } else { (i + 1) % n });
                return self.sel = vec![i];
            }
            _ => match c {
                Some('z') if k.shift => Do::Redo,
                Some('z') => Do::Undo,
                Some('y') => Do::Redo,
                Some('a') => Do::All,
                Some('c') => Do::Copy,
                Some('x') => Do::Cut,
                Some('v') => Do::Paste,
                Some('d') => Do::Double,
                Some('g') => Do::Group(!k.shift),
                Some('n') if self.show => Do::Add(if self.kind == Kind::Pdf { 3 } else { 1 }),
                Some('b') => Do::Text(write::Do::Bold),
                Some('i') => Do::Text(write::Do::Italic),
                Some('u') => Do::Text(write::Do::Under),
                Some(_) => return,
                None => match k.text.as_str() {
                    " " if self.kind == Kind::Pdf => {
                        // A window further.
                        self.wheel.1 = Instant::now() - Duration::from_secs(1);
                        let d = (self.view.h / self.scale / 48.0 - 1.5) * if k.shift { -1.0 } else { 1.0 };
                        return self.wheel(d);
                    }
                    "h" if self.kind == Kind::Pdf => Do::Tool(Tool::Marker),
                    "v" => Do::Tool(Tool::Move),
                    "r" => Do::Tool(Tool::Rect),
                    "o" => Do::Tool(Tool::Ellipse),
                    "l" => Do::Tool(Tool::Line),
                    "t" => Do::Tool(Tool::Text),
                    "p" => Do::Tool(Tool::Pen),
                    "b" => Do::Tool(Tool::Hand),
                    "]" => Do::Order(true),
                    "[" => Do::Order(false),
                    _ => return,
                },
            },
        };
        self.act(cx.text, d);
    }

    // ------------------------------------------------------------ paint

    fn paint_tools(&mut self, ui: &mut Ui, area: Rect) -> f32 {
        let s = ui.scale;
        let words = self.look();
        let l = words.map_or(Look::default(), |w| w.0);
        let (has, some) = (words.is_some(), !self.sel.is_empty());
        let align = words.map_or(9, |w| w.1);
        let anchor = self.sel.first().and_then(|i| self.all().get(*i)).map_or(0, |s| s.anchor);
        let (h, left) = (36.0 * s, area.x + 14.0 * s);
        let (mut x, mut y) = (left, area.y + 10.0 * s);
        type B = (char, &'static str, bool, bool, Do);
        let now = SHAPES.iter().find(|s| s.2 == self.tool);
        let tool = |c: char, n: &'static str, t: Tool| -> B { (c, n, self.tool == t, true, Do::Tool(t)) };
        let mut groups: Vec<Vec<B>> = vec![
            vec![(glyph::FILE, "New", false, true, Do::Menu(Menu::New)), (g::OPEN, "Open", false, true, Do::Open), (g::SAVE, "Save", false, true, Do::Save), (g::PDF, "Export", false, true, Do::Menu(Menu::Export)), (g::UNDO, "Undo", false, !self.undo.is_empty(), Do::Undo), (g::REDO, "Redo", false, !self.redo.is_empty(), Do::Redo)],
            vec![tool(g::CURSOR, "Select", Tool::Move), (now.map_or(g::RECT, |n| n.0), "Shapes", now.is_some(), true, Do::Menu(Menu::Shapes)), tool(g::LINE, "Line", Tool::Line), tool(g::ARROW, "Arrow", Tool::Pointer), tool(g::PEN, "Pen", Tool::Pen), tool(g::HAND, "Drawing by hand", Tool::Hand), tool(g::TEXT, "Text", Tool::Text), (glyph::IMAGE, "Insert a picture", false, true, Do::Picture)],
            vec![(g::BUCKET, "Fill", false, true, Do::Menu(Menu::Fill)), (glyph::PENCIL, "Outline", false, true, Do::Menu(Menu::Edge)), (g::EDGE, "Thickness", false, true, Do::Menu(Menu::Thick)), (g::DROP, "Opacity", false, some, Do::Menu(Menu::Alpha)), (g::STACK, "Arrange", false, some, Do::Menu(Menu::Arrange)), (g::PATH, "Edit points", self.points, self.sel.len() == 1, Do::Points)],
            vec![],
            vec![(g::BOLD, "Bold", has && l.bold, has, Do::Text(write::Do::Bold)), (g::ITALIC, "Italic", has && l.italic, has, Do::Text(write::Do::Italic)), (g::UNDER, "Underline", has && l.under, has, Do::Text(write::Do::Under)), (g::LETTERS, "Text colour", has && l.ink.is_some(), has, Do::Menu(Menu::Ink)), (g::DOTS, "Bullets", words.is_some_and(|w| w.2 == List::Dots), has, Do::Text(write::Do::Bullets(List::Dots)))],
            vec![(g::ALIGN[0], "Left", align == 0, has, Do::Text(write::Do::Align(0))), (g::ALIGN[1], "Centre", align == 1, has, Do::Text(write::Do::Align(1))), (g::ALIGN[2], "Right", align == 2, has, Do::Text(write::Do::Align(2)))],
            vec![(g::UP, "To the top", has && anchor == 0, has, Do::Anchor(0)), (g::HALF, "In the middle", has && anchor == 1, has, Do::Anchor(1)), (g::DOWN_TO, "To the bottom", has && anchor == 2, has, Do::Anchor(2))],
        ];
        match self.kind {
            Kind::Slides => groups.push(vec![(g::ADD, "New slide", false, true, Do::Menu(Menu::Slide)), (g::PALETTE, "Look", false, true, Do::Menu(Menu::Looks))]),
            Kind::Pdf => {
                // Reading comes first; what only drawings need goes.
                groups[0].remove(0);
                groups[1].insert(1, tool(g::MARK, "Highlight", Tool::Marker));
                groups[1].retain(|b| b.4 != Do::Tool(Tool::Pen));
                groups[2].truncate(4);
                groups.truncate(5);
                groups[4].truncate(4);
                groups.insert(1, vec![(glyph::MAGNIFYING_GLASS, "Find", self.find.is_some(), true, Do::Find), (g::ADD, "Pages", false, true, Do::Menu(Menu::Slide))]);
            }
            Kind::Vector => {}
        }
        let end = area.right() - 14.0 * s;
        for (i, list) in groups.iter().enumerate() {
            if list.is_empty() {
                let pills = [write::FACES[l.face as usize].to_string(), format!("{}", (l.size * 10.0).round() / 10.0)];
                let widths: Vec<f32> = pills.iter().map(|p| kit::text_width(ui, p, ui::BOLD, 13.0) + 48.0 * s).collect();
                if x + widths.iter().sum::<f32>() > end {
                    (x, y) = (left, y + h + 8.0 * s);
                }
                for (n, (text, w)) in pills.iter().zip(&widths).enumerate() {
                    let r = Rect::new(x, y, *w, h);
                    if write::pill(ui, &format!("board:pill{n}"), r, text, n == 0, n == 1, has) {
                        self.hits.add(r, Do::Menu(Menu::Font(n as u8)));
                    }
                    x += w + 3.0 * s;
                }
                x += 7.0 * s;
                continue;
            }
            let w = ui::tools_w(ui, h, list.len());
            if x > left && x + w > end {
                (x, y) = (left, y + h + 8.0 * s);
            }
            let tools: Vec<ui::Tool> = list.iter().map(|b| (b.0, t(b.1), b.2, b.3)).collect();
            for (r, b) in ui::tools(ui, &format!("board:{i}"), x, y, h, &tools).into_iter().zip(list).filter(|z| z.1 .3) {
                self.hits.add(r, b.4);
                // What is chosen, as a stripe under its icon.
                let c = match b.4 { Do::Menu(Menu::Fill) => self.now().0.map(|f| f.a), Do::Menu(Menu::Edge) => self.now().1, _ => None };
                if let Some(c) = c {
                    ui.scene.push_solid(Rect::new(r.x + r.w * 0.28, r.bottom() - 7.0 * s, r.w * 0.44, 3.0 * s), 1.5 * s, c);
                }
            }
            x += w + 10.0 * s;
        }
        if self.show {
            let w = kit::text_width(ui, t("Present"), ui::BOLD, 14.0) + 56.0 * s;
            if x + w > end {
                y += h + 8.0 * s;
            }
            let r = ui::pill_button(ui, "board:play", Rect::new(end - w, y, w, h), Some(glyph::PLAY), t("Present"), true);
            self.hits.add(r, Do::Play);
        }
        y + h + 10.0 * s
    }

    /// The fill and the outline of what is chosen, or of what comes next.
    fn now(&self) -> (Option<Fill>, Option<Color>) {
        self.sel.first().and_then(|i| self.all().get(*i)).map_or((self.fill, self.edge), |s| (s.fill, s.line))
    }

    fn paint_page(&mut self, ui: &mut Ui) {
        let c = ui.theme.roles.clone();
        let s = ui.scale;
        let v = self.view;
        let (k, o) = self.at();
        let page = Rect::new(o.0, o.1, self.size.0 * k, self.size.1 * k);
        let start = ui.scene.cmds.len();
        ui.scene.push_shadow_off(page, 3.0 * s, 4.0 * s, Color::BLACK.with_alpha(0.3), 14.0 * s);
        ui.scene.push_solid(page, 0.0, Color::WHITE);
        if self.shot.is_none() || self.shot_of != (v, k, o) {
            let mut p = Paper::new(v.w.max(1.0) as usize, v.h.max(1.0) as usize, Color::TRANSPARENT);
            let m = M([k, 0.0, 0.0, k, o.0 - v.x.floor(), o.1 - v.y.floor()]);
            let now = &self.pages[self.cur];
            self.ground(&mut p, self.cur, m, ui.text, false, false);
            self.paint_words(&mut p, m, &c);
            for (i, x) in now.shapes.iter().enumerate() {
                let mark = self.write.as_ref().filter(|w| w.0 == i).map(|(_, w)| { let (a, b) = w.sel(); Mark { from: a, to: b, caret: w.at, color: c.primary } });
                self.store.draw(&mut p, x, m, ui.text, now.ink(), mark.as_ref());
            }
            self.paint_marks(&mut p, m, &c);
            self.shot = Some(Arc::new(p.done()));
            self.shot_of = (v, k, o);
        }
        if let Some(i) = self.shot.clone() {
            ui.scene.push_image(Rect::new(v.x.floor(), v.y.floor(), i.width as f32, i.height as f32), 0.0, i);
        }
        ui.scene.clip_from(start, v);
    }

    /// What is looked for and what is chosen in a PDF's words.
    fn paint_words(&self, p: &mut Paper, m: M, c: &leafy_core::color::Roles) {
        let bar = |p: &mut Paper, r: (f32, f32, f32, f32), col: Color| p.fill(&[[(r.0, r.1), (r.2, r.1), (r.2, r.3), (r.0, r.3)].map(|q| m.at(q)).to_vec()], false, |_, _| col);
        for (i, h) in self.hits_on(self.cur).into_iter().enumerate() {
            for r in self.stripes(h.0, h.1) {
                bar(p, r, if self.found == Some(i) { Color::rgba(255, 140, 0, 130) } else { Color::rgba(255, 220, 40, 110) });
            }
        }
        if let Some((a, b)) = self.picked {
            for r in self.stripes(a, b) {
                bar(p, r, c.primary.with_alpha(0.35));
            }
        }
    }

    /// Frames, handles, guides and what is being drawn.
    fn paint_marks(&self, p: &mut Paper, m: M, c: &leafy_core::color::Roles) {
        let s = self.scale;
        let thin = 1.5 * s;
        let accent = Color::rgb(46, 112, 240);
        let ring = |p: &mut Paper, q: &[P], col: Color| p.stroke(&[(q.iter().map(|x| m.at(*x)).collect(), true)], thin, col);
        for i in &self.sel {
            let Some(x) = self.all().get(*i).filter(|x| !x.is_line()) else { continue };
            let t = x.matrix();
            ring(p, &[(x.x, x.y), (x.x + x.w, x.y), (x.x + x.w, x.y + x.h), (x.x, x.y + x.h)].map(|q| t.at(q)), accent);
        }
        if self.sel.len() > 1 {
            let b = around(&self.chosen());
            ring(p, &[(b.0, b.1), (b.2, b.1), (b.2, b.3), (b.0, b.3)], accent);
        }
        let dot = |p: &mut Paper, at: P, r: f32, fill: Color, square: bool| {
            let q = m.at(at);
            let e = Shape { form: if square { Form::Rect(0.25) } else { Form::Ellipse }, x: q.0 - r, y: q.1 - r, w: r * 2.0, h: r * 2.0, ..Shape::default() };
            let l = flat(&e.outline(), M::NONE, 1.0);
            p.fill(&l.iter().map(|l| l.0.clone()).collect::<Vec<_>>(), false, |_, _| fill);
            p.stroke(&l, thin, accent);
        };
        for h in self.handles() {
            dot(p, h.2, 4.5 * s, Color::WHITE, h.0 != 0.0 || h.1 != 0.0);
        }
        let points = self.path_points();
        for (n, q) in points.iter().enumerate() {
            // A handle hangs on its point.
            let base = match q.1 { 0 => n.checked_sub(1).map(|n| points[n].2), 1 => points.get(n + 1).map(|n| n.2), _ => None };
            if let Some(b) = base {
                p.stroke(&[(vec![m.at(q.2), m.at(b)], false)], 1.0 * s, accent.with_alpha(0.6));
            }
            dot(p, q.2, if q.1 == 2 { 4.5 * s } else { 3.0 * s }, if q.1 == 2 { Color::WHITE } else { accent }, q.1 == 2);
        }
        for (up, at) in &self.guides {
            let (a, b) = if *up { ((*at, 0.0), (*at, self.size.1)) } else { ((0.0, *at), (self.size.0, *at)) };
            p.stroke(&[(vec![m.at(a), m.at(b)], false)], thin, Color::rgb(230, 60, 120));
        }
        match &self.drag {
            Some(Drag::Frame(a, b)) => {
                let q = [*a, (b.0, a.1), *b, (a.0, b.1)];
                p.fill(&[q.map(|x| m.at(x)).to_vec()], false, |_, _| accent.with_alpha(0.15));
                ring(p, &q, accent);
            }
            Some(Drag::Hand(l)) => {
                let col = self.edge.or(self.fill.map(|f| f.a)).unwrap_or(c.primary);
                p.stroke(&[(l.iter().map(|x| m.at(*x)).collect(), false)], self.thick * m.size(), col);
            }
            _ => {}
        }
        if !self.pen.is_empty() {
            let mut segs = self.pen_path(false);
            if self.drag.is_none() {
                segs.push(join(self.pen[self.pen.len() - 1], (self.mouse, self.mouse)));
            }
            p.stroke(&flat(&segs, m, 1.0), 2.0 * s, accent);
            for (q, h) in &self.pen {
                if q != h {
                    let back = (2.0 * q.0 - h.0, 2.0 * q.1 - h.1);
                    p.stroke(&[(vec![m.at(back), m.at(*h)], false)], 1.0 * s, accent.with_alpha(0.6));
                    dot(p, *h, 3.0 * s, accent, false);
                }
                dot(p, *q, 4.5 * s, Color::WHITE, true);
            }
        }
    }

    fn paint_slides(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        self.thumbs.resize(self.pages.len(), None);
        let w = r.w - 44.0 * s;
        let h = w * if self.kind == Kind::Pdf { 1.3 } else { self.size.1 / self.size.0 };
        let step = h + 14.0 * s;
        self.list.fit(r, step * self.pages.len() as f32 + 8.0 * s);
        let start = ui.scene.cmds.len();
        for i in 0..self.pages.len() {
            // (Pages of every size fit into the same place.)
            let size = self.size_of(i);
            let k = (w / size.0).min(h / size.1);
            let (tw, th) = (size.0 * k, size.1 * k);
            let mut q = Rect::new(r.x + 34.0 * s + (w - tw) * 0.5, r.y + 6.0 * s + i as f32 * step - self.list.at + (h - th) * 0.5, tw, th);
            if let Some(Drag::Slide(from, y)) = &self.drag {
                if *from == i {
                    q.y = y - h * 0.5;
                }
            }
            if q.bottom() < r.y || q.y > r.bottom() {
                self.hits.add(q, Do::Slide(i));
                continue;
            }
            // (Not at every step of a drag: the page itself is enough.)
            if self.thumbs[i].is_none() && self.drag.is_none() {
                self.thumbs[i] = Some(Arc::new(self.picture(ui.text, i, k, false)));
            }
            let on = i == self.cur;
            if on {
                let k = 3.0 * s;
                ui.scene.push_solid(Rect::new(q.x - k, q.y - k, q.w + 2.0 * k, q.h + 2.0 * k), 9.0 * s, c.primary);
            }
            ui.scene.push_solid(q, 6.0 * s, Color::WHITE);
            if let Some(t) = self.thumbs[i].clone() {
                ui.scene.push_image(q, 6.0 * s, t);
            }
            ui::label_centered(ui, &format!("{}", i + 1), if on { ui::BOLD } else { ui::REGULAR }, 12.0, Rect::new(r.x + 6.0 * s, q.y, 24.0 * s, q.h), if on { c.primary } else { c.on_surface_variant });
            self.hits.add_in(q, r, Do::Slide(i));
        }
        ui.scene.clip_from(start, r);
        self.list.bar(ui);
    }

    fn paint_play(&mut self, ui: &mut Ui, area: Rect) {
        let Some(mut p) = self.play.take() else { return };
        ui.scene.push_solid(area, 0.0, Color::BLACK);
        let whole = self.size_of(p.at);
        let k = (area.w / whole.0).min(area.h / whole.1);
        let size = (area.w as usize, area.h as usize);
        if p.now.is_none() || p.size != size {
            p.now = Some(Arc::new(self.picture(ui.text, p.at, k, true)));
            p.size = size;
            p.since = Instant::now();
        }
        let f = (p.since.elapsed().as_secs_f32() / 0.28).min(1.0);
        for (i, a) in [(p.was.clone(), 1.0), (p.now.clone(), f * f * (3.0 - 2.0 * f))] {
            if let Some(i) = i {
                let (w, h) = (i.width as f32, i.height as f32);
                let start = ui.scene.cmds.len();
                ui.scene.push_image(Rect::new((area.x + (area.w - w) * 0.5).round(), (area.y + (area.h - h) * 0.5).round(), w, h), 0.0, i);
                ui.scene.fade_from(start, a);
            }
        }
        if f >= 1.0 {
            p.was = None;
        }
        self.play = Some(p);
    }

    fn turn_page(&mut self, back: bool) {
        let Some(p) = self.play.as_mut() else { return };
        let to = if back { p.at.checked_sub(1) } else { Some(p.at + 1) };
        let Some(to) = to else { return };
        if to >= self.pages.len() {
            self.play = None;
            self.stale(false);
            return;
        }
        p.was = p.now.take();
        p.at = to;
        self.cur = to;
        self.sel.clear();
        self.shot = None;
    }
}

/// Bigger or smaller around `fix`, words and lines too.
fn grow(s: &mut Shape, k: f32, fix: P) {
    (s.x, s.y, s.w, s.h) = (fix.0 + (s.x - fix.0) * k, fix.1 + (s.y - fix.1) * k, s.w * k, s.h * k);
    s.thick *= k;
    if let Some(d) = s.text.as_mut() {
        for i in 0..d.paras.len() {
            for r in &mut d.para(i).runs {
                r.1.size *= k;
            }
        }
    }
}

fn join(a: (P, P), b: (P, P)) -> Seg {
    // The curve arrives from the other side of the next point's handle.
    let into = (2.0 * b.0 .0 - b.1 .0, 2.0 * b.0 .1 - b.1 .1);
    if a.0 == a.1 && b.0 == b.1 { Seg::Line(b.0 .0, b.0 .1) } else { Seg::Curve(a.1 .0, a.1 .1, into.0, into.1, b.0 .0, b.0 .1) }
}

/// With Shift: only every 15 degrees.
fn straight(from: P, to: P, on: bool) -> P {
    if !on {
        return to;
    }
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let a = ((dy.atan2(dx).to_degrees() / 15.0).round() * 15.0).to_radians();
    let l = dx.hypot(dy);
    (from.0 + a.cos() * l, from.1 + a.sin() * l)
}

impl App for Board {
    fn app_id(&self) -> &'static str {
        match self.kind { Kind::Slides => "leafy-show", Kind::Vector => "leafy-vector", Kind::Pdf => "leafy-pdf" }
    }
    fn title(&self) -> String {
        let app = t(match self.kind { Kind::Slides => "Slides", Kind::Vector => "Vector", Kind::Pdf => "PDF" });
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        format!("{}{}", if self.dirty { "• " } else { "" }, name.map_or_else(|| app.to_string(), |n| format!("{n} — {app}")))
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
    fn touch_drags(&self) -> bool {
        true
    }
    fn full(&self) -> bool {
        self.play.is_some()
    }
    fn wakeup(&self) -> Option<Duration> {
        if self.kind == Kind::Pdf && self.sources().iter().any(|s| s.busy()) {
            return Some(Duration::from_millis(25));
        }
        self.status.as_ref().map(|_| Duration::from_secs(1))
    }
    fn poll(&mut self) -> bool {
        let mut new = false;
        for s in if self.kind == Kind::Pdf { self.sources() } else { Vec::new() } {
            for (n, small) in s.poll() {
                new = true;
                self.shot = None;
                for (i, p) in self.pages.iter().enumerate().filter(|_| small) {
                    if p.sheet.as_ref().is_some_and(|x| x.n == n && Rc::ptr_eq(&x.from, &s)) {
                        if let Some(t) = self.thumbs.get_mut(i) {
                            *t = None;
                        }
                    }
                }
            }
        }
        let old = self.status.as_ref().is_some_and(|s| s.1.elapsed() > Duration::from_secs(4));
        if old {
            self.status = None;
        }
        old || new
    }
    fn animating(&self) -> bool {
        self.popup.as_ref().is_some_and(Popup::moving) || self.play.as_ref().is_some_and(|p| p.now.is_none() || p.since.elapsed() < Duration::from_millis(320))
    }
    fn closing(&mut self) {
        self.done_writing();
        if self.dirty && !cfg!(test) {
            let mut text = TextEngine::new(256);
            leafy_shell::fonts::load_defaults(&mut text);
            let _ = self.write_to(&mut text, &self.unsaved());
        }
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        self.scale = s;
        if self.play.is_some() {
            return self.paint_play(ui, area);
        }
        self.size = self.size_of(self.cur);
        let c = ui.theme.roles.clone();
        let top = self.paint_tools(ui, area);
        let foot = 44.0 * s;
        let side = if self.show && area.w > 640.0 * s { 184.0 * s } else { 0.0 };
        self.view = Rect::new(area.x + side, top, area.w - side, area.bottom() - foot - top);
        if side > 0.0 {
            self.paint_slides(ui, Rect::new(area.x, top, side, self.view.h));
        }
        self.paint_page(ui);
        let y = area.bottom() - 38.0 * s;
        let zoom = format!("{:.0}%", self.at().0 / s * 100.0);
        let zw = 60.0 * s;
        let mut x = area.right() - 46.0 * s;
        for (id, ch, d) in [("in", glyph::PLUS, Do::Zoom(1)), ("out", glyph::MINUS, Do::Zoom(-1))] {
            let r = Rect::new(x, y, 32.0 * s, 32.0 * s);
            ui::icon_button(ui, &format!("board:zoom{id}"), r, ch, false, true);
            self.hits.add(r, d);
            x -= 32.0 * s + zw;
        }
        let zr = Rect::new(area.right() - 46.0 * s - zw, y, zw, 32.0 * s);
        ui::label_centered(ui, &zoom, ui::BOLD, 13.0, zr, c.on_surface);
        self.hits.add(zr, Do::Zoom(0));
        let n = |v: f32| format!("{}", (v * 10.0).round() / 10.0);
        let chosen = self.chosen();
        let info = match &self.status {
            Some((s, _)) => s.clone(),
            None if !chosen.is_empty() => {
                let b = if let [s] = chosen.as_slice() { (s.x, s.y, s.x + s.w, s.y + s.h) } else { around(&chosen) };
                let turn = if let [s] = chosen.as_slice() { if s.turn != 0.0 { format!("   {}°", n(s.turn)) } else { String::new() } } else { String::new() };
                format!("{}, {}   {} × {}{turn}", n(b.0), n(b.1), n(b.2 - b.0), n(b.3 - b.1))
            }
            None if self.show => format!("{} {}/{}", t(if self.kind == Kind::Pdf { "Page" } else { "Slide" }), self.cur + 1, self.pages.len()),
            None => format!("{} × {}", n(self.size.0), n(self.size.1)),
        };
        let info = ui::fit(ui, &info, ui::REGULAR, 13.0, zr.x - area.x - 70.0 * s);
        ui::label(ui, &info, ui::REGULAR, 13.0, area.x + 18.0 * s, y + 16.0 * s, c.on_surface_variant, area);
        if let Some((l, at)) = self.find.as_mut() {
            let r = Rect::new(area.right() - 354.0 * s, self.view.y + 6.0 * s, 330.0 * s, 44.0 * s);
            *at = r;
            ui::menu_shadow(ui, r, 22.0 * s);
            ui::pane(ui.scene, ui.theme, r, Corners::uniform(22.0 * s), c.container_high);
            l.paint(ui, "board:find", Rect::new(r.x + 4.0 * s, r.y + 4.0 * s, r.w - 84.0 * s, 36.0 * s));
            for (i, (ch, d)) in [(glyph::CARET_UP, Do::Next(true)), (g::DOWN, Do::Next(false))].into_iter().enumerate() {
                let q = Rect::new(r.right() - 76.0 * s + i as f32 * 36.0 * s, r.y + 5.0 * s, 34.0 * s, 34.0 * s);
                ui::icon_button(ui, &format!("board:find{i}"), q, ch, false, true);
                self.hits.add(q, d);
            }
        }
        if let Some((l, _, at)) = self.hex.as_mut() {
            let r = Rect::new(area.x + (area.w - 260.0 * s) * 0.5, self.view.y + 8.0 * s, 260.0 * s, 48.0 * s);
            *at = r;
            ui::menu_shadow(ui, r, 24.0 * s);
            ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), c.container_high);
            l.place(r);
            l.paint(ui, "board:hex", Rect::new(r.x + 4.0 * s, r.y + 4.0 * s, r.w - 8.0 * s, r.h - 8.0 * s));
        }
        if let Some(p) = self.popup.as_mut() {
            p.paint(ui, area);
        }
        if let Some((b, _)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if self.play.is_some() {
            cx.redraw();
            match ev {
                Ev::Down { button: BTN_LEFT, .. } => self.turn_page(false),
                Ev::Down { button: BTN_RIGHT, .. } => self.turn_page(true),
                Ev::Key(k) => match k.sym {
                    sym::ESCAPE => {
                        self.play = None;
                        self.stale(false);
                    }
                    sym::LEFT | sym::UP | sym::PAGE_UP | sym::BACKSPACE => self.turn_page(true),
                    sym::RIGHT | sym::DOWN | sym::PAGE_DOWN | sym::RETURN | sym::KP_ENTER => self.turn_page(false),
                    _ if k.text == " " => self.turn_page(false),
                    _ => {}
                },
                _ => {}
            }
            return;
        }
        if let Some((b, what)) = self.browse.as_mut() {
            let what = *what;
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    match what {
                        Wait::Open => self.open(&p),
                        Wait::Save => self.save(cx.text, p),
                        Wait::Picture => self.add_picture(&p, None),
                        Wait::Merge => match Self::sheets(&p) {
                            Some(new) => {
                                self.step();
                                let at = self.cur + 1;
                                self.pages.splice(at..at, new);
                                self.stale(true);
                                self.go_to(at);
                            }
                            None => self.say(format!("{}: {}", t("Cannot open"), p.display())),
                        },
                        w => self.export(cx.text, w, &p),
                    }
                }
            }
            return;
        }
        if let Some(p) = self.popup.as_mut() {
            match p.event(cx, ev) {
                kit::Chosen::No => {}
                kit::Chosen::Close => self.popup = None,
                kit::Chosen::This(Do::Menu(m)) => {
                    let at = p.at;
                    self.menu(m, at.0, at.1);
                }
                kit::Chosen::This(d) => {
                    self.popup = None;
                    self.act(cx.text, d);
                }
            }
            return;
        }
        if let Some((l, edge, r)) = self.hex.as_mut() {
            let edge = *edge;
            cx.redraw();
            match ev {
                Ev::Key(k) if k.sym == sym::ESCAPE => self.hex = None,
                Ev::Key(k) if matches!(k.sym, sym::RETURN | sym::KP_ENTER) => {
                    if let Some(c) = office::color(l.text().trim()) {
                        self.hex = None;
                        self.act(cx.text, if edge { Do::Edge(Some(c)) } else { Do::Fill(Some(c)) });
                    }
                }
                Ev::Key(k) => drop(l.key(cx, k)),
                Ev::Down { x, y, .. } => {
                    if r.contains(*x, *y) { l.press(cx, *x, *y); } else { self.hex = None }
                }
                _ => {}
            }
            return;
        }
        if let Some((l, r)) = self.find.as_mut() {
            let mut used = true;
            match ev {
                Ev::Key(k) if k.sym == sym::ESCAPE => self.find = None,
                Ev::Key(k) if matches!(k.sym, sym::RETURN | sym::KP_ENTER | sym::F3) => self.search(k.shift),
                Ev::Key(k) if !(k.ctrl && k.text.is_empty()) || matches!(char::from_u32(k.sym), Some('a' | 'c' | 'v' | 'x')) => {
                    if l.key(cx, k) {
                        self.found = None;
                    }
                }
                Ev::Down { x, y, .. } if r.contains(*x, *y) && self.hits.at(*x, *y).is_none() => drop(l.press(cx, *x, *y)),
                _ => used = false,
            }
            if used {
                self.shot = None;
                return cx.redraw();
            }
        }
        if self.show && self.drag.is_none() && matches!(ev, Ev::Scroll { x, .. } if *x < self.view.x) && self.list.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Move(x, y) => {
                if let Some(Drag::Slide(from, _)) = &self.drag {
                    // Only once it really moves.
                    self.drag = Some(Drag::Slide(*from, *y));
                    return cx.redraw();
                }
                self.moved(cx, *x, *y);
                cx.cursor = match self.hits.at(*x, *y) {
                    Some(_) => Cursor::Pointer,
                    None if self.view.contains(*x, *y) && (self.tool == Tool::Text || self.write.is_some()) => Cursor::Text,
                    None if self.kind == Kind::Pdf && self.view.contains(*x, *y) && matches!(self.tool, Tool::Move | Tool::Marker) && self.nearest(self.mouse, 0.0).is_some() => Cursor::Text,
                    _ => Cursor::Default,
                };
                cx.redraw();
            }
            Ev::Down { x, y, button } => {
                let (x, y) = (*x, *y);
                cx.redraw();
                match self.hits.at(x, y) {
                    Some(Do::Slide(i)) => {
                        self.act(cx.text, Do::Slide(i));
                        if *button == BTN_RIGHT {
                            self.menu(Menu::Slide, x, y);
                        } else if self.pages.len() > 1 {
                            let mid = self.hits.rect(|d| *d == Do::Slide(i)).map_or(y, |r| r.y + r.h * 0.5);
                            self.drag = Some(Drag::Slide(i, mid));
                        }
                    }
                    Some(Do::Menu(m)) if *button == BTN_LEFT => {
                        let r = self.hits.rect(|d| *d == Do::Menu(m)).unwrap_or(Rect::new(x, y, 0.0, 0.0));
                        self.menu(m, r.x, r.bottom() + 4.0 * cx.scale);
                    }
                    Some(d) if *button == BTN_LEFT => self.act(cx.text, d),
                    Some(_) => {}
                    None if self.view.contains(x, y) => self.down(cx, x, y, *button),
                    None => {}
                }
            }
            Ev::Up { .. } => self.up(cx),
            Ev::Scroll { x, y, dx, dy } if self.view.contains(*x, *y) => {
                if cx.ctrl || (self.zoom == 0.0 && !self.show) {
                    self.zoom_by(1.12f32.powf(-dy), (*x, *y));
                } else if self.show && dy.abs() > dx.abs() && !cx.shift {
                    self.wheel(*dy);
                } else if self.zoom > 0.0 {
                    let (dx, dy) = if cx.shift { (*dy, *dx) } else { (*dx, *dy) };
                    self.pan = (self.pan.0 - dx * 48.0 * cx.scale, self.pan.1 - dy * 48.0 * cx.scale);
                    self.shot = None;
                }
                cx.redraw();
            }
            Ev::Drop { x, y, files } => {
                let at = self.unit(*x, *y);
                for f in files {
                    if f.extension().is_some_and(|e| exts(self.kind).iter().any(|x| e.eq_ignore_ascii_case(x))) && (self.show || self.all().is_empty()) {
                        self.open(f);
                    } else {
                        self.add_picture(f, Some(at));
                    }
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> TextEngine {
        let mut t = TextEngine::new(256);
        leafy_shell::fonts::load_defaults(&mut t);
        t
    }

    fn cx<'a>(theme: &'a leafy_core::theme::Theme, text: &'a mut TextEngine) -> Cx<'a> {
        Cx { theme, text, scale: 1.0, repaint: false, close: false, cursor: Cursor::Default, ctrl: false, shift: false }
    }

    #[test]
    fn shapes_are_drawn_moved_and_turned_with_the_mouse() {
        let (theme, mut text) = (leafy_core::theme::Theme::from_seed(Color::rgb(120, 90, 200), leafy_core::color::Mode::Dark, leafy_core::color::Variant::Expressive), engine());
        let mut b = Board::new(Kind::Vector, None);
        (b.view, b.zoom) = (Rect::new(0.0, 0.0, 512.0, 512.0), 1.0);
        let mut c = cx(&theme, &mut text);
        let pull = |b: &mut Board, c: &mut Cx, from: P, to: P| {
            b.clicks.0 = None;
            b.down(c, from.0, from.1, BTN_LEFT);
            b.moved(c, to.0, to.1);
            b.up(c);
        };
        b.act(c.text, Do::Tool(Tool::Rect));
        pull(&mut b, &mut c, (100.0, 100.0), (180.0, 140.0));
        let s = b.all()[0].clone();
        assert_eq!((s.x, s.y, s.w, s.h, b.tool), (100.0, 100.0, 80.0, 40.0, Tool::Move));
        c.ctrl = true;
        pull(&mut b, &mut c, (120.0, 120.0), (153.0, 127.0));
        assert_eq!((b.all()[0].x, b.all()[0].y), (133.0, 107.0));
        // By a corner, then around.
        pull(&mut b, &mut c, (213.0, 147.0), (233.0, 167.0));
        assert_eq!((b.all()[0].w, b.all()[0].h), (100.0, 60.0));
        pull(&mut b, &mut c, (183.0, 81.0), (300.0, 137.0));
        assert_eq!(b.all()[0].turn, 90.0);
        for _ in 0..4 {
            b.back(false);
        }
        assert!(b.all().is_empty());
        b.back(true);
        assert_eq!(b.all().len(), 1);
        // Two by hand and with the pen, grouped and copied.
        b.act(c.text, Do::Tool(Tool::Pen));
        for p in [(300.0, 300.0), (400.0, 300.0), (400.0, 400.0), (300.0, 300.0)] {
            pull(&mut b, &mut c, p, p);
        }
        assert!(matches!(b.all()[1].form, Form::Path(_)) && b.pen.is_empty());
        b.act(c.text, Do::All);
        b.act(c.text, Do::Group(true));
        b.act(c.text, Do::Copy);
        b.act(c.text, Do::Paste);
        assert_eq!((b.all().len(), b.all()[2].group, b.all()[2].x), (4, 2, 116.0));
        b.sel = vec![1];
        b.act(c.text, Do::Points);
        b.move_point(0, 2, (280.0, 290.0));
        assert_eq!((b.all()[1].x, b.all()[1].y, b.all()[1].w), (280.0, 290.0, 120.0));
    }

    #[test]
    fn slides_are_added_moved_and_written_on() {
        let (theme, mut text) = (leafy_core::theme::Theme::from_seed(Color::rgb(120, 90, 200), leafy_core::color::Mode::Dark, leafy_core::color::Variant::Expressive), engine());
        let mut b = Board::new(Kind::Slides, None);
        b.view = Rect::new(0.0, 0.0, 960.0, 540.0);
        let mut c = cx(&theme, &mut text);
        b.act(c.text, Do::Add(1));
        assert_eq!((b.pages.len(), b.cur, b.all().len()), (2, 1, 2));
        b.start_writing(0);
        let key = |t: &str| Key { text: t.into(), sym: 0, ..Default::default() };
        if let Some((_, w)) = b.write.as_mut() {
            w.act(c.text, write::Do::All);
        }
        for l in ["H", "e", "j"] {
            b.key(&mut c, &key(l));
        }
        b.done_writing();
        assert_eq!(b.all()[0].text.as_ref().unwrap().paras[0].text, "Hej");
        b.act(c.text, Do::Text(write::Do::Size(12)));
        assert_eq!(b.look().unwrap().0.size, 48.0);
        b.act(c.text, Do::Look(2));
        assert!(b.pages[0].ink().luminance() > 0.8);
        b.act(c.text, Do::Remove);
        assert_eq!((b.pages.len(), b.cur), (1, 0));
        b.back(false);
        assert_eq!(b.pages.len(), 2);
        let i = b.picture(c.text, 1, 0.5, true);
        assert_eq!((i.width, i.height), (480, 270));
    }
}
