//! Sheets: a spreadsheet for `.xlsx` and `.csv` (`cells.rs` does the
//! counting). Everything a hand does is here: selecting, typing, filling,
//! sorting, colours, and a quick chart of what is selected.

use crate::app::{sym, App, Cursor, Cx, Ev, Key, Ui, BTN_LEFT, BTN_RIGHT};
use crate::cells::{self, letters, place, At, Calc, Cell, Kind, Sheet, Style, Val, COLS, ROWS};
use crate::kit::{self, Browse, Browsed, Hits, Popup};
use crate::office;
use crate::textedit::{clipboard_get, clipboard_set, TextEdit};
use crate::ui::{self, glyph};
use leafy_core::i18n::{self, t, Lang};
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::{png::Image, Corners};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const ROW: f32 = 28.0;
const COL: f32 = 104.0;
const HEAD: f32 = 28.0;

mod g {
    pub const BOLD: char = '\u{e5be}';
    pub const ITALIC: char = '\u{e5c0}';
    pub const LEFT: char = '\u{e484}';
    pub const CENTER: char = '\u{e480}';
    pub const RIGHT: char = '\u{e486}';
    pub const CHART: char = '\u{e150}';
    pub const FUNCTION: char = '\u{ebe4}';
    pub const BUCKET: char = '\u{e392}';
    pub const LETTERS: char = '\u{e6ee}';
    pub const MONEY: char = '\u{e550}';
    pub const SAVE: char = '\u{e248}';
    pub const OPEN: char = '\u{e256}';
    pub const REDO: char = '\u{e08c}';
    pub const UNDO: char = '\u{e08a}';
    pub const UP: char = '\u{e066}';
    pub const DOWN: char = '\u{e05c}';
    pub const LESS: char = '\u{e062}';
    pub const MORE: char = '\u{e064}';
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Do {
    New,
    Open,
    Save,
    SaveAs,
    Undo,
    Redo,
    Bold,
    Italic,
    Align(u8),
    Kind(Kind),
    Digits(i8),
    Inks(bool),
    Ink(bool, Option<Color>),
    Chart,
    ChartKind(u8),
    Total(&'static str),
    Sort(bool),
    Insert(bool),
    Remove(bool),
    Copy,
    Cut,
    Paste,
    Clear,
    Tab(usize),
    AddTab,
    Rename,
    RemoveTab,
    Formula,
    Offer(&'static str),
    Corner,
}

enum Drag {
    /// Selecting; `true` writes the range into the formula being typed.
    Cells(bool),
    Fill,
    Rows,
    Cols,
    /// A column's edge: which, where it was taken, its width then.
    Edge(u32, f32, f32),
}

/// What Ctrl+C took, for formulas and looks (the clipboard has the words).
struct Taken {
    text: String,
    from: At,
    size: (u32, u32),
    cells: BTreeMap<At, Cell>,
}

struct Edit {
    at: At,
    line: TextEdit,
    /// In the field above rather than in the cell.
    above: bool,
    /// Where the reference put in by the pointer starts.
    refer: Option<usize>,
}

pub struct SheetWin {
    sheets: Vec<Sheet>,
    tab: usize,
    path: Option<PathBuf>,
    /// Where the selection starts, and its other corner.
    at: At,
    to: At,
    scroll: (f32, f32),
    vals: HashMap<(usize, At), Val>,
    edit: Option<Edit>,
    undo: Vec<(Vec<Sheet>, usize, At)>,
    redo: Vec<(Vec<Sheet>, usize, At)>,
    dirty: bool,
    hits: Hits<Do>,
    grid: Rect,
    drag: Option<Drag>,
    fill: At,
    popup: Option<Popup<Do>>,
    browse: Option<(Browse, bool)>,
    name: Option<TextEdit>,
    chart: Option<u8>,
    pic: Option<(String, Arc<Image>)>,
    taken: Option<Taken>,
    clicked: Option<(At, Instant)>,
    status: Option<(String, Instant)>,
    polish: bool,
    comma: bool,
    money: &'static str,
    scale: f32,
    bar: Rect,
}

fn unsaved() -> PathBuf {
    leafy_core::paths::data_dir().join("sheet-unsaved.xlsx")
}

impl SheetWin {
    pub fn new(file: Option<PathBuf>) -> SheetWin {
        let lang = i18n::current();
        let mut w = SheetWin {
            sheets: vec![Sheet::new(&format!("{} 1", t("Sheet")))],
            tab: 0,
            path: None,
            at: (0, 0),
            to: (0, 0),
            scroll: (0.0, 0.0),
            vals: HashMap::new(),
            edit: None,
            undo: Vec::new(),
            redo: Vec::new(),
            dirty: false,
            hits: Hits::new(),
            grid: Rect::default(),
            drag: None,
            fill: (0, 0),
            popup: None,
            browse: None,
            name: None,
            chart: None,
            pic: None,
            taken: None,
            clicked: None,
            status: None,
            polish: lang == Lang::Pl,
            comma: lang != Lang::En,
            money: match lang {
                Lang::Pl => "zł",
                Lang::En => "$",
                Lang::Cs => "Kč",
                Lang::Uk => "₴",
                Lang::Ru => "₽",
                _ => "€",
            },
            scale: 1.0,
            bar: Rect::default(),
        };
        match file {
            Some(f) => w.open(&f),
            None if !cfg!(test) => {
                if let Some(s) = std::fs::read(unsaved()).ok().and_then(|z| cells::open_xlsx(&z)) {
                    w.sheets = s;
                    w.dirty = true;
                    w.say(t("Restored unsaved changes").into());
                }
            }
            None => {}
        }
        w.count();
        w
    }

    fn say(&mut self, s: String) {
        self.status = Some((s, Instant::now()));
    }

    fn open(&mut self, p: &Path) {
        let csv = p.extension().is_some_and(|e| ["csv", "tsv", "txt"].iter().any(|x| e.eq_ignore_ascii_case(x)));
        let read = std::fs::read(p).ok();
        let new = !p.exists();
        let sheets = read.and_then(|b| {
            if csv {
                let mut s = cells::read_csv(&String::from_utf8_lossy(&b));
                s.name = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                Some(vec![s])
            } else {
                cells::open_xlsx(&b)
            }
        });
        if let Some(s) = sheets.or(new.then(|| vec![Sheet::new(&format!("{} 1", t("Sheet")))])) {
            (self.sheets, self.tab, self.path, self.dirty) = (s, 0, Some(p.to_path_buf()), false);
            (self.at, self.to, self.scroll) = ((0, 0), (0, 0), (0.0, 0.0));
            self.undo.clear();
            self.redo.clear();
            self.edit = None;
            self.count();
        } else {
            self.say(format!("{}: {}", t("Cannot open"), p.display()));
        }
    }

    fn save(&mut self, p: PathBuf) {
        let csv = p.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv"));
        let p = if csv || p.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsx")) { p } else { p.with_extension("xlsx") };
        let done = if csv {
            let sep = if self.comma { ';' } else { ',' };
            leafy_core::fsio::save(&p, cells::write_csv(&self.sheets, self.tab, (0, 0), self.sheets[self.tab].end(), sep, self.comma, self.money).as_bytes())
        } else {
            cells::save_xlsx(&self.sheets, &p, self.money)
        };
        match done {
            Ok(()) => {
                self.say(t("Saved").into());
                self.path = Some(p);
                self.dirty = false;
                let _ = std::fs::remove_file(unsaved());
            }
            Err(e) => self.say(format!("{}: {e}", t("Not saved"))),
        }
    }

    fn sheet(&mut self) -> &mut Sheet {
        &mut self.sheets[self.tab]
    }

    /// Selected: top left and bottom right.
    fn area(&self) -> (At, At) {
        ((self.at.0.min(self.to.0), self.at.1.min(self.to.1)), (self.at.0.max(self.to.0), self.at.1.max(self.to.1)))
    }

    /// The selection, not further than there is anything.
    fn used(&self) -> (At, At) {
        let ((r0, c0), (r1, c1)) = self.area();
        let e = self.sheets[self.tab].end();
        ((r0, c0), (r1.min(e.0.max(r0)), c1.min(e.1.max(c0))))
    }

    fn mark(&mut self) {
        self.undo.push((self.sheets.clone(), self.tab, self.at));
        // Big books keep fewer steps.
        let size: usize = self.sheets.iter().map(|s| s.cells.len()).sum();
        let most = (1_500_000 / size.max(1)).clamp(4, 100);
        if self.undo.len() > most {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    fn back(&mut self, redo: bool) {
        let from = if redo { &mut self.redo } else { &mut self.undo };
        let Some((s, tab, at)) = from.pop() else { return };
        let old = (std::mem::replace(&mut self.sheets, s), self.tab, self.at);
        if redo { &mut self.undo } else { &mut self.redo }.push(old);
        (self.tab, self.at, self.to, self.dirty) = (tab, at, at, true);
        self.count();
    }

    fn count(&mut self) {
        self.vals = Calc::all(&self.sheets);
    }

    fn value(&self, at: At) -> Val {
        if let Some(v) = self.vals.get(&(self.tab, at)) {
            return v.clone();
        }
        self.sheets[self.tab].cells.get(&at).map_or(Val::Empty, |c| cells::typed(&c.input).0)
    }

    fn shown_at(&self, at: At) -> String {
        let style = self.sheets[self.tab].cells.get(&at).map(|c| c.style).unwrap_or_default();
        cells::shown(&self.value(at), &style, self.comma, self.money)
    }

    /// What to type to have this cell.
    fn typed_at(&self, at: At) -> String {
        let Some(c) = self.sheets[self.tab].cells.get(&at) else { return String::new() };
        if c.input.starts_with('=') {
            return cells::displayed(&c.input, self.polish, self.comma);
        }
        match (cells::typed(&c.input).0, c.style.kind) {
            (Val::Num(_), Kind::Date) => self.shown_at(at),
            (Val::Num(v), Kind::Percent) => cells::shown(&Val::Num(v * 100.0), &Style::default(), self.comma, "") + "%",
            (Val::Num(v), _) => cells::shown(&Val::Num(v), &Style::default(), self.comma, ""),
            _ => c.input.clone(),
        }
    }

    fn put(&mut self, at: At, typed: &str) {
        let comma = self.comma;
        let typed = typed.trim_end_matches('\n');
        let input = if comma || typed.starts_with('=') { cells::stored(typed, comma) } else { cells::no_commas(typed) };
        let (v, kind) = if input.starts_with('=') { (Val::Empty, Kind::Auto) } else { cells::typed(&input) };
        let look = cells::like(&self.sheets[self.tab], &input);
        let cell = self.sheet().cells.entry(at).or_default();
        if let Some(l) = look.filter(|_| cell.style.kind == Kind::Auto) {
            (cell.style.kind, cell.style.digits) = (l.kind, l.digits);
        }
        // Kept plainly: files and formulas know points only.
        cell.input = match v {
            Val::Num(n) if !input.starts_with('\'') => format!("{n}"),
            _ => input,
        };
        if kind != Kind::Auto && cell.style.kind == Kind::Auto {
            cell.style.kind = kind;
            cell.style.digits = if kind == Kind::Money { 2 } else { 0 };
        }
        if cell.input.is_empty() && cell.style == Style::default() {
            self.sheet().cells.remove(&at);
        }
    }

    fn begin(&mut self, start: Option<&str>, above: bool) {
        let at = self.at;
        let line = TextEdit::new(&start.map_or_else(|| self.typed_at(at), str::to_string), false);
        self.edit = Some(Edit { at, line, above, refer: None });
        self.reveal();
    }

    /// Ends typing; `keep`: what was typed counts.
    fn finish(&mut self, keep: bool) {
        if let Some(e) = self.edit.take().filter(|_| keep) {
            if e.line.text != self.typed_at(e.at) {
                self.mark();
                self.put(e.at, &e.line.text);
                self.count();
            }
        }
        if let Some(n) = self.name.take().filter(|n| keep && !n.text.trim().is_empty()) {
            let new: String = n.text.trim().chars().filter(|c| !"[]:*?/\\'!".contains(*c)).take(31).collect();
            if !new.is_empty() && !self.sheets.iter().any(|s| s.name.eq_ignore_ascii_case(&new)) {
                self.mark();
                self.sheet().name = new;
                self.count();
            }
        }
    }

    fn width(&self, c: u32) -> f32 {
        self.sheets[self.tab].widths.get(&c).copied().unwrap_or(COL)
    }

    /// Where a cell is in the window.
    fn rect(&self, (r, c): At) -> Rect {
        let s = self.scale;
        let mut x: f32 = c as f32 * COL;
        for (_, w) in self.sheets[self.tab].widths.range(..c) {
            x += w - COL;
        }
        Rect::new(self.grid.x + (x - self.scroll.0) * s, self.grid.y + (r as f32 * ROW - self.scroll.1) * s, self.width(c) * s, ROW * s)
    }

    fn cell_at(&self, x: f32, y: f32) -> At {
        let s = self.scale;
        let r = ((y.max(self.grid.y) - self.grid.y) / s + self.scroll.1) / ROW;
        let mut left = (x.max(self.grid.x) - self.grid.x) / s + self.scroll.0;
        let mut c = 0;
        while c + 1 < COLS && left >= self.width(c) {
            left -= self.width(c);
            c += 1;
        }
        ((r.max(0.0) as u32).min(ROWS - 1), c)
    }

    fn reveal(&mut self) {
        let (r, s) = (self.rect(self.to), self.scale);
        if self.grid.w <= 0.0 {
            return;
        }
        if r.right() > self.grid.right() {
            self.scroll.0 += (r.right() - self.grid.right()) / s;
        }
        if r.x < self.grid.x {
            self.scroll.0 = (self.scroll.0 - (self.grid.x - r.x) / s).max(0.0);
        }
        if r.bottom() > self.grid.bottom() {
            self.scroll.1 += (r.bottom() - self.grid.bottom()) / s;
        }
        if r.y < self.grid.y {
            self.scroll.1 = (self.scroll.1 - (self.grid.y - r.y) / s).max(0.0);
        }
    }

    fn select(&mut self, at: At, more: bool) {
        self.to = (at.0.min(ROWS - 1), at.1.min(COLS - 1));
        if !more {
            self.at = self.to;
        }
        self.reveal();
    }

    /// One step, or with `jump` to the end of what is filled there.
    fn go(&mut self, dr: i64, dc: i64, more: bool, jump: bool) {
        let from = if more { self.to } else { self.at };
        let step = |(r, c): At| -> At { ((r as i64 + dr).clamp(0, ROWS as i64 - 1) as u32, (c as i64 + dc).clamp(0, COLS as i64 - 1) as u32) };
        let mut to = step(from);
        if jump {
            let full = |a: At| self.sheets[self.tab].cells.get(&a).is_some_and(|c| !c.input.is_empty());
            let end = self.sheets[self.tab].end();
            let run = full(from) && full(to);
            while step(to) != to && (if run { full(step(to)) } else { !full(to) }) {
                to = step(to);
                if (dr > 0 && to.0 > end.0) || (dc > 0 && to.1 > end.1) {
                    to = if dr > 0 { (end.0.max(from.0), to.1) } else { (to.0, end.1.max(from.1)) };
                    break;
                }
            }
        }
        self.select(to, more);
    }

    fn style(&mut self, f: impl Fn(&mut Style)) {
        self.mark();
        let (a, b) = self.area();
        // Whole rows and columns: only what is there, or it would be endless.
        let many = (b.0 - a.0 + 1) as u64 * (b.1 - a.1 + 1) as u64 > 20_000;
        let (a, b) = if many { self.used() } else { (a, b) };
        for r in a.0..=b.0 {
            for c in a.1..=b.1 {
                f(&mut self.sheet().cells.entry((r, c)).or_default().style);
            }
        }
        self.sheet().cells.retain(|_, c| *c != Cell::default());
    }

    fn copy(&mut self) {
        let (a, b) = self.used();
        let text = cells::write_csv(&self.sheets, self.tab, a, b, '\t', self.comma, self.money).trim_end_matches('\n').to_string();
        let cells = self.sheets[self.tab].cells.range((a.0, 0)..=(b.0, u32::MAX)).filter(|(at, _)| (a.1..=b.1).contains(&at.1)).map(|(at, c)| (*at, c.clone())).collect();
        if !cfg!(test) {
            clipboard_set(&text);
        }
        self.taken = Some(Taken { text, from: a, size: (b.0 - a.0 + 1, b.1 - a.1 + 1), cells });
    }

    fn paste(&mut self, text: Option<String>) {
        let (a, b) = self.area();
        // Ours, unless something else was copied since.
        let ours = self.taken.take().filter(|k| text.as_ref().is_none_or(|t| t.trim_end_matches('\n').replace('\r', "") == k.text));
        self.mark();
        if let Some(k) = ours {
            // One cell fills all that is selected.
            let spots: Vec<At> = if k.size == (1, 1) && (b.0 - a.0 + 1) as u64 * ((b.1 - a.1 + 1) as u64) < 100_000 { (a.0..=b.0).flat_map(|r| (a.1..=b.1).map(move |c| (r, c))).collect() } else { vec![a] };
            for to in &spots {
                for r in 0..k.size.0 {
                    for c in 0..k.size.1 {
                        self.set_moved(k.cells.get(&(k.from.0 + r, k.from.1 + c)).cloned(), (k.from.0 + r, k.from.1 + c), (to.0 + r, to.1 + c));
                    }
                }
            }
            if spots.len() == 1 {
                self.to = (a.0 + k.size.0 - 1, a.1 + k.size.1 - 1);
                self.at = a;
            }
            self.taken = Some(k);
        } else if let Some(text) = text {
            let tabs = text.contains('\t');
            for (r, line) in text.trim_end_matches('\n').split('\n').enumerate() {
                let parts: Vec<&str> = if tabs { line.split('\t').collect() } else { vec![line] };
                for (c, p) in parts.iter().enumerate() {
                    let at = (a.0 + r as u32, a.1 + c as u32);
                    if at.0 < ROWS && at.1 < COLS {
                        self.put(at, p.trim_end_matches('\r'));
                    }
                }
            }
        }
        self.count();
    }

    fn set_moved(&mut self, cell: Option<Cell>, from: At, to: At) {
        if to.0 >= ROWS || to.1 >= COLS {
            return;
        }
        match cell {
            Some(mut c) => {
                c.input = cells::moved(&c.input, (to.0 as i64 - from.0 as i64, to.1 as i64 - from.1 as i64));
                self.sheet().cells.insert(to, c);
            }
            None => {
                self.sheet().cells.remove(&to);
            }
        }
    }

    /// The selection continued up to `self.fill` (down or to the right).
    fn fill_on(&mut self) {
        let (a, b) = self.area();
        let to = self.fill;
        if to == b {
            return;
        }
        self.mark();
        let down = to.0 > b.0;
        let (n, lines) = if down { (b.0 - a.0 + 1, a.1..=b.1) } else { (b.1 - a.1 + 1, a.0..=b.0) };
        for line in lines {
            let cell = |i: u32| if down { (a.0 + i, line) } else { (line, a.1 + i) };
            let nums: Vec<Option<f64>> = (0..n).map(|i| self.sheets[self.tab].cells.get(&cell(i)).filter(|c| !c.input.starts_with('=')).and_then(|c| if let Val::Num(v) = cells::typed(&c.input).0 { Some(v) } else { None })).collect();
            let date = self.sheets[self.tab].cells.get(&cell(0)).is_some_and(|c| c.style.kind == Kind::Date);
            // 1, 2 goes on with 3; a single date with the next day.
            let step = match nums[..] {
                [Some(x), Some(y), ..] if nums.iter().all(Option::is_some) && nums.windows(2).all(|w| (w[1].unwrap_or(0.0) - w[0].unwrap_or(0.0) - (y - x)).abs() < 1e-9) => Some(y - x),
                [Some(_)] if date => Some(1.0),
                _ => None,
            };
            let end = if down { to.0 - a.0 } else { to.1 - a.1 };
            for i in n..=end {
                let from = cell(i % n);
                let mut c = self.sheets[self.tab].cells.get(&from).cloned();
                if let (Some(c), Some(d), Some(v)) = (c.as_mut(), step, nums[0]) {
                    // (Ten steps of 0.1 are 1, not 0.9999999999999999.)
                    c.input = format!("{}", ((v + d * i as f64) * 1e10).round() / 1e10);
                }
                self.set_moved(c, from, cell(i));
            }
        }
        (self.at, self.to) = (a, (to.0.max(b.0), to.1.max(b.1)));
        self.count();
    }

    fn insert(&mut self, rows: bool, remove: bool) {
        let (a, b) = self.area();
        let (at, n) = if rows { (a.0, b.0 - a.0 + 1) } else { (a.1, b.1 - a.1 + 1) };
        self.mark();
        let tab = self.tab;
        let name = self.sheets[tab].name.clone();
        let by = if remove { -(n as i64) } else { n as i64 };
        for (i, s) in self.sheets.iter_mut().enumerate() {
            for c in s.cells.values_mut() {
                c.input = cells::shifted(&c.input, i == tab, &name, rows, at, by);
            }
        }
        let shift = |v: u32| if v < at { Some(v) } else if remove && v < at + n { None } else { Some((v as i64 + by) as u32) };
        let s = &mut self.sheets[tab];
        s.cells = std::mem::take(&mut s.cells)
            .into_iter()
            .filter_map(|((r, c), cell)| Some((if rows { (shift(r)?, c) } else { (r, shift(c)?) }, cell)))
            .filter(|((r, c), _)| *r < ROWS && *c < COLS)
            .collect();
        if !rows {
            s.widths = std::mem::take(&mut s.widths).into_iter().filter_map(|(c, w)| Some((shift(c)?, w))).collect();
        }
        self.to = self.at;
        self.count();
    }

    fn sort(&mut self, up: bool) {
        let by = self.at.1;
        let (a, mut b) = self.used();
        if a == b || a.0 == b.0 {
            return self.say(t("Select the rows to sort first").into());
        }
        // Headings over numbers stay on top.
        let mut a = a;
        let number = |v: Val| matches!(v, Val::Num(_));
        if (a.1..=b.1).any(|c| number(self.value((a.0 + 1, c)))) && (a.1..=b.1).all(|c| !number(self.value((a.0, c)))) {
            a.0 += 1;
        }
        b.0 = b.0.max(a.0);
        let mut rows: Vec<(Val, u32)> = (a.0..=b.0).map(|r| (self.value((r, by)), r)).collect();
        rows.sort_by(|x, y| {
            // Empty ones last, both ways.
            match (&x.0, &y.0) {
                (Val::Empty, Val::Empty) => std::cmp::Ordering::Equal,
                (Val::Empty, _) => std::cmp::Ordering::Greater,
                (_, Val::Empty) => std::cmp::Ordering::Less,
                (p, q) if up => cells::compare(p, q),
                (p, q) => cells::compare(q, p),
            }
        });
        self.mark();
        let old = self.sheets[self.tab].cells.clone();
        for (i, (_, from)) in rows.iter().enumerate() {
            for c in a.1..=b.1 {
                self.set_moved(old.get(&(*from, c)).cloned(), (*from, c), (a.0 + i as u32, c));
            }
        }
        self.count();
    }

    /// `=SUM(…)` under or beside the numbers.
    fn total(&mut self, f: &str) {
        let (a, b) = self.used();
        let number = |s: &Self, at| matches!(s.value(at), Val::Num(_));
        self.mark();
        if a != b {
            // Under every column of the selection.
            for c in a.1..=b.1 {
                if (a.0..=b.0).any(|r| number(self, (r, c))) {
                    self.put_formula((b.0 + 1, c), format!("={f}({}:{})", place((a.0, c)), place((b.0, c))));
                }
            }
            self.at = (b.0 + 1, a.1);
            self.to = (b.0 + 1, b.1);
        } else {
            let (r, c) = a;
            let mut top = r;
            while top > 0 && number(self, (top - 1, c)) {
                top -= 1;
            }
            let mut left = c;
            while top == r && left > 0 && number(self, (r, left - 1)) {
                left -= 1;
            }
            let range = if top < r { format!("{}:{}", place((top, c)), place((r - 1, c))) } else if left < c { format!("{}:{}", place((r, left)), place((r, c - 1))) } else { String::new() };
            if range.is_empty() {
                self.undo.pop();
                self.begin(Some(&cells::displayed(&format!("={f}("), self.polish, self.comma)), false);
                return;
            }
            self.put_formula(a, format!("={f}({range})"));
        }
        self.count();
        self.reveal();
    }

    fn put_formula(&mut self, at: At, f: String) {
        let style = self.sheets[self.tab].cells.get(&(at.0.saturating_sub(1), at.1)).map(|c| c.style).unwrap_or_default();
        let c = self.sheet().cells.entry(at).or_default();
        c.input = f;
        if c.style.kind == Kind::Auto {
            (c.style.kind, c.style.digits) = (style.kind, style.digits);
        }
    }

    fn act(&mut self, d: Do) {
        if !matches!(d, Do::Offer(_) | Do::Formula) {
            self.finish(true);
        }
        let now = self.sheets[self.tab].cells.get(&self.at).map(|c| c.style).unwrap_or_default();
        match d {
            Do::New => {
                if self.dirty {
                    self.mark();
                }
                let undo = std::mem::take(&mut self.undo);
                *self = SheetWin { undo, ..SheetWin::blank(self) };
            }
            Do::Open => self.browse = Some((Browse::open("Open a spreadsheet", &self.folder(), vec!["xlsx", "csv", "tsv"]), false)),
            Do::Save => match self.path.clone() {
                Some(p) => self.save(p),
                None => self.act(Do::SaveAs),
            },
            Do::SaveAs => {
                let name = self.path.as_ref().and_then(|p| p.file_name()).map_or_else(|| format!("{}.xlsx", t("Spreadsheet")), |n| n.to_string_lossy().into_owned());
                self.browse = Some((Browse::save("Save as", &self.folder(), &name), true));
            }
            Do::Undo => self.back(false),
            Do::Redo => self.back(true),
            Do::Bold => self.style(|s| s.bold = !now.bold),
            Do::Italic => self.style(|s| s.italic = !now.italic),
            Do::Align(a) => self.style(|s| s.align = if now.align == a { 0 } else { a }),
            Do::Kind(k) => {
                let k = if now.kind == k { Kind::Auto } else { k };
                self.style(|s| (s.kind, s.digits) = (k, if k == Kind::Money { 2 } else { 0 }));
            }
            Do::Digits(d) => self.style(|s| {
                if s.kind == Kind::Auto {
                    s.kind = Kind::Number;
                }
                s.digits = (s.digits as i8 + d).clamp(0, 8) as u8;
            }),
            Do::Ink(fill, c) => self.style(|s| if fill { s.fill = c } else { s.ink = c }),
            Do::Inks(_) | Do::Corner => {}
            Do::Chart => self.chart = if self.chart.is_some() { None } else { Some(0) },
            Do::ChartKind(k) => self.chart = Some(k),
            Do::Total(f) => self.total(f),
            Do::Sort(up) => self.sort(up),
            Do::Insert(rows) => self.insert(rows, false),
            Do::Remove(rows) => self.insert(rows, true),
            Do::Copy => self.copy(),
            Do::Cut => {
                self.copy();
                self.act(Do::Clear);
            }
            Do::Paste => self.paste(clipboard_get()),
            Do::Clear => {
                self.mark();
                let (a, b) = self.area();
                self.sheet().cells.retain(|at, c| {
                    if (a.0..=b.0).contains(&at.0) && (a.1..=b.1).contains(&at.1) {
                        c.input.clear();
                    }
                    *c != Cell::default()
                });
                self.count();
            }
            Do::Tab(i) => {
                (self.tab, self.at, self.to, self.scroll) = (i, (0, 0), (0, 0), (0.0, 0.0));
            }
            Do::AddTab => {
                self.mark();
                let n = (1..).find(|n| !self.sheets.iter().any(|s| s.name == format!("{} {n}", t("Sheet")))).unwrap_or(1);
                self.sheets.push(Sheet::new(&format!("{} {n}", t("Sheet"))));
                self.act(Do::Tab(self.sheets.len() - 1));
            }
            Do::Rename => {
                let mut e = TextEdit::new(&self.sheets[self.tab].name, false);
                e.select_all();
                self.name = Some(e);
            }
            Do::RemoveTab if self.sheets.len() > 1 => {
                self.mark();
                self.sheets.remove(self.tab);
                self.count();
                self.act(Do::Tab(self.tab.saturating_sub(1)));
            }
            Do::RemoveTab => {}
            Do::Formula => match self.edit.as_mut() {
                Some(e) => e.above = true,
                None => self.begin(None, true),
            },
            Do::Offer(n) => {
                if let Some(e) = self.edit.as_mut() {
                    let from = word_start(&e.line.text[..e.line.selection().1]);
                    let to = e.line.selection().1;
                    e.line.select_range(from, to);
                    e.line.insert(&format!("{n}("));
                }
            }
        }
    }

    fn blank(old: &SheetWin) -> SheetWin {
        let mut w = SheetWin::new(Some(PathBuf::from("/nonexistent/new.xlsx")));
        (w.path, w.scale, w.grid) = (None, old.scale, old.grid);
        w
    }

    fn folder(&self) -> PathBuf {
        self.path.as_ref().and_then(|p| p.parent()).map_or_else(|| leafy_core::paths::user_dir("DOCUMENTS", "Documents"), Path::to_path_buf)
    }

    /// Functions that begin like the word being typed.
    fn offers(&self) -> Vec<&'static str> {
        let Some(e) = self.edit.as_ref().filter(|e| e.line.text.starts_with('=')) else { return Vec::new() };
        let before = &e.line.text[..e.line.selection().1];
        let w = &before[word_start(before)..];
        if w.is_empty() || !w.chars().all(|c| c.is_alphabetic() || c == '.') { Vec::new() } else { cells::functions(w, self.polish) }
    }

    /// Is a cell clicked now to go into the formula?
    fn wants_cell(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| {
            let before = e.line.text[..e.line.selection().1].trim_end();
            before.starts_with('=') && (e.refer.is_some() || before.ends_with(['=', '+', '-', '*', '/', '(', ';', ',', ':', '<', '>', '&', '^']))
        })
    }

    fn refer(&mut self) {
        let (a, b) = self.area();
        let text = if a == b { place(a) } else { format!("{}:{}", place(a), place(b)) };
        if let Some(e) = self.edit.as_mut() {
            let end = e.line.selection().1;
            let from = *e.refer.get_or_insert(end);
            e.line.select_range(from.min(end), end);
            e.line.insert(&text);
        }
    }

    fn menu(&mut self, x: f32, y: f32) {
        let mut rows = vec![(glyph::SCISSORS, "Cut", Do::Cut), (glyph::COPY, "Copy", Do::Copy), (glyph::CLIPBOARD, "Paste", Do::Paste), (glyph::BACKSPACE, "Clear", Do::Clear)];
        rows.extend([(glyph::PLUS, "Insert rows", Do::Insert(true)), (glyph::PLUS, "Insert columns", Do::Insert(false)), (glyph::TRASH, "Remove rows", Do::Remove(true)), (glyph::TRASH, "Remove columns", Do::Remove(false))]);
        rows.extend([(g::UP, "Sort ascending", Do::Sort(true)), (g::DOWN, "Sort descending", Do::Sort(false))]);
        self.popup = Some(Popup::new(x, y, rows));
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        cx.redraw();
        if let Some(n) = self.name.as_mut() {
            match k.sym {
                sym::RETURN | sym::KP_ENTER => self.finish(true),
                sym::ESCAPE => self.name = None,
                _ => {
                    n.key(cx.text, k);
                }
            }
            return;
        }
        if self.edit.is_some() {
            let step = match k.sym {
                sym::ESCAPE => return self.finish(false),
                sym::RETURN | sym::KP_ENTER => Some(if k.shift { (-1, 0) } else { (1, 0) }),
                sym::TAB => {
                    if let Some(n) = self.offers().first() {
                        return self.act(Do::Offer(n));
                    }
                    Some(if k.shift { (0, -1) } else { (0, 1) })
                }
                // (In the cell, over an existing text, arrows move in it.)
                sym::UP => Some((-1, 0)),
                sym::DOWN => Some((1, 0)),
                _ => None,
            };
            if let Some((dr, dc)) = step {
                let at = self.edit.as_ref().map_or(self.at, |e| e.at);
                self.finish(true);
                (self.at, self.to) = (at, at);
                return self.go(dr, dc, false, false);
            }
            if let Some(e) = self.edit.as_mut() {
                e.refer = None;
                e.line.key(cx.text, k);
            }
            return;
        }
        let page = (self.grid.h / self.scale / ROW) as i64 - 1;
        match k.sym {
            sym::LEFT => self.go(0, -1, k.shift, k.ctrl),
            sym::RIGHT => self.go(0, 1, k.shift, k.ctrl),
            sym::UP => self.go(-1, 0, k.shift, k.ctrl),
            sym::DOWN => self.go(1, 0, k.shift, k.ctrl),
            sym::PAGE_UP => self.go(-page, 0, k.shift, false),
            sym::PAGE_DOWN => self.go(page, 0, k.shift, false),
            sym::HOME => self.select(if k.ctrl { (0, 0) } else { (self.to.0, 0) }, k.shift),
            sym::END => {
                let e = self.sheets[self.tab].end();
                self.select(if k.ctrl { e } else { (self.to.0, e.1) }, k.shift);
            }
            sym::RETURN | sym::KP_ENTER => self.go(if k.shift { -1 } else { 1 }, 0, false, false),
            sym::TAB => self.go(0, if k.shift { -1 } else { 1 }, false, false),
            sym::DELETE | sym::BACKSPACE => self.act(Do::Clear),
            sym::F2 => self.begin(None, false),
            sym::ESCAPE => self.to = self.at,
            c if k.ctrl => match char::from_u32(c).map(|c| c.to_ascii_lowercase()) {
                Some('c') => self.act(Do::Copy),
                Some('x') => self.act(Do::Cut),
                Some('v') => self.act(Do::Paste),
                Some('z') if k.shift => self.act(Do::Redo),
                Some('z') => self.act(Do::Undo),
                Some('y') => self.act(Do::Redo),
                Some('b') => self.act(Do::Bold),
                Some('i') => self.act(Do::Italic),
                Some('s') if k.shift => self.act(Do::SaveAs),
                Some('s') => self.act(Do::Save),
                Some('o') => self.act(Do::Open),
                Some('n') => self.act(Do::New),
                Some('a') => {
                    self.at = (0, 0);
                    self.to = self.sheets[self.tab].end();
                }
                _ => {}
            },
            _ if !k.text.is_empty() && !k.alt && !k.text.chars().any(char::is_control) => self.begin(Some(&k.text), false),
            _ => {}
        }
    }

    fn paint_tools(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let st = self.sheets[self.tab].cells.get(&self.at).map(|c| c.style).unwrap_or_default();
        let (h, y) = (36.0 * s, area.y + 10.0 * s);
        let mut x = area.x + 14.0 * s;
        let groups: [&[(char, &str, bool, bool, Do)]; 5] = [
            &[(glyph::FILE, "New", false, true, Do::New), (g::OPEN, "Open", false, true, Do::Open), (g::SAVE, "Save", false, true, Do::Save), (g::UNDO, "Undo", false, !self.undo.is_empty(), Do::Undo), (g::REDO, "Redo", false, !self.redo.is_empty(), Do::Redo)],
            &[(g::BOLD, "Bold", st.bold, true, Do::Bold), (g::ITALIC, "Italic", st.italic, true, Do::Italic), (g::LETTERS, "Text colour", st.ink.is_some(), true, Do::Inks(false)), (g::BUCKET, "Fill colour", st.fill.is_some(), true, Do::Inks(true))],
            &[(g::LEFT, "Left", st.align == 1, true, Do::Align(1)), (g::CENTER, "Centre", st.align == 2, true, Do::Align(2)), (g::RIGHT, "Right", st.align == 3, true, Do::Align(3))],
            &[(g::MONEY, "Money", st.kind == Kind::Money, true, Do::Kind(Kind::Money)), (glyph::PERCENT, "Percent", st.kind == Kind::Percent, true, Do::Kind(Kind::Percent)), (g::LESS, "Fewer decimals", false, true, Do::Digits(-1)), (g::MORE, "More decimals", false, true, Do::Digits(1))],
            &[(g::FUNCTION, "Sum", false, true, Do::Total("SUM")), (g::UP, "Sort ascending", false, true, Do::Sort(true)), (g::DOWN, "Sort descending", false, true, Do::Sort(false)), (g::CHART, "Chart", self.chart.is_some(), true, Do::Chart)],
        ];
        for (i, list) in groups.iter().enumerate() {
            let w = ui::tools_w(ui, h, list.len());
            if x + w > area.right() - 10.0 * s {
                break;
            }
            let tools: Vec<ui::Tool> = list.iter().map(|b| (b.0, t(b.1), b.2, b.3)).collect();
            for (r, b) in ui::tools(ui, &format!("sheet:{i}"), x, y, h, &tools).into_iter().zip(*list) {
                self.hits.add(r, b.4);
            }
            x += w + 10.0 * s;
        }
    }

    /// A drawn part of the chart, made again only when it changes.
    fn pic(&mut self, key: String, make: impl FnOnce() -> Image) -> Arc<Image> {
        match &self.pic {
            Some((k, p)) if *k == key => p.clone(),
            _ => {
                let p = Arc::new(make());
                self.pic = Some((key, p.clone()));
                p
            }
        }
    }

    fn paint_chart(&mut self, ui: &mut Ui, r: Rect, kind: u8) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(ui.theme.r(22.0) * s), ui.theme.card());
        let names = [t("Bars"), t("Line"), t("Pie")];
        let mut x = r.x + 14.0 * s;
        for (i, n) in names.iter().enumerate() {
            let b = kit::chip(ui, &format!("sheet:chart{i}"), x, r.y + 12.0 * s, n, kind == i as u8);
            self.hits.add(b, Do::ChartKind(i as u8));
            x = b.right() + 6.0 * s;
        }
        let (a, b) = self.used();
        let number = |v: Val| if let Val::Num(n) = v { Some(n) } else { None };
        let word = |s: &Self, at| !matches!(s.value(at), Val::Num(_) | Val::Empty);
        // The first column has names, when it has words; so has the first row.
        let named = b.1 > a.1 && (a.0..=b.0).any(|r| word(self, (r, a.1)));
        let first = a.1 + named as u32;
        let head = b.0 > a.0 && (first..=b.1).any(|c| word(self, (a.0, c)));
        let top = a.0 + head as u32;
        let rows: Vec<u32> = (top..=b.0.min(top + 59)).collect();
        let cols: Vec<u32> = (first..=b.1).filter(|c| rows.iter().any(|r| number(self.value((*r, *c))).is_some())).take(6).collect();
        let place_r = Rect::new(r.x + 18.0 * s, r.y + 58.0 * s, r.w - 36.0 * s, r.h - 76.0 * s);
        if cols.is_empty() || (rows.len() < 2 && cols.len() < 2) {
            return ui::label_centered(ui, t("Select numbers to see them here"), ui::REGULAR, 14.0, place_r, c.on_surface_variant);
        }
        let val = |s: &Self, r: u32, c: u32| number(s.value((r, c))).unwrap_or(0.0);
        let label = |s: &Self, r: u32| if named { s.shown_at((r, a.1)) } else { format!("{}", r - top + 1) };
        if kind == 2 {
            let col = cols[0];
            let sum: f64 = rows.iter().map(|r| val(self, *r, col).max(0.0)).sum();
            let d = (place_r.w * 0.52).min(place_r.h);
            let mut shares = Vec::new();
            let line = 24.0 * s;
            for (i, r) in rows.iter().enumerate() {
                let share = if sum > 0.0 { val(self, *r, col).max(0.0) / sum } else { 0.0 };
                let tint = pie_tint(ui.theme, i);
                shares.push((share as f32, tint));
                let y = place_r.y + line * (i as f32 + 0.5) + (place_r.h - line * rows.len() as f32).max(0.0) * 0.5;
                if y + line * 0.5 <= place_r.bottom() {
                    let x = place_r.x + d + 18.0 * s;
                    ui.scene.push_solid(Rect::new(x, y - 6.0 * s, 12.0 * s, 12.0 * s), 4.0 * s, tint);
                    let text = format!("{}  {:.0}%", label(self, *r), share * 100.0);
                    let text = ui::fit(ui, &text, ui::REGULAR, 13.0, place_r.right() - x - 20.0 * s);
                    ui::label(ui, &text, ui::REGULAR, 13.0, x + 20.0 * s, y, c.on_surface, place_r);
                }
            }
            let key = format!("{d}{shares:?}");
            let pic = self.pic(key, || kit::pie(d as usize, &shares));
            ui.scene.push_image(Rect::new(place_r.x, (place_r.y + (place_r.h - d) * 0.5).round(), d.floor(), d.floor()), 0.0, pic);
            return;
        }
        let all: Vec<f64> = rows.iter().flat_map(|r| cols.iter().map(|c| val(self, *r, *c)).collect::<Vec<_>>()).collect();
        let (lo, hi) = all.iter().fold((0.0f64, 0.0f64), |m, v| (m.0.min(*v), m.1.max(*v)));
        let step = nice((hi - lo).max(1e-9) / 4.0);
        let (lo, hi) = ((lo / step).floor() * step, (hi / step).ceil().max((lo / step).floor() + 1.0) * step);
        let tick = |v: f64| cells::shown(&Val::Num((v * 1e9).round() / 1e9), &Style::default(), self.comma, "");
        let ticks: Vec<f64> = (0..=((hi - lo) / step).round() as i32).map(|i| lo + i as f64 * step).collect();
        let left = ticks.iter().map(|v| kit::text_width(ui, &tick(*v), ui::REGULAR, 11.0)).fold(0.0, f32::max) + 8.0 * s;
        let legend = if head && cols.len() > 1 { 24.0 * s } else { 0.0 };
        let plot = Rect::new(place_r.x + left, place_r.y + legend, place_r.w - left, place_r.h - 22.0 * s - legend);
        let y_of = |v: f64| plot.bottom() - ((v - lo) / (hi - lo)) as f32 * plot.h;
        for v in &ticks {
            let y = y_of(*v);
            ui.scene.push_solid(Rect::new(plot.x, y.round(), plot.w, s.max(1.0)), 0.0, c.on_surface.with_alpha(if *v == 0.0 { 0.35 } else { 0.1 }));
            ui::label(ui, &tick(*v), ui::REGULAR, 11.0, place_r.x, y, c.on_surface_variant, place_r);
        }
        if legend > 0.0 {
            let mut x = plot.x;
            for (i, col) in cols.iter().enumerate() {
                let y = place_r.y + 8.0 * s;
                ui.scene.push_solid(Rect::new(x, y - 5.0 * s, 10.0 * s, 10.0 * s), 3.0 * s, ui::tint(ui.theme, i));
                x = ui::label(ui, &self.shown_at((a.0, *col)), ui::REGULAR, 12.0, x + 15.0 * s, y, c.on_surface, place_r) + 14.0 * s;
            }
        }
        let slot = plot.w / rows.len() as f32;
        let mut free = plot.x;
        let mut lines: Vec<(Vec<(f32, f32)>, Color)> = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            let x = plot.x + slot * i as f32;
            if kind == 0 {
                let w = (slot * 0.72 / cols.len() as f32).min(48.0 * s);
                let x0 = x + (slot - w * cols.len() as f32) * 0.5;
                for (j, col) in cols.iter().enumerate() {
                    let (y0, y1) = (y_of(0.0), y_of(val(self, *r, *col)));
                    let b = Rect::new(x0 + w * j as f32 + 1.0 * s, y0.min(y1), (w - 2.0 * s).max(1.0), (y0 - y1).abs().max(1.0));
                    let k = (b.w * 0.3).min(b.h * 0.5);
                    ui.scene.push_solid_corners(b, if y1 < y0 { Corners { tl: k, tr: k, bl: 0.0, br: 0.0 } } else { Corners { tl: 0.0, tr: 0.0, bl: k, br: k } }, ui::tint(ui.theme, j));
                }
            } else {
                for (j, col) in cols.iter().enumerate() {
                    let p = (x + slot * 0.5, y_of(val(self, *r, *col)));
                    if i == 0 {
                        lines.push((Vec::new(), ui::tint(ui.theme, j)));
                    }
                    lines[j].0.push((p.0 - place_r.x, p.1 - place_r.y));
                    if rows.len() < 30 {
                        ui.scene.push_solid(Rect::new(p.0 - 4.0 * s, p.1 - 4.0 * s, 8.0 * s, 8.0 * s), 4.0 * s, ui::tint(ui.theme, j));
                    }
                }
            }
            let text = ui::fit(ui, &label(self, *r), ui::REGULAR, 11.0, slot.max(46.0 * s));
            let w = kit::text_width(ui, &text, ui::REGULAR, 11.0);
            let at = x + (slot - w) * 0.5;
            if at >= free && at + w <= r_right(place_r) {
                ui::label(ui, &text, ui::REGULAR, 11.0, at, place_r.bottom() - 7.0 * s, c.on_surface_variant, place_r);
                free = at + w + 6.0 * s;
            }
        }
        if !lines.is_empty() {
            let (w, h) = (place_r.w as usize, place_r.h as usize);
            let pic = self.pic(format!("{w} {h} {lines:?}"), || kit::lines(w, h, 2.5 * s, &lines));
            ui.scene.push_image(Rect::new(place_r.x, place_r.y, w as f32, h as f32), 0.0, pic);
        }
    }
}

