//! The spreadsheet without its window: cells, formulas, `.xlsx` and `.csv`.

use crate::office::{self, escape, Node, Package};
use leafy_core::Color;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Row, column, from 0.
pub type At = (u32, u32);
pub const ROWS: u32 = 100_000;
pub const COLS: u32 = 702;

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Empty,
    Num(f64),
    Text(String),
    Bool(bool),
    /// `#DIV/0!` and its kin.
    Err(&'static str),
}

pub const DIV: &str = "#DIV/0!";
pub const NAME: &str = "#NAME?";
pub const VALUE: &str = "#VALUE!";
pub const REF: &str = "#REF!";
pub const NA: &str = "#N/A";
pub const NUM: &str = "#NUM!";
pub const LOOP: &str = "#LOOP!";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Kind {
    #[default]
    Auto,
    Number,
    Percent,
    Money,
    Date,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    /// 0 = by content, 1 = left, 2 = centre, 3 = right.
    pub align: u8,
    pub kind: Kind,
    /// Digits after the point.
    pub digits: u8,
    pub ink: Option<Color>,
    pub fill: Option<Color>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    /// As typed: a number, words, or a formula after `=`.
    pub input: String,
    pub style: Style,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub cells: BTreeMap<At, Cell>,
    /// Columns of another width than usual, in points of the window.
    pub widths: BTreeMap<u32, f32>,
}

impl Sheet {
    pub fn new(name: &str) -> Sheet {
        Sheet { name: name.into(), cells: BTreeMap::new(), widths: BTreeMap::new() }
    }
    pub fn end(&self) -> At {
        self.cells.iter().filter(|c| !c.1.input.is_empty()).fold((0, 0), |e, (a, _)| (e.0.max(a.0), e.1.max(a.1)))
    }
}

/// 0 → A, 26 → AA.
pub fn letters(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

pub fn place((r, c): At) -> String {
    format!("{}{}", letters(c), r + 1)
}

/// `$B$12` → where, and which parts are fixed.
fn address(s: &str) -> Option<(At, bool, bool)> {
    let (s, fixed_c) = s.strip_prefix('$').map_or((s, false), |r| (r, true));
    let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    let (l, d) = s.split_at(n);
    let (d, fixed_r) = d.strip_prefix('$').map_or((d, false), |r| (r, true));
    if l.is_empty() || l.len() > 3 || d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let c = l.bytes().fold(0, |v, b| v * 26 + (b.to_ascii_uppercase() - b'A') as u32 + 1) - 1;
    let r = d.parse::<u32>().ok()?.checked_sub(1)?;
    (r < ROWS && c < COLS).then_some(((r, c), fixed_r, fixed_c))
}

// ---------------------------------------------------------------- dates

/// Days since 30.12.1899, as spreadsheets count.
pub fn day_number(y: i64, m: i64, d: i64) -> f64 {
    let (y, m) = (y + (m - 1).div_euclid(12), (m - 1).rem_euclid(12) + 1);
    let yy = if m <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    (era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468 + 25_569) as f64
}

/// Year, month, day.
pub fn day_of(n: f64) -> (i64, i64, i64) {
    let z = n.floor() as i64 - 25_569 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

fn read_date(s: &str) -> Option<f64> {
    let sep = s.chars().find(|c| !c.is_ascii_digit()).filter(|c| matches!(c, '-' | '.' | '/'))?;
    let p: Vec<i64> = s.split(sep).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [a, b, c] = p[..] else { return None };
    let (y, m, d) = if a > 31 { (a, b, c) } else { (c, b, a) };
    ((1900..=9999).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) && day_of(day_number(y, m, d)) == (y, m, d)).then(|| day_number(y, m, d))
}

/// `1,234,567.8` without the commas; anything else as it is.
pub fn no_commas(s: &str) -> String {
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let body = s.trim().trim_matches(|c: char| !c.is_ascii_digit());
    let (whole, part) = body.split_once('.').unwrap_or((body, "0"));
    let mut groups = whole.split(',');
    let first = groups.next().unwrap_or("");
    let rest: Vec<&str> = groups.collect();
    let good = digits(first) && first.len() <= 3 && !rest.is_empty() && rest.iter().all(|g| g.len() == 3 && digits(g)) && (part.is_empty() || digits(part));
    if good { s.replace(',', "") } else { s.to_string() }
}

/// What was typed, when it is no formula, and the kind it asks for.
pub fn typed(s: &str) -> (Val, Kind) {
    let t = s.trim();
    if t.is_empty() {
        return (if s.is_empty() { Val::Empty } else { Val::Text(s.into()) }, Kind::Auto);
    }
    if let Some(t) = s.strip_prefix('\'') {
        return (Val::Text(t.into()), Kind::Auto);
    }
    let number = |t: &str| -> Option<f64> {
        // `1 234,5` and `1234.5`; one separator only.
        let t: String = t.chars().filter(|c| !matches!(c, ' ' | '\u{a0}' | '\u{202f}')).collect();
        let t = if t.contains('.') || t.matches(',').count() > 1 { no_commas(&t) } else { t.replacen(',', ".", 1) };
        (t.bytes().any(|b| b.is_ascii_digit()) && t.bytes().all(|b| b.is_ascii_digit() || b"+-.eE".contains(&b))).then(|| t.parse().ok()).flatten()
    };
    if let Some(v) = number(t) {
        return (Val::Num(v), Kind::Auto);
    }
    if let Some(v) = t.strip_suffix('%').and_then(number) {
        return (Val::Num(v / 100.0), Kind::Percent);
    }
    for sign in ["zł", "€", "$", "£", "Kč", "₴", "₽"] {
        if let Some(v) = t.strip_suffix(sign).or(t.strip_prefix(sign)).and_then(number) {
            return (Val::Num(v), Kind::Money);
        }
    }
    if let Some(v) = read_date(t) {
        return (Val::Num(v), Kind::Date);
    }
    match t.to_uppercase().as_str() {
        "TRUE" | "PRAWDA" => (Val::Bool(true), Kind::Auto),
        "FALSE" | "FAŁSZ" => (Val::Bool(false), Kind::Auto),
        _ => (Val::Text(s.into()), Kind::Auto),
    }
}

fn grouped(v: f64, digits: usize, comma: bool) -> String {
    let s = format!("{:.digits$}", v.abs());
    let (whole, part) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(if comma { '\u{a0}' } else { ',' });
        }
        out.push(c);
    }
    let zero = s.bytes().all(|b| matches!(b, b'0' | b'.'));
    format!("{}{out}{}{part}", if v < 0.0 && !zero { "-" } else { "" }, if part.is_empty() { "" } else if comma { "," } else { "." })
}

/// How a value looks. `comma`: decimals after a comma.
pub fn shown(v: &Val, style: &Style, comma: bool, money: &str) -> String {
    let v = match v {
        Val::Empty => return String::new(),
        Val::Text(t) => return t.clone(),
        Val::Bool(b) => return if *b { "TRUE" } else { "FALSE" }.into(),
        Val::Err(e) => return e.to_string(),
        Val::Num(v) => *v,
    };
    let d = style.digits as usize;
    match style.kind {
        Kind::Auto => {
            // Fifteen digits hide what binary fractions add (0.1 + 0.2).
            let mut s = if v != 0.0 && (v.abs() >= 1e15 || v.abs() < 1e-9) { format!("{v:.6e}") } else { format!("{:.*}", (14 - v.abs().max(1.0).log10() as i32).clamp(0, 10) as usize, v) };
            if s.contains('.') && !s.contains('e') {
                s.truncate(s.trim_end_matches('0').trim_end_matches('.').len());
            }
            if s == "-0" {
                s = "0".into();
            }
            if comma { s.replace('.', ",") } else { s }
        }
        Kind::Number => grouped(v, d, comma),
        Kind::Percent => grouped(v * 100.0, d, comma) + "%",
        Kind::Money => match money {
            "$" | "£" => format!("{money}{}", grouped(v, d.max(2), comma)),
            m => format!("{}\u{a0}{m}", grouped(v, d.max(2), comma)),
        },
        Kind::Date => {
            let (y, m, dd) = day_of(v);
            if comma { format!("{dd:02}.{m:02}.{y}") } else { format!("{y}-{m:02}-{dd:02}") }
        }
    }
}

