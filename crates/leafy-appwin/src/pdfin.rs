//! PDFs from elsewhere: their objects, read well enough to put pages in a
//! new order, turn them, and draw over them. (Showing them is poppler's
//! work: `Source`.)

use crate::canvas::P;
use crate::kit;
use crate::pdfout::Pdf;
use leafy_render::png::{self, Image};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::ops::Range;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub enum Obj {
    /// Numbers, strings, true, null: as they stand.
    Raw(Vec<u8>),
    Name(String),
    Arr(Vec<Obj>),
    Dict(Dict),
    Stream(Dict, Range<usize>),
    Ref(u32),
}

type Dict = Vec<(String, Obj)>;

fn get<'a>(d: &'a Dict, k: &str) -> Option<&'a Obj> {
    d.iter().find(|e| e.0 == k).map(|e| &e.1)
}

fn set(d: &mut Dict, k: &str, v: Obj) {
    d.retain(|e| e.0 != k);
    d.push((k.into(), v));
}

fn raw(s: impl ToString) -> Obj {
    Obj::Raw(s.to_string().into_bytes())
}

impl Obj {
    fn num(&self) -> Option<f32> {
        if let Obj::Raw(r) = self { std::str::from_utf8(r).ok()?.parse().ok() } else { None }
    }
    fn dict(&self) -> Option<&Dict> {
        if let Obj::Dict(d) | Obj::Stream(d, _) = self { Some(d) } else { None }
    }
}

struct Lexer<'a> {
    b: &'a [u8],
    i: usize,
}

fn space(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}

fn plain(c: u8) -> bool {
    !space(c) && !matches!(c, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

impl Lexer<'_> {
    fn at(&self) -> u8 {
        *self.b.get(self.i).unwrap_or(&0)
    }

    fn skip(&mut self) {
        while self.i < self.b.len() {
            if self.at() == b'%' {
                while self.i < self.b.len() && !matches!(self.at(), 10 | 13) {
                    self.i += 1;
                }
            } else if space(self.at()) {
                self.i += 1;
            } else {
                return;
            }
        }
    }

    fn word(&mut self) -> &[u8] {
        let start = self.i;
        while self.i < self.b.len() && plain(self.b[self.i]) {
            self.i += 1;
        }
        &self.b[start..self.i]
    }

    fn int(&mut self) -> Option<u32> {
        self.skip();
        std::str::from_utf8(self.word()).ok()?.parse().ok()
    }

    fn keyword(&mut self, k: &[u8]) -> bool {
        self.skip();
        let yes = self.b[self.i.min(self.b.len())..].starts_with(k);
        if yes {
            self.i += k.len();
        }
        yes
    }

    fn obj(&mut self, deep: u32) -> Option<Obj> {
        self.skip();
        if deep > 200 || self.i >= self.b.len() {
            return None;
        }
        let start = self.i;
        match self.at() {
            b'/' => {
                self.i += 1;
                Some(Obj::Name(self.word().iter().map(|c| *c as char).collect()))
            }
            b'(' => {
                let mut open = 0;
                while self.i < self.b.len() {
                    match self.at() {
                        b'\\' => self.i += 1,
                        b'(' => open += 1,
                        b')' => open -= 1,
                        _ => {}
                    }
                    self.i += 1;
                    if open == 0 {
                        break;
                    }
                }
                Some(Obj::Raw(self.b[start..self.i.min(self.b.len())].to_vec()))
            }
            b'[' => {
                self.i += 1;
                let mut v = Vec::new();
                while !self.keyword(b"]") {
                    v.push(self.obj(deep + 1)?);
                }
                Some(Obj::Arr(v))
            }
            b'<' if self.b.get(self.i + 1) == Some(&b'<') => {
                self.i += 2;
                let mut d = Vec::new();
                while !self.keyword(b">>") {
                    let Obj::Name(k) = self.obj(deep + 1)? else { return None };
                    d.push((k, self.obj(deep + 1)?));
                }
                Some(Obj::Dict(d))
            }
            b'<' => {
                self.i += self.b[self.i..].iter().position(|c| *c == b'>')? + 1;
                Some(Obj::Raw(self.b[start..self.i].to_vec()))
            }
            c if plain(c) => {
                let w = self.word().to_vec();
                // "12 0 R"
                if w.iter().all(u8::is_ascii_digit) {
                    let back = self.i;
                    if let Some(_gen) = self.int() {
                        self.skip();
                        if self.word() == b"R" {
                            return std::str::from_utf8(&w).ok()?.parse().ok().map(Obj::Ref);
                        }
                    }
                    self.i = back;
                }
                Some(Obj::Raw(w))
            }
            _ => None,
        }
    }
}

/// An object stream: what is in it, and which object starts where.
type Pack = Rc<(Vec<u8>, HashMap<u32, usize>)>;

#[derive(Clone, Copy)]
enum Place {
    At(usize),
    In(u32),
}

/// A PDF's objects.
pub struct Objects {
    data: Vec<u8>,
    at: HashMap<u32, Place>,
    top: Dict,
    packs: RefCell<HashMap<u32, Option<Pack>>>,
}

fn find(b: &[u8], what: &[u8], from: usize) -> Option<usize> {
    b.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| i + from)
}

