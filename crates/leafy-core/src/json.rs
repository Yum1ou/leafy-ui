//! Zero-dependency JSON, reused from the Glitter tools and extended with a
//! writer. LeafyUI uses it for the control socket and for module snapshots;
//! nothing in a frame loop parses JSON.

use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    pub fn get(&self, k: &str) -> Option<&J> {
        if let J::Obj(v) = self {
            v.iter().find(|(n, _)| n == k).map(|(_, x)| x)
        } else {
            None
        }
    }

    pub fn num(&self) -> Option<f64> {
        match self {
            J::Num(n) => Some(*n),
            J::Str(s) => s.parse().ok(),
            J::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        self.num().map(|n| n as f32)
    }

    pub fn str(&self) -> Option<&str> {
        if let J::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }

    pub fn bool(&self) -> Option<bool> {
        if let J::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    pub fn arr(&self) -> Option<&Vec<J>> {
        if let J::Arr(a) = self {
            Some(a)
        } else {
            None
        }
    }

    pub fn obj(&self) -> Option<&Vec<(String, J)>> {
        if let J::Obj(o) = self {
            Some(o)
        } else {
            None
        }
    }

    pub fn pair(&self) -> Option<(f64, f64)> {
        let a = self.arr()?;
        Some((a.first()?.num()?, a.get(1)?.num()?))
    }

    /// Compact serialisation. Strings are escaped; numbers use the shortest
    /// representation that round-trips.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(64);
        self.write_json(&mut out);
        out
    }

    fn write_json(&self, out: &mut String) {
        match self {
            J::Null => out.push_str("null"),
            J::Bool(true) => out.push_str("true"),
            J::Bool(false) => out.push_str("false"),
            J::Num(n) => {
                if !n.is_finite() {
                    out.push_str("null");
                } else if n.fract() == 0.0 && n.abs() < 1e15 {
                    let _ = write!(out, "{}", *n as i64);
                } else {
                    let _ = write!(out, "{n}");
                }
            }
            J::Str(s) => write_string(out, s),
            J::Arr(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_json(out);
                }
                out.push(']');
            }
            J::Obj(entries) => {
                out.push('{');
                for (i, (k, v)) in entries.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_string(out, k);
                    out.push(':');
                    v.write_json(out);
                }
                out.push('}');
            }
        }
    }

    /// Builder helpers keep IPC handlers short.
    pub fn obj_from(entries: impl IntoIterator<Item = (&'static str, J)>) -> J {
        J::Obj(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    pub fn s(v: impl Into<String>) -> J {
        J::Str(v.into())
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn parse(s: &str) -> Option<J> {
    let b = s.as_bytes();
    let mut i = 0;
    let v = value(b, &mut i)?;
    ws(b, &mut i);
    if i != b.len() {
        return None;
    }
    Some(v)
}

fn ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && (b[*i] as char).is_ascii_whitespace() {
        *i += 1;
    }
}

fn value(b: &[u8], i: &mut usize) -> Option<J> {
    ws(b, i);
    match *b.get(*i)? {
        b'{' => {
            *i += 1;
            let mut out = Vec::new();
            loop {
                ws(b, i);
                if *b.get(*i)? == b'}' {
                    *i += 1;
                    return Some(J::Obj(out));
                }
                if *b.get(*i)? == b',' {
                    *i += 1;
                    continue;
                }
                let k = string(b, i)?;
                ws(b, i);
                if *b.get(*i)? != b':' {
                    return None;
                }
                *i += 1;
                out.push((k, value(b, i)?));
            }
        }
        b'[' => {
            *i += 1;
            let mut out = Vec::new();
            loop {
                ws(b, i);
                if *b.get(*i)? == b']' {
                    *i += 1;
                    return Some(J::Arr(out));
                }
                if *b.get(*i)? == b',' {
                    *i += 1;
                    continue;
                }
                out.push(value(b, i)?);
            }
        }
        b'"' => Some(J::Str(string(b, i)?)),
        b't' => {
            if b.get(*i..*i + 4)? != b"true" {
                return None;
            }
            *i += 4;
            Some(J::Bool(true))
        }
        b'f' => {
            if b.get(*i..*i + 5)? != b"false" {
                return None;
            }
            *i += 5;
            Some(J::Bool(false))
        }
        b'n' => {
            if b.get(*i..*i + 4)? != b"null" {
                return None;
            }
            *i += 4;
            Some(J::Null)
        }
        _ => {
            let st = *i;
            while *i < b.len() && matches!(b[*i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                *i += 1;
            }
            if st == *i {
                return None;
            }
            std::str::from_utf8(&b[st..*i])
                .ok()?
                .parse()
                .ok()
                .map(J::Num)
        }
    }
}

fn string(b: &[u8], i: &mut usize) -> Option<String> {
    if *b.get(*i)? != b'"' {
        return None;
    }
    *i += 1;
    let mut out: Vec<u8> = Vec::new();
    while *i < b.len() {
        match b[*i] {
            b'"' => {
                *i += 1;
                return String::from_utf8(out).ok();
            }
            b'\\' => {
                *i += 1;
                match *b.get(*i)? {
                    b'n' => out.push(b'\n'),
                    b't' => out.push(b'\t'),
                    b'r' => out.push(b'\r'),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'u' => {
                        let h = std::str::from_utf8(b.get(*i + 1..*i + 5)?).ok()?;
                        let c = char::from_u32(u32::from_str_radix(h, 16).ok()?).unwrap_or('?');
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                        *i += 4;
                    }
                    c => out.push(c),
                }
                *i += 1;
            }
            c => {
                out.push(c);
                *i += 1;
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_nested() {
        let v = parse(r#"{"a":[1,2,{"b":"x"}],"c":true,"d":null}"#).unwrap();
        assert_eq!(v.get("c").unwrap().bool(), Some(true));
        assert_eq!(v.get("d"), Some(&J::Null));
        let a = v.get("a").unwrap().arr().unwrap();
        assert_eq!(a[0].num(), Some(1.0));
        assert_eq!(a[2].get("b").unwrap().str(), Some("x"));
    }

    #[test]
    fn rejects_trailing_garbage() {
        assert!(parse("{} x").is_none());
        assert!(parse("{").is_none());
        assert!(parse("tru").is_none());
    }

    #[test]
    fn round_trip() {
        let src = r#"{"k":"a\"b\nc","n":-12.5,"arr":[0,1],"ok":false}"#;
        let v = parse(src).unwrap();
        assert_eq!(parse(&v.to_json()).unwrap(), v);
    }

    #[test]
    fn escapes_control_characters() {
        let v = J::Str("a\u{1}b".into());
        assert_eq!(v.to_json(), "\"a\\u0001b\"");
    }

    #[test]
    fn number_formatting() {
        assert_eq!(J::Num(3.0).to_json(), "3");
        assert_eq!(J::Num(1.25).to_json(), "1.25");
        assert_eq!(J::Num(f64::NAN).to_json(), "null");
    }

    #[test]
    fn builder() {
        let v = J::obj_from([("version", J::s("0.1.0")), ("ok", J::Bool(true))]);
        assert_eq!(v.to_json(), r#"{"version":"0.1.0","ok":true}"#);
    }
}