// ---------------------------------------------------------------- formulas

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Num(f64),
    Text(String),
    /// A name or a cell; with the sheet before `!`.
    Word(Option<String>, String),
    Op(&'static str),
}

const OPS: [&str; 17] = ["<=", ">=", "<>", "+", "-", "*", "/", "^", "&", "=", "<", ">", "(", ")", ":", "%", ";"];

/// Tokens and where each stands in `s`.
fn tokens(s: &str, comma: bool) -> Option<Vec<(Tok, std::ops::Range<usize>)>> {
    let mut out: Vec<(Tok, std::ops::Range<usize>)> = Vec::new();
    let mut i = 0;
    // `;` between arguments leaves `,` to decimals, as in Poland.
    let decimal_comma = comma || s.contains(';');
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next()?;
        let from = i;
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && rest[1..].starts_with(|c: char| c.is_ascii_digit())) {
            let b = rest.as_bytes();
            let mut n = 0;
            let mut point = false;
            while n < b.len() {
                let dot = b[n] == b'.' || (decimal_comma && b[n] == b',');
                let exp = matches!(b[n], b'e' | b'E') && b.get(n + 1).is_some_and(|c| c.is_ascii_digit() || (matches!(c, b'+' | b'-') && b.get(n + 2).is_some_and(u8::is_ascii_digit)));
                if b[n].is_ascii_digit() || (dot && !point) {
                    point |= dot;
                    n += 1;
                } else if exp {
                    n += 2;
                } else {
                    break;
                }
            }
            out.push((Tok::Num(rest[..n].replace(',', ".").parse().ok()?), from..from + n));
            i += n;
        } else if c == '"' {
            let mut text = String::new();
            let mut it = rest[1..].char_indices().peekable();
            let mut end = None;
            while let Some((k, c)) = it.next() {
                if c != '"' {
                    text.push(c);
                } else if it.peek().is_some_and(|n| n.1 == '"') {
                    text.push('"');
                    it.next();
                } else {
                    end = Some(k + 2);
                    break;
                }
            }
            i += end?;
            out.push((Tok::Text(text), from..i));
        } else if c.is_alphabetic() || matches!(c, '$' | '_' | '\'') {
            let mut sheet = None;
            let mut rest = rest;
            if c == '\'' {
                let end = rest[1..].find("'!")? + 1;
                sheet = Some(rest[1..end].to_string());
                rest = &rest[end + 2..];
            }
            let word = |r: &str| r.find(|c: char| !(c.is_alphanumeric() || matches!(c, '$' | '_' | '.'))).unwrap_or(r.len());
            let mut n = word(rest);
            if sheet.is_none() && rest[n..].starts_with('!') {
                sheet = Some(rest[..n].to_string());
                rest = &rest[n + 1..];
                n = word(rest);
            }
            if n == 0 {
                return None;
            }
            i = s.len() - rest.len() + n;
            out.push((Tok::Word(sheet, rest[..n].to_string()), from..i));
        } else {
            let op = if c == ',' { ";" } else { OPS.iter().find(|o| rest.starts_with(**o))? };
            i += if c == ',' { 1 } else { op.len() };
            out.push((Tok::Op(op), from..i));
        }
    }
    Some(out)
}

/// `input` moved by rows and columns, as when a cell is copied: what has no
/// `$` moves along.
pub fn moved(input: &str, by: (i64, i64)) -> String {
    let Some(body) = input.strip_prefix('=') else { return input.to_string() };
    let Some(toks) = tokens(body, false) else { return input.to_string() };
    let mut out = String::from("=");
    let mut at = 0;
    for (t, r) in toks {
        let Tok::Word(_, w) = &t else { continue };
        let Some(((row, col), fr, fc)) = address(w).filter(|_| !body[r.end..].trim_start().starts_with('(')) else { continue };
        let start = r.end - w.len();
        out += &body[at..start];
        let (row, col) = (if fr { row as i64 } else { row as i64 + by.0 }, if fc { col as i64 } else { col as i64 + by.1 });
        if row < 0 || col < 0 || row >= ROWS as i64 || col >= COLS as i64 {
            out += REF;
        } else {
            out += &format!("{}{}{}{}", if fc { "$" } else { "" }, letters(col as u32), if fr { "$" } else { "" }, row + 1);
        }
        at = r.end;
    }
    out + &body[at..]
}

/// What a part of a formula is worth: a value, or a block of cells.
enum Got {
    One(Val),
    Block(usize, At, At),
}

type Res = Result<Val, &'static str>;

fn num(v: &Val) -> Result<f64, &'static str> {
    match v {
        Val::Num(n) => Ok(*n),
        Val::Empty => Ok(0.0),
        Val::Bool(b) => Ok(*b as u8 as f64),
        Val::Text(t) => if let (Val::Num(n), _) = typed(t) { Ok(n) } else { Err(VALUE) },
        Val::Err(e) => Err(e),
    }
}

fn truth(v: &Val) -> Result<bool, &'static str> {
    match v {
        Val::Bool(b) => Ok(*b),
        v => num(v).map(|n| n != 0.0),
    }
}

fn text(v: &Val) -> Result<String, &'static str> {
    if let Val::Err(e) = v { Err(e) } else { Ok(shown(v, &Style::default(), false, "")) }
}

pub fn compare(a: &Val, b: &Val) -> std::cmp::Ordering {
    let rank = |v: &Val| match v { Val::Num(_) | Val::Empty => 0, Val::Text(_) => 1, _ => 2 };
    match (a, b) {
        (Val::Text(a), Val::Text(b)) => a.to_lowercase().cmp(&b.to_lowercase()),
        (Val::Text(a), Val::Empty) => a.is_empty().cmp(&false).reverse(),
        (Val::Empty, Val::Text(b)) => false.cmp(&b.is_empty()),
        (a, b) if rank(a) == rank(b) => num(a).unwrap_or(0.0).total_cmp(&num(b).unwrap_or(0.0)),
        (a, b) => rank(a).cmp(&rank(b)),
    }
}

/// `>10`, `<>abc`, `tak*` of COUNTIF and SUMIF.
fn fits(v: &Val, rule: &Val) -> bool {
    use std::cmp::Ordering::*;
    let Val::Text(r) = rule else { return !matches!(v, Val::Empty) && compare(v, rule) == Equal };
    let (op, rest) = ["<=", ">=", "<>", "<", ">", "="].iter().find_map(|o| r.strip_prefix(o).map(|x| (*o, x))).unwrap_or(("=", r));
    let want = typed(rest).0;
    if let (Val::Text(p), "=" | "<>") = (&want, op) {
        fn like(p: &[char], s: &[char]) -> bool {
            match p.first() {
                None => s.is_empty(),
                Some('*') => (0..=s.len()).any(|i| like(&p[1..], &s[i..])),
                Some('?') => !s.is_empty() && like(&p[1..], &s[1..]),
                Some(c) => s.first() == Some(c) && like(&p[1..], &s[1..]),
            }
        }
        let low = |s: &str| s.to_lowercase().chars().collect::<Vec<_>>();
        let same = matches!(v, Val::Text(t) if like(&low(p), &low(t)));
        return same == (op == "=");
    }
    if op == "<>" {
        return compare(v, &want) != Equal;
    }
    if matches!(v, Val::Empty) || std::mem::discriminant(v) != std::mem::discriminant(&want) {
        return false;
    }
    let o = compare(v, &want);
    match op { "<=" => o != Greater, ">=" => o != Less, "<" => o == Less, ">" => o == Greater, _ => o == Equal }
}