impl Objects {
    /// `None`: not a PDF that can be read, or a locked one.
    pub fn read(data: Vec<u8>) -> Option<Objects> {
        let mut o = Objects { data, at: HashMap::new(), top: Vec::new(), packs: Default::default() };
        let tail = o.data.len().saturating_sub(2048);
        let start = o.data[tail..].windows(9).rposition(|w| w == b"startxref").and_then(|i| Lexer { b: &o.data, i: tail + i + 9 }.int());
        if start.and_then(|s| o.table(s as usize)).is_none() || o.pages().is_none_or(|p| p.is_empty()) {
            o.scan();
        }
        (get(&o.top, "Encrypt").is_none() && o.pages().is_some_and(|p| !p.is_empty())).then_some(o)
    }

    fn table(&mut self, start: usize) -> Option<()> {
        let mut todo = vec![start];
        let mut seen = Vec::new();
        while let Some(i) = todo.pop() {
            if seen.contains(&i) {
                continue;
            }
            seen.push(i);
            let data = std::mem::take(&mut self.data);
            let d = self.part(&data, i);
            self.data = data;
            let d = d?;
            let next = |k: &str| get(&d, k).and_then(Obj::num).map(|v| v as usize);
            // (The newer one counts, and `XRefStm` before `Prev`.)
            todo.extend(next("Prev"));
            todo.extend(next("XRefStm"));
            for (k, v) in d {
                if get(&self.top, &k).is_none() {
                    self.top.push((k, v));
                }
            }
        }
        get(&self.top, "Root").map(|_| ())
    }

    fn part(&mut self, b: &[u8], i: usize) -> Option<Dict> {
        let mut l = Lexer { b, i };
        if l.keyword(b"xref") {
            loop {
                if l.keyword(b"trailer") {
                    return l.obj(0)?.dict().cloned();
                }
                let (first, count) = (l.int()?, l.int()?);
                for k in 0..count {
                    let (at, _) = (l.int()?, l.int()?);
                    l.skip();
                    if l.word() == b"n" {
                        self.at.entry(first.checked_add(k)?).or_insert(Place::At(at as usize));
                    }
                }
            }
        }
        // A table that is a stream.
        let (_, _) = (l.int()?, l.int()?);
        let o = l.keyword(b"obj").then(|| Self::body(&mut l, |_| None))??;
        let Obj::Stream(d, r) = o else { return None };
        let table = unpack(&d, b.get(r)?)?;
        let ints = |k: &str| -> Option<Vec<usize>> { if let Obj::Arr(a) = get(&d, k)? { a.iter().map(|v| v.num().map(|v| v as usize)).collect() } else { None } };
        let w = ints("W").filter(|w| w.len() == 3)?;
        let index = ints("Index").unwrap_or(vec![0, get(&d, "Size")?.num()? as usize]);
        let mut rows = table.chunks_exact(w.iter().sum::<usize>().max(1));
        for part in index.chunks_exact(2) {
            for k in 0..part[1] {
                let Some(row) = rows.next() else { break };
                let num = |r: Range<usize>| row[r].iter().fold(0usize, |a, b| a << 8 | *b as usize);
                let kind = if w[0] == 0 { 1 } else { num(0..w[0]) };
                let v = num(w[0]..w[0] + w[1]);
                let at = match kind { 1 => Place::At(v), 2 => Place::In(v as u32), _ => continue };
                self.at.entry((part[0] + k) as u32).or_insert(at);
            }
        }
        Some(d)
    }

