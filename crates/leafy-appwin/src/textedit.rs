//! A text field and code editor: caret, selection, word wrap or a
//! horizontally scrolling no-wrap view, undo/redo, mouse placement and drag
//! selection, the usual keys, code helpers (auto-indent, block indent,
//! comment toggling, line duplicate/move), line numbers, syntax colours,
//! highlighted search matches, and the clipboard through `wl-copy` /
//! `wl-paste` (no extra protocol code for a few copies a day).
//!
//! Layout is cached: lines are only re-wrapped when the text, the width or
//! the font change, and only visible lines are measured and drawn.

use crate::app::{sym, Key};
use crate::syntax::{self, Lang, Tok};
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
struct Op {
    at: usize,
    del: String,
    ins: String,
    before: (usize, usize),
    after: (usize, usize),
    time: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct TextEdit {
    pub text: String,
    /// Byte offsets: the caret and the other end of the selection.
    pub caret: usize,
    pub anchor: usize,
    pub multiline: bool,
    /// Multiline only: wrap long lines (else scroll sideways).
    pub wrap: bool,
    /// Code editing: indent helpers, comment toggling, colours.
    pub lang: Option<Lang>,
    /// Line numbers in a gutter.
    pub gutter: bool,
    pub tab_size: usize,
    pub use_tabs: bool,
    /// Ranges to highlight (search matches).
    pub marks: Vec<(usize, usize)>,
    /// First visible pixel row / column (scrolled).
    pub scroll: f32,
    pub hscroll: f32,
    /// Bumped on every change of `text`.
    pub version: u64,
    /// Remembered x for up/down moves.
    goal_x: Option<f32>,
    /// Visual lines of the last layout: byte range, and the logical line
    /// (paragraph) each belongs to.
    lines: Vec<(usize, usize)>,
    line_para: Vec<u32>,
    paras: u32,
    layout_key: (u64, usize, u32, u32, u8, bool, usize),
    /// Open block comment at the start of each paragraph.
    block_at: Vec<bool>,
    block_key: u64,
    /// Geometry of the last paint: text box, font size, line height.
    area: Rect,
    px: f32,
    line_h: f32,
    font: u8,
    /// Mouse drag in progress.
    dragging: bool,
    /// Scroll the caret into view at the next paint.
    reveal: bool,
    undo: Vec<Op>,
    redo: Vec<Op>,
    /// The next edit starts a new undo step.
    sealed: bool,
}

/// Previous char boundary.
fn prev(s: &str, i: usize) -> usize {
    s[..i].char_indices().next_back().map_or(0, |(j, _)| j)
}

/// Next char boundary.
fn next(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(i, |c| i + c.len_utf8())
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_left(s: &str, mut i: usize) -> usize {
    while i > 0 && s[..i].chars().next_back().is_some_and(|c| c.is_whitespace()) {
        i = prev(s, i);
    }
    let w = s[..i].chars().next_back().is_some_and(word_char);
    while i > 0 && s[..i].chars().next_back().is_some_and(|c| !c.is_whitespace() && word_char(c) == w) {
        i = prev(s, i);
    }
    i
}

fn word_right(s: &str, mut i: usize) -> usize {
    let w = s[i..].chars().next().is_some_and(word_char);
    while i < s.len() && s[i..].chars().next().is_some_and(|c| !c.is_whitespace() && word_char(c) == w) {
        i = next(s, i);
    }
    while i < s.len() && s[i..].chars().next().is_some_and(|c| c.is_whitespace() && c != '\n') {
        i = next(s, i);
    }
    i
}

/// Put `text` on the clipboard.
pub fn clipboard_set(text: &str) {
    use std::io::Write;
    if let Ok(mut child) = std::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        // wl-copy forks to serve the selection; reap the parent.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

/// The clipboard's text, if any.
pub fn clipboard_get() -> Option<String> {
    let out = std::process::Command::new("wl-paste").args(["-n", "-t", "text"]).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Syntax colours for one paint. The theme's own accents are pastel in
/// dark mode (tone 80) and barely differ from the text, so these are
/// saturated cousins: hues fanned out from the primary hue, so they stay in
/// harmony with the wallpaper colours yet differ from each other.
pub struct Palette {
    base: Color,
    keyword: Color,
    ty: Color,
    string: Color,
    number: Color,
    comment: Color,
    key: Color,
    punct: Color,
    added: Color,
    removed: Color,
}

impl Palette {
    pub fn new(theme: &Theme, base: Color) -> Palette {
        use leafy_core::color::Oklch;
        let r = &theme.roles;
        let dark = r.surface.luminance() < 0.4;
        let (l, c) = if dark { (0.80, 0.14) } else { (0.50, 0.16) };
        let h = r.primary.to_oklch().h;
        let at = |deg: f32| Color::gamut_map(Oklch { l, c, h: (h + deg.to_radians()).rem_euclid(std::f32::consts::TAU), alpha: 1.0 });
        Palette {
            base,
            keyword: at(0.0),
            ty: at(50.0),
            string: at(150.0),
            number: at(95.0),
            comment: r.on_surface_variant.with_alpha(0.72),
            key: at(-45.0),
            punct: r.on_surface_variant,
            added: Color::gamut_map(Oklch { l, c, h: 145f32.to_radians(), alpha: 1.0 }),
            removed: r.error,
        }
    }

    pub fn of(&self, tok: Tok) -> Color {
        match tok {
            Tok::Text => self.base,
            Tok::Keyword | Tok::Section => self.keyword,
            Tok::Type => self.ty,
            Tok::Str => self.string,
            Tok::Num => self.number,
            Tok::Comment => self.comment,
            Tok::Key => self.key,
            Tok::Punct => self.punct,
            Tok::Added => self.added,
            Tok::Removed => self.removed,
        }
    }
}

impl TextEdit {
    pub fn new(text: &str, multiline: bool) -> TextEdit {
        TextEdit { text: text.to_string(), caret: text.len(), anchor: text.len(), multiline, wrap: true, tab_size: 4, ..TextEdit::default() }
    }

    /// Replace everything (a new document: no undo across it).
    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.scroll = 0.0;
        self.hscroll = 0.0;
        self.goal_x = None;
        self.undo.clear();
        self.redo.clear();
        self.version += 1;
    }

    /// New contents of the same document (reloaded from disk): keep the
    /// caret and scroll where they were.
    pub fn reload(&mut self, text: &str) {
        let (c, a) = (self.caret, self.anchor);
        self.text = text.to_string();
        let fix = |s: &str, mut i: usize| {
            i = i.min(s.len());
            while !s.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        self.caret = fix(&self.text, c);
        self.anchor = fix(&self.text, a);
        self.undo.clear();
        self.redo.clear();
        self.version += 1;
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> &str {
        let (a, b) = self.selection();
        &self.text[a..b]
    }

    /// Select `a..b` and bring it into view.
    pub fn select_range(&mut self, a: usize, b: usize) {
        self.anchor = a.min(self.text.len());
        self.caret = b.min(self.text.len());
        self.goal_x = None;
        self.reveal = true;
        self.sealed = true;
    }

    /// 1-based line and column of the caret.
    pub fn line_col(&self) -> (usize, usize) {
        let before = &self.text[..self.caret];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
        (line, col)
    }

    /// Put the caret at the start of 1-based line `n`.
    pub fn goto_line(&mut self, n: usize) {
        let mut at = 0;
        for _ in 1..n.max(1) {
            match self.text[at..].find('\n') {
                Some(p) => at += p + 1,
                None => break,
            }
        }
        self.select_range(at, at);
    }

    /// The one place text changes: records undo, merging runs of typing
    /// and of deleting into one step.
    fn edit(&mut self, a: usize, b: usize, with: &str, caret: usize, anchor: usize) {
        let op = Op { at: a, del: self.text[a..b].to_string(), ins: with.to_string(), before: (self.caret, self.anchor), after: (caret, anchor), time: Instant::now() };
        self.text.replace_range(a..b, with);
        self.caret = caret;
        self.anchor = anchor;
        self.goal_x = None;
        self.version += 1;
        self.reveal = true;
        self.redo.clear();
        let sealed = std::mem::take(&mut self.sealed);
        if let Some(last) = self.undo.last_mut().filter(|_| !sealed) {
            let recent = last.time.elapsed() < Duration::from_millis(1200);
            let one = |s: &str| s.chars().count() == 1;
            let typing = op.del.is_empty() && last.del.is_empty() && one(&op.ins) && op.ins != "\n" && op.at == last.at + last.ins.len()
                // A space after a word ends the step (undo goes word by word).
                && !(op.ins.trim().is_empty() && !last.ins.ends_with(char::is_whitespace));
            let back = op.ins.is_empty() && last.ins.is_empty() && one(&op.del) && op.at + op.del.len() == last.at;
            let fwd = op.ins.is_empty() && last.ins.is_empty() && one(&op.del) && op.at == last.at;
            if recent && typing {
                last.ins.push_str(&op.ins);
            } else if recent && back {
                last.del = format!("{}{}", op.del, last.del);
                last.at = op.at;
            } else if recent && fwd {
                last.del.push_str(&op.del);
            } else {
                self.undo.push(op);
                if self.undo.len() > 400 {
                    self.undo.remove(0);
                }
                return;
            }
            last.after = op.after;
            last.time = op.time;
            return;
        }
        self.undo.push(op);
    }

    pub fn undo(&mut self) -> bool {
        let Some(op) = self.undo.pop() else { return false };
        self.text.replace_range(op.at..op.at + op.ins.len(), &op.del);
        (self.caret, self.anchor) = op.before;
        self.redo.push(op);
        self.version += 1;
        self.reveal = true;
        self.sealed = true;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(op) = self.redo.pop() else { return false };
        self.text.replace_range(op.at..op.at + op.del.len(), &op.ins);
        (self.caret, self.anchor) = op.after;
        self.undo.push(op);
        self.version += 1;
        self.reveal = true;
        self.sealed = true;
        true
    }

    fn replace_selection(&mut self, with: &str) {
        let (a, b) = self.selection();
        let with: String = if self.multiline { with.replace("\r\n", "\n").replace('\r', "\n") } else { with.replace(['\n', '\r'], " ") };
        let end = a + with.len();
        self.edit(a, b, &with, end, end);
    }

    pub fn insert(&mut self, s: &str) {
        self.replace_selection(s);
    }

    /// Replace `a..b` as one undo step (search and replace).
    pub fn replace_range(&mut self, a: usize, b: usize, with: &str) {
        self.sealed = true;
        let end = a + with.len();
        self.edit(a, b, with, end, end);
        self.sealed = true;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    fn para_start(&self, i: usize) -> usize {
        self.text[..i].rfind('\n').map_or(0, |p| p + 1)
    }

    fn para_end(&self, i: usize) -> usize {
        self.text[i..].find('\n').map_or(self.text.len(), |p| i + p)
    }

    /// Whole logical lines the selection touches: (start, end) without the
    /// last newline.
    fn sel_block(&self) -> (usize, usize) {
        let (a, b) = self.selection();
        let b = if b > a && self.text[..b].ends_with('\n') { b - 1 } else { b };
        (self.para_start(a), self.para_end(b.max(a)))
    }

    fn indent_unit(&self) -> String {
        if self.use_tabs {
            "\t".into()
        } else {
            " ".repeat(self.tab_size.max(1))
        }
    }

    /// Change every line of the selection block with `f`; the block stays
    /// selected (or the caret keeps its place in its line).
    fn map_lines(&mut self, f: impl Fn(&str) -> String) {
        let (s, e) = self.sel_block();
        let had_sel = self.caret != self.anchor;
        let caret_off = self.caret - self.para_start(self.caret);
        let first_len = self.para_end(s) - s;
        let new: Vec<String> = self.text[s..e].split('\n').map(f).collect();
        let joined = new.join("\n");
        if had_sel {
            let end = s + joined.len();
            self.sealed = true;
            self.edit(s, e, &joined, end, s);
        } else {
            let delta = new[0].len() as isize - first_len as isize;
            let c = (s as isize + caret_off as isize + delta).clamp(s as isize, (s + new[0].len()) as isize) as usize;
            self.sealed = true;
            self.edit(s, e, &joined, c, c);
        }
        self.sealed = true;
    }

    fn indent(&mut self) {
        let unit = self.indent_unit();
        self.map_lines(|l| if l.is_empty() { String::new() } else { format!("{unit}{l}") });
    }

    fn dedent(&mut self) {
        let n = self.tab_size.max(1);
        self.map_lines(|l| {
            if let Some(rest) = l.strip_prefix('\t') {
                return rest.to_string();
            }
            let spaces = l.chars().take(n).take_while(|c| *c == ' ').count();
            l[spaces..].to_string()
        });
    }

    fn toggle_comment(&mut self) {
        let Some(prefix) = self.lang.and_then(|l| l.line_comment()) else { return };
        let (s, e) = self.sel_block();
        let lines: Vec<&str> = self.text[s..e].split('\n').collect();
        let all = lines.iter().filter(|l| !l.trim().is_empty()).all(|l| l.trim_start().starts_with(prefix));
        let indent = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
        let p = prefix.to_string();
        self.map_lines(move |l| {
            if l.trim().is_empty() {
                return l.to_string();
            }
            if all {
                let lead = l.len() - l.trim_start().len();
                let rest = &l[lead + p.len()..];
                format!("{}{}", &l[..lead], rest.strip_prefix(' ').unwrap_or(rest))
            } else {
                let cut = indent.min(l.len());
                format!("{}{} {}", &l[..cut], p, &l[cut..])
            }
        });
    }

    fn duplicate_lines(&mut self) {
        let (s, e) = self.sel_block();
        let block = self.text[s..e].to_string();
        let (c, a) = (self.caret + block.len() + 1, self.anchor + block.len() + 1);
        self.sealed = true;
        self.edit(e, e, &format!("\n{block}"), c, a);
        self.sealed = true;
    }

    fn move_lines(&mut self, up: bool) {
        let (s, e) = self.sel_block();
        if up && s == 0 || !up && e >= self.text.len() {
            return;
        }
        let block = self.text[s..e].to_string();
        let (c, a) = (self.caret, self.anchor);
        self.sealed = true;
        if up {
            let ps = self.para_start(s - 1);
            let above = self.text[ps..s - 1].to_string();
            let shift = above.len() + 1;
            self.edit(ps, e, &format!("{block}\n{above}"), c - shift, a - shift);
        } else {
            let ne = self.para_end(e + 1);
            let below = self.text[e + 1..ne].to_string();
            let shift = below.len() + 1;
            self.edit(s, ne, &format!("{below}\n{block}"), c + shift, a + shift);
        }
        self.sealed = true;
    }

    /// Enter in code: keep the line's indent, one more after an opener,
    /// and split `{|}` onto three lines.
    fn newline(&mut self) {
        if self.lang.is_none_or(|l| l.is_prose()) {
            self.replace_selection("\n");
            return;
        }
        let (a, _) = self.selection();
        let ps = self.para_start(a);
        let line = &self.text[ps..a];
        let indent: String = line.chars().take_while(|c| *c == ' ' || *c == '\t').collect();
        let last = line.trim_end().chars().next_back();
        let opener = matches!(last, Some('{' | '[' | '('))
            || last == Some(':') && matches!(self.lang, Some(Lang::Python | Lang::Yaml));
        let unit = self.indent_unit();
        let next_c = self.text[self.selection().1..].chars().next();
        let closes = matches!((last, next_c), (Some('{'), Some('}')) | (Some('['), Some(']')) | (Some('('), Some(')')));
        if closes {
            let first = format!("\n{indent}{unit}");
            let whole = format!("{first}\n{indent}");
            let (sa, sb) = self.selection();
            let c = sa + first.len();
            self.edit(sa, sb, &whole, c, c);
        } else if opener {
            self.replace_selection(&format!("\n{indent}{unit}"));
        } else {
            self.replace_selection(&format!("\n{indent}"));
        }
    }

    fn line_of(&self, i: usize) -> usize {
        self.lines.partition_point(|l| l.0 <= i).saturating_sub(1)
    }

    fn tab_w(&self, text: &TextEngine) -> f32 {
        (text.measure(" ", self.font, self.px) * self.tab_size.max(1) as f32).max(1.0)
    }

    /// Advance `x` over `s`, tabs jumping to the next stop.
    fn advance(&self, text: &TextEngine, mut x: f32, s: &str) -> f32 {
        if !s.contains('\t') {
            return x + text.measure(s, self.font, self.px);
        }
        let tw = self.tab_w(text);
        for (k, part) in s.split('\t').enumerate() {
            if k > 0 {
                x = ((x / tw).floor() + 1.0) * tw;
            }
            x += text.measure(part, self.font, self.px);
        }
        x
    }

    fn x_of(&self, text: &TextEngine, i: usize) -> f32 {
        let (a, _) = self.lines.get(self.line_of(i)).copied().unwrap_or((0, 0));
        self.advance(text, 0.0, &self.text[a..i.max(a)])
    }

    fn index_at_x(&self, text: &TextEngine, line: usize, x: f32) -> usize {
        let Some(&(a, b)) = self.lines.get(line) else { return self.text.len() };
        let mut i = a;
        let mut px = 0.0;
        while i < b {
            let n = next(&self.text, i);
            let nx = self.advance(text, px, &self.text[i..n]);
            if x < (px + nx) * 0.5 {
                return i;
            }
            px = nx;
            i = n;
        }
        b
    }

    fn vertical(&mut self, text: &TextEngine, delta: i32) -> usize {
        let line = self.line_of(self.caret) as i32 + delta;
        if line < 0 {
            return 0;
        }
        if line as usize >= self.lines.len() {
            return self.text.len();
        }
        let x = self.goal_x.unwrap_or_else(|| self.x_of(text, self.caret));
        self.goal_x = Some(x);
        self.index_at_x(text, line as usize, x)
    }

    fn page_rows(&self) -> i32 {
        if self.line_h > 0.0 {
            ((self.area.h / self.line_h) as i32 - 1).max(1)
        } else {
            10
        }
    }

    /// A key; `true` when it was for this field.
    pub fn key(&mut self, text: &TextEngine, k: &Key) -> bool {
        let code = self.multiline && self.lang.is_some_and(|l| !l.is_prose());
        let moved = |this: &mut TextEdit, to: usize, keep_goal: bool| {
            this.caret = to;
            if !k.shift {
                this.anchor = to;
            }
            if !keep_goal {
                this.goal_x = None;
            }
            this.reveal = true;
            this.sealed = true;
        };
        if k.alt && self.multiline && (k.sym == sym::UP || k.sym == sym::DOWN) {
            self.move_lines(k.sym == sym::UP);
            return true;
        }
        if k.ctrl {
            let s = &self.text;
            match k.sym {
                0x61 | 0x41 => self.select_all(),
                0x63 | 0x43 => {
                    if self.caret != self.anchor {
                        clipboard_set(self.selected());
                    } else if code {
                        // Nothing selected: the whole line, like code editors.
                        let (a, b) = (self.para_start(self.caret), self.para_end(self.caret));
                        clipboard_set(&format!("{}\n", &self.text[a..b]));
                    }
                }
                0x78 | 0x58 => {
                    if self.caret != self.anchor {
                        clipboard_set(self.selected());
                        self.sealed = true;
                        self.replace_selection("");
                    }
                }
                0x76 | 0x56 => {
                    if let Some(t) = clipboard_get() {
                        self.sealed = true;
                        self.insert(&t);
                        self.sealed = true;
                    }
                }
                0x7a | 0x5a if k.shift => {
                    self.redo();
                }
                0x7a | 0x5a => {
                    self.undo();
                }
                0x79 | 0x59 => {
                    self.redo();
                }
                0x2f | 0x37 if code => self.toggle_comment(),
                0x64 | 0x44 if code => self.duplicate_lines(),
                sym::LEFT => {
                    let to = word_left(s, self.caret);
                    moved(self, to, false);
                }
                sym::RIGHT => {
                    let to = word_right(s, self.caret);
                    moved(self, to, false);
                }
                sym::BACKSPACE => {
                    if self.caret == self.anchor {
                        self.anchor = word_left(s, self.caret);
                    }
                    self.sealed = true;
                    self.replace_selection("");
                }
                sym::DELETE => {
                    if self.caret == self.anchor {
                        self.anchor = word_right(s, self.caret);
                    }
                    self.sealed = true;
                    self.replace_selection("");
                }
                sym::HOME => moved(self, 0, false),
                sym::END => {
                    let to = s.len();
                    moved(self, to, false);
                }
                _ => return false,
            }
            return true;
        }
        let s = &self.text;
        match k.sym {
            sym::LEFT => {
                let to = if self.caret != self.anchor && !k.shift { self.selection().0 } else { prev(s, self.caret) };
                moved(self, to, false);
            }
            sym::RIGHT => {
                let to = if self.caret != self.anchor && !k.shift { self.selection().1 } else { next(s, self.caret) };
                moved(self, to, false);
            }
            sym::UP if self.multiline => {
                let to = self.vertical(text, -1);
                moved(self, to, true);
            }
            sym::DOWN if self.multiline => {
                let to = self.vertical(text, 1);
                moved(self, to, true);
            }
            sym::PAGE_UP if self.multiline => {
                let to = self.vertical(text, -self.page_rows());
                self.scroll -= self.page_rows() as f32 * self.line_h;
                moved(self, to, true);
            }
            sym::PAGE_DOWN if self.multiline => {
                let to = self.vertical(text, self.page_rows());
                self.scroll += self.page_rows() as f32 * self.line_h;
                moved(self, to, true);
            }
            sym::HOME => {
                let ls = self.lines.get(self.line_of(self.caret)).map_or(0, |l| l.0);
                // Smart home: first the indent's end, then the line start.
                let ind = ls + self.text[ls..].chars().take_while(|c| *c == ' ' || *c == '\t').map(char::len_utf8).sum::<usize>();
                let to = if code && self.caret != ind { ind } else { ls };
                moved(self, to, false);
            }
            sym::END => {
                let to = self.lines.get(self.line_of(self.caret)).map_or(s.len(), |l| l.1);
                moved(self, to, false);
            }
            sym::BACKSPACE => {
                if self.caret == self.anchor {
                    // In an indent, take a whole indent step.
                    let ps = self.para_start(self.caret);
                    let before = &self.text[ps..self.caret];
                    let n = self.tab_size.max(1);
                    if code && !before.is_empty() && before.chars().all(|c| c == ' ') && !self.use_tabs {
                        let take = match before.len() % n {
                            0 => n,
                            r => r,
                        };
                        self.anchor = self.caret - take.min(before.len());
                    } else {
                        self.anchor = prev(&self.text, self.caret);
                    }
                }
                self.replace_selection("");
            }
            sym::DELETE => {
                if self.caret == self.anchor {
                    self.anchor = next(s, self.caret);
                }
                self.replace_selection("");
            }
            sym::RETURN | sym::KP_ENTER if self.multiline => {
                self.sealed = true;
                self.newline();
            }
            sym::TAB if self.multiline && k.shift => self.dedent(),
            sym::TAB if self.multiline => {
                let (a, b) = self.selection();
                if self.text[a..b].contains('\n') {
                    self.indent();
                } else {
                    let unit = self.indent_unit();
                    self.replace_selection(&unit);
                }
            }
            _ if !k.text.is_empty() && !k.text.chars().any(char::is_control) => {
                let t = k.text.clone();
                self.replace_selection(&t);
            }
            _ => return false,
        }
        true
    }

    /// Lines for `width` (cached until text, width or font change).
    fn layout(&mut self, text: &TextEngine, width: f32) {
        let wrap = self.multiline && self.wrap;
        let key = (self.version, self.text.len(), width.to_bits(), self.px.to_bits(), self.font, wrap, self.tab_size);
        if key == self.layout_key && !self.lines.is_empty() {
            return;
        }
        self.layout_key = key;
        self.lines.clear();
        self.line_para.clear();
        let mut start = 0;
        let mut para = 0u32;
        let s = std::mem::take(&mut self.text);
        for line in s.split('\n') {
            let end = start + line.len();
            if !wrap {
                self.lines.push((start, end));
                self.line_para.push(para);
            } else {
                // One pass: running width, break after the last space.
                let mut a = start;
                let mut x = 0.0;
                let mut space: Option<usize> = None;
                let mut i = start;
                while i < end {
                    let n = next(&s, i);
                    let nx = self.advance(text, x, &s[i..n]);
                    if nx > width && i > a {
                        let cut = space.filter(|&p| p > a).unwrap_or(i);
                        self.lines.push((a, cut));
                        self.line_para.push(para);
                        a = cut;
                        space = None;
                        x = self.advance(text, 0.0, &s[a..n]);
                        i = n;
                        continue;
                    }
                    if s[i..n].chars().all(char::is_whitespace) {
                        space = Some(n);
                    }
                    x = nx;
                    i = n;
                }
                self.lines.push((a, end));
                self.line_para.push(para);
            }
            start = end + 1;
            para += 1;
        }
        self.text = s;
        self.paras = para.max(1);
        if self.lines.is_empty() {
            self.lines.push((0, 0));
            self.line_para.push(0);
        }
    }

    /// Block-comment state at each paragraph start (code with `/* */`).
    fn block_states(&mut self, lang: Lang) {
        if self.block_key == self.version && !self.block_at.is_empty() {
            return;
        }
        self.block_key = self.version;
        self.block_at.clear();
        let mut block = false;
        let mut out = Vec::new();
        let has_block = self.text.contains("/*") || self.text.contains("<!--");
        for line in self.text.split('\n') {
            self.block_at.push(block);
            if has_block {
                syntax::tokens(lang, line, &mut block, &mut out);
            }
        }
    }

    /// Byte index under (`x`, `y`) of the last paint.
    pub fn index_at(&self, text: &TextEngine, x: f32, y: f32) -> usize {
        if self.lines.is_empty() || self.line_h <= 0.0 {
            return self.text.len();
        }
        let line = ((y - self.area.y + self.scroll) / self.line_h).floor().max(0.0) as usize;
        let line = line.min(self.lines.len() - 1);
        self.index_at_x(text, line, x - self.area.x + self.hscroll)
    }

    /// Press at (`x`, `y`): place the caret (Shift extends), start a drag.
    /// `double` selects the word.
    pub fn press(&mut self, text: &TextEngine, x: f32, y: f32, shift: bool, double: bool) {
        let i = self.index_at(text, x, y);
        self.caret = i;
        if double {
            let s = &self.text;
            let mut a = i;
            while a > 0 && s[..a].chars().next_back().is_some_and(word_char) {
                a = prev(s, a);
            }
            let mut e = i;
            while e < s.len() && s[e..].chars().next().is_some_and(word_char) {
                e = next(s, e);
            }
            if a == e {
                e = next(s, e);
            }
            self.anchor = a;
            self.caret = e;
        } else if !shift {
            self.anchor = i;
        }
        self.goal_x = None;
        self.dragging = true;
        self.sealed = true;
    }

    pub fn drag(&mut self, text: &TextEngine, x: f32, y: f32) -> bool {
        if !self.dragging {
            return false;
        }
        self.caret = self.index_at(text, x, y);
        self.reveal = true;
        true
    }

    pub fn release(&mut self) {
        self.dragging = false;
    }

    pub fn scroll_by(&mut self, dy: f32) {
        let max = (self.lines.len() as f32 * self.line_h - self.area.h * 0.5).max(0.0);
        self.scroll = (self.scroll + dy).clamp(0.0, max);
    }

    pub fn scroll_x_by(&mut self, dx: f32) {
        if self.multiline && self.wrap {
            return;
        }
        self.hscroll = (self.hscroll + dx).max(0.0);
    }

    /// Lay out in `area` and draw: gutter, current line, marks, selection,
    /// text, the caret when `focused`. `placeholder` shows while empty.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        area: Rect,
        font: u8,
        px: f32,
        color: Color,
        placeholder: &str,
        focused: bool,
        theme: &Theme,
        text: &mut TextEngine,
        quads: &mut Vec<TextQuad>,
        scene: &mut Scene,
        scale: f32,
    ) {
        self.px = px;
        self.font = font;
        self.line_h = if self.multiline { (px * if self.lang.is_some_and(|l| !l.is_prose()) { 1.5 } else { 1.45 }).round() } else { area.h.max(px * 1.3) };
        // Gutter for line numbers.
        let digits = self.text.matches('\n').count().saturating_add(1).to_string().len().max(2);
        let gutter_w = if self.gutter && self.multiline { text.measure(&"0".repeat(digits), font, px * 0.9) + 26.0 * scale } else { 0.0 };
        let ta = Rect::new(area.x + gutter_w, area.y, area.w - gutter_w, area.h);
        self.area = ta;
        let wrap_w = ta.w - 4.0 * scale;
        self.layout(text, wrap_w);
        let lang = self.lang.filter(|l| *l != Lang::Plain);
        if let Some(l) = lang {
            self.block_states(l);
        }
        let caret_line = self.line_of(self.caret);
        if std::mem::take(&mut self.reveal) {
            let top = caret_line as f32 * self.line_h;
            if top < self.scroll {
                self.scroll = top;
            }
            if top + self.line_h > self.scroll + ta.h {
                self.scroll = top + self.line_h - ta.h;
            }
            if !(self.multiline && self.wrap) {
                let cx = self.x_of(text, self.caret);
                let margin = 24.0 * scale;
                if cx - self.hscroll > ta.w - margin {
                    self.hscroll = cx - ta.w + margin;
                }
                if cx - self.hscroll < margin.min(cx) {
                    self.hscroll = (cx - margin).max(0.0);
                }
            }
        }
        let max = (self.lines.len() as f32 * self.line_h - if self.multiline { ta.h * 0.5 } else { ta.h }).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max);
        if self.multiline && self.wrap {
            self.hscroll = 0.0;
        }

        if self.text.is_empty() {
            quads.clear();
            text.layout(placeholder, font, px, ta.x, ta.y + self.line_h * 0.5 + px * 0.35, theme.roles.on_surface_variant.with_alpha(0.7), quads);
            scene.push_text(quads, Some(ta));
        }
        let (sa, sb) = self.selection();
        let first = (self.scroll / self.line_h).floor().max(0.0) as usize;
        let rows = (ta.h / self.line_h).ceil() as usize + 1;
        let code = lang.is_some_and(|l| !l.is_prose());
        let caret_para = self.line_para.get(caret_line).copied().unwrap_or(0);
        // The current line, softly.
        if focused && code && sa == sb && self.multiline {
            let y = ta.y + caret_line as f32 * self.line_h - self.scroll;
            let r = Rect::new(area.x, y, area.w, self.line_h).intersection(area);
            if !r.is_empty() {
                scene.push_solid(r, 6.0 * scale, theme.roles.on_surface.with_alpha(0.05));
            }
        }
        let mut toks: Vec<(usize, usize, Tok)> = Vec::new();
        let mut toks_para = u32::MAX;
        let mut para_start = 0usize;
        let mut widest = 0.0f32;
        let pal = lang.map(|_| Palette::new(theme, color));
        for li in first..(first + rows).min(self.lines.len()) {
            let (a, b) = self.lines[li];
            let para = self.line_para[li];
            let y = ta.y + li as f32 * self.line_h - self.scroll;
            let x0 = ta.x - self.hscroll;
            // Line number on a paragraph's first visual line.
            if gutter_w > 0.0 && (li == 0 || self.line_para[li - 1] != para) {
                let num = (para + 1).to_string();
                let npx = px * 0.9;
                let w = text.measure(&num, font, npx);
                let c = if para == caret_para && focused { theme.roles.primary } else { theme.roles.on_surface_variant.with_alpha(0.55) };
                quads.clear();
                text.layout(&num, font, npx, area.x + gutter_w - 14.0 * scale - w, y + self.line_h * 0.5 + npx * 0.35, c, quads);
                scene.push_text(quads, Some(Rect::new(area.x, area.y, gutter_w, area.h)));
            }
            // Search marks and the selection on this line.
            for &(ma, mb) in self.marks.iter().filter(|m| m.1 > a && m.0 < b.max(a + 1)) {
                let xa = self.advance(text, 0.0, &self.text[a..ma.max(a)]);
                let xb = self.advance(text, 0.0, &self.text[a..mb.min(b)]);
                let r = Rect::new(x0 + xa, y + 1.0 * scale, (xb - xa).max(2.0 * scale), self.line_h - 2.0 * scale).intersection(ta);
                if !r.is_empty() {
                    scene.push_solid(r, 4.0 * scale, theme.roles.tertiary.with_alpha(0.32));
                }
            }
            if sb > sa && sa <= b && sb >= a {
                let xa = self.advance(text, 0.0, &self.text[a..sa.max(a)]);
                let xb = if sb > b { self.advance(text, 0.0, &self.text[a..b]) + px * 0.4 } else { self.advance(text, 0.0, &self.text[a..sb]) };
                let r = Rect::new(x0 + xa, y, (xb - xa).max(1.0), self.line_h).intersection(ta);
                if !r.is_empty() {
                    scene.push_solid(r, 4.0 * scale, theme.roles.primary.with_alpha(0.28));
                }
            }
            if b <= a {
                continue;
            }
            let base_y = y + self.line_h * 0.5 + px * 0.35;
            match lang {
                Some(l) => {
                    if toks_para != para {
                        toks_para = para;
                        para_start = self.para_start(a);
                        let pe = self.para_end(a);
                        let mut block = self.block_at.get(para as usize).copied().unwrap_or(false);
                        syntax::tokens(l, &self.text[para_start..pe], &mut block, &mut toks);
                    }
                    let mut x = 0.0;
                    for &(ta_, tb_, tok) in &toks {
                        let (s, e) = ((para_start + ta_).max(a), (para_start + tb_).min(b));
                        if e <= s {
                            continue;
                        }
                        let piece = &self.text[s..e];
                        let c = pal.as_ref().map_or(color, |p| p.of(tok));
                        if x0 + x > ta.right() {
                            break;
                        }
                        if piece.contains('\t') {
                            for (k, part) in piece.split('\t').enumerate() {
                                if k > 0 {
                                    x = self.advance(text, x, "\t");
                                }
                                if !part.is_empty() {
                                    quads.clear();
                                    x += text.layout(part, font, px, x0 + x, base_y, c, quads);
                                    scene.push_text(quads, Some(ta));
                                }
                            }
                        } else if !piece.trim().is_empty() {
                            quads.clear();
                            x += text.layout(piece, font, px, x0 + x, base_y, c, quads);
                            scene.push_text(quads, Some(ta));
                        } else {
                            x = self.advance(text, x, piece);
                        }
                    }
                    widest = widest.max(x);
                }
                None => {
                    let line = &self.text[a..b];
                    let mut x = 0.0;
                    for (k, part) in line.split('\t').enumerate() {
                        if k > 0 {
                            x = self.advance(text, x, "\t");
                        }
                        if !part.is_empty() {
                            quads.clear();
                            x += text.layout(part, font, px, x0 + x, base_y, color, quads);
                            scene.push_text(quads, Some(ta));
                        }
                    }
                    widest = widest.max(x);
                }
            }
        }
        if !(self.multiline && self.wrap) {
            // Don't scroll sideways past the longest visible line.
            let cx = self.x_of(text, self.caret);
            let limit = (widest.max(cx) - ta.w * 0.5).max(0.0);
            self.hscroll = self.hscroll.min(limit);
        }
        if focused {
            let x = ta.x + self.x_of(text, self.caret) - self.hscroll;
            let y = ta.y + caret_line as f32 * self.line_h - self.scroll;
            let caret = Rect::new(x - scale, y + self.line_h * 0.15, 2.0 * scale, self.line_h * 0.7);
            if caret.y >= ta.y - 1.0 && caret.bottom() <= ta.bottom() + 1.0 && caret.x >= ta.x - 2.0 * scale && caret.x <= ta.right() {
                scene.push_solid(caret, scale, theme.roles.primary);
            }
        }
    }
}

/// All matches of `needle` in `hay` (byte ranges), case-insensitive unless
/// `case`. Capped so a one-letter search in a big file stays quick.
pub fn find_all(hay: &str, needle: &str, case: bool) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    if needle.is_empty() {
        return out;
    }
    if case {
        let mut at = 0;
        while let Some(p) = hay[at..].find(needle) {
            out.push((at + p, at + p + needle.len()));
            at += p + needle.len().max(1);
            if out.len() >= 5000 {
                break;
            }
        }
        return out;
    }
    // Lowercasing can change byte lengths (rare); compare char by char.
    let n: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let idx: Vec<(usize, char)> = hay.char_indices().collect();
    let mut i = 0;
    while i < idx.len() {
        let mut j = 0;
        let mut k = i;
        while j < n.len() && k < idx.len() {
            let mut lc = idx[k].1.to_lowercase();
            let c = lc.next().unwrap_or(idx[k].1);
            if c != n[j] {
                break;
            }
            j += 1;
            k += 1;
        }
        if j == n.len() {
            let end = idx.get(k).map_or(hay.len(), |x| x.0);
            out.push((idx[i].0, end));
            i = k.max(i + 1);
            if out.len() >= 5000 {
                break;
            }
        } else {
            i += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(sym: u32, text: &str) -> Key {
        Key { sym, text: text.into(), ctrl: false, shift: false, alt: false, repeat: false }
    }

    fn engine() -> TextEngine {
        TextEngine::new(256)
    }

    #[test]
    fn words_and_boundaries_respect_utf8() {
        let s = "zażółć gęślą jaźń";
        assert_eq!(word_right(s, 0), "zażółć ".len());
        assert_eq!(word_left(s, s.len()), "zażółć gęślą ".len());
        assert_eq!(prev(s, "za".len() + 'ż'.len_utf8()), 2);
    }

    #[test]
    fn typing_replaces_the_selection_and_single_lines_drop_newlines() {
        let mut t = TextEdit::new("hello world", false);
        t.anchor = 0;
        t.caret = 5;
        t.insert("bye\nnow");
        assert_eq!(t.text, "bye now world");
        assert_eq!(t.caret, "bye now".len());
    }

    #[test]
    fn undo_goes_word_by_word_and_redo_comes_back() {
        let e = engine();
        let mut t = TextEdit::new("", true);
        for c in "ab cd".chars() {
            t.key(&e, &key(c as u32, &c.to_string()));
        }
        assert_eq!(t.text, "ab cd");
        assert!(t.undo());
        assert_eq!(t.text, "ab");
        assert!(t.undo());
        assert_eq!(t.text, "");
        assert!(t.redo());
        assert!(t.redo());
        assert_eq!(t.text, "ab cd");
        assert_eq!(t.caret, 5);
    }

    #[test]
    fn code_enter_keeps_indent_and_splits_braces() {
        let e = engine();
        let mut t = TextEdit::new("fn x() {}", true);
        t.lang = Some(Lang::Rust);
        t.caret = 8;
        t.anchor = 8;
        t.key(&e, &key(sym::RETURN, "\r"));
        assert_eq!(t.text, "fn x() {\n    \n}");
        assert_eq!(t.caret, "fn x() {\n    ".len());
        t.key(&e, &key(sym::RETURN, "\r"));
        assert_eq!(t.text, "fn x() {\n    \n    \n}");
    }

    #[test]
    fn block_indent_dedent_and_comment_toggle() {
        let mut t = TextEdit::new("a\nb\nc", true);
        t.lang = Some(Lang::Shell);
        t.anchor = 0;
        t.caret = 3; // a\nb
        t.indent();
        assert_eq!(t.text, "    a\n    b\nc");
        t.dedent();
        assert_eq!(t.text, "a\nb\nc");
        t.toggle_comment();
        assert_eq!(t.text, "# a\n# b\nc");
        t.toggle_comment();
        assert_eq!(t.text, "a\nb\nc");
        assert!(t.undo());
        assert_eq!(t.text, "# a\n# b\nc");
    }

    #[test]
    fn lines_move_and_duplicate() {
        let mut t = TextEdit::new("one\ntwo\nthree", true);
        t.lang = Some(Lang::Rust);
        t.caret = 5;
        t.anchor = 5;
        t.move_lines(true);
        assert_eq!(t.text, "two\none\nthree");
        assert_eq!(&t.text[t.caret..t.caret + 2], "wo");
        t.duplicate_lines();
        assert_eq!(t.text, "two\ntwo\none\nthree");
    }

    #[test]
    fn finds_case_insensitively_with_utf8() {
        let m = find_all("Zażółć ZAŻÓŁĆ x", "żółć", false);
        assert_eq!(m.len(), 2);
        assert_eq!(&"Zażółć ZAŻÓŁĆ x"[m[1].0..m[1].1], "ŻÓŁĆ");
        assert_eq!(find_all("aaa", "a", true).len(), 3);
    }
}