/// Functions, in English and Polish.
const NAMES: [(&str, &str); 52] = [
    ("SUM", "SUMA"), ("AVERAGE", "ŚREDNIA"), ("MIN", "MIN"), ("MAX", "MAX"), ("COUNT", "ILE.LICZB"), ("COUNTA", "ILE.NIEPUSTYCH"),
    ("COUNTBLANK", "LICZ.PUSTE"), ("PRODUCT", "ILOCZYN"), ("MEDIAN", "MEDIANA"), ("STDEV", "ODCH.STANDARDOWE"), ("IF", "JEŻELI"),
    ("AND", "ORAZ"), ("OR", "LUB"), ("NOT", "NIE"), ("IFERROR", "JEŻELI.BŁĄD"), ("ROUND", "ZAOKR"), ("ROUNDUP", "ZAOKR.GÓRA"),
    ("ROUNDDOWN", "ZAOKR.DÓŁ"), ("INT", "ZAOKR.DO.CAŁK"), ("ABS", "MODUŁ.LICZBY"), ("SQRT", "PIERWIASTEK"), ("POWER", "POTĘGA"), ("MOD", "MOD"),
    ("PI", "PI"), ("EXP", "EXP"), ("LN", "LN"), ("LOG", "LOG"), ("LOG10", "LOG10"), ("SIN", "SIN"), ("COS", "COS"), ("TAN", "TAN"), ("RAND", "LOS"),
    ("COUNTIF", "LICZ.JEŻELI"), ("SUMIF", "SUMA.JEŻELI"), ("AVERAGEIF", "ŚREDNIA.JEŻELI"), ("VLOOKUP", "WYSZUKAJ.PIONOWO"),
    ("INDEX", "INDEKS"), ("MATCH", "PODAJ.POZYCJĘ"), ("LEN", "DŁ"), ("UPPER", "LITERY.WIELKIE"), ("LOWER", "LITERY.MAŁE"), ("LEFT", "LEWY"),
    ("RIGHT", "PRAWY"), ("MID", "FRAGMENT.TEKSTU"), ("TRIM", "USUŃ.ZBĘDNE.ODSTĘPY"), ("CONCATENATE", "ZŁĄCZ.TEKSTY"), ("TODAY", "DZIŚ"),
    ("DATE", "DATA"), ("YEAR", "ROK"), ("MONTH", "MIESIĄC"), ("DAY", "DZIEŃ"), ("WEEKDAY", "DZIEŃ.TYG"),
];

/// Names to offer while typing.
pub fn functions(start: &str, polish: bool) -> Vec<&'static str> {
    let start = start.to_uppercase();
    NAMES.iter().map(|n| if polish { n.1 } else { n.0 }).filter(|n| n.starts_with(&start)).collect()
}

/// A formula as files keep it: English names, points in numbers and commas
/// between arguments. `comma`: it was typed with decimals after a comma.
pub fn stored(input: &str, comma: bool) -> String {
    renamed(input, comma, |n| n.0, false)
}

/// A kept formula as the user writes it.
pub fn displayed(input: &str, polish: bool, comma: bool) -> String {
    renamed(input, false, |n| if polish { n.1 } else { n.0 }, comma)
}

fn renamed(input: &str, from_comma: bool, name: impl Fn(&(&'static str, &'static str)) -> &'static str, to_comma: bool) -> String {
    let Some(body) = input.strip_prefix('=') else { return input.to_string() };
    let Some(toks) = tokens(body, from_comma) else { return input.to_string() };
    let mut out = String::from("=");
    let mut at = 0;
    for (t, r) in toks {
        let new = match t {
            Tok::Word(None, w) if body[r.end..].trim_start().starts_with('(') => {
                let up = w.to_uppercase();
                let Some(n) = NAMES.iter().find(|n| n.0 == up || n.1 == up) else { continue };
                name(n).to_string()
            }
            Tok::Op(";") => if to_comma { ";" } else { "," }.into(),
            Tok::Num(_) => if to_comma { body[r.clone()].replace('.', ",") } else { body[r.clone()].replace(',', ".") },
            _ => continue,
        };
        out += &body[at..r.start];
        out += &new;
        at = r.end;
    }
    out + &body[at..]
}

/// `input` (of sheet `own`) after `n` rows (or columns) were put in before
/// `at` on the sheet `name`, or taken out when `n` is negative.
pub fn shifted(input: &str, own: bool, name: &str, rows: bool, at: u32, n: i64) -> String {
    let Some(body) = input.strip_prefix('=') else { return input.to_string() };
    let Some(toks) = tokens(body, false) else { return input.to_string() };
    let mut out = String::from("=");
    let mut done = 0;
    let gone = at as i64 - n.min(0);
    for (i, (t, r)) in toks.iter().enumerate() {
        let is = |j: usize, o: &str| matches!(toks.get(j), Some((Tok::Op(x), _)) if *x == o);
        let Tok::Word(sheet, w) = t else { continue };
        // The end of a range has the sheet of its start.
        let sheet = if i > 1 && is(i - 1, ":") { match &toks[i - 2].0 { Tok::Word(s, _) => s, _ => sheet } } else { sheet };
        if !sheet.as_ref().map_or(own, |s| s.eq_ignore_ascii_case(name)) || is(i + 1, "(") {
            continue;
        }
        let Some(((row, col), fr, fc)) = address(w) else { continue };
        let v = if rows { row } else { col } as i64;
        let new = match v {
            v if v < at as i64 => v,
            v if n > 0 || v >= gone => v + n,
            // Taken out: a range gets shorter, a single cell is lost.
            _ if is(i + 1, ":") => at as i64,
            _ if i > 0 && is(i - 1, ":") => at as i64 - 1,
            _ => -1,
        };
        let (row, col) = if rows { (new, col as i64) } else { (row as i64, new) };
        out += &body[done..r.end - w.len()];
        if row < 0 || col < 0 || row >= ROWS as i64 || col >= COLS as i64 {
            out += REF;
        } else {
            out += &format!("{}{}{}{}", if fc { "$" } else { "" }, letters(col as u32), if fr { "$" } else { "" }, row + 1);
        }
        done = r.end;
    }
    out + &body[done..]
}

/// Computes cells of a book, each once.
pub struct Calc<'a> {
    sheets: &'a [Sheet],
    done: RefCell<HashMap<(usize, At), Val>>,
    busy: RefCell<HashSet<(usize, At)>>,
}

struct Reader<'c, 'a> {
    calc: &'c Calc<'a>,
    sheet: usize,
    toks: Vec<Tok>,
    i: usize,
}