    /// A broken table: every "n g obj" there is.
    fn scan(&mut self) {
        self.at.clear();
        self.top.clear();
        let mut i = 0;
        let mut packs = Vec::new();
        while let Some(at) = find(&self.data, b" obj", i) {
            i = at + 4;
            let digits = |end: usize| (0..end).rev().take(10).take_while(|k| self.data[*k].is_ascii_digit()).last().unwrap_or(end);
            let g = digits(at);
            if g == at || g == 0 {
                continue;
            }
            let n = digits(g - 1);
            let Some(num) = std::str::from_utf8(&self.data[n..g - 1]).ok().and_then(|s| s.parse::<u32>().ok()) else { continue };
            self.at.insert(num, Place::At(n));
            if let Some(o) = self.obj(num) {
                match o.dict().and_then(|d| get(d, "Type")) {
                    Some(Obj::Name(t)) if t == "Catalog" => set(&mut self.top, "Root", Obj::Ref(num)),
                    Some(Obj::Name(t)) if t == "ObjStm" => packs.push(num),
                    Some(Obj::Name(t)) if t == "XRef" => if let Some(e) = o.dict().and_then(|d| get(d, "Encrypt")) { set(&mut self.top, "Encrypt", e.clone()) },
                    _ => {}
                }
            }
        }
        for p in packs {
            for n in self.pack(p).iter().flat_map(|p| p.1.keys().copied().collect::<Vec<_>>()) {
                self.at.entry(n).or_insert(Place::In(p));
                if matches!(self.obj(n).as_ref().and_then(Obj::dict).and_then(|d| get(d, "Type")), Some(Obj::Name(t)) if t == "Catalog") {
                    set(&mut self.top, "Root", Obj::Ref(n));
                }
            }
        }
        if let Some(t) = find(&self.data, b"trailer", 0).and_then(|i| Lexer { b: &self.data, i: i + 7 }.obj(0)) {
            if let Some(e) = t.dict().and_then(|d| get(d, "Encrypt")) {
                set(&mut self.top, "Encrypt", e.clone());
            }
        }
    }

    /// An object after its "obj", with its stream if it has one.
    fn body(l: &mut Lexer, len: impl Fn(u32) -> Option<f32>) -> Option<Obj> {
        let o = l.obj(0)?;
        let Obj::Dict(d) = o else { return Some(o) };
        if !l.keyword(b"stream") {
            return Some(Obj::Dict(d));
        }
        if l.at() == 13 {
            l.i += 1;
        }
        if l.at() == 10 {
            l.i += 1;
        }
        let start = l.i;
        let said = match get(&d, "Length") { Some(Obj::Ref(r)) => len(*r), Some(o) => o.num(), None => None };
        let end = said.map(|n| start + n as usize).filter(|e| { let mut k = Lexer { b: l.b, i: *e }; *e <= l.b.len() && k.keyword(b"endstream") }).or_else(|| find(l.b, b"endstream", start))?;
        Some(Obj::Stream(d, start..end))
    }

    fn pack(&self, n: u32) -> Option<Pack> {
        if let Some(p) = self.packs.borrow().get(&n) {
            return p.clone();
        }
        let made = (|| {
            let Obj::Stream(d, r) = self.obj(n)? else { return None };
            let b = unpack(&d, &self.data[r])?;
            let (count, first) = (get(&d, "N")?.num()? as usize, get(&d, "First")?.num()? as usize);
            let mut l = Lexer { b: &b, i: 0 };
            let mut at = HashMap::new();
            for _ in 0..count {
                let (n, i) = (l.int()?, l.int()?);
                at.insert(n, first + i as usize);
            }
            Some(Rc::new((b, at)))
        })();
        self.packs.borrow_mut().insert(n, made.clone());
        made
    }

    pub fn obj(&self, n: u32) -> Option<Obj> {
        match *self.at.get(&n)? {
            Place::At(i) => {
                let mut l = Lexer { b: &self.data, i };
                if l.int()? != n {
                    return None;
                }
                l.int()?;
                l.keyword(b"obj").then(|| Self::body(&mut l, |r| if r == n { None } else { self.obj(r)?.num() }))?
            }
            // (Never one inside another.)
            Place::In(p) if matches!(self.at.get(&p), Some(Place::At(_))) => {
                let p = self.pack(p)?;
                Lexer { b: &p.0, i: *p.1.get(&n)? }.obj(0)
            }
            Place::In(_) => None,
        }
    }

    fn real(&self, o: &Obj) -> Option<Obj> {
        let mut o = o.clone();
        for _ in 0..20 {
            match o {
                Obj::Ref(n) => o = self.obj(n)?,
                o => return Some(o),
            }
        }
        None
    }

    fn root(&self) -> Option<Dict> {
        self.real(get(&self.top, "Root")?)?.dict().cloned()
    }

    /// Every page: its object's number, and what it says and inherits.
    pub fn pages(&self) -> Option<Vec<(u32, Dict)>> {
        let root = self.root()?;
        let mut out = Vec::new();
        let Obj::Ref(top) = get(&root, "Pages")? else { return None };
        self.walk(*top, &Vec::new(), &mut out, &mut Vec::new());
        Some(out)
    }