fn r_right(r: Rect) -> f32 {
    r.right() + 2.0
}

/// Many slices: the theme's seven tints, then the same ones paler.
fn pie_tint(theme: &leafy_core::theme::Theme, i: usize) -> Color {
    ui::tint(theme, i).mix(theme.roles.surface, (i / 7) as f32 * 0.35 % 0.8)
}

/// 1, 2 or 5 times a power of ten, not less than `v`.
fn nice(v: f64) -> f64 {
    let p = 10f64.powf(v.log10().floor());
    [1.0, 2.0, 5.0, 10.0].iter().map(|k| k * p).find(|k| *k >= v * 0.999_999).unwrap_or(p * 10.0)
}

fn word_start(s: &str) -> usize {
    s.rfind(|c: char| !(c.is_alphanumeric() || c == '.')).map_or(0, |i| i + s[i..].chars().next().map_or(1, char::len_utf8))
}

impl App for SheetWin {
    fn app_id(&self) -> &'static str {
        "leafy-sheet"
    }
    fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        format!("{}{}", if self.dirty { "• " } else { "" }, name.map_or_else(|| t("Sheets").to_string(), |n| format!("{n} — {}", t("Sheets"))))
    }
    fn size(&self) -> (u32, u32) {
        (1080, 700)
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
        self.finish(true);
        if self.dirty && !cfg!(test) {
            match self.path.clone() {
                // Beside the user's file, never over it unasked.
                Some(_) | None => drop(cells::save_xlsx(&self.sheets, &unsaved(), self.money)),
            }
        }
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        self.scale = s;
        let c = ui.theme.roles.clone();
        self.paint_tools(ui, area);
        // The field with what is in the cell.
        let pad = 14.0 * s;
        let fy = area.y + 56.0 * s;
        let (a, b) = self.area();
        let name = if a == b { place(a) } else { format!("{}:{}", place(a), place(b)) };
        let nr = Rect::new(area.x + pad, fy, 96.0 * s, 36.0 * s);
        ui::pane(ui.scene, ui.theme, nr, Corners { tl: 18.0 * s, bl: 18.0 * s, tr: 6.0 * s, br: 6.0 * s }, ui.theme.control());
        ui::label_centered(ui, &ui::fit(ui, &name, ui::BOLD, 13.0, nr.w - 10.0 * s), ui::BOLD, 13.0, nr, c.on_surface);
        let field = Rect::new(nr.right() + 3.0 * s, fy, area.right() - pad - nr.right() - 3.0 * s, 36.0 * s);
        self.bar = field;
        let above = self.edit.as_ref().is_some_and(|e| e.above);
        let inside = ui::field_in(ui, "sheet:field", field, g::FUNCTION, above, Corners { tl: 6.0 * s, bl: 6.0 * s, tr: 18.0 * s, br: 18.0 * s });
        self.hits.add(field, Do::Formula);
        let shown = self.edit.as_ref().map_or_else(|| self.typed_at(self.at), |e| e.line.text.clone());
        match self.edit.as_mut().filter(|e| e.above) {
            Some(e) => e.line.paint(inside, ui::REGULAR, 15.0 * s, c.on_surface, "", true, ui.theme, ui.text, ui.quads, ui.scene, s),
            None => drop(ui::label(ui, &ui::fit(ui, &shown, ui::REGULAR, 15.0, inside.w), ui::REGULAR, 15.0, inside.x, inside.y + inside.h * 0.5, c.on_surface, inside)),
        }
        // The sheet itself.
        let foot = 50.0 * s;
        let mut card = Rect::new(area.x + pad, fy + 46.0 * s, area.w - 2.0 * pad, area.bottom() - foot - fy - 46.0 * s);
        let mut chart = None;
        if let Some(k) = self.chart {
            let gap = 10.0 * s;
            if card.w > card.h * 1.2 {
                let w = (card.w * 0.42).min(520.0 * s);
                card.w -= w + gap;
                chart = Some((k, Rect::new(card.right() + gap, card.y, w, card.h)));
            } else {
                let h = card.h * 0.45;
                card.h -= h + gap;
                chart = Some((k, Rect::new(card.x, card.bottom() + gap, card.w, h)));
            }
        }
        let round = ui.theme.r(14.0) * s;
        ui::pane(ui.scene, ui.theme, card, Corners::uniform(round), ui.theme.card());
        let start = ui.scene.cmds.len();
        let (hh, hw) = (HEAD * s, 52.0 * s);
        self.grid = Rect::new(card.x + hw, card.y + hh, card.w - hw - s, card.h - hh - s);
        let grid = self.grid;
        let first = self.cell_at(grid.x, grid.y);
        let last = self.cell_at(grid.right(), grid.bottom());
        let line = c.on_surface.with_alpha(0.08);
        for r in first.0..=last.0 {
            let y = self.rect((r, first.1)).bottom().round();
            if y > grid.y {
                ui.scene.push_solid(Rect::new(card.x, y, card.w, 1.0), 0.0, line);
            }
        }
        for col in first.1..=last.1 {
            let x = self.rect((first.0, col)).right().round();
            if x > grid.x {
                ui.scene.push_solid(Rect::new(x, card.y, 1.0, card.h - round * 0.3), 0.0, line);
            }
        }
        // Fills, the selection over them, then words.
        let cut = |r: Rect| {
            let (x, y) = (r.x.max(grid.x), r.y.max(grid.y));
            Rect::new(x, y, (r.right().min(grid.right()) - x).max(0.0), (r.bottom().min(grid.bottom()) - y).max(0.0))
        };
        let here: Vec<(At, Cell)> = self.sheets[self.tab].cells.range((first.0, 0)..=(last.0, u32::MAX)).filter(|(at, _)| at.1 <= last.1).map(|(a, c)| (*a, c.clone())).collect();
        for (at, cell) in &here {
            if let Some(f) = cell.style.fill {
                ui.scene.push_solid(cut(self.rect(*at)), 0.0, f);
            }
        }
        let sel = {
            let (p, q) = (self.rect(a), self.rect(b));
            Rect::new(p.x, p.y, q.right() - p.x, q.bottom() - p.y)
        };
        if a != b {
            ui.scene.push_solid(cut(sel), 0.0, c.primary.with_alpha(0.16));
        }
        for (at, cell) in &here {
            let typing = self.edit.as_ref().filter(|e| e.at == *at);
            if cell.input.is_empty() || typing.is_some_and(|e| !e.above) {
                continue;
            }
            let v = typing.map_or_else(|| self.value(*at), |e| Val::Text(e.line.text.clone()));
            let mut r = self.rect(*at);
            let text = cells::shown(&v, &cell.style, self.comma, self.money);
            let text = text.lines().next().unwrap_or("").to_string();
            let font = if cell.style.italic { office::font(ui.text, office::Face::Sans, cell.style.bold, true) } else if cell.style.bold { ui::BOLD } else { ui::REGULAR };
            let w = kit::text_width(ui, &text, font, 13.5);
            let align = match (cell.style.align, &v) {
                (0, Val::Num(_)) => 3,
                (0, Val::Bool(_) | Val::Err(_)) => 2,
                (0, _) => 1,
                (a, _) => a,
            };
            let inner = r.w - 12.0 * s;
            let mut words = text;
            if w > inner {
                if matches!(v, Val::Num(_)) {
                    words = "###".into();
                } else if align == 1 {
                    // Over the empty ones beside it.
                    let mut col = at.1 + 1;
                    while r.w < w + 12.0 * s && col <= last.1 && !self.sheets[self.tab].cells.get(&(at.0, col)).is_some_and(|c| !c.input.is_empty()) {
                        r.w += self.width(col) * s;
                        col += 1;
                    }
                }
            }
            let w = w.min(r.w - 12.0 * s);
            let x = match align { 2 => r.x + (r.w - w) * 0.5, 3 => r.right() - w - 6.0 * s, _ => r.x + 6.0 * s };
            let ink = match (cell.style.ink, cell.style.fill) {
                _ if matches!(v, Val::Err(_)) => c.error,
                // Black from a file on a dark sheet would not be seen.
                (Some(i), None) if (i.luminance() - c.surface.luminance()).abs() < 0.18 => i.mix(c.on_surface, 0.6),
                (Some(i), _) => i,
                (None, Some(f)) => if f.luminance() > 0.4 { Color::rgb(24, 24, 28) } else { Color::WHITE },
                _ => c.on_surface,
            };
            ui::label(ui, &words, font, 13.5, x.round(), r.y + r.h * 0.5, ink, cut(r));
        }
        // The ring, and the dot to fill from.
        let ring = |ui: &mut Ui, r: Rect, col: Color, w: f32| {
            let v = cut(Rect::new(r.x - w * 0.5, r.y - w * 0.5, r.w + w, r.h + w));
            for q in [Rect::new(r.x - w * 0.5, r.y - w * 0.5, r.w + w, w), Rect::new(r.x - w * 0.5, r.bottom() - w * 0.5, r.w + w, w), Rect::new(r.x - w * 0.5, r.y, w, r.h), Rect::new(r.right() - w * 0.5, r.y, w, r.h)] {
                let (x, y) = (q.x.max(v.x), q.y.max(v.y));
                ui.scene.push_solid(Rect::new(x, y, (q.right().min(v.right()) - x).max(0.0), (q.bottom().min(v.bottom()) - y).max(0.0)), 0.0, col);
            }
        };
        ring(ui, sel, c.primary, 2.0 * s);
        if matches!(self.drag, Some(Drag::Fill)) {
            let q = self.rect(self.fill);
            ring(ui, Rect::new(sel.x, sel.y, q.right().max(sel.right()) - sel.x, q.bottom().max(sel.bottom()) - sel.y), c.tertiary, 2.0 * s);
        }
        let dot = Rect::new(sel.right() - 5.0 * s, sel.bottom() - 5.0 * s, 10.0 * s, 10.0 * s);
        if self.edit.is_none() && grid.contains(dot.x + 5.0 * s, dot.y + 5.0 * s) {
            ui.scene.push_solid(dot, 5.0 * s, c.surface);
            ui.scene.push_solid(Rect::new(dot.x + 1.5 * s, dot.y + 1.5 * s, 7.0 * s, 7.0 * s), 3.5 * s, c.primary);
            self.hits.add(dot, Do::Corner);
        }
        // Names of rows and columns.
        let heads = ui.theme.control().with_alpha(1.0).mix(c.container_high, 0.5);
        let round = round - 1.0;
        ui.scene.push_solid_corners(Rect::new(card.x + 1.0, card.y + 1.0, card.w - 2.0, hh - 1.0), Corners { tl: round, tr: round, bl: 0.0, br: 0.0 }, heads);
        ui.scene.push_solid_corners(Rect::new(card.x + 1.0, card.y + hh, hw - 1.0, card.h - hh - 1.0), Corners { tl: 0.0, tr: 0.0, bl: round, br: 0.0 }, heads);
        for col in first.1..=last.1 {
            let r = self.rect((0, col));
            let h = Rect::new(r.x.max(grid.x), card.y, r.right() - r.x.max(grid.x), hh);
            let on = (a.1..=b.1).contains(&col);
            if on {
                ui.scene.push_solid(h, 0.0, c.primary.with_alpha(0.22));
            }
            ui::label_centered(ui, &letters(col), ui::BOLD, 12.0, h, if on { c.primary } else { c.on_surface_variant });
        }
        for row in first.0..=last.0 {
            let r = self.rect((row, 0));
            let h = Rect::new(card.x, r.y.max(grid.y), hw, r.bottom() - r.y.max(grid.y));
            let on = (a.0..=b.0).contains(&row);
            if on {
                ui.scene.push_solid(h, 0.0, c.primary.with_alpha(0.22));
            }
            if h.h > 14.0 * s {
                ui::label_centered(ui, &format!("{}", row + 1), ui::BOLD, 12.0, h, if on { c.primary } else { c.on_surface_variant });
            }
        }
        if let Some(at) = self.edit.as_ref().filter(|e| !e.above).map(|e| e.at) {
            let mut r = self.rect(at);
            let text = self.edit.as_ref().map(|e| e.line.text.clone()).unwrap_or_default();
            r.w = r.w.max(kit::text_width(ui, &text, ui::REGULAR, 13.5) + 22.0 * s).min(grid.right() - r.x);
            ui.scene.push_solid(r, 4.0 * s, c.container_highest.with_alpha(1.0));
            ui.scene.push_solid(Rect::new(r.x, r.bottom() - 2.0 * s, r.w, 2.0 * s), 0.0, c.primary);
            if let Some(e) = self.edit.as_mut() {
                e.line.paint(Rect::new(r.x + 6.0 * s, r.y, r.w - 10.0 * s, r.h), ui::REGULAR, 13.5 * s, c.on_surface, "", true, ui.theme, ui.text, ui.quads, ui.scene, s);
            }
        }
        ui.scene.clip_from(start, card);
        // What the word being typed could be.
        let offers = self.offers();
        if !offers.is_empty() {
            let base = if above { self.bar } else { self.rect(self.edit.as_ref().map_or(self.at, |e| e.at)) };
            let mut x = base.x;
            for n in offers.into_iter().take(6) {
                let w = kit::text_width(ui, n, ui::BOLD, 13.0) + 24.0 * s;
                if x + w > area.right() - pad {
                    break;
                }
                let r = kit::chip(ui, &format!("sheet:of:{n}"), x, base.bottom() + 6.0 * s, n, false);
                self.hits.add(r, Do::Offer(n));
                x = r.right() + 5.0 * s;
            }
        }
        if let Some((k, r)) = chart {
            self.paint_chart(ui, r, k);
        }
        // Sheets of the book, and what the selection adds up to.
        let y = area.bottom() - 41.0 * s;
        let mut x = area.x + pad;
        for i in 0..self.sheets.len() {
            let on = i == self.tab;
            if let Some(n) = self.name.as_mut().filter(|_| on) {
                let r = Rect::new(x, y, 150.0 * s, 32.0 * s);
                ui::pane(ui.scene, ui.theme, r, Corners::uniform(r.h * 0.3), ui.theme.control());
                n.paint(Rect::new(r.x + 12.0 * s, r.y, r.w - 20.0 * s, r.h), ui::BOLD, 13.0 * s, c.on_surface, "", true, ui.theme, ui.text, ui.quads, ui.scene, s);
                x = r.right() + 6.0 * s;
                continue;
            }
            let name = ui::fit(ui, &self.sheets[i].name, ui::BOLD, 13.0, 160.0 * s);
            let r = kit::chip(ui, &format!("sheet:tab{i}"), x, y, &name, on);
            self.hits.add(r, Do::Tab(i));
            x = r.right() + 6.0 * s;
        }
        let add = Rect::new(x, y, 32.0 * s, 32.0 * s);
        ui::icon_button(ui, "sheet:addtab", add, glyph::PLUS, false, true);
        self.hits.add(add, Do::AddTab);
        let info = match &self.status {
            Some((t, _)) => t.clone(),
            None if a != b => {
                let (a, b) = self.used();
                let (mut n, mut sum) = (0, 0.0);
                for (at, _) in self.sheets[self.tab].cells.range((a.0, 0)..=(b.0, u32::MAX)).filter(|(at, _)| (a.1..=b.1).contains(&at.1)) {
                    if let Val::Num(v) = self.value(*at) {
                        n += 1;
                        sum += v;
                    }
                }
                let f = |v: f64| cells::shown(&Val::Num(v), &Style::default(), self.comma, "");
                if n > 0 { format!("{} {}   {} {}   {} {n}", t("Sum"), f(sum), t("Mean"), f((sum / n as f64 * 100.0).round() / 100.0), t("Count")) } else { String::new() }
            }
            _ => String::new(),
        };
        let room = area.right() - pad - add.right() - 14.0 * s;
        let info = ui::fit(ui, &info, ui::REGULAR, 13.0, room.max(0.0));
        let w = kit::text_width(ui, &info, ui::REGULAR, 13.0);
        ui::label(ui, &info, ui::REGULAR, 13.0, area.right() - pad - w, y + 16.0 * s, c.on_surface_variant, area);
        if let Some(p) = self.popup.as_mut() {
            p.paint(ui, area);
        }
        if let Some((b, _)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        if let Some((b, saving)) = self.browse.as_mut() {
            let saving = *saving;
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    if saving { self.save(p) } else { self.open(&p) }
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
                    self.act(d);
                }
            }
            return;
        }
        let s = cx.scale;
        let (head, side) = (Rect::new(self.grid.x, self.grid.y - HEAD * s, self.grid.w, HEAD * s), Rect::new(self.grid.x - 52.0 * s, self.grid.y, 52.0 * s, self.grid.h));
        let edge = |w: &Self, x: f32| {
            let c = w.cell_at(x + 5.0 * s, w.grid.y).1;
            (0..2).filter_map(|i| c.checked_sub(i)).find(|c| (w.rect((0, *c)).right() - x).abs() < 6.0 * s)
        };
        match ev {
            Ev::Move(x, y) => {
                match self.drag {
                    Some(Drag::Edge(c, from, w)) => {
                        let w = (w + (x - from) / s).clamp(24.0, 600.0);
                        self.sheet().widths.insert(c, w);
                    }
                    Some(Drag::Fill) => {
                        let (_, b) = self.area();
                        let at = self.cell_at(*x, *y);
                        // One way at a time: the further one.
                        self.fill = if at.0 as i64 - b.0 as i64 >= at.1 as i64 - b.1 as i64 { (at.0.max(b.0), b.1) } else { (b.0, at.1.max(b.1)) };
                    }
                    Some(Drag::Cells(refer)) => {
                        let at = self.cell_at(x.min(self.grid.right() + 8.0 * s), y.min(self.grid.bottom() + 8.0 * s));
                        if at != self.to {
                            self.select(at, true);
                            if refer {
                                self.refer();
                            }
                        }
                    }
                    Some(Drag::Rows) => self.to = (self.cell_at(self.grid.x, *y).0, COLS - 1),
                    Some(Drag::Cols) => self.to = (ROWS - 1, self.cell_at(*x, self.grid.y).1),
                    None => {
                        if let Some(e) = self.edit.as_mut() {
                            e.line.drag(cx.text, *x, *y);
                        }
                        let text = self.edit.is_some() && self.bar.contains(*x, *y);
                        cx.cursor = if head.contains(*x, *y) && edge(self, *x).is_some() || self.hits.at(*x, *y).is_some_and(|d| d == Do::Corner) { Cursor::Grab } else if text { Cursor::Text } else if self.hits.at(*x, *y).is_some() { Cursor::Pointer } else { Cursor::Default };
                    }
                }
                cx.redraw();
            }
            Ev::Down { x, y, button } => {
                let (x, y) = (*x, *y);
                cx.redraw();
                if *button == BTN_RIGHT {
                    if self.grid.contains(x, y) || head.contains(x, y) || side.contains(x, y) {
                        self.finish(true);
                        let at = self.cell_at(x, y);
                        let (a, b) = self.area();
                        if head.contains(x, y) {
                            (self.at, self.to) = ((0, at.1), (ROWS - 1, at.1));
                        } else if side.contains(x, y) {
                            (self.at, self.to) = ((at.0, 0), (at.0, COLS - 1));
                        } else if !((a.0..=b.0).contains(&at.0) && (a.1..=b.1).contains(&at.1)) {
                            self.select(at, false);
                        }
                        self.menu(x, y);
                    } else if let Some(Do::Tab(i)) = self.hits.at(x, y) {
                        self.act(Do::Tab(i));
                        self.popup = Some(Popup::new(x, y, vec![(glyph::PENCIL, "Rename", Do::Rename), (glyph::TRASH, "Remove the sheet", Do::RemoveTab)]));
                    }
                    return;
                }
                if *button != BTN_LEFT {
                    return;
                }
                // The text being typed.
                if let Some(e) = self.edit.as_mut() {
                    let mine = if e.above { self.bar } else { Rect::default() };
                    let at = e.at;
                    if mine.contains(x, y) {
                        e.line.press(cx.text, x, y, cx.shift, false);
                        return;
                    }
                    if !e.above && self.rect(at).contains(x, y) {
                        if let Some(e) = self.edit.as_mut() {
                            e.line.press(cx.text, x, y, cx.shift, false);
                        }
                        return;
                    }
                }
                if let Some(d) = self.hits.at(x, y) {
                    match d {
                        Do::Corner => {
                            self.fill = self.area().1;
                            self.drag = Some(Drag::Fill);
                        }
                        Do::Inks(fill) => {
                            self.finish(true);
                            let mut p = Popup::colors(x, y + 26.0 * s, office::INKS.iter().map(|c| (*c, Do::Ink(fill, Some(*c)))).collect());
                            p.rows.push((glyph::X, "No colour", Do::Ink(fill, None)));
                            self.popup = Some(p);
                        }
                        Do::Tab(i) if i == self.tab => {
                            // A second click on its name.
                            if self.clicked.is_some_and(|c| c.0 == (u32::MAX, i as u32) && c.1.elapsed() < Duration::from_millis(450)) {
                                self.act(Do::Rename);
                            }
                            self.clicked = Some(((u32::MAX, i as u32), Instant::now()));
                        }
                        d => self.act(d),
                    }
                    return;
                }
                let at = self.cell_at(x, y);
                if head.contains(x, y) {
                    if let Some(c) = edge(self, x) {
                        self.finish(true);
                        self.mark();
                        self.drag = Some(Drag::Edge(c, x, self.width(c)));
                        return;
                    }
                    self.finish(true);
                    (self.at, self.to) = ((0, if cx.shift { self.at.1 } else { at.1 }), (ROWS - 1, at.1));
                    self.drag = Some(Drag::Cols);
                } else if side.contains(x, y) {
                    self.finish(true);
                    (self.at, self.to) = ((if cx.shift { self.at.0 } else { at.0 }, 0), (at.0, COLS - 1));
                    self.drag = Some(Drag::Rows);
                } else if self.grid.contains(x, y) {
                    if self.wants_cell() {
                        (self.at, self.to) = (at, at);
                        self.refer();
                        self.drag = Some(Drag::Cells(true));
                        return;
                    }
                    self.finish(true);
                    let twice = self.clicked.is_some_and(|c| c.0 == at && c.1.elapsed() < Duration::from_millis(450));
                    self.clicked = Some((at, Instant::now()));
                    self.select(at, cx.shift);
                    if twice {
                        self.begin(None, false);
                    } else {
                        self.drag = Some(Drag::Cells(false));
                    }
                } else {
                    self.finish(true);
                }
            }
            Ev::Up { .. } => {
                if let Some(e) = self.edit.as_mut() {
                    e.line.release();
                }
                match self.drag.take() {
                    Some(Drag::Fill) => self.fill_on(),
                    // The formula goes on where it is typed.
                    Some(Drag::Cells(true)) => {
                        if let Some(at) = self.edit.as_ref().map(|e| e.at) {
                            (self.at, self.to) = (at, at);
                        }
                    }
                    _ => {}
                }
                cx.redraw();
            }
            Ev::Scroll { x, y, dx, dy } if self.grid.contains(*x, *y) => {
                let (dx, dy) = if cx.shift { (*dy, *dx) } else { (*dx, *dy) };
                let end = self.sheets[self.tab].end();
                // A little past what there is.
                let most = ((end.0.max(self.to.0.min(ROWS - 100)) + 60) as f32 * ROW, (end.1.max(self.to.1.min(COLS - 20)) + 14) as f32 * COL);
                self.scroll.1 = (self.scroll.1 + dy * 48.0).clamp(0.0, most.0);
                self.scroll.0 = (self.scroll.0 + dx * 48.0).clamp(0.0, most.1);
                cx.redraw();
            }
            Ev::Drop { files, .. } => {
                if let Some(f) = files.first() {
                    self.open(f);
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
        let _ = area;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(cells: &[(&str, At)]) -> SheetWin {
        let mut w = SheetWin::new(None);
        for (t, at) in cells {
            w.put(*at, t);
        }
        w.count();
        w
    }

    #[test]
    fn filling_goes_on_with_what_is_there() {
        let mut w = win(&[("1", (0, 0)), ("2", (1, 0)), ("=A1*2", (0, 1)), ("x", (0, 2))]);
        (w.at, w.to, w.fill) = ((0, 0), (1, 0), (4, 0));
        w.fill_on();
        (w.at, w.to, w.fill) = ((0, 1), (0, 2), (4, 2));
        w.fill_on();
        assert_eq!((w.shown_at((4, 0)), w.shown_at((4, 1)), w.shown_at((3, 2))), ("5".into(), "10".into(), "x".into()));
        w.act(Do::Undo);
        w.act(Do::Undo);
        assert_eq!((w.shown_at((4, 0)), w.shown_at((1, 0))), ("".into(), "2".into()));
        w.act(Do::Redo);
        assert_eq!(w.shown_at((4, 0)), "5");
    }

    #[test]
    fn sorting_keeps_rows_and_the_heading() {
        let mut w = win(&[("Name", (0, 0)), ("Price", (0, 1)), ("b", (1, 0)), ("3", (1, 1)), ("a", (2, 0)), ("1", (2, 1)), ("c", (3, 0)), ("2", (3, 1))]);
        (w.at, w.to) = ((0, 1), (3, 0));
        w.sort(true);
        let col: Vec<String> = (0..4).map(|r| w.shown_at((r, 0)) + &w.shown_at((r, 1))).collect();
        assert_eq!(col, ["NamePrice", "a1", "c2", "b3"]);
        (w.at, w.to) = ((1, 1), (3, 1));
        w.total("SUM");
        assert_eq!(w.shown_at((4, 1)), "6");
        (w.at, w.to) = ((2, 0), (2, 0));
        w.insert(true, true);
        assert_eq!((w.shown_at((3, 1)), w.sheets[0].cells[&(3, 1)].input.as_str()), ("4".into(), "=SUM(B2:B3)"));
    }

    #[test]
    fn copies_and_words_from_outside() {
        let mut w = win(&[("5", (0, 0)), ("=A1+1", (0, 1))]);
        (w.at, w.to) = ((0, 0), (0, 1));
        w.copy();
        (w.at, w.to) = ((2, 0), (2, 0));
        w.paste(None);
        assert_eq!(w.shown_at((2, 1)), "6");
        (w.at, w.to) = ((5, 0), (5, 0));
        w.paste(Some("a\tb\r\n12%\t3".into()));
        assert_eq!((w.shown_at((5, 1)), w.shown_at((6, 0)), w.value((6, 0))), ("b".into(), "12%".into(), Val::Num(0.12)));
        assert_eq!((nice(0.3), nice(7.0), nice(20.0)), (0.5, 10.0, 20.0));
        assert_eq!(word_start("=1+ŚRE"), 3);
    }
}