impl<'a> Calc<'a> {
    pub fn new(sheets: &'a [Sheet]) -> Calc<'a> {
        Calc { sheets, done: Default::default(), busy: Default::default() }
    }

    /// Every formula of the book, from the top: a long column of running
    /// totals never gets deep.
    pub fn all(sheets: &[Sheet]) -> HashMap<(usize, At), Val> {
        let c = Calc::new(sheets);
        for (i, s) in sheets.iter().enumerate() {
            for (at, _) in s.cells.iter().filter(|(_, c)| c.input.starts_with('=')) {
                c.value(i, *at);
            }
        }
        c.done.into_inner()
    }

    pub fn value(&self, sheet: usize, at: At) -> Val {
        let Some(cell) = self.sheets.get(sheet).and_then(|s| s.cells.get(&at)) else { return Val::Empty };
        let Some(f) = cell.input.strip_prefix('=').filter(|f| !f.trim().is_empty()) else { return typed(&cell.input).0 };
        if let Some(v) = self.done.borrow().get(&(sheet, at)) {
            return v.clone();
        }
        // (Also a limit for very long chains: the stack is finite.)
        if self.busy.borrow().len() > 400 || !self.busy.borrow_mut().insert((sheet, at)) {
            return Val::Err(LOOP);
        }
        let v = self.formula(sheet, f);
        self.busy.borrow_mut().remove(&(sheet, at));
        self.done.borrow_mut().insert((sheet, at), v.clone());
        v
    }

    pub fn formula(&self, sheet: usize, f: &str) -> Val {
        let Some(toks) = tokens(f, false) else { return Val::Err(NAME) };
        let mut r = Reader { calc: self, sheet, toks: toks.into_iter().map(|t| t.0).collect(), i: 0 };
        let v = r.compare(0).and_then(|g| r.one(g));
        match v {
            Ok(Val::Empty) => Val::Num(0.0),
            Ok(Val::Num(n)) if !n.is_finite() => Val::Err(NUM),
            Ok(_) if r.i < r.toks.len() => Val::Err(NAME),
            Ok(v) => v,
            Err(e) => Val::Err(e),
        }
    }
}

impl Reader<'_, '_> {
    fn op(&mut self, all: &[&'static str]) -> Option<&'static str> {
        match self.toks.get(self.i) {
            Some(Tok::Op(o)) if all.contains(o) => {
                self.i += 1;
                Some(o)
            }
            _ => None,
        }
    }

    fn one(&self, g: Got) -> Res {
        match g {
            Got::One(Val::Err(e)) => Err(e),
            Got::One(v) => Ok(v),
            Got::Block(s, a, b) if a == b => match self.calc.value(s, a) {
                Val::Err(e) => Err(e),
                v => Ok(v),
            },
            Got::Block(..) => Err(VALUE),
        }
    }

    fn compare(&mut self, deep: u32) -> Result<Got, &'static str> {
        use std::cmp::Ordering::*;
        if deep > 60 {
            return Err(VALUE);
        }
        let mut a = self.join(deep)?;
        while let Some(o) = self.op(&["<=", ">=", "<>", "=", "<", ">"]) {
            let b = self.join(deep)?;
            let c = compare(&self.one(a)?, &self.one(b)?);
            a = Got::One(Val::Bool(match o { "<=" => c != Greater, ">=" => c != Less, "<>" => c != Equal, "=" => c == Equal, "<" => c == Less, _ => c == Greater }));
        }
        Ok(a)
    }
    fn join(&mut self, deep: u32) -> Result<Got, &'static str> {
        let mut a = self.sum(deep)?;
        while self.op(&["&"]).is_some() {
            let b = self.sum(deep)?;
            a = Got::One(Val::Text(text(&self.one(a)?)? + &text(&self.one(b)?)?));
        }
        Ok(a)
    }
    fn sum(&mut self, deep: u32) -> Result<Got, &'static str> {
        let mut a = self.product(deep)?;
        while let Some(o) = self.op(&["+", "-"]) {
            let b = self.product(deep)?;
            let (x, y) = (num(&self.one(a)?)?, num(&self.one(b)?)?);
            a = Got::One(Val::Num(if o == "+" { x + y } else { x - y }));
        }
        Ok(a)
    }
    fn product(&mut self, deep: u32) -> Result<Got, &'static str> {
        let mut a = self.power(deep)?;
        while let Some(o) = self.op(&["*", "/"]) {
            let b = self.power(deep)?;
            let (x, y) = (num(&self.one(a)?)?, num(&self.one(b)?)?);
            if o == "/" && y == 0.0 {
                return Err(DIV);
            }
            a = Got::One(Val::Num(if o == "*" { x * y } else { x / y }));
        }
        Ok(a)
    }
    fn power(&mut self, deep: u32) -> Result<Got, &'static str> {
        // (A minus binds tighter than `^` in spreadsheets: -2^2 is 4.)
        let mut a = self.sign(deep)?;
        while self.op(&["^"]).is_some() {
            let b = self.sign(deep)?;
            a = Got::One(Val::Num(num(&self.one(a)?)?.powf(num(&self.one(b)?)?)));
        }
        Ok(a)
    }
    fn sign(&mut self, deep: u32) -> Result<Got, &'static str> {
        let mut minus = false;
        let mut any = false;
        while let Some(o) = self.op(&["+", "-"]) {
            minus ^= o == "-";
            any = true;
        }
        let mut a = self.atom(deep)?;
        while self.op(&["%"]).is_some() {
            a = Got::One(Val::Num(num(&self.one(a)?)? / 100.0));
        }
        if any {
            let v = num(&self.one(a)?)?;
            a = Got::One(Val::Num(if minus { -v } else { v }));
        }
        Ok(a)
    }

    fn atom(&mut self, deep: u32) -> Result<Got, &'static str> {
        let t = self.toks.get(self.i).cloned().ok_or(NAME)?;
        self.i += 1;
        match t {
            Tok::Num(n) => Ok(Got::One(Val::Num(n))),
            Tok::Text(t) => Ok(Got::One(Val::Text(t))),
            Tok::Op("(") => {
                let v = self.compare(deep + 1)?;
                self.op(&[")"]).ok_or(NAME)?;
                Ok(v)
            }
            Tok::Word(sheet, w) => {
                let sheet = match sheet {
                    Some(n) => self.calc.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(&n)).ok_or(REF)?,
                    None => self.sheet,
                };
                if self.toks.get(self.i) == Some(&Tok::Op("(")) {
                    self.i += 1;
                    return self.call(&w.to_uppercase(), deep + 1).map(Got::One);
                }
                if let Some((a, ..)) = address(&w) {
                    let mut b = a;
                    if self.op(&[":"]).is_some() {
                        let Some(Tok::Word(None, w)) = self.toks.get(self.i) else { return Err(REF) };
                        b = address(w).ok_or(REF)?.0;
                        self.i += 1;
                    }
                    return Ok(Got::Block(sheet, (a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1))));
                }
                match w.to_uppercase().as_str() {
                    "TRUE" | "PRAWDA" => Ok(Got::One(Val::Bool(true))),
                    "FALSE" | "FAŁSZ" => Ok(Got::One(Val::Bool(false))),
                    _ => Err(NAME),
                }
            }
            _ => Err(NAME),
        }
    }

    /// Every cell of a block that has something, or the value itself.
    fn each(&self, g: &Result<Got, &'static str>, mut f: impl FnMut(Val, bool)) -> Result<(), &'static str> {
        match g {
            Err(e) => return Err(e),
            Ok(Got::One(Val::Err(e))) => return Err(e),
            Ok(Got::One(v)) => f(v.clone(), false),
            Ok(Got::Block(s, a, b)) => {
                for (at, _) in self.calc.sheets[*s].cells.range((a.0, 0)..=(b.0, u32::MAX)).filter(|(at, _)| (a.1..=b.1).contains(&at.1)) {
                    match self.calc.value(*s, *at) {
                        Val::Err(e) => return Err(e),
                        Val::Empty => {}
                        v => f(v, true),
                    }
                }
            }
        }
        Ok(())
    }

    fn call(&mut self, name: &str, deep: u32) -> Res {
        let mut args: Vec<Result<Got, &'static str>> = Vec::new();
        if self.op(&[")"]).is_none() {
            loop {
                if matches!(self.toks.get(self.i), Some(Tok::Op(";" | ")"))) {
                    args.push(Ok(Got::One(Val::Empty)));
                } else {
                    // An error in an argument must not stop the reading:
                    // IFERROR wants it.
                    let from = self.i;
                    let v = self.compare(deep);
                    if v.is_err() {
                        self.i = from;
                        let mut open = 0;
                        while let Some(t) = self.toks.get(self.i) {
                            match t {
                                Tok::Op("(") => open += 1,
                                Tok::Op(")") if open > 0 => open -= 1,
                                Tok::Op(";" | ")") if open == 0 => break,
                                _ => {}
                            }
                            self.i += 1;
                        }
                    }
                    args.push(v);
                }
                match self.op(&[";", ")"]) {
                    Some(")") => break,
                    Some(_) => {}
                    None => return Err(NAME),
                }
            }
        }
        let name = NAMES.iter().find(|n| n.0 == name || n.1 == name).map(|n| n.0).ok_or(NAME)?;
        let n = args.len();
        let arg = |i: usize| -> Res {
            match args.get(i) {
                None => Err(VALUE),
                Some(Err(e)) => Err(e),
                Some(Ok(Got::One(Val::Err(e)))) => Err(e),
                Some(Ok(Got::One(v))) => Ok(v.clone()),
                Some(Ok(Got::Block(s, a, b))) if a == b => match self.calc.value(*s, *a) {
                    Val::Err(e) => Err(e),
                    v => Ok(v),
                },
                _ => Err(VALUE),
            }
        };
        let block = |i: usize| match args.get(i) {
            Some(Ok(Got::Block(s, a, b))) => Ok((*s, *a, *b)),
            Some(Err(e)) => Err(*e),
            _ => Err(VALUE),
        };
        let x = |i: usize| num(&arg(i)?);
        let or = |i: usize, d: f64| if i < n { x(i) } else { Ok(d) };
        // Numbers of all arguments; words in cells do not count.
        let numbers = || -> Result<Vec<f64>, &'static str> {
            let mut all = Vec::new();
            let mut bad = None;
            for a in &args {
                self.each(a, |v, cell| match v {
                    Val::Num(n) => all.push(n),
                    v if !cell => match num(&v) {
                        Ok(n) => all.push(n),
                        Err(e) => bad = Some(e),
                    },
                    _ => {}
                })?;
            }
            bad.map_or(Ok(all), Err)
        };
        let mean = |v: &[f64]| if v.is_empty() { Err(DIV) } else { Ok(v.iter().sum::<f64>() / v.len() as f64) };
        let places = |i: usize| Ok::<f64, &'static str>(10f64.powi(or(i, 0.0)? as i32));
        // The cells of SUMIF and AVERAGEIF that count.
        let picked = || -> Result<Vec<f64>, &'static str> {
            let ((s, a, b), rule) = (block(0)?, arg(1)?);
            let (s2, a2, _) = if n > 2 { block(2)? } else { (s, a, b) };
            let mut out = Vec::new();
            for at in self.calc.sheets[s].cells.range((a.0, 0)..=(b.0, u32::MAX)).map(|c| *c.0).filter(|at| (a.1..=b.1).contains(&at.1)) {
                if fits(&self.calc.value(s, at), &rule) {
                    match self.calc.value(s2, (a2.0 + at.0 - a.0, a2.1 + at.1 - a.1)) {
                        Val::Num(v) => out.push(v),
                        Val::Err(e) => return Err(e),
                        _ => {}
                    }
                }
            }
            Ok(out)
        };
        let ok = |v: f64| Ok(Val::Num(v));
        match name {
            "SUM" => ok(numbers()?.iter().sum()),
            "PRODUCT" => ok(numbers()?.iter().product()),
            "AVERAGE" => ok(mean(&numbers()?)?),
            "MIN" => ok(numbers()?.into_iter().reduce(f64::min).unwrap_or(0.0)),
            "MAX" => ok(numbers()?.into_iter().reduce(f64::max).unwrap_or(0.0)),
            "MEDIAN" => {
                let mut v = numbers()?;
                v.sort_by(f64::total_cmp);
                let m = v.len() / 2;
                if v.is_empty() { Err(NUM) } else { ok(if v.len() % 2 == 1 { v[m] } else { (v[m - 1] + v[m]) / 2.0 }) }
            }
            "STDEV" => {
                let v = numbers()?;
                let m = mean(&v)?;
                if v.len() < 2 { Err(DIV) } else { ok((v.iter().map(|x| (x - m).powi(2)).sum::<f64>() / (v.len() - 1) as f64).sqrt()) }
            }
            "COUNT" | "COUNTA" => {
                let mut c = 0;
                for a in &args {
                    self.each(a, |v, _| c += (name == "COUNTA" || matches!(v, Val::Num(_))) as u32)?;
                }
                ok(c as f64)
            }
            "COUNTBLANK" => {
                let (_, a, b) = block(0)?;
                let mut c = 0;
                self.each(&args[0], |_, _| c += 1)?;
                ok(((b.0 - a.0 + 1) as f64) * ((b.1 - a.1 + 1) as f64) - c as f64)
            }
            "COUNTIF" => {
                let ((s, a, b), rule) = (block(0)?, arg(1)?);
                let c = self.calc.sheets[s].cells.range((a.0, 0)..=(b.0, u32::MAX)).filter(|c| (a.1..=b.1).contains(&c.0 .1) && fits(&self.calc.value(s, *c.0), &rule)).count();
                ok(c as f64)
            }
            "SUMIF" => ok(picked()?.iter().sum()),
            "AVERAGEIF" => ok(mean(&picked()?)?),
            "IF" => {
                if truth(&arg(0)?)? { arg(1) } else if n > 2 { arg(2) } else { Ok(Val::Bool(false)) }
            }
            "IFERROR" => arg(0).or_else(|_| arg(1)),
            "AND" | "OR" => {
                let mut all = Vec::new();
                for a in &args {
                    self.each(a, |v, _| all.extend(truth(&v).ok()))?;
                }
                if all.is_empty() { Err(VALUE) } else { Ok(Val::Bool(if name == "AND" { all.iter().all(|b| *b) } else { all.iter().any(|b| *b) })) }
            }
            "NOT" => Ok(Val::Bool(!truth(&arg(0)?)?)),
            // (A hair more: 2.675 is a little less than that in binary.)
            "ROUND" => { let (v, p) = (x(0)?, places(1)?); ok((v * p * (1.0 + f64::EPSILON)).round() / p) }
            "ROUNDUP" => { let (v, p) = (x(0)?, places(1)?); ok((v.abs() * p - 1e-9).ceil() / p * v.signum()) }
            "ROUNDDOWN" => { let (v, p) = (x(0)?, places(1)?); ok((v.abs() * p + 1e-9).floor() / p * v.signum()) }
            "INT" => ok(x(0)?.floor()),
            "ABS" => ok(x(0)?.abs()),
            "SQRT" => { let v = x(0)?; if v < 0.0 { Err(NUM) } else { ok(v.sqrt()) } }
            "POWER" => ok(x(0)?.powf(x(1)?)),
            "MOD" => { let (a, b) = (x(0)?, x(1)?); if b == 0.0 { Err(DIV) } else { ok(a - b * (a / b).floor()) } }
            "PI" => ok(std::f64::consts::PI),
            "EXP" => ok(x(0)?.exp()),
            "LN" => ok(x(0)?.ln()),
            "LOG" => ok(x(0)?.ln() / or(1, 10.0)?.ln()),
            "LOG10" => ok(x(0)?.log10()),
            "SIN" => ok(x(0)?.sin()),
            "COS" => ok(x(0)?.cos()),
            "TAN" => ok(x(0)?.tan()),
            "RAND" => ok(crate::kit::Rng::new().next() as f64),
            "VLOOKUP" => {
                let (want, (s, a, b), col) = (arg(0)?, block(1)?, x(2)? as i64);
                if col < 1 || col > (b.1 - a.1 + 1) as i64 {
                    return Err(REF);
                }
                let near = n < 4 || truth(&arg(3)?)?;
                let mut found = None;
                for r in self.calc.sheets[s].cells.range((a.0, a.1)..=(b.0, a.1)).map(|c| *c.0).filter(|c| c.1 == a.1).map(|c| c.0) {
                    let o = compare(&self.calc.value(s, (r, a.1)), &want);
                    if o == std::cmp::Ordering::Equal {
                        found = Some(r);
                        break;
                    }
                    if near && o == std::cmp::Ordering::Less {
                        found = Some(r);
                    }
                }
                match self.calc.value(s, (found.ok_or(NA)?, a.1 + col as u32 - 1)) {
                    Val::Err(e) => Err(e),
                    v => Ok(v),
                }
            }
            "INDEX" => {
                let ((s, a, b), r) = (block(0)?, x(1)? as i64);
                let (r, c) = if n < 3 && a.0 == b.0 { (1, r) } else { (r, or(2, 1.0)? as i64) };
                if r < 1 || c < 1 || r > (b.0 - a.0 + 1) as i64 || c > (b.1 - a.1 + 1) as i64 {
                    return Err(REF);
                }
                match self.calc.value(s, (a.0 + r as u32 - 1, a.1 + c as u32 - 1)) {
                    Val::Err(e) => Err(e),
                    v => Ok(v),
                }
            }
            "MATCH" => {
                let (want, (s, a, b)) = (arg(0)?, block(1)?);
                let near = or(2, 1.0)? != 0.0;
                let mut last = None;
                for c in self.calc.sheets[s].cells.range((a.0, 0)..=(b.0, u32::MAX)).map(|c| *c.0).filter(|c| (a.1..=b.1).contains(&c.1)) {
                    let i = if a.0 == b.0 { c.1 - a.1 } else { c.0 - a.0 } + 1;
                    match compare(&self.calc.value(s, c), &want) {
                        std::cmp::Ordering::Equal => return ok(i as f64),
                        std::cmp::Ordering::Less if near => last = Some(i),
                        _ => {}
                    }
                }
                last.map(|i| Val::Num(i as f64)).ok_or(NA)
            }
            "LEN" => ok(text(&arg(0)?)?.chars().count() as f64),
            "UPPER" => Ok(Val::Text(text(&arg(0)?)?.to_uppercase())),
            "LOWER" => Ok(Val::Text(text(&arg(0)?)?.to_lowercase())),
            "TRIM" => Ok(Val::Text(text(&arg(0)?)?.split_whitespace().collect::<Vec<_>>().join(" "))),
            "LEFT" => Ok(Val::Text(text(&arg(0)?)?.chars().take(or(1, 1.0)?.max(0.0) as usize).collect())),
            "RIGHT" => {
                let t: Vec<char> = text(&arg(0)?)?.chars().collect();
                Ok(Val::Text(t[t.len().saturating_sub(or(1, 1.0)?.max(0.0) as usize)..].iter().collect()))
            }
            "MID" => Ok(Val::Text(text(&arg(0)?)?.chars().skip((x(1)? as usize).saturating_sub(1)).take(x(2)?.max(0.0) as usize).collect())),
            "CONCATENATE" => {
                let mut out = String::new();
                for a in &args {
                    self.each(a, |v, _| out += &text(&v).unwrap_or_default())?;
                }
                Ok(Val::Text(out))
            }
            "TODAY" => {
                let d = leafy_shell::datetime::DateTime::now();
                ok(day_number(d.year as i64, d.month as i64, d.day as i64))
            }
            "DATE" => ok(day_number(x(0)? as i64, x(1)? as i64, 1) + x(2)? - 1.0),
            "YEAR" => ok(day_of(x(0)?).0 as f64),
            "MONTH" => ok(day_of(x(0)?).1 as f64),
            "DAY" => ok(day_of(x(0)?).2 as f64),
            // 1 = Sunday, or Monday when the second argument is 2.
            "WEEKDAY" => { let d = x(0)?.floor() as i64; ok(if or(1, 1.0)? == 2.0 { (d - 2).rem_euclid(7) + 1 } else { (d - 1).rem_euclid(7) + 1 } as f64) }
            _ => Err(NAME),
        }
    }
}