    fn walk(&self, n: u32, above: &Dict, out: &mut Vec<(u32, Dict)>, path: &mut Vec<u32>) {
        if path.contains(&n) || path.len() > 60 {
            return;
        }
        let Some(mut d) = self.obj(n).and_then(|o| o.dict().cloned()) else { return };
        for k in ["Resources", "MediaBox", "CropBox", "Rotate"] {
            if let (None, Some(v)) = (get(&d, k), get(above, k)) {
                d.push((k.into(), v.clone()));
            }
        }
        match get(&d, "Kids").and_then(|k| self.real(k)) {
            Some(Obj::Arr(kids)) => {
                path.push(n);
                for k in kids {
                    if let Obj::Ref(k) = k {
                        self.walk(k, &d, out, path);
                    }
                }
                path.pop();
            }
            _ => out.push((n, d)),
        }
    }

    fn rect(&self, d: &Dict, k: &str) -> Option<[f32; 4]> {
        let Obj::Arr(a) = self.real(get(d, k)?)? else { return None };
        let v: Vec<f32> = a.iter().filter_map(|v| self.real(v)?.num()).collect();
        let [a, b, c, d] = v[..] else { return None };
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    }

    /// What is seen of a page: left, bottom, right, top; and its turn.
    fn seen(&self, d: &Dict) -> ([f32; 4], i32) {
        let m = self.rect(d, "MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let c = self.rect(d, "CropBox").map_or(m, |c| [c[0].max(m[0]), c[1].max(m[1]), c[2].min(m[2]), c[3].min(m[3])]);
        let turn = get(d, "Rotate").and_then(|r| self.real(r)?.num()).unwrap_or(0.0) as i32;
        (if c[2] > c[0] && c[3] > c[1] { c } else { m }, turn.rem_euclid(360))
    }
}

/// A stream's bytes: deflate only, with the predictors tables use.
fn unpack(d: &Dict, b: &[u8]) -> Option<Vec<u8>> {
    let filter = match get(d, "Filter") {
        None => return Some(b.to_vec()),
        Some(Obj::Arr(a)) if a.len() == 1 => &a[0],
        Some(o) => o,
    };
    if !matches!(filter, Obj::Name(n) if n == "FlateDecode" || n == "Fl") {
        return None;
    }
    let out = png::inflate(b.get(2..)?, 256 << 20)?;
    let parms = match get(d, "DecodeParms") { Some(Obj::Arr(a)) => a.first().and_then(Obj::dict), Some(o) => o.dict(), None => None };
    let n = |k: &str, or: usize| parms.and_then(|p| get(p, k)).and_then(Obj::num).map_or(or, |v| v as usize);
    if n("Predictor", 1) < 10 {
        return Some(out);
    }
    let bpp = (n("Colors", 1) * n("BitsPerComponent", 8)).div_ceil(8).max(1);
    let row = (n("Columns", 1) * n("Colors", 1) * n("BitsPerComponent", 8)).div_ceil(8);
    let mut was = vec![0u8; row];
    let mut all = Vec::with_capacity(out.len());
    for line in out.chunks(row + 1) {
        let mut now = line[1..].to_vec();
        now.resize(row, 0);
        for i in 0..row {
            let a = if i >= bpp { now[i - bpp] as i32 } else { 0 };
            let (b, c) = (was[i] as i32, if i >= bpp { was[i - bpp] as i32 } else { 0 });
            let add = match line[0] {
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => { let p = a + b - c; let (x, y, z) = ((p - a).abs(), (p - b).abs(), (p - c).abs()); if x <= y && x <= z { a } else if y <= z { b } else { c } }
                _ => 0,
            };
            now[i] = now[i].wrapping_add(add as u8);
        }
        all.extend_from_slice(&now);
        was = now;
    }
    Some(all)
}

/// A page of the new file: one of `files` (which, page, turned by), or an
/// empty one; its size as it is seen; anything drawn over it?
pub struct Put {
    pub from: Option<(usize, usize, i32)>,
    pub size: P,
    pub over: bool,
}

struct Copy<'a> {
    files: &'a [&'a Objects],
    out: Vec<Vec<u8>>,
    /// Old numbers, by file: new ones.
    new: HashMap<(usize, u32), usize>,
    todo: Vec<(usize, u32, usize)>,
    /// Page objects; the ones that are not taken are not there.
    pages: Vec<HashMap<u32, Option<usize>>>,
}

