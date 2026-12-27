//! A text document: paragraphs with looks, lists, tables and pictures; how it
//! falls into pages; `.docx`, `.md` and `.txt`, and PDF.

use crate::office::{self, escape, Face, Node, Package};
use crate::pdfout::{self, Pdf};
use crate::raster::unzip;
use leafy_core::Color;
use leafy_render::TextEngine;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    pub face: Face,
    /// Points.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub under: bool,
    pub strike: bool,
    /// `None`: the paper's own ink.
    pub ink: Option<Color>,
    pub mark: Option<Color>,
}

impl Default for Look {
    fn default() -> Self {
        Look { face: Face::Sans, size: 11.0, bold: false, italic: false, under: false, strike: false, ink: None, mark: None }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Body,
    Title,
    H1,
    H2,
    H3,
    Quote,
}

impl Kind {
    pub const ALL: [Kind; 6] = [Kind::Body, Kind::Title, Kind::H1, Kind::H2, Kind::H3, Kind::Quote];
    /// Size and weight of its words.
    pub fn look(self) -> (f32, bool, bool) {
        match self {
            Kind::Body => (11.0, false, false),
            Kind::Title => (26.0, true, false),
            Kind::H1 => (20.0, true, false),
            Kind::H2 => (16.0, true, false),
            Kind::H3 => (13.0, true, false),
            Kind::Quote => (11.0, false, true),
        }
    }
    /// Room before and after.
    fn room(self) -> (f32, f32) {
        match self {
            Kind::Body | Kind::Quote => (0.0, 8.0),
            Kind::Title => (0.0, 14.0),
            Kind::H1 => (16.0, 8.0),
            Kind::H2 => (12.0, 6.0),
            Kind::H3 => (10.0, 4.0),
        }
    }
    fn id(self) -> &'static str {
        ["", "Title", "Heading1", "Heading2", "Heading3", "Quote"][self as usize]
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum List {
    #[default]
    No,
    Dots,
    Numbers,
}

/// A place in a table: which one, row, column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Spot {
    pub table: u32,
    pub row: u32,
    pub col: u32,
}

#[derive(Clone, Debug)]
pub struct Pic {
    pub data: Arc<Vec<u8>>,
    /// Points.
    pub w: f32,
    pub h: f32,
}

impl PartialEq for Pic {
    fn eq(&self, o: &Pic) -> bool {
        Arc::ptr_eq(&self.data, &o.data) && self.w == o.w && self.h == o.h
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Para {
    pub text: String,
    /// Bytes and their look; never empty, together as long as the text.
    pub runs: Vec<(usize, Look)>,
    pub kind: Kind,
    /// 0 left, 1 centre, 2 right, 3 both.
    pub align: u8,
    pub list: List,
    pub level: u8,
    pub spot: Option<Spot>,
    pub pic: Option<Pic>,
    /// Starts a new page.
    pub fresh: bool,
}

impl Default for Para {
    fn default() -> Self {
        Para { text: String::new(), runs: vec![(0, Look::default())], kind: Kind::Body, align: 0, list: List::No, level: 0, spot: None, pic: None, fresh: false }
    }
}

impl Para {
    pub fn new(text: &str, look: Look) -> Para {
        Para { text: text.into(), runs: vec![(text.len(), look)], ..Para::default() }
    }
    /// The look typing at `i` goes on with.
    /// How far one level of a list goes in.
    pub fn step(&self) -> f32 {
        18.0 * (self.look(0).size / 18.0).max(1.0)
    }

    pub fn look(&self, i: usize) -> Look {
        let mut at = 0;
        for (n, l) in &self.runs {
            at += n;
            if i <= at && (*n > 0 || self.text.is_empty()) {
                return *l;
            }
        }
        self.runs[self.runs.len() - 1].1
    }
    fn tidy(&mut self) {
        let last = self.runs.last().map_or(Look::default(), |r| r.1);
        self.runs.retain(|r| r.0 > 0);
        self.runs.dedup_by(|b, a| a.1 == b.1 && { a.0 += b.0; true });
        if self.runs.is_empty() {
            self.runs.push((0, last));
        }
    }
    /// Which run `i` begins (cutting one in two when it must).
    fn cut(&mut self, i: usize) -> usize {
        let mut at = 0;
        for k in 0..self.runs.len() {
            if i <= at {
                return k;
            }
            let (n, l) = self.runs[k];
            if i < at + n {
                self.runs[k].0 = i - at;
                self.runs.insert(k + 1, (at + n - i, l));
                return k + 1;
            }
            at += n;
        }
        self.runs.len()
    }
    pub fn insert(&mut self, i: usize, s: &str, look: Look) {
        let k = self.cut(i);
        self.runs.insert(k, (s.len(), look));
        self.text.insert_str(i, s);
        self.tidy();
    }
    pub fn remove(&mut self, r: Range<usize>) {
        let look = self.look(r.start + 1);
        let (a, b) = (self.cut(r.start), self.cut(r.end));
        self.runs.drain(a..b);
        self.text.replace_range(r, "");
        if self.text.is_empty() {
            self.runs = vec![(0, look)];
        }
        self.tidy();
    }
    pub fn style(&mut self, r: Range<usize>, f: impl Fn(&mut Look)) {
        if self.text.is_empty() {
            return f(&mut self.runs[0].1);
        }
        let (a, b) = (self.cut(r.start), self.cut(r.end));
        self.runs[a..b].iter_mut().for_each(|x| f(&mut x.1));
        self.tidy();
    }
    /// Everything from `i` on, as a paragraph of its own.
    pub fn split(&mut self, i: usize) -> Para {
        let look = self.look(i);
        let k = self.cut(i);
        let mut runs = self.runs.split_off(k);
        if runs.is_empty() {
            runs.push((0, look));
        }
        let mut p = Para { text: self.text.split_off(i), runs, pic: None, fresh: false, ..self.clone_shape() };
        if self.runs.is_empty() {
            self.runs.push((0, look));
        }
        p.tidy();
        self.tidy();
        p
    }
    fn clone_shape(&self) -> Para {
        Para { kind: self.kind, align: self.align, list: self.list, level: self.level, spot: self.spot, ..Para::default() }
    }
    fn join(&mut self, o: &Para) {
        self.text += &o.text;
        self.runs.extend(&o.runs);
        self.tidy();
    }
    pub fn set_kind(&mut self, k: Kind) {
        let (size, bold, italic) = k.look();
        self.kind = k;
        self.style(0..self.text.len(), |l| (l.size, l.bold, l.italic) = (size, bold, italic));
    }
}

/// Paragraph and byte.
pub type Pos = (usize, usize);

#[derive(Clone, PartialEq, Debug)]
pub struct Doc {
    pub paras: Vec<Rc<Para>>,
    pub size: (f32, f32),
    /// Left, top, right, bottom.
    pub margin: [f32; 4],
    /// Paragraphs stand apart.
    pub loose: bool,
}

impl Default for Doc {
    fn default() -> Self {
        Doc { paras: vec![Rc::default()], size: (595.3, 841.9), margin: [71.0; 4], loose: true }
    }
}

impl Doc {
    pub fn para(&mut self, i: usize) -> &mut Para {
        Rc::make_mut(&mut self.paras[i])
    }

    /// Takes `a..b` out; the caret is then at the answer.
    pub fn delete(&mut self, a: Pos, b: Pos) -> Pos {
        if a.0 == b.0 {
            if a.1 < b.1 {
                self.para(a.0).remove(a.1..b.1);
            }
            return a;
        }
        if self.paras[a.0].spot.is_some() || self.paras[b.0].spot.is_some() {
            // A table keeps its cells, only their words go.
            for i in (a.0..=b.0).rev() {
                let (from, to) = (if i == a.0 { a.1 } else { 0 }, if i == b.0 { b.1 } else { self.paras[i].text.len() });
                if self.paras[i].spot.is_none() && i != a.0 && i != b.0 {
                    self.paras.remove(i);
                } else if from < to {
                    self.para(i).remove(from..to);
                }
            }
            return a;
        }
        let mut end = (*self.paras[b.0]).clone();
        let tail = end.split(b.1);
        let from = self.paras[a.0].text.len();
        let first = self.para(a.0);
        if a.1 < from {
            first.remove(a.1..from);
        }
        if first.pic.is_some() && a.1 == 0 {
            first.pic = None;
        }
        first.join(&tail);
        self.paras.drain(a.0 + 1..=b.0);
        a
    }

    pub fn insert(&mut self, at: Pos, s: &str, look: Look) -> Pos {
        let mut at = at;
        // A cell is one paragraph; its lines stay inside.
        let cell = self.paras[at.0].spot.is_some();
        for (i, part) in s.split('\n').enumerate() {
            if i > 0 {
                if cell {
                    self.para(at.0).insert(at.1, "\n", look);
                    at.1 += 1;
                } else {
                    at = self.enter(at);
                }
            }
            if !part.is_empty() {
                if self.paras[at.0].pic.is_some() {
                    at = self.enter(at);
                }
                self.para(at.0).insert(at.1, part, look);
                at.1 += part.len();
            }
        }
        at
    }

    /// A new paragraph at `at`.
    pub fn enter(&mut self, at: Pos) -> Pos {
        let mut next = self.para(at.0).split(at.1);
        // After a heading comes text.
        if next.text.is_empty() && !matches!(next.kind, Kind::Body | Kind::Quote) {
            next.set_kind(Kind::Body);
        }
        self.paras.insert(at.0 + 1, Rc::new(next));
        (at.0 + 1, 0)
    }

    pub fn copy(&self, a: Pos, b: Pos) -> Vec<Para> {
        (a.0..=b.0)
            .map(|i| {
                let mut p = (*self.paras[i]).clone();
                if i == b.0 {
                    p.split(b.1);
                }
                if i == a.0 && a.1 > 0 {
                    p = p.split(a.1);
                }
                p
            })
            .collect()
    }

    pub fn words(&self, a: Pos, b: Pos) -> String {
        self.copy(a, b).iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    pub fn paste(&mut self, at: Pos, what: &[Para]) -> Pos {
        let whole = what.iter().any(|p| p.spot.is_some() || p.pic.is_some());
        if self.paras[at.0].spot.is_some() {
            let text = what.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n");
            let look = self.paras[at.0].look(at.1);
            return self.insert(at, &text, look);
        }
        let tail = self.para(at.0).split(at.1);
        // Pasted tables are new ones.
        let shift = self.free_table();
        let low = what.iter().filter_map(|p| p.spot).map(|s| s.table).min().unwrap_or(0);
        let mut last = at.0;
        for (i, p) in what.iter().enumerate() {
            if i == 0 && !whole {
                let shape = self.paras[last].text.is_empty().then(|| p.clone_shape());
                let here = self.para(last);
                here.join(p);
                if let Some(s) = shape {
                    (here.kind, here.align, here.list, here.level) = (s.kind, s.align, s.list, s.level);
                }
                continue;
            }
            let mut p = p.clone();
            if let Some(s) = p.spot.as_mut() {
                s.table += shift - low;
            }
            last += 1;
            self.paras.insert(last, Rc::new(p));
        }
        let end = self.paras[last].text.len();
        if whole {
            self.paras.insert(last + 1, Rc::new(tail));
            return (last + 1, 0);
        }
        self.para(last).join(&tail);
        (last, end)
    }

    pub fn free_table(&self) -> u32 {
        self.paras.iter().filter_map(|p| p.spot).map(|s| s.table + 1).max().unwrap_or(0)
    }

    pub fn add_table(&mut self, at: usize, rows: u32, cols: u32) {
        let table = self.free_table();
        let look = self.paras[at].look(0);
        let cells = (0..rows * cols).map(|i| Rc::new(Para { spot: Some(Spot { table, row: i / cols, col: i % cols }), ..Para::new("", Look { face: look.face, ..Look::default() }) }));
        self.paras.splice(at + 1..at + 1, cells);
        // Somewhere to go on after it.
        if self.paras.get(at + 1 + (rows * cols) as usize).is_none_or(|p| p.spot.is_some()) {
            self.paras.insert(at + 1 + (rows * cols) as usize, Rc::default());
        }
    }

    /// Paragraphs of the table that `i` is in, its rows and columns.
    pub fn table(&self, i: usize) -> Option<(Range<usize>, u32, u32)> {
        let t = self.paras.get(i)?.spot?.table;
        let same = |p: &Rc<Para>| p.spot.is_some_and(|s| s.table == t);
        let from = i - self.paras[..i].iter().rev().take_while(|p| same(p)).count();
        let to = i + self.paras[i..].iter().take_while(|p| same(p)).count();
        let last = self.paras[to - 1].spot?;
        Some((from..to, last.row + 1, last.col + 1))
    }

    /// Adds or takes a row or a column at the cell `i`.
    pub fn reshape(&mut self, i: usize, row: bool, add: bool) -> Option<usize> {
        let (range, rows, cols) = self.table(i)?;
        let here = self.paras[i].spot?;
        let old: Vec<Rc<Para>> = self.paras[range.clone()].to_vec();
        let (n, at) = if row { (rows, here.row) } else { (cols, here.col) };
        if !add && n == 1 {
            self.paras.drain(range.clone());
            if self.paras.is_empty() {
                self.paras.push(Rc::default());
            }
            return Some(range.start.min(self.paras.len() - 1));
        }
        let (rows, cols) = match (row, add) { (true, true) => (rows + 1, cols), (true, _) => (rows - 1, cols), (_, true) => (rows, cols + 1), _ => (rows, cols - 1) };
        let from = |v: u32| if add { if v == at + 1 { None } else { Some(v - (v > at) as u32) } } else { Some(v + (v >= at) as u32) };
        let blank = Para { spot: None, ..Para::new("", self.paras[i].look(0)) };
        let new = (0..rows * cols).map(|k| {
            let (r, c) = (k / cols, k % cols);
            let src = if row { from(r).map(|r| (r, c)) } else { from(c).map(|c| (r, c)) };
            let mut p = src.and_then(|(r, c)| old.iter().find(|p| p.spot.is_some_and(|s| (s.row, s.col) == (r, c)))).map_or_else(|| blank.clone(), |p| (**p).clone());
            p.spot = Some(Spot { table: here.table, row: r, col: c });
            Rc::new(p)
        });
        let new: Vec<_> = new.collect();
        self.paras.splice(range.clone(), new);
        let (r, c) = (here.row.min(rows - 1), here.col.min(cols - 1));
        Some(range.start + (r * cols + c) as usize)
    }

    pub fn end(&self) -> Pos {
        (self.paras.len() - 1, self.paras[self.paras.len() - 1].text.len())
    }
}

// ---------------------------------------------------------------- pages

/// A piece of a line in one look.
#[derive(Clone, Debug)]
pub struct Piece {
    pub range: Range<usize>,
    pub x: f32,
    pub w: f32,
    pub look: Look,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub range: Range<usize>,
    pub pieces: Vec<Piece>,
    pub w: f32,
    pub h: f32,
    pub base: f32,
}

/// A line on a page.
#[derive(Clone, Debug)]
pub struct Placed {
    pub para: usize,
    pub line: Rc<Vec<Line>>,
    pub n: usize,
    pub page: usize,
    pub x: f32,
    pub y: f32,
    /// How wide lines may be here.
    pub room: f32,
}

impl Placed {
    pub fn line(&self) -> &Line {
        &self.line[self.n]
    }
}

/// A table's cell on a page: page, x, y, w, h, paragraph.
pub type Cell = (usize, f32, f32, f32, f32, usize);

#[derive(Default)]
pub struct Pages {
    pub lines: Vec<Placed>,
    pub cells: Vec<Cell>,
    pub count: usize,
    /// First line of each paragraph.
    pub first: Vec<usize>,
    /// What each list item is called.
    pub marks: Vec<String>,
    kept: HashMap<(*const Para, u32), (Rc<Para>, Rc<Vec<Line>>)>,
}

const PAD: f32 = 5.0;

fn font(text: &mut TextEngine, l: &Look) -> u8 {
    office::font(text, l.face, l.bold, l.italic)
}

fn measure(text: &mut TextEngine, l: &Look, s: &str) -> f32 {
    let f = font(text, l);
    // Glyphs have no kerning, so any size measures the same.
    text.measure(s, f, l.size * 4.0) / 4.0
}

/// Lines of one paragraph in `room` points.
fn wrap(text: &mut TextEngine, p: &Para, room: f32) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut line = Line::default();
    if let Some(pic) = &p.pic {
        let k = (room / pic.w).min(1.0);
        return vec![Line { w: pic.w * k, h: pic.h * k, base: pic.h * k, ..Line::default() }];
    }
    // The break after the last space: how much of the line is before it.
    let mut last: Option<(usize, usize, f32)> = None;
    let mut x = 0.0;
    let mut run_from = 0;
    let look_of = |i: usize| {
        let mut at = 0;
        p.runs.iter().find(|r| { at += r.0; i < at }).unwrap_or(&p.runs[p.runs.len() - 1]).1
    };
    let mut widths: HashMap<(u8, u32, char), f32> = HashMap::new();
    let mut i = 0;
    let chars: Vec<(usize, char)> = p.text.char_indices().collect();
    let mut from = 0;
    let close = |line: &mut Line, from: usize, to: usize, w: f32, lines: &mut Vec<Line>, text: &mut TextEngine| {
        line.range = from..to;
        line.w = w;
        let looks: Vec<Look> = if line.pieces.is_empty() { vec![look_of(from)] } else { line.pieces.iter().map(|p| p.look).collect() };
        for l in looks {
            let f = font(text, &l);
            let (a, h) = (text.ascent(f, l.size), text.line_height(f, l.size));
            line.h = line.h.max(h * 1.15);
            line.base = line.base.max(a + h * 0.075);
        }
        lines.push(std::mem::take(line));
    };
    while i < chars.len() {
        let (at, ch) = chars[i];
        if at >= run_from {
            // A new look starts here.
            let l = look_of(at);
            if line.pieces.last().is_none_or(|q| q.look != l) {
                line.pieces.push(Piece { range: at..at, x, w: 0.0, look: l });
            }
            let mut end = 0;
            run_from = p.runs.iter().map(|r| { end += r.0; end }).find(|e| *e > at).unwrap_or(p.text.len());
        }
        let l = look_of(at);
        if ch == '\n' {
            close(&mut line, from, at, x, &mut lines, text);
            (from, x, last, run_from) = (at + 1, 0.0, None, 0);
            i += 1;
            if i == chars.len() {
                close(&mut line, from, from, 0.0, &mut lines, text);
                return lines;
            }
            continue;
        }
        let key = (l.face as u8 * 4 + l.bold as u8 + 2 * l.italic as u8, l.size.to_bits(), ch);
        let w = if ch == '\t' { 36.0 - x % 36.0 } else { *widths.entry(key).or_insert_with(|| measure(text, &l, ch.encode_utf8(&mut [0; 4]))) };
        if x + w > room && !ch.is_whitespace() && at > from {
            // Back to the last space, or cut the word.
            let (next, end, width) = last.unwrap_or((i, at, x));
            let to = chars.get(next).map_or(p.text.len(), |c| c.0);
            line.pieces.retain(|q| q.range.start < end);
            if let Some(q) = line.pieces.last_mut() {
                q.range.end = end.min(q.range.end);
                q.w = width - q.x;
            }
            close(&mut line, from, to, width, &mut lines, text);
            (from, x, last, run_from, i) = (to, 0.0, None, 0, next);
            continue;
        }
        x += w;
        if let Some(q) = line.pieces.last_mut() {
            q.range.end = at + ch.len_utf8();
            q.w = x - q.x;
        }
        if ch == ' ' || ch == '-' || ch == '\t' {
            // (A space at the end takes no room.)
            last = Some((i + 1, if ch == '-' { at + 1 } else { at }, if ch == '-' { x } else { x - w }));
        }
        i += 1;
    }
    close(&mut line, from, p.text.len(), x, &mut lines, text);
    lines
}

impl Pages {
    /// Everything again; paragraphs that are the same keep their lines.
    pub fn new(doc: &Doc, text: &mut TextEngine, mut old: Pages) -> Pages {
        let mut out = Pages { count: 1, ..Pages::default() };
        let [left, top, right, bottom] = doc.margin;
        let (room, floor) = ((doc.size.0 - left - right).max(60.0), (doc.size.1 - bottom).max(top + 60.0));
        let mut lines_of = |out: &mut Pages, p: &Rc<Para>, w: f32, text: &mut TextEngine| -> Rc<Vec<Line>> {
            let key = (Rc::as_ptr(p), w.to_bits());
            let v = old.kept.remove(&key).or_else(|| out.kept.get(&key).cloned()).unwrap_or_else(|| (p.clone(), Rc::new(wrap(text, p, w))));
            let l = v.1.clone();
            out.kept.insert(key, v);
            l
        };
        let (mut page, mut y) = (0, top);
        let mut counts = [0u32; 9];
        let mut i = 0;
        while i < doc.paras.len() {
            let p = &doc.paras[i];
            if let (Some(_), Some((range, rows, cols))) = (p.spot, doc.table(i)) {
                let w = room / cols as f32;
                for r in 0..rows {
                    let row: Vec<usize> = range.clone().skip((r * cols) as usize).take(cols as usize).collect();
                    let sets: Vec<_> = row.iter().map(|k| lines_of(&mut out, &doc.paras[*k], w - 2.0 * PAD, text)).collect();
                    let h = sets.iter().map(|s| s.iter().map(|l| l.h).sum::<f32>()).fold(0.0, f32::max) + 2.0 * PAD;
                    if y + h > floor && y > top {
                        (page, y) = (page + 1, top);
                    }
                    for (c, (k, set)) in row.iter().zip(sets).enumerate() {
                        let x = left + w * c as f32;
                        out.cells.push((page, x, y, w, h, *k));
                        out.first.push(out.lines.len());
                        out.marks.push(String::new());
                        let mut ly = y + PAD;
                        for n in 0..set.len() {
                            out.lines.push(Placed { para: *k, line: set.clone(), n, page, x: x + PAD, y: ly, room: w - 2.0 * PAD });
                            ly += set[n].h;
                        }
                    }
                    y += h;
                }
                y += 10.0;
                i = range.end;
                continue;
            }
            let level = p.level.min(8) as usize;
            out.marks.push(match p.list {
                List::No => { counts = [0; 9]; String::new() }
                List::Dots => ["•", "◦", "▪"][level % 3].into(),
                List::Numbers => {
                    counts[level] += 1;
                    counts[level + 1..].fill(0);
                    format!("{}.", counts[level])
                }
            });
            let indent = match p.list { List::No => 0.0, _ => p.step() } + p.step() * p.level as f32 + if p.kind == Kind::Quote { 14.0 } else { 0.0 };
            let set = lines_of(&mut out, p, (room - indent).max(40.0), text);
            let (before, after) = if doc.loose { p.kind.room() } else { (0.0, 0.0) };
            // Points of one list stand together.
            let after = if p.list != List::No && doc.paras.get(i + 1).is_some_and(|q| q.list != List::No) { 2.0 } else { after };
            if p.fresh && i > 0 {
                (page, y) = (page + 1, top);
            }
            if y > top {
                y += before;
            }
            // A heading does not stay alone at the bottom.
            let need = set[0].h + if matches!(p.kind, Kind::H1 | Kind::H2 | Kind::H3) { 30.0 } else { 0.0 };
            if y + need > floor && y > top {
                (page, y) = (page + 1, top);
            }
            out.first.push(out.lines.len());
            for n in 0..set.len() {
                if y + set[n].h > floor && y > top {
                    (page, y) = (page + 1, top);
                }
                out.lines.push(Placed { para: i, line: set.clone(), n, page, x: left + indent, y, room: (room - indent).max(40.0) });
                y += set[n].h;
            }
            y += after;
            i += 1;
        }
        out.count = page + 1;
        out
    }

    /// Where a line starts, by how its paragraph is set.
    pub fn start(&self, doc: &Doc, i: usize) -> (f32, f32) {
        let l = &self.lines[i];
        let p = &doc.paras[l.para];
        let free = (l.room - l.line().w).max(0.0);
        let last = l.n + 1 == l.line.len() || p.text[..l.line().range.end].ends_with('\n') || p.text[l.line().range.end..].starts_with('\n');
        match p.align {
            1 => (l.x + free * 0.5, 0.0),
            2 => (l.x + free, 0.0),
            3 if !last => {
                let spaces = p.text[l.line().range.clone()].trim_end().matches(' ').count();
                (l.x, if spaces > 0 { free / spaces as f32 } else { 0.0 })
            }
            _ => (l.x, 0.0),
        }
    }

    pub fn line_of(&self, at: Pos) -> usize {
        let from = self.first[at.0];
        let n = self.lines[from].line.len();
        // The caret at a break belongs to the next line.
        (0..n).rev().find(|k| self.lines[from + k].line().range.start <= at.1).unwrap_or(0) + from
    }

    /// How far from the line's start byte `i` is.
    pub fn x_of(&self, doc: &Doc, text: &mut TextEngine, line: usize, i: usize) -> f32 {
        let l = &self.lines[line];
        let p = &doc.paras[l.para];
        if p.pic.is_some() {
            return 0.0;
        }
        let gap = self.start(doc, line).1;
        let spaces = p.text[l.line().range.start..i.max(l.line().range.start)].matches(' ').count() as f32 * gap;
        for q in l.line().pieces.iter().rev() {
            if i >= q.range.start {
                return q.x + width(text, &q.look, &p.text[q.range.start..i.min(l.line().range.end.max(q.range.start))], q.x) + spaces;
            }
        }
        0.0
    }

    /// The byte nearest to `x` in a line.
    pub fn at_x(&self, doc: &Doc, text: &mut TextEngine, line: usize, x: f32) -> usize {
        let l = &self.lines[line];
        let p = &doc.paras[l.para];
        let x = x - self.start(doc, line).0;
        let r = l.line().range.clone();
        let mut best = (f32::MAX, r.start);
        let end = r.end;
        // At a broken line's end the caret stays before the space.
        let broken = l.n + 1 < l.line.len();
        for i in p.text[r.clone()].char_indices().map(|c| r.start + c.0).chain([end]) {
            if i == end && broken && i > r.start && p.text[..i].ends_with([' ', '-']) {
                continue;
            }
            let d = (self.x_of(doc, text, line, i) - x).abs();
            if d < best.0 {
                best = (d, i);
            }
        }
        best.1
    }

    /// The line nearest to a point of a page.
    pub fn line_at(&self, page: usize, x: f32, y: f32) -> usize {
        if let Some(c) = self.cells.iter().find(|c| c.0 == page && (c.1..c.1 + c.3).contains(&x) && (c.2..c.2 + c.4).contains(&y)) {
            let from = self.first[c.5];
            let n = self.lines[from].line.len();
            return (from..from + n).find(|i| y < self.lines[*i].y + self.lines[*i].line().h).unwrap_or(from + n - 1);
        }
        let mut best = (f32::MAX, 0);
        for (i, l) in self.lines.iter().enumerate().filter(|l| l.1.page == page) {
            let h = l.line().h;
            let dy = (l.y - y).max(y - l.y - h).max(0.0);
            let dx = (l.x - x).max(x - l.x - l.room).max(0.0);
            if dy * 4.0 + dx < best.0 {
                best = (dy * 4.0 + dx, i);
            }
        }
        best.1
    }

    pub fn pdf(&self, doc: &Doc, text: &mut TextEngine) -> Vec<u8> {
        let mut out = Pdf::default();
        for page in 0..self.count {
            out.page(doc.size.0, doc.size.1);
            self.put(doc, text, &mut out, page, (0.0, 0.0), Color::BLACK);
        }
        out.save()
    }

    /// One page's words and pictures, moved by `off`.
    pub fn put(&self, doc: &Doc, text: &mut TextEngine, out: &mut Pdf, page: usize, off: (f32, f32), black: Color) {
        {
            for c in self.cells.iter().filter(|c| c.0 == page) {
                let c = (c.1 + off.0, c.2 + off.1, c.3, c.4);
                let b = [(c.0, c.1), (c.0 + c.2, c.1), (c.0 + c.2, c.1 + c.3), (c.0, c.1 + c.3)];
                let segs = [pdfout::Seg::Move(b[0].0, b[0].1), pdfout::Seg::Line(b[1].0, b[1].1), pdfout::Seg::Line(b[2].0, b[2].1), pdfout::Seg::Line(b[3].0, b[3].1), pdfout::Seg::Close];
                out.path(&segs, None, Some((Color::rgb(150, 150, 150), 0.6)));
            }
            for (i, l) in self.lines.iter().enumerate().filter(|l| l.1.page == page) {
                let p = &doc.paras[l.para];
                let (x, gap) = self.start(doc, i);
                let (x, top) = (x + off.0, l.y + off.1);
                if let Some(pic) = &p.pic {
                    if let Some(k) = out.picture(&pic.data) {
                        out.place(k, x, top, l.line().w, l.line().h, 255);
                    }
                    continue;
                }
                let base = top + l.line().base;
                if l.n == 0 && p.list != List::No {
                    let k = p.look(0);
                    out.text(l.x + off.0 - doc.paras[l.para].step() * 0.8, base, (k.face, false, false), k.size, k.ink.unwrap_or(black), &self.marks[l.para]);
                }
                for q in &l.line().pieces {
                    let k = q.look;
                    let (a, b) = (x + self.x_of(doc, text, i, q.range.start), x + self.x_of(doc, text, i, q.range.end));
                    let ink = k.ink.unwrap_or(black);
                    if let Some(m) = k.mark {
                        out.rect(a, top, b - a, l.line().h, m);
                    }
                    let mut from = q.range.start;
                    // Word by word when they are spread or have tabs.
                    for part in p.text[q.range.clone()].split_inclusive(|c| c == '\t' || (gap > 0.0 && c == ' ')) {
                        let words = part.trim_end_matches('\t');
                        if !words.trim().is_empty() {
                            let at = x + self.x_of(doc, text, i, from);
                            out.text(at, base, (k.face, k.bold, k.italic), k.size, ink, words);
                        }
                        from += part.len();
                    }
                    let thick = (k.size * 0.06).max(0.5);
                    if k.under {
                        out.rect(a, base + k.size * 0.12, b - a, thick, ink);
                    }
                    if k.strike {
                        out.rect(a, base - k.size * 0.28, b - a, thick, ink);
                    }
                }
            }
        }
    }
}

/// Of words that start at `x` (tabs go to the next stop).
pub fn width(text: &mut TextEngine, l: &Look, s: &str, x: f32) -> f32 {
    if !s.contains('\t') {
        return measure(text, l, s);
    }
    let mut at = x;
    for (i, part) in s.split('\t').enumerate() {
        if i > 0 {
            at += 36.0 - at % 36.0;
        }
        at += measure(text, l, part);
    }
    at - x
}

// ---------------------------------------------------------------- docx

const W: &str = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"";

fn look_xml(l: &Look, base: &Look) -> String {
    let mut s = String::new();
    if l.face != base.face {
        s += &format!("<w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\"/>", l.face.name());
    }
    for (tag, on, was) in [("b", l.bold, base.bold), ("i", l.italic, base.italic), ("strike", l.strike, base.strike)] {
        if on != was {
            s += &format!("<w:{tag}{}/>", if on { "" } else { " w:val=\"0\"" });
        }
    }
    if let Some(c) = l.ink {
        s += &format!("<w:color w:val=\"{}\"/>", office::hex(c));
    }
    if l.size != base.size {
        s += &format!("<w:sz w:val=\"{}\"/>", (l.size * 2.0).round());
    }
    if l.under {
        s += "<w:u w:val=\"single\"/>";
    }
    if let Some(c) = l.mark {
        s += &format!("<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>", office::hex(c));
    }
    s
}

fn kind_look(k: Kind) -> Look {
    let (size, bold, italic) = k.look();
    Look { size, bold, italic, ..Look::default() }
}

fn para_xml(p: &Para, links: &mut Vec<(&'static str, String)>, pics: &mut Vec<Arc<Vec<u8>>>) -> String {
    let mut s = String::from("<w:p><w:pPr>");
    if p.kind != Kind::Body {
        s += &format!("<w:pStyle w:val=\"{}\"/>", p.kind.id());
    }
    if p.fresh {
        s += "<w:pageBreakBefore/>";
    }
    if p.list != List::No {
        s += &format!("<w:numPr><w:ilvl w:val=\"{}\"/><w:numId w:val=\"{}\"/></w:numPr>", p.level, if p.list == List::Dots { 1 } else { 2 });
    } else if p.level > 0 {
        s += &format!("<w:ind w:left=\"{}\"/>", p.level as u32 * 360);
    }
    if p.align > 0 {
        s += &format!("<w:jc w:val=\"{}\"/>", ["left", "center", "right", "both"][p.align as usize & 3]);
    }
    s += "</w:pPr>";
    if let Some(pic) = &p.pic {
        pics.push(pic.data.clone());
        let ext = if pic.data.starts_with(&[0xff, 0xd8]) { "jpg" } else { "png" };
        links.push(("image", format!("media/image{}.{ext}", pics.len())));
        let (n, id) = (pics.len(), links.len());
        let (cx, cy) = ((pic.w * 12700.0) as i64, (pic.h * 12700.0) as i64);
        s += &format!("<w:r><w:drawing><wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{cx}\" cy=\"{cy}\"/><wp:docPr id=\"{n}\" name=\"Picture {n}\"/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{n}\" name=\"Picture {n}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"rId{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>");
    }
    let mut at = 0;
    let base = kind_look(p.kind);
    for (n, l) in &p.runs {
        let words = &p.text[at..at + n];
        at += n;
        let look = look_xml(l, &base);
        s += &format!("<w:r><w:rPr>{look}</w:rPr>");
        for (i, part) in words.split('\n').enumerate() {
            if i > 0 {
                s += "<w:br/>";
            }
            for (j, t) in part.split('\t').enumerate() {
                if j > 0 {
                    s += "<w:tab/>";
                }
                if !t.is_empty() {
                    s += &format!("<w:t xml:space=\"preserve\">{}</w:t>", escape(t));
                }
            }
        }
        s += "</w:r>";
    }
    s + "</w:p>"
}

pub fn save_docx(doc: &Doc, path: &Path) -> std::io::Result<()> {
    let mut z = Package::new("word/document.xml", "wordprocessingml.document.main");
    let mut links = vec![("styles", "styles.xml".to_string()), ("numbering", "numbering.xml".to_string())];
    let mut pics = Vec::new();
    let mut body = String::new();
    let tw = |v: f32| (v * 20.0).round() as i64;
    let mut i = 0;
    while i < doc.paras.len() {
        if let Some((range, rows, cols)) = doc.table(i) {
            let w = tw((doc.size.0 - doc.margin[0] - doc.margin[2]) / cols as f32);
            let edges: String = ["top", "left", "bottom", "right", "insideH", "insideV"].iter().map(|e| format!("<w:{e} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"969696\"/>")).collect();
            body += &format!("<w:tbl><w:tblPr><w:tblW w:w=\"{}\" w:type=\"dxa\"/><w:tblBorders>{edges}</w:tblBorders></w:tblPr><w:tblGrid>{}</w:tblGrid>", w * cols as i64, format!("<w:gridCol w:w=\"{w}\"/>").repeat(cols as usize));
            for r in 0..rows {
                body += "<w:tr>";
                for c in 0..cols {
                    let p = &doc.paras[range.start + (r * cols + c) as usize];
                    body += &format!("<w:tc><w:tcPr><w:tcW w:w=\"{w}\" w:type=\"dxa\"/></w:tcPr>{}</w:tc>", para_xml(p, &mut links, &mut pics));
                }
                body += "</w:tr>";
            }
            body += "</w:tbl>";
            i = range.end;
            continue;
        }
        body += &para_xml(&doc.paras[i], &mut links, &mut pics);
        i += 1;
    }
    let [l, t, r, b] = doc.margin.map(tw);
    body += &format!("<w:sectPr><w:pgSz w:w=\"{}\" w:h=\"{}\"/><w:pgMar w:top=\"{t}\" w:right=\"{r}\" w:bottom=\"{b}\" w:left=\"{l}\" w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr>", tw(doc.size.0), tw(doc.size.1));
    z.add("word/document.xml", "", &format!("<w:document {W}><w:body>{body}</w:body></w:document>"));
    let styles: String = Kind::ALL[1..]
        .iter()
        .map(|k| {
            let (before, after) = k.room();
            let name = ["", "Title", "heading 1", "heading 2", "heading 3", "Quote"][*k as usize];
            let level = match k { Kind::H1 => "<w:outlineLvl w:val=\"0\"/>", Kind::H2 => "<w:outlineLvl w:val=\"1\"/>", Kind::H3 => "<w:outlineLvl w:val=\"2\"/>", Kind::Quote => "<w:ind w:left=\"280\"/>", _ => "" };
            format!("<w:style w:type=\"paragraph\" w:styleId=\"{}\"><w:name w:val=\"{name}\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before=\"{}\" w:after=\"{}\"/>{level}</w:pPr><w:rPr>{}</w:rPr></w:style>", k.id(), tw(before), tw(after), look_xml(&kind_look(*k), &Look::default()))
        })
        .collect();
    z.add("word/styles.xml", "wordprocessingml.styles", &format!("<w:styles {W}><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii=\"{0}\" w:hAnsi=\"{0}\" w:cs=\"{0}\"/><w:sz w:val=\"22\"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"160\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/></w:style>{styles}</w:styles>", Face::Sans.name()));
    let list = |id: u32, dots: bool| {
        let levels: String = (0..9).map(|n| format!("<w:lvl w:ilvl=\"{n}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{}\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/><w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr></w:lvl>", if dots { "bullet" } else { "decimal" }, if dots { ["•", "◦", "▪"][n % 3].to_string() } else { format!("%{}.", n + 1) }, 360 * (n + 1))).collect();
        format!("<w:abstractNum w:abstractNumId=\"{id}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>{levels}</w:abstractNum>")
    };
    z.add("word/numbering.xml", "wordprocessingml.numbering", &format!("<w:numbering {W}>{}{}<w:num w:numId=\"1\"><w:abstractNumId w:val=\"0\"/></w:num><w:num w:numId=\"2\"><w:abstractNumId w:val=\"1\"/></w:num></w:numbering>", list(0, true), list(1, false)));
    let named: Vec<(&str, String)> = links;
    z.links("word/document.xml", &named);
    for (i, p) in pics.iter().enumerate() {
        z.raw(&format!("word/media/image{}.{}", i + 1, if p.starts_with(&[0xff, 0xd8]) { "jpg" } else { "png" }), p);
    }
    z.save(path)
}

struct Reader<'a> {
    zip: &'a [u8],
    links: Vec<(String, String)>,
    styles: HashMap<String, Node>,
    /// Is this list one of numbers?
    numbers: HashMap<String, bool>,
    base: Look,
    pics: HashMap<String, Arc<Vec<u8>>>,
}

fn on(n: &Node) -> bool {
    !matches!(n.attr("val"), Some("0" | "false" | "none" | "off"))
}

fn apply(l: &mut Look, r: &Node) {
    for k in &r.kids {
        let val = k.attr("val");
        match k.name.as_str() {
            "b" => l.bold = on(k),
            "i" => l.italic = on(k),
            "strike" | "dstrike" => l.strike = on(k),
            "u" => l.under = on(k),
            "sz" => l.size = val.and_then(|v| v.parse::<f32>().ok()).map_or(l.size, |v| (v / 2.0).clamp(1.0, 400.0)),
            "color" => l.ink = val.and_then(office::color).filter(|c| *c != Color::BLACK),
            "rFonts" => l.face = k.attr("ascii").or(k.attr("hAnsi")).map_or(l.face, Face::of),
            "shd" => l.mark = k.attr("fill").and_then(office::color),
            "highlight" => {
                l.mark = match val.unwrap_or("none") {
                    "yellow" => Some(Color::rgb(255, 240, 100)),
                    "green" | "darkGreen" => Some(Color::rgb(170, 240, 170)),
                    "cyan" | "darkCyan" => Some(Color::rgb(160, 235, 245)),
                    "magenta" | "red" | "darkRed" | "darkMagenta" => Some(Color::rgb(250, 180, 200)),
                    "blue" | "darkBlue" => Some(Color::rgb(180, 200, 255)),
                    "none" => None,
                    _ => Some(Color::rgb(215, 215, 215)),
                }
            }
            _ => {}
        }
    }
}

impl Reader<'_> {
    fn style(&self, id: &str, look: &mut Look, p: &mut Para, deep: u32) {
        let Some(s) = self.styles.get(id).filter(|_| deep < 12) else { return };
        if let Some(b) = s.find("basedOn").and_then(|b| b.attr("val")) {
            self.style(b, look, p, deep + 1);
        }
        let name = s.find("name").and_then(|n| n.attr("val")).unwrap_or("").to_lowercase();
        p.kind = match name.as_str() {
            "title" => Kind::Title,
            "heading 1" => Kind::H1,
            "heading 2" => Kind::H2,
            "heading 3" | "heading 4" | "heading 5" | "heading 6" => Kind::H3,
            "quote" | "intense quote" => Kind::Quote,
            _ => p.kind,
        };
        if let Some(r) = s.kid("rPr") {
            apply(look, r);
        }
        if let Some(q) = s.kid("pPr") {
            self.shape(q, p);
        }
    }

    fn shape(&self, q: &Node, p: &mut Para) {
        if let Some(j) = q.find("jc").and_then(|j| j.attr("val")) {
            p.align = match j { "center" => 1, "right" | "end" => 2, "both" | "distribute" => 3, _ => 0 };
        }
        if let Some(b) = q.find("pageBreakBefore") {
            p.fresh = on(b);
        }
        if let Some(n) = q.find("numPr") {
            let id = n.find("numId").and_then(|i| i.attr("val")).unwrap_or("0");
            p.level = n.find("ilvl").and_then(|i| i.attr("val")).and_then(|v| v.parse().ok()).unwrap_or(0).min(8);
            p.list = match self.numbers.get(id) { _ if id == "0" => List::No, Some(true) => List::Numbers, _ => List::Dots };
        }
    }

    fn para(&mut self, n: &Node, spot: Option<Spot>, out: &mut Vec<Rc<Para>>) {
        let mut p = Para { spot, runs: Vec::new(), ..Para::default() };
        let mut look = self.base;
        if let Some(q) = n.kid("pPr") {
            let id = q.find("pStyle").and_then(|s| s.attr("val")).unwrap_or("Normal").to_string();
            self.style(&id, &mut look, &mut p, 0);
            self.shape(q, &mut p);
        } else {
            self.style("Normal", &mut look, &mut p, 0);
        }
        let shape = p.clone_shape();
        self.runs(n, look, &mut p, &shape, out);
        if p.runs.is_empty() {
            p.runs.push((0, look));
        }
        p.tidy();
        // (Nothing left after a picture that stood alone.)
        if !(p.text.is_empty() && out.last().is_some_and(|q| q.pic.is_some()) && n.kids.iter().any(|k| k.name == "r")) || spot.is_some() {
            out.push(Rc::new(p));
        }
    }

    fn runs(&mut self, n: &Node, look: Look, p: &mut Para, shape: &Para, out: &mut Vec<Rc<Para>>) {
        for r in &n.kids {
            match r.name.as_str() {
                "hyperlink" | "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" => self.runs(r, look, p, shape, out),
                "r" => {
                    let mut l = look;
                    if let Some(q) = r.kid("rPr") {
                        if let Some(id) = q.find("rStyle").and_then(|s| s.attr("val")) {
                            self.style(id, &mut l, &mut Para::default(), 0);
                        }
                        apply(&mut l, q);
                    }
                    self.run(r, l, p, shape, out);
                }
                _ => {}
            }
        }
    }

    fn run(&mut self, r: &Node, l: Look, p: &mut Para, shape: &Para, out: &mut Vec<Rc<Para>>) {
        for k in &r.kids {
            let words = match k.name.as_str() {
                "t" => k.words(),
                "tab" => "\t".into(),
                "noBreakHyphen" => "-".into(),
                "br" if k.attr("type") == Some("page") => {
                    let runs = std::mem::take(&mut p.runs);
                    let before = Para { text: std::mem::take(&mut p.text), runs: if runs.is_empty() { vec![(0, l)] } else { runs }, fresh: p.fresh, ..shape.clone() };
                    if !before.text.is_empty() {
                        out.push(Rc::new(before));
                    }
                    p.fresh = p.spot.is_none();
                    continue;
                }
                "br" | "cr" => "\n".into(),
                "drawing" | "pict" | "AlternateContent" => {
                    if p.spot.is_none() {
                        self.picture(k, p, shape, out);
                    }
                    continue;
                }
                _ => continue,
            };
            p.runs.push((words.len(), l));
            p.text += &words;
        }
    }

    fn picture(&mut self, k: &Node, p: &mut Para, shape: &Para, out: &mut Vec<Rc<Para>>) {
        let (mut blips, mut sizes) = (Vec::new(), Vec::new());
        k.every("blip", &mut blips);
        k.every("extent", &mut sizes);
        let Some(id) = blips.first().and_then(|b| b.attr("embed")) else { return };
        let Some(name) = self.links.iter().find(|l| l.0 == id).map(|l| l.1.clone()) else { return };
        let zip = self.zip;
        let Some(data) = self.pics.get(&name).cloned().or_else(|| unzip(zip, &name).map(Arc::new)) else { return };
        self.pics.insert(name, data.clone());
        let pt = |a: &str| sizes.first().and_then(|s| s.attr(a)).and_then(|v| v.parse::<f32>().ok()).map_or(200.0, |v| (v / 12700.0).clamp(4.0, 3000.0));
        if !p.text.is_empty() {
            let q = Para { text: std::mem::take(&mut p.text), runs: std::mem::take(&mut p.runs), ..shape.clone() };
            out.push(Rc::new(q));
        }
        out.push(Rc::new(Para { pic: Some(Pic { data, w: pt("cx"), h: pt("cy") }), kind: Kind::Body, list: List::No, ..shape.clone() }));
    }

    fn body(&mut self, n: &Node, out: &mut Vec<Rc<Para>>, tables: &mut u32) {
        for k in &n.kids {
            match k.name.as_str() {
                "p" => self.para(k, None, out),
                "sdt" | "sdtContent" | "ins" => self.body(k, out, tables),
                "tbl" => {
                    let rows: Vec<Vec<&Node>> = k.all("tr").map(|r| r.all("tc").collect()).collect();
                    let cols = rows.iter().map(Vec::len).max().unwrap_or(0) as u32;
                    let table = *tables;
                    *tables += 1;
                    for (r, row) in rows.iter().enumerate() {
                        for c in 0..cols {
                            let spot = Some(Spot { table, row: r as u32, col: c });
                            let mut all: Vec<Rc<Para>> = Vec::new();
                            if let Some(tc) = row.get(c as usize) {
                                for q in tc.all("p") {
                                    self.para(q, spot, &mut all);
                                }
                            }
                            // One cell, one paragraph.
                            let mut one = all.first().map_or_else(|| Para { spot, ..Para::default() }, |p| (**p).clone());
                            for more in all.iter().skip(1) {
                                let (at, l) = (one.text.len(), one.look(one.text.len()));
                                one.insert(at, "\n", l);
                                one.join(more);
                            }
                            (one.list, one.fresh) = (List::No, false);
                            out.push(Rc::new(one));
                        }
                    }
                    // Two tables in a row would be one here.
                    if cols > 0 {
                        out.push(Rc::default());
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn open_docx(zip: &[u8]) -> Option<Doc> {
    let root = office::part(zip, "word/document.xml")?;
    let body = root.find("body")?;
    let mut r = Reader { zip, links: office::links(zip, "word/document.xml"), styles: HashMap::new(), numbers: HashMap::new(), base: Look { size: 10.0, face: Face::Serif, ..Look::default() }, pics: HashMap::new() };
    if let Some(s) = office::part(zip, "word/styles.xml") {
        let mut def = Vec::new();
        s.every("rPrDefault", &mut def);
        if let Some(q) = def.first().and_then(|d| d.find("rPr")) {
            apply(&mut r.base, q);
            // (A theme's font: Calibri and the like.)
            if q.find("rFonts").is_some_and(|f| f.attr("ascii").is_none() && f.attr("asciiTheme").is_some()) {
                r.base.face = Face::Sans;
            }
        }
        r.styles = s.find("styles")?.all("style").filter_map(|n| Some((n.attr("styleId")?.to_string(), n.clone()))).collect();
    }
    if let Some(n) = office::part(zip, "word/numbering.xml").as_ref().and_then(|n| n.find("numbering")) {
        let numbered: HashMap<&str, bool> = n.all("abstractNum").filter_map(|a| Some((a.attr("abstractNumId")?, a.find("lvl")?.find("numFmt")?.attr("val") != Some("bullet")))).collect();
        r.numbers = n.all("num").filter_map(|m| Some((m.attr("numId")?.to_string(), *numbered.get(m.find("abstractNumId")?.attr("val")?)?))).collect();
    }
    let mut paras = Vec::new();
    r.body(body, &mut paras, &mut 0);
    if paras.is_empty() {
        paras.push(Rc::default());
    }
    let mut doc = Doc { paras, ..Doc::default() };
    if let Some(s) = body.find("sectPr") {
        let num = |n: &str, a: &str| s.find(n).and_then(|n| n.attr(a)).and_then(|v| v.parse::<f32>().ok()).map(|v| v / 20.0);
        doc.size = (num("pgSz", "w").unwrap_or(doc.size.0).clamp(100.0, 4000.0), num("pgSz", "h").unwrap_or(doc.size.1).clamp(100.0, 4000.0));
        for (i, side) in ["left", "top", "right", "bottom"].iter().enumerate() {
            doc.margin[i] = num("pgMar", side).unwrap_or(71.0).abs().min(doc.size.0 * 0.4);
        }
    }
    Some(doc)
}

// ---------------------------------------------------------------- plain text

pub fn read_text(s: &str, md: bool) -> Doc {
    let mut paras: Vec<Rc<Para>> = Vec::new();
    for line in s.trim_start_matches('\u{feff}').lines() {
        let line = line.trim_end_matches('\r');
        if !md {
            paras.push(Rc::new(Para::new(line, Look::default())));
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let level = ((line.len() - line.trim_start().len()) / 2).min(8) as u8;
        let t = line.trim_start();
        let number = t.split_once(". ").filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let (kind, list, rest) = if let Some(r) = t.strip_prefix("### ") { (Kind::H3, List::No, r) } else if let Some(r) = t.strip_prefix("## ") { (Kind::H2, List::No, r) } else if let Some(r) = t.strip_prefix("# ") { (Kind::H1, List::No, r) } else if let Some(r) = t.strip_prefix("> ") { (Kind::Quote, List::No, r) } else if let Some(r) = t.strip_prefix("- ").or(t.strip_prefix("* ")) { (Kind::Body, List::Dots, r) } else if let Some((_, r)) = number { (Kind::Body, List::Numbers, r) } else { (Kind::Body, List::No, t) };
        let base = kind_look(kind);
        let mut p = Para { kind, list, level: if list == List::No { 0 } else { level }, runs: Vec::new(), ..Para::default() };
        let mut look = base;
        let mut rest = rest;
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix("**") {
                look.bold = !look.bold;
                rest = r;
            } else if let Some(r) = rest.strip_prefix("~~") {
                look.strike = !look.strike;
                rest = r;
            } else if let Some(r) = rest.strip_prefix('*') {
                look.italic = !look.italic;
                rest = r;
            } else if let Some(r) = rest.strip_prefix('`') {
                look.face = if look.face == Face::Mono { base.face } else { Face::Mono };
                rest = r;
            } else {
                let c = rest.chars().next().map_or(1, char::len_utf8);
                p.text += &rest[..c];
                p.runs.push((c, look));
                rest = &rest[c..];
            }
        }
        p.runs.push((0, base));
        p.tidy();
        paras.push(Rc::new(p));
    }
    if paras.is_empty() {
        paras.push(Rc::default());
    }
    Doc { paras, ..Doc::default() }
}

pub fn write_text(doc: &Doc, md: bool) -> String {
    if !md {
        return doc.paras.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join("\n") + "\n";
    }
    let mut out = String::new();
    let mut count = 0;
    for (i, p) in doc.paras.iter().enumerate() {
        count = if p.list == List::Numbers { count + 1 } else { 0 };
        if let Some(s) = p.spot {
            let (_, _, cols) = doc.table(i).unwrap_or((0..0, 1, 1));
            out += &format!("| {} ", p.text.replace('\n', " "));
            if s.col + 1 == cols {
                out += "|\n";
                if s.row == 0 {
                    out += &("|---".repeat(cols as usize) + "|\n");
                }
            }
            continue;
        }
        out += &"  ".repeat(p.level as usize);
        out += match (p.kind, p.list) {
            (_, List::Dots) => "- ",
            (Kind::Title | Kind::H1, _) => "# ",
            (Kind::H2, _) => "## ",
            (Kind::H3, _) => "### ",
            (Kind::Quote, _) => "> ",
            _ => "",
        };
        if p.list == List::Numbers {
            out += &format!("{count}. ");
        }
        let base = kind_look(p.kind);
        let mut at = 0;
        for (n, l) in &p.runs {
            let words = &p.text[at..at + n];
            at += n;
            let mark = [("**", l.bold && !base.bold), ("*", l.italic && !base.italic), ("~~", l.strike), ("`", l.face == Face::Mono)];
            let around: String = mark.iter().filter(|m| m.1 && !words.trim().is_empty()).map(|m| m.0).collect();
            let back: String = mark.iter().rev().filter(|m| m.1 && !words.trim().is_empty()).map(|m| m.0).collect();
            out += &format!("{around}{words}{back}");
        }
        out += if p.list != List::No && doc.paras.get(i + 1).is_some_and(|q| q.list != List::No) { "\n" } else { "\n\n" };
    }
    out.trim_end().to_string() + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> TextEngine {
        let mut t = TextEngine::new(256);
        leafy_shell::fonts::load_defaults(&mut t);
        t
    }

    #[test]
    fn looks_follow_their_words() {
        let mut p = Para::new("Ala ma kota", Look::default());
        p.style(4..6, |l| l.bold = true);
        assert_eq!(p.runs.iter().map(|r| r.0).collect::<Vec<_>>(), [4, 2, 5]);
        p.insert(5, "X", p.look(5));
        assert_eq!((p.text.as_str(), p.runs[1].0), ("Ala mXa kota", 3));
        let q = p.split(6);
        assert_eq!((p.text.as_str(), q.text.as_str(), q.runs[0]), ("Ala mX", "a kota", (1, p.runs[1].1)));
        p.join(&q);
        p.remove(4..7);
        assert_eq!((p.text.as_str(), p.runs.len()), ("Ala  kota", 1));
        p.remove(0..9);
        assert_eq!(p.runs.len(), 1);
    }

    #[test]
    fn deleting_and_pasting_across_paragraphs() {
        let mut d = read_text("one\ntwo\nthree", false);
        let took = d.copy((0, 1), (2, 2));
        assert_eq!(d.words((0, 1), (2, 2)), "ne\ntwo\nth");
        assert_eq!(d.delete((0, 1), (2, 2)), (0, 1));
        assert_eq!((d.paras.len(), d.paras[0].text.as_str()), (1, "oree"));
        assert_eq!(d.paste((0, 1), &took), (2, 2));
        assert_eq!(write_text(&d, false), "one\ntwo\nthree\n");
        d.add_table(0, 2, 2);
        assert_eq!(d.paras.len(), 7);
        d.insert((1, 0), "a\nb", Look::default());
        assert_eq!(d.reshape(1, false, true), Some(1));
        assert_eq!((d.table(2).unwrap(), d.paras[1].text.as_str()), ((1..7, 2, 3), "a\nb"));
        d.reshape(1, true, false);
        assert_eq!((d.table(1).unwrap().1, d.paras[1].text.as_str()), (1, ""));
        d.delete((0, 0), d.end());
        assert_eq!(d.paras.iter().filter(|p| p.spot.is_some()).count(), 0);
    }

    #[test]
    fn long_text_breaks_into_lines_and_pages() {
        let mut t = engine();
        let words = "Zażółć gęślą jaźń i jeszcze trochę dłuższych słów. ".repeat(400);
        let mut d = Doc::default();
        d.insert((0, 0), &words, Look::default());
        d.para(0).align = 3;
        let p = Pages::new(&d, &mut t, Pages::default());
        assert!(p.count >= 4, "{}", p.count);
        // Nothing is lost between lines, and none is too wide.
        let mut at = 0;
        for (i, l) in p.lines.iter().enumerate() {
            assert_eq!(l.line().range.start, at);
            assert!(l.line().w <= l.room + 0.01 && l.y + l.line().h <= d.size.1 - 71.0 + 0.01);
            at = l.line().range.end;
            if i == 3 {
                let end = d.paras[0].text[..at].trim_end().len();
                let (x, _) = p.start(&d, i);
                assert!((x + p.x_of(&d, &mut t, i, end) - (l.x + l.room)).abs() < 0.6);
            }
        }
        assert_eq!(at, words.len());
        let line = p.line_of((0, 500));
        let x = p.start(&d, line).0 + p.x_of(&d, &mut t, line, 500);
        assert_eq!(p.at_x(&d, &mut t, line, x), 500);
        // The same paragraph is not measured again.
        let kept = p.lines[0].line.clone();
        let again = Pages::new(&d, &mut t, p);
        assert!(Rc::ptr_eq(&kept, &again.lines[0].line));
        assert!(again.pdf(&d, &mut t).starts_with(b"%PDF"));
    }

    #[test]
    fn a_docx_comes_back_the_same() {
        let mut d = read_text("# Tytuł\nzwykły **gruby** i *pochyły*\n- jeden\n  - dwa\n1. raz\n> cytat", true);
        assert_eq!(d.paras.iter().map(|p| (p.kind, p.list, p.level)).collect::<Vec<_>>()[2..5], [(Kind::Body, List::Dots, 0), (Kind::Body, List::Dots, 1), (Kind::Body, List::Numbers, 0)]);
        assert!(write_text(&d, true).contains("zwykły **gruby** i *pochyły*"));
        d.para(1).align = 3;
        d.para(1).style(0..4, |l| (l.ink, l.mark, l.size, l.face, l.under) = (Some(Color::rgb(200, 0, 0)), Some(Color::rgb(255, 240, 100)), 18.0, Face::Serif, true));
        d.add_table(5, 2, 2);
        d.insert((7, 0), "x < y\n& z\tq", Look::default());
        let png = leafy_render::png::encode_png(1, 1, &[1, 2, 3, 255]);
        let n = d.paras.len();
        d.paras.insert(n, Rc::new(Para { pic: Some(Pic { data: Arc::new(png), w: 100.0, h: 50.0 }), fresh: false, ..Para::default() }));
        d.paras.push(Rc::new(Para { fresh: true, ..Para::new("koniec", Look::default()) }));
        let f = std::env::temp_dir().join(format!("leafy-docx-{}.docx", std::process::id()));
        save_docx(&d, &f).unwrap();
        let back = open_docx(&std::fs::read(&f).unwrap()).unwrap();
        let _ = std::fs::remove_file(&f);
        let key = |d: &Doc| d.paras.iter().filter(|p| p.pic.is_none() && !(p.text.is_empty() && p.spot.is_none())).map(|p| (**p).clone()).collect::<Vec<_>>();
        assert_eq!(key(&back), key(&d));
        let pic = |d: &Doc| d.paras.iter().find_map(|p| p.pic.clone()).map(|p| (p.data.to_vec(), p.w, p.h));
        assert_eq!(pic(&back), pic(&d));
        assert!((back.size.0 - d.size.0).abs() < 0.1);
    }
}