// ---------------------------------------------------------------- files

pub fn read_csv(s: &str) -> Sheet {
    let s = s.trim_start_matches('\u{feff}');
    let line = s.lines().next().unwrap_or("");
    let sep = ['\t', ';', ','].into_iter().max_by_key(|c| line.matches(*c).count()).filter(|c| line.contains(*c)).unwrap_or(',');
    let mut sheet = Sheet::new("");
    let (mut r, mut c, mut cell, mut quoted) = (0, 0, String::new(), false);
    let mut it = s.chars().peekable();
    let mut put = |r: u32, c: u32, cell: &mut String| {
        let text = std::mem::take(cell);
        if !text.is_empty() && r < ROWS && c < COLS {
            // (No function reaches outside the book: formulas are safe.)
            let input = if text.starts_with('=') { stored(&text, sep == ';' && !text.contains('.')) } else if sep == ',' { no_commas(&text) } else { text };
            let kind = typed(&input).1;
            sheet.cells.insert((r, c), Cell { input, style: Style { kind, ..Style::default() } });
        }
    };
    while let Some(ch) = it.next() {
        match ch {
            '"' if quoted && it.peek() == Some(&'"') => {
                cell.push('"');
                it.next();
            }
            '"' if quoted || cell.is_empty() => quoted = !quoted,
            c2 if c2 == sep && !quoted => {
                put(r, c, &mut cell);
                c += 1;
            }
            '\r' if !quoted => {}
            '\n' if !quoted => {
                put(r, c, &mut cell);
                (r, c) = (r + 1, 0);
            }
            c2 => cell.push(c2),
        }
    }
    put(r, c, &mut cell);
    let looks: Vec<(At, Style)> = sheet.cells.iter().filter_map(|(at, c)| Some((*at, like(&sheet, &c.input)?))).collect();
    for (at, style) in looks {
        sheet.cells.entry(at).or_default().style = style;
    }
    sheet
}