impl Copy<'_> {
    fn number(&mut self) -> usize {
        self.out.push(Vec::new());
        self.out.len()
    }

    fn put(&mut self, o: &Obj, f: usize, w: &mut Vec<u8>) {
        match o {
            Obj::Raw(r) => w.extend(r),
            Obj::Name(n) => {
                w.push(b'/');
                w.extend(n.chars().map(|c| c as u8));
            }
            Obj::Arr(a) => {
                w.push(b'[');
                for o in a {
                    self.put(o, f, w);
                    w.push(b' ');
                }
                w.push(b']');
            }
            Obj::Dict(d) | Obj::Stream(d, _) => {
                w.extend(b"<<");
                for (k, v) in d {
                    if matches!(o, Obj::Stream(..)) && k == "Length" {
                        continue;
                    }
                    self.put(&Obj::Name(k.clone()), f, w);
                    w.push(b' ');
                    self.put(v, f, w);
                    w.push(b'\n');
                }
                if let Obj::Stream(_, r) = o {
                    let data = &self.files[f].data[r.clone()];
                    w.extend(format!("/Length {}>>\nstream\n", data.len()).as_bytes());
                    w.extend(data);
                    w.extend(b"\nendstream");
                } else {
                    w.extend(b">>");
                }
            }
            Obj::Ref(n) => {
                let to = if let Some(p) = self.pages[f].get(n) {
                    *p
                } else if let Some(k) = self.new.get(&(f, *n)) {
                    Some(*k)
                } else {
                    let k = self.number();
                    self.new.insert((f, *n), k);
                    self.todo.push((f, *n, k));
                    Some(k)
                };
                w.extend(to.map_or("null".into(), |k| format!("{k} 0 R")).as_bytes());
            }
        }
    }

    fn rest(&mut self) {
        while let Some((f, n, k)) = self.todo.pop() {
            let mut w = Vec::new();
            match self.files[f].obj(n) {
                Some(o) => self.put(&o, f, &mut w),
                None => w.extend(b"null"),
            }
            self.out[k - 1] = w;
        }
    }
}