/// A formula with no look of its own is shown like the first cell it reads.
pub fn like(sheet: &Sheet, input: &str) -> Option<Style> {
    let toks = tokens(input.strip_prefix('=')?, false)?;
    let at = toks.iter().find_map(|(t, _)| if let Tok::Word(None, w) = t { address(w) } else { None })?.0;
    let s = sheet.cells.get(&at)?.style;
    (s.kind != Kind::Auto).then_some(Style { kind: s.kind, digits: s.digits, ..Style::default() })
}

/// Values of a block, separated by `sep`.
pub fn write_csv(sheets: &[Sheet], sheet: usize, from: At, to: At, sep: char, comma: bool, money: &str) -> String {
    let calc = Calc::new(sheets);
    let mut out = String::new();
    for r in from.0..=to.0 {
        for c in from.1..=to.1 {
            let v = calc.value(sheet, (r, c));
            let style = sheets[sheet].cells.get(&(r, c)).map(|c| c.style).unwrap_or_default();
            let t = shown(&v, &style, comma, money).replace('\u{a0}', " ");
            if t.contains([sep, '"', '\n']) { out += &format!("\"{}\"", t.replace('"', "\"\"")) } else { out += &t }
            if c < to.1 {
                out.push(sep);
            }
        }
        out.push('\n');
    }
    out
}

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

fn format_code(s: &Style, money: &str) -> String {
    let d = |n: u8| if n == 0 { String::new() } else { format!(".{}", "0".repeat(n as usize)) };
    match s.kind {
        Kind::Auto => "General".into(),
        Kind::Number => format!("#,##0{}", d(s.digits)),
        Kind::Percent => format!("0{}%", d(s.digits)),
        Kind::Money if matches!(money, "$" | "£") => format!("\"{money}\"#,##0{}", d(s.digits.max(2))),
        Kind::Money => format!("#,##0{}\\ \"{money}\"", d(s.digits.max(2))),
        Kind::Date => "yyyy\\-mm\\-dd".into(),
    }
}

/// The kind a format code stands for.
fn kind_of(code: &str) -> (Kind, u8) {
    let first = code.split(';').next().unwrap_or("");
    let digits = first.split_once('.').map_or(0, |(_, d)| d.bytes().take_while(|b| *b == b'0').count().min(8) as u8);
    // What is in quotes or brackets is only words, but may be a currency.
    let mut bare = String::new();
    let mut quoted = false;
    for c in first.chars() {
        match c {
            '"' => quoted = !quoted,
            c if !quoted => bare.push(c),
            _ => {}
        }
    }
    let low = bare.to_lowercase();
    if ["$", "€", "zł", "£", "kč", "₴", "₽", "pln", "eur", "usd"].iter().any(|m| first.to_lowercase().contains(m)) && first.contains('0') {
        (Kind::Money, digits)
    } else if low.contains('%') {
        (Kind::Percent, digits)
    } else if low.contains("yy") || (low.contains('d') && low.contains('m')) {
        (Kind::Date, 0)
    } else if low.contains('0') {
        (Kind::Number, digits)
    } else {
        (Kind::Auto, 0)
    }
}

pub fn save_xlsx(sheets: &[Sheet], path: &Path, money: &str) -> std::io::Result<()> {
    let calc = Calc::new(sheets);
    let mut styles: Vec<Style> = vec![Style::default()];
    let mut p = Package::new("xl/workbook.xml", "spreadsheetml.sheet.main");
    let mut parts = Vec::new();
    for (i, s) in sheets.iter().enumerate() {
        let mut x = format!("<worksheet xmlns=\"{MAIN}\">");
        if !s.widths.is_empty() {
            x += "<cols>";
            for (c, w) in &s.widths {
                x += &format!("<col min=\"{0}\" max=\"{0}\" width=\"{1:.2}\" customWidth=\"1\"/>", c + 1, w / 7.0);
            }
            x += "</cols>";
        }
        x += "<sheetData>";
        let mut row = None;
        for (at, c) in &s.cells {
            if row != Some(at.0) {
                x += &format!("{}<row r=\"{}\">", if row.is_some() { "</row>" } else { "" }, at.0 + 1);
                row = Some(at.0);
            }
            let st = styles.iter().position(|s| *s == c.style).unwrap_or_else(|| {
                styles.push(c.style);
                styles.len() - 1
            });
            let head = format!("<c r=\"{}\" s=\"{st}\"", place(*at));
            let f = stored(&c.input, false).strip_prefix('=').filter(|f| !f.is_empty()).map(|f| format!("<f>{}</f>", escape(f))).unwrap_or_default();
            x += &match calc.value(i, *at) {
                Val::Empty => head + "/>",
                Val::Num(v) => format!("{head}>{f}<v>{v}</v></c>"),
                Val::Bool(b) => format!("{head} t=\"b\">{f}<v>{}</v></c>", b as u8),
                Val::Err(e) => format!("{head} t=\"e\">{f}<v>{}</v></c>", if e == LOOP { REF } else { e }),
                Val::Text(t) if f.is_empty() => format!("{head} t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>", escape(&t)),
                Val::Text(t) => format!("{head} t=\"str\">{f}<v>{}</v></c>", escape(&t)),
            };
        }
        x += if row.is_some() { "</row></sheetData></worksheet>" } else { "</sheetData></worksheet>" };
        p.add(&format!("xl/worksheets/sheet{}.xml", i + 1), "spreadsheetml.worksheet", &x);
        parts.push(("worksheet", format!("worksheets/sheet{}.xml", i + 1)));
    }
    let list: String = sheets.iter().enumerate().map(|(i, s)| format!("<sheet name=\"{}\" sheetId=\"{1}\" r:id=\"rId{1}\"/>", escape(&s.name), i + 1)).collect();
    p.add("xl/workbook.xml", "", &format!("<workbook xmlns=\"{MAIN}\" xmlns:r=\"{REL}\"><sheets>{list}</sheets></workbook>"));
    let (mut fonts, mut fills, mut codes, mut xfs) = (String::new(), String::from("<fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>"), String::new(), String::new());
    for (i, s) in styles.iter().enumerate() {
        fonts += &format!("<font>{}{}<sz val=\"11\"/>{}<name val=\"Calibri\"/></font>", if s.bold { "<b/>" } else { "" }, if s.italic { "<i/>" } else { "" }, s.ink.map(|c| format!("<color rgb=\"FF{}\"/>", office::hex(c))).unwrap_or_default());
        fills += &match s.fill {
            Some(c) => format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{}\"/></patternFill></fill>", office::hex(c)),
            None => "<fill><patternFill patternType=\"none\"/></fill>".into(),
        };
        codes += &format!("<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", 164 + i, escape(&format_code(s, money)));
        let align = ["", "left", "center", "right"][s.align.min(3) as usize];
        let align = if align.is_empty() { String::new() } else { format!("<alignment horizontal=\"{align}\"/>") };
        xfs += &format!("<xf numFmtId=\"{}\" fontId=\"{i}\" fillId=\"{}\" borderId=\"0\" xfId=\"0\" applyNumberFormat=\"1\" applyFont=\"1\" applyFill=\"1\" applyAlignment=\"1\">{align}</xf>", if s.kind == Kind::Auto { 0 } else { 164 + i }, i + 2);
    }
    let n = styles.len();
    p.add("xl/styles.xml", "spreadsheetml.styles", &format!("<styleSheet xmlns=\"{MAIN}\"><numFmts count=\"{n}\">{codes}</numFmts><fonts count=\"{n}\">{fonts}</fonts><fills count=\"{}\">{fills}</fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs><cellXfs count=\"{n}\">{xfs}</cellXfs></styleSheet>", n + 2));
    parts.push(("styles", "styles.xml".into()));
    p.links("xl/workbook.xml", &parts);
    p.save(path)
}