/// A new file of these pages; `over` has a page for each of them.
pub fn assemble(files: &[&Objects], pages: &[Put], over: Pdf) -> Option<Vec<u8>> {
    let lists: Vec<Vec<(u32, Dict)>> = files.iter().map(|f| f.pages()).collect::<Option<_>>()?;
    let mut c = Copy { files, out: Vec::new(), new: HashMap::new(), todo: Vec::new(), pages: lists.iter().map(|l| l.iter().map(|p| (p.0, None)).collect()).collect() };
    let (top, tree) = (c.number(), c.number());
    let numbers: Vec<usize> = pages.iter().map(|_| c.number()).collect();
    for (p, n) in pages.iter().zip(&numbers) {
        if let Some((f, i, _)) = p.from {
            c.pages[f].entry(lists[f].get(i)?.0).and_modify(|to| *to = to.or(Some(*n)));
        }
    }
    // The drawings over the pages share their fonts and pictures.
    let res = c.number();
    let first = c.out.len() + 1;
    let (drawn, dict, objs) = over.parts(first);
    c.out[res - 1] = dict.into_bytes();
    c.out.extend(objs);
    for ((p, n), (_, _, words)) in pages.iter().zip(&numbers).zip(drawn) {
        let (w, h) = p.size;
        let form = if p.over {
            let z = crate::pdfout::zlib(words.as_bytes());
            let k = c.number();
            c.out[k - 1] = [format!("<</Type /XObject /Subtype /Form /BBox [0 0 {w} {h}] /Resources {res} 0 R /Filter /FlateDecode /Length {}>>\nstream\n", z.len()).as_bytes(), &z, b"\nendstream"].concat();
            Some(k)
        } else {
            None
        };
        let stream = |c: &mut Copy, s: String| {
            let k = c.number();
            c.out[k - 1] = format!("<</Length {}>>\nstream\n{s}\nendstream", s.len()).into_bytes();
            k
        };
        let Some((f, i, turn)) = p.from else {
            let k = stream(&mut c, if form.is_some() { "/LeafyOver Do".into() } else { String::new() });
            c.out[n - 1] = format!("<</Type /Page /Parent {tree} 0 R /MediaBox [0 0 {w} {h}] /Contents {k} 0 R /Resources <<{}>>>>", form.map(|f| format!("/XObject <</LeafyOver {f} 0 R>>")).unwrap_or_default()).into_bytes();
            continue;
        };
        let file = files[f];
        let mut d = lists[f][i].1.clone();
        let ([l, b, r, t], own) = file.seen(&d);
        let turn = (own + turn).rem_euclid(360);
        d.retain(|e| !matches!(e.0.as_str(), "Parent" | "B" | "StructParents" | "Rotate"));
        if turn != 0 {
            d.push(("Rotate".into(), raw(turn)));
        }
        let mut contents = None;
        if let Some(k) = form {
            // From what is seen back to the page's own directions.
            let m = match turn {
                90 => [0.0, 1.0, -1.0, 0.0, r, b],
                180 => [-1.0, 0.0, 0.0, -1.0, r, t],
                270 => [0.0, -1.0, 1.0, 0.0, l, t],
                _ => [1.0, 0.0, 0.0, 1.0, l, b],
            };
            let (before, after) = (stream(&mut c, "q".into()), stream(&mut c, format!("Q q {} cm /LeafyOver Do Q", m.map(|v| v.to_string()).join(" "))));
            let all = match get(&d, "Contents") {
                Some(Obj::Arr(a)) => a.clone(),
                Some(o @ Obj::Ref(_)) => match file.real(o) { Some(Obj::Arr(a)) => a, _ => vec![o.clone()] },
                _ => Vec::new(),
            };
            let mut w = format!("[{before} 0 R ").into_bytes();
            for o in &all {
                c.put(o, f, &mut w);
                w.push(b' ');
            }
            w.extend(format!("{after} 0 R]").as_bytes());
            contents = Some(w);
            d.retain(|e| e.0 != "Contents");
            let whole = |o: Option<&Obj>| o.and_then(|o| file.real(o)).and_then(|o| o.dict().cloned()).unwrap_or_default();
            let mut res = whole(get(&d, "Resources"));
            let mut x = whole(get(&res, "XObject"));
            // (A number of the new file: written as it stands.)
            set(&mut x, "LeafyOver", raw(format!("{k} 0 R")));
            set(&mut res, "XObject", Obj::Dict(x));
            set(&mut d, "Resources", Obj::Dict(res));
        }
        set(&mut d, "Parent", raw(format!("{tree} 0 R")));
        if let Some(w) = contents {
            set(&mut d, "Contents", Obj::Raw(w));
        }
        let mut w = Vec::new();
        c.put(&Obj::Dict(d), f, &mut w);
        c.out[n - 1] = w;
    }
    // Chapters, links' names and forms of the first file.
    let mut w = format!("<</Type /Catalog /Pages {tree} 0 R\n").into_bytes();
    for (k, v) in files.first().and_then(|f| f.root()).unwrap_or_default() {
        if matches!(k.as_str(), "Outlines" | "Names" | "Dests" | "AcroForm" | "Lang" | "OCProperties") {
            w.extend(format!("/{k} ").as_bytes());
            c.put(&v, 0, &mut w);
            w.push(b'\n');
        }
    }
    w.extend(b">>");
    c.out[top - 1] = w;
    c.out[tree - 1] = format!("<</Type /Pages /Count {} /Kids [{}]>>", pages.len(), numbers.iter().map(|n| format!("{n} 0 R ")).collect::<String>()).into_bytes();
    c.rest();
    Some(crate::pdfout::file(&c.out, top))
}

// ---------------------------------------------------------------- showing

/// A word on a page: left, top, right, bottom in points.
pub type Word = (f32, f32, f32, f32, String);
type Job = (usize, u32, bool, Receiver<Option<Image>>);

/// An opened file. The file stays open, so that saving over it does not
/// pull the pages away.
pub struct Source {
    file: std::fs::File,
    /// Each page's size as it is seen.
    pub sizes: Vec<P>,
    words: RefCell<Vec<Vec<Word>>>,
    reading: RefCell<Option<Receiver<Vec<Vec<Word>>>>>,
    /// By page and whether it is a small one.
    shots: RefCell<HashMap<(usize, bool), (u32, Arc<Image>)>>,
    want: RefCell<Vec<(usize, u32, bool)>>,
    job: RefCell<Option<Job>>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "Source({})", self.sizes.len())
    }
}

fn shot(path: &str, n: usize, w: u32) -> Option<Image> {
    let page = (n + 1).to_string();
    let o = Command::new("pdftoppm").args(["-f", &page, "-l", &page, "-cropbox", "-scale-to-x", &w.to_string(), "-scale-to-y", "-1", path]).stderr(Stdio::null()).output().ok()?;
    // "P6 w h 255 " and the pixels.
    let mut l = Lexer { b: &o.stdout, i: 2 };
    let (w, h, _) = (l.int()?, l.int()?, l.int()?);
    let px = o.stdout.get(l.i + 1..l.i + 1 + w as usize * h as usize * 3)?;
    Some(Image { width: w, height: h, rgba: px.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect() })
}