fn read_styles(n: &Node) -> Vec<Style> {
    let list = |group: &str, item: &'static str| -> Vec<Node> { n.find(group).map(|g| g.all(item).cloned().collect()).unwrap_or_default() };
    let (fonts, fills) = (list("fonts", "font"), list("fills", "fill"));
    let codes: HashMap<String, String> = list("numFmts", "numFmt").iter().filter_map(|f| Some((f.attr("numFmtId")?.into(), f.attr("formatCode")?.into()))).collect();
    let on = |f: &Node, k: &str| f.kid(k).is_some_and(|b| !matches!(b.attr("val"), Some("0" | "false")));
    let rgb = |c: Option<&Node>| c.and_then(|c| c.attr("rgb")).and_then(office::color);
    list("cellXfs", "xf")
        .iter()
        .map(|x| {
            let at = |k: &str| x.attr(k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let mut s = Style::default();
            if let Some(f) = fonts.get(at("fontId")) {
                (s.bold, s.italic, s.ink) = (on(f, "b"), on(f, "i"), rgb(f.kid("color")).filter(|c| *c != Color::BLACK));
            }
            s.fill = fills.get(at("fillId")).and_then(|f| f.kid("patternFill")).filter(|p| p.attr("patternType") == Some("solid")).and_then(|p| rgb(p.kid("fgColor")));
            s.align = match x.kid("alignment").and_then(|a| a.attr("horizontal")) { Some("left") => 1, Some("center") => 2, Some("right") => 3, _ => 0 };
            (s.kind, s.digits) = match at("numFmtId") {
                0 | 49 => (Kind::Auto, 0),
                1 | 3 => (Kind::Number, 0),
                2 | 4 => (Kind::Number, 2),
                9 => (Kind::Percent, 0),
                10 => (Kind::Percent, 2),
                5..=8 | 37..=44 => (Kind::Money, 2),
                14..=17 | 22 => (Kind::Date, 0),
                id => codes.get(&id.to_string()).map_or((Kind::Auto, 0), |c| kind_of(c)),
            };
            s
        })
        .collect()
}

pub fn open_xlsx(z: &[u8]) -> Option<Vec<Sheet>> {
    let book = office::part(z, "xl/workbook.xml")?;
    let links = office::links(z, "xl/workbook.xml");
    let shared: Vec<String> = office::part(z, "xl/sharedStrings.xml")
        .and_then(|n| {
            // Readings for Asian scripts (`rPh`) are not a part of the text.
            fn words(n: &Node) -> String {
                n.kids.iter().filter(|k| k.name != "rPh" && k.name != "phoneticPr").map(|k| if k.name == "t" { k.words() } else { words(k) }).collect()
            }
            Some(n.kid("sst")?.all("si").map(words).collect())
        })
        .unwrap_or_default();
    let styles = office::part(z, "xl/styles.xml").map(|n| read_styles(&n)).unwrap_or_default();
    let mut out = Vec::new();
    for s in book.find("sheets")?.all("sheet") {
        let id = s.attr("r:id").or(s.attr("id"))?;
        let Some(n) = links.iter().find(|l| l.0 == id).and_then(|l| office::part(z, &l.1)) else { continue };
        let mut sheet = Sheet::new(s.attr("name").unwrap_or("Sheet"));
        for c in n.find("cols").iter().flat_map(|c| c.all("col")) {
            let at = |k: &str| c.attr(k).and_then(|v| v.parse::<f32>().ok());
            if let (Some(a), Some(b), Some(w)) = (at("min"), at("max"), at("width")) {
                // (Often one width for all to the end: only a sane part.)
                for i in a as u32..=(b as u32).min(a as u32 + 60) {
                    sheet.widths.insert(i.saturating_sub(1), (w * 7.0).clamp(24.0, 600.0));
                }
            }
        }
        // Formulas shared by a block stand in its first cell.
        let mut common: HashMap<String, (At, String)> = HashMap::new();
        let mut row_no = 0;
        for row in n.find("sheetData")?.all("row") {
            row_no = row.attr("r").and_then(|r| r.parse().ok()).unwrap_or(row_no + 1);
            let mut col_no = 0;
            for c in row.all("c") {
                let at = c.attr("r").and_then(address).map(|a| a.0).unwrap_or((row_no - 1, col_no));
                col_no = at.1 + 1;
                let style = c.attr("s").and_then(|v| v.parse::<usize>().ok()).and_then(|i| styles.get(i)).copied().unwrap_or_default();
                let v = c.kid("v").map(Node::words).unwrap_or_default();
                let mut input = match c.attr("t") {
                    Some("s") => v.trim().parse::<usize>().ok().and_then(|i| shared.get(i)).cloned().unwrap_or_default(),
                    Some("inlineStr") => c.kid("is").map(Node::words).unwrap_or_default(),
                    Some("b") => if v.trim() == "1" { "TRUE" } else { "FALSE" }.into(),
                    Some("str" | "e") => v,
                    _ => v.trim().to_string(),
                };
                if matches!(c.attr("t"), Some("s" | "inlineStr" | "str")) && (input.starts_with(['=', '\'']) || !matches!(typed(&input).0, Val::Text(_) | Val::Empty)) {
                    input.insert(0, '\'');
                }
                if let Some(f) = c.kid("f") {
                    let own = f.words();
                    let id = f.attr("si").filter(|_| f.attr("t") == Some("shared")).map(str::to_string);
                    let body = match (&id, own.is_empty()) {
                        (Some(id), true) => common.get(id).map(|(from, body)| moved(body, (at.0 as i64 - from.0 as i64, at.1 as i64 - from.1 as i64))),
                        (_, true) => None,
                        (id, false) => {
                            let body = format!("={}", own.replace("_xlfn.", ""));
                            if let Some(id) = id {
                                common.insert(id.clone(), (at, body.clone()));
                            }
                            Some(body)
                        }
                    };
                    input = body.unwrap_or(input);
                }
                if !input.is_empty() || style != Style::default() {
                    sheet.cells.insert(at, Cell { input, style });
                }
            }
        }
        out.push(sheet);
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(cells: &[(&str, &str)]) -> Vec<Sheet> {
        let mut s = Sheet::new("Dane");
        for (a, t) in cells {
            s.cells.insert(address(a).unwrap().0, Cell { input: t.to_string(), style: Style::default() });
        }
        vec![s]
    }
    fn f(b: &[Sheet], s: &str) -> String {
        shown(&Calc::new(b).formula(0, s), &Style::default(), false, "zł")
    }

    #[test]
    fn formulas_count() {
        let b = book(&[("A1", "10"), ("A2", "20,5"), ("A3", "tak"), ("A4", "=A1*2"), ("B1", "x"), ("B2", "y"), ("B4", "x"), ("C1", "=C2"), ("C2", "=C1"), ("D1", "=1/0")]);
        for (q, a) in [
            ("1+2*3", "7"), ("(1+2)*3", "9"), ("-2^2", "4"), ("2^3^2", "64"), ("50%*4", "2"), ("0.1+0.2", "0.3"), ("1/3", "0.3333333333"),
            ("SUM(A1:A4)", "50.5"), ("suma(A1:A4; 1,5)", "52"), ("AVERAGE(A1,A2)", "15.25"), ("COUNTA(A1:A4)", "4"), ("COUNT(A1:A4)", "3"),
            ("IF(A1>5;\"duże\";\"małe\")", "duże"), ("JEŻELI(A3=\"TAK\";1;2)", "1"), ("IFERROR(1/0;\"-\")", "-"), ("1/0", DIV), ("SUM(D1:D2)", DIV),
            ("\"a\"&\"b\"&1", "ab1"), ("A3+1", VALUE), ("NOPE(1)", NAME), ("C1", LOOP), ("SUMIF(B1:B4;\"x\";A1:A4)", "30"), ("COUNTIF(A1:A4;\">15\")", "2"),
            ("VLOOKUP(20,5;A1:B4;2;FALSE)", "y"), ("ROUND(2.675,2)", "2.68"), ("MOD(-1,3)", "2"), ("Dane!A1", "10"), ("Inne!A1", REF), ("LEN(\"żółw\")", "4"),
            ("YEAR(DATE(2026,14,1))", "2027"), ("MEDIAN(1,3,2)", "2"), ("INDEX(A1:B4,2,1)", "20.5"), ("MATCH(\"y\",B1:B4,0)", "2"), ("A1:A4", VALUE), ("1+", NAME),
        ] {
            assert_eq!(f(&b, q), a, "{q}");
        }
    }

    #[test]
    fn what_is_typed_is_understood() {
        assert_eq!(typed("1 234,5").0, Val::Num(1234.5));
        assert_eq!(typed("12%"), (Val::Num(0.12), Kind::Percent));
        assert_eq!(typed("5 zł"), (Val::Num(5.0), Kind::Money));
        assert_eq!(typed("27.12.2026"), (Val::Num(day_number(2026, 12, 27)), Kind::Date));
        assert_eq!((day_number(1900, 3, 1), day_of(46_383.0)), (61.0, (2026, 12, 27)));
        assert!(matches!(typed("31.02.2026").0, Val::Text(_)) && matches!(typed("1.2.3.4").0, Val::Text(_)));
        let s = Style { kind: Kind::Money, digits: 2, ..Style::default() };
        assert_eq!((no_commas("$1,234"), no_commas("1,5"), no_commas("a,123"), typed("1,5").0), ("$1234".into(), "1,5".into(), "a,123".into(), Val::Num(1.5)));
        assert_eq!((shown(&Val::Num(1200.5), &s, false, "$"), typed("$1,200.50"), typed("1,200.50").0), ("$1,200.50".into(), (Val::Num(1200.5), Kind::Money), Val::Num(1200.5)));
        assert_eq!(shown(&Val::Num(-1234567.891), &s, true, "zł"), "-1\u{a0}234\u{a0}567,89\u{a0}zł");
    }

    #[test]
    fn copies_move_what_is_not_fixed() {
        assert_eq!(moved("=A1+$B$2*C$3&\"A1\"", (1, 1)), "=B2+$B$2*D$3&\"A1\"");
        assert_eq!((moved("=A1", (-1, 0)), moved("A1", (1, 1)), moved("=LOG10(A1)", (1, 0))), (format!("={REF}"), "A1".into(), "=LOG10(A2)".into()));
        assert_eq!((stored("=SUMA(A1;1,5)", true), stored("=1,5+A1", true), displayed("=SUM(A1,1.5)", true, true)), ("=SUM(A1,1.5)".into(), "=1.5+A1".into(), "=SUMA(A1;1,5)".into()));
        let cut = |f: &str, at, n| shifted(f, true, "Dane", true, at, n);
        assert_eq!((cut("=A5+$A$1", 2, 1), cut("=SUM(A2:A9)", 1, -2), cut("=A2", 1, -1), cut("=X!A5", 0, 3)), ("=A6+$A$1".into(), "=SUM(A2:A7)".into(), format!("={REF}"), "=X!A5".into()));
        assert_eq!((letters(0), letters(26), letters(701)), ("A".into(), "AA".into(), "ZZ".into()));
    }

    #[test]
    fn files_come_back_the_same() {
        let mut b = book(&[("A1", "Zażółć <&>"), ("B2", "=SUM(A2:A3)"), ("A2", "1.5"), ("A3", "2"), ("C3", "'007"), ("D4", "TRUE")]);
        b[0].cells.get_mut(&(1, 1)).unwrap().style = Style { bold: true, kind: Kind::Percent, digits: 1, fill: Some(Color::rgb(1, 2, 3)), align: 2, ..Style::default() };
        b[0].widths.insert(1, 140.0);
        b.push(Sheet::new("Drugi arkusz"));
        let f = std::env::temp_dir().join(format!("leafy-cells-{}.xlsx", std::process::id()));
        save_xlsx(&b, &f, "zł").unwrap();
        let back = open_xlsx(&std::fs::read(&f).unwrap()).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert_eq!(back, b);
        let csv = write_csv(&b, 0, (0, 0), (2, 2), ';', true, "zł");
        assert_eq!(csv, "Zażółć <&>;;\n1,5;350,0%;\n2;;007\n");
        let back = read_csv("a;\"b;\"\"c\"\nx;=1+1");
        assert_eq!((back.cells[&(0, 1)].input.as_str(), back.cells[&(1, 1)].input.as_str()), ("b;\"c", "=1+1"));
    }
}