fn read_words(html: &str) -> Vec<Vec<Word>> {
    let mut out = Vec::new();
    for l in html.lines().map(str::trim) {
        if l.starts_with("<page ") {
            out.push(Vec::new());
        } else if let (Some(w), Some(p)) = (l.strip_prefix("<word "), out.last_mut()) {
            let v = |k: &str| w.split(k).nth(1)?.split('"').next()?.parse::<f32>().ok();
            let text = w.split_once('>').and_then(|t| Some(t.1.rsplit_once("</word>")?.0)).unwrap_or("");
            if let (Some(a), Some(b), Some(c), Some(d)) = (v("xMin=\""), v("yMin=\""), v("xMax=\""), v("yMax=\"")) {
                p.push((a, b, c, d, text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&amp;", "&")));
            }
        }
    }
    out
}

impl Source {
    pub fn open(p: &Path) -> Option<Source> {
        let file = std::fs::File::open(p).ok()?;
        let path = format!("/proc/{}/fd/{}", std::process::id(), file.as_raw_fd());
        let o = Command::new("pdfinfo").args(["-f", "1", "-l", "-1", &path]).stderr(Stdio::null()).output().ok()?;
        let mut sizes: Vec<P> = Vec::new();
        for l in String::from_utf8_lossy(&o.stdout).lines() {
            // "Page    1 size:  595.28 x 841.89 pts (A4)", "Page    1 rot:   90"
            let Some((what, v)) = l.strip_prefix("Page ").and_then(|l| l.split_once(':')) else { continue };
            let mut v = v.split_whitespace();
            if what.ends_with(" size") {
                let n = |s: Option<&str>| s.and_then(|s| s.parse::<f32>().ok()).unwrap_or(600.0).clamp(1.0, 20_000.0);
                sizes.push((n(v.next()), n(v.nth(1))));
            } else if what.ends_with(" rot") && matches!(v.next(), Some("90" | "270")) {
                if let Some(s) = sizes.last_mut() {
                    *s = (s.1, s.0);
                }
            }
        }
        if sizes.is_empty() {
            return None;
        }
        let words = kit::background(move || {
            let o = Command::new("pdftotext").args(["-bbox", "-cropbox", &path, "-"]).stderr(Stdio::null()).output();
            o.map(|o| read_words(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
        });
        Some(Source { file, sizes, words: Default::default(), reading: RefCell::new(Some(words)), shots: Default::default(), want: Default::default(), job: Default::default() })
    }

    fn path(&self) -> String {
        format!("/proc/{}/fd/{}", std::process::id(), self.file.as_raw_fd())
    }

    pub fn objects(&self) -> Option<Objects> {
        let mut v = Vec::new();
        // (By its path: a handle of its own, from the start.)
        std::fs::File::open(self.path()).ok()?.read_to_end(&mut v).ok()?;
        Objects::read(v)
    }

    pub fn words<R>(&self, n: usize, f: impl FnOnce(&[Word]) -> R) -> R {
        f(self.words.borrow().get(n).map_or(&[], Vec::as_slice))
    }

    /// Page `n` about `w` pixels wide: the best there is for now, or with
    /// `wait` exactly that.
    pub fn shot(&self, n: usize, w: f32, small: bool, wait: bool) -> Option<Arc<Image>> {
        let w = (w.round() as u32).clamp(16, 6000);
        let have = self.shots.borrow().get(&(n, small)).cloned();
        if let Some((_, i)) = have.as_ref().filter(|h| h.0 == w || (small && h.0 > w)) {
            return Some(i.clone());
        }
        if wait {
            return shot(&self.path(), n, w).map(Arc::new);
        }
        let mut want = self.want.borrow_mut();
        want.retain(|k| (k.0, k.2) != (n, small));
        // The one asked for last is the one looked at.
        want.push((n, w, small));
        drop(want);
        have.or_else(|| self.shots.borrow().get(&(n, true)).cloned()).map(|h| h.1)
    }

    pub fn busy(&self) -> bool {
        self.job.borrow().is_some() || self.reading.borrow().is_some() || !self.want.borrow().is_empty()
    }

    /// Goes on with the work; says which pages have a new picture.
    pub fn poll(&self) -> Vec<(usize, bool)> {
        let got = self.reading.borrow().as_ref().and_then(|r| r.try_recv().ok());
        let mut out = Vec::new();
        if let Some(w) = got {
            *self.words.borrow_mut() = w;
            *self.reading.borrow_mut() = None;
        }
        let mut job = self.job.borrow_mut();
        if let Some((n, w, small, r)) = job.as_ref() {
            match r.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => return out,
                Ok(Some(i)) => {
                    let mut s = self.shots.borrow_mut();
                    s.insert((*n, *small), (*w, Arc::new(i)));
                    // Of the big ones only those next to it stay.
                    s.retain(|k, _| k.1 || k.0.abs_diff(*n) <= 1);
                    out.push((*n, *small));
                }
                _ => {}
            }
            *job = None;
        }
        let mut want = self.want.borrow_mut();
        if want.len() > 40 {
            want.drain(..20);
        }
        // Big ones first.
        let next = want.iter().rposition(|w| !w.2).or(want.len().checked_sub(1));
        if let Some((n, w, small)) = next.map(|i| want.remove(i)) {
            let path = self.path();
            *job = Some((n, w, small, kit::background(move || shot(&path, n, w))));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::Face;
    use leafy_core::Color;

    fn text(d: &[u8], f: &str) -> String {
        let p = std::env::temp_dir().join(format!("leafy-pdf-{}-{f}.pdf", std::process::id()));
        std::fs::write(&p, d).unwrap();
        let o = Command::new("pdftotext").args(["-layout", p.to_str().unwrap(), "-"]).output().unwrap();
        let _ = std::fs::remove_file(&p);
        assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn sample(words: &[&str]) -> Vec<u8> {
        let mut p = Pdf::default();
        for w in words {
            p.page(300.0, 200.0);
            p.text(20.0, 40.0, (Face::Sans, false, false), 12.0, Color::BLACK, w);
        }
        p.save()
    }

    #[test]
    fn objects_are_read() {
        let b = b"<</A 1/B[1 0 R (a\\)b) <0f>]/C<</D/E#20f>>/F true>>";
        let o = Lexer { b, i: 0 }.obj(0).unwrap();
        let d = o.dict().unwrap();
        assert_eq!(get(d, "A"), Some(&raw(1)));
        assert_eq!(get(d, "B"), Some(&Obj::Arr(vec![Obj::Ref(1), raw("(a\\)b)"), raw("<0f>")])));
        assert_eq!(get(get(d, "C").unwrap().dict().unwrap(), "D"), Some(&Obj::Name("E#20f".into())));
        // Rows with the "up" predictor.
        let z = crate::pdfout::zlib(&[2, 1, 2, 2, 1, 1]);
        let d = vec![("Filter".into(), Obj::Name("FlateDecode".into())), ("DecodeParms".into(), Obj::Dict(vec![("Predictor".into(), raw(12)), ("Columns".into(), raw(2))]))];
        assert_eq!(unpack(&d, &z), Some(vec![1, 2, 2, 3]));
    }

    #[test]
    fn pages_are_put_in_another_order_with_drawings_over_them() {
        if !kit::has("pdftotext") {
            return;
        }
        let (a, b) = (sample(&["raz", "dwa", "trzy"]), sample(&["obcy"]));
        // A lost table is found again.
        let mut broken = a.clone();
        let at = broken.windows(9).rposition(|w| w == b"startxref").unwrap();
        broken.truncate(at);
        assert_eq!(Objects::read(broken).unwrap().pages().unwrap().len(), 3);
        let (a, b) = (Objects::read(a).unwrap(), Objects::read(b).unwrap());
        let mut over = Pdf::default();
        for (w, h, s) in [(300.0, 200.0, ""), (200.0, 300.0, "podpis"), (300.0, 200.0, ""), (100.0, 100.0, "pusta")] {
            over.page(w, h);
            over.text(10.0, 90.0, (Face::Sans, true, false), 10.0, Color::BLACK, s);
        }
        let put = |from, size, over| Put { from, size, over };
        let new = assemble(&[&a, &b], &[put(Some((0, 2, 0)), (300.0, 200.0), false), put(Some((0, 0, 90)), (200.0, 300.0), true), put(Some((1, 0, 0)), (300.0, 200.0), false), put(None, (100.0, 100.0), true)], over).unwrap();
        let t = text(&new, "new");
        let pages: Vec<&str> = t.split('\u{c}').map(str::trim).collect();
        assert_eq!(pages[0], "trzy");
        assert!(pages[1].contains("raz") && pages[1].contains("podpis"), "{:?}", pages[1]);
        assert_eq!((pages[2], pages[3]), ("obcy", "pusta"));
        assert!(!t.contains("dwa"));
        // What we wrote can be read once more.
        let again = Objects::read(new).unwrap();
        let p = again.pages().unwrap();
        assert_eq!((p.len(), again.seen(&p[1].1).1), (4, 90));
    }
}
