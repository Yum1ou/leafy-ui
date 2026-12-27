//! What Writer, Sheets and Slides share: Office files are zips of XML, and
//! documents have fonts of their own, the same ones on every computer.

use crate::raster::{unzip, Zip};
use leafy_core::Color;
use leafy_render::TextEngine;
use std::path::Path;

// ---------------------------------------------------------------- XML

/// One element. Text is a child without a name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// Without its prefix (`w:p` is `p`).
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub kids: Vec<Node>,
    pub text: String,
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            // Not allowed in XML at all.
            c if (c as u32) < 32 && !matches!(c, '\t' | '\n') => {}
            c => out.push(c),
        }
    }
    out
}

fn plain(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out += &rest[..i];
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e < 12) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => n.strip_prefix("#x").map(|h| u32::from_str_radix(h, 16)).or(n.strip_prefix('#').map(|d| d.parse())).and_then(|v| v.ok()).and_then(char::from_u32),
        };
        match ch {
            Some(c) => out.push(c),
            None => out += &rest[..=end],
        }
        rest = &rest[end + 1..];
    }
    out + rest
}

impl Node {
    pub fn read(xml: &str) -> Option<Node> {
        let mut open: Vec<Node> = vec![Node::default()];
        let mut rest = xml;
        while let Some(i) = rest.find('<') {
            if i > 0 {
                open.last_mut()?.kids.push(Node { text: plain(&rest[..i]), ..Default::default() });
            }
            rest = &rest[i..];
            if let Some(r) = rest.strip_prefix("<!--") {
                rest = &r[r.find("-->")? + 3..];
            } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
                let end = r.find("]]>")?;
                open.last_mut()?.kids.push(Node { text: r[..end].to_string(), ..Default::default() });
                rest = &r[end + 3..];
            } else if rest.starts_with("<?") || rest.starts_with("<!") {
                rest = &rest[rest.find('>')? + 1..];
            } else if rest.starts_with("</") {
                rest = &rest[rest.find('>')? + 1..];
                if open.len() < 2 {
                    return None;
                }
                let done = open.pop()?;
                open.last_mut()?.kids.push(done);
            } else {
                // The tag's end, not a `>` in a value.
                let mut quote = None;
                let end = rest.char_indices().find(|(_, c)| {
                    match (quote, *c) {
                        (None, '"' | '\'') => quote = Some(*c),
                        (Some(q), c) if c == q => quote = None,
                        (None, '>') => return true,
                        _ => {}
                    }
                    false
                })?.0;
                let mut tag = &rest[1..end];
                let empty = tag.ends_with('/');
                tag = tag.trim_end_matches('/');
                rest = &rest[end + 1..];
                let cut = tag.find(char::is_whitespace).unwrap_or(tag.len());
                let short = |n: &str| n.rsplit(':').next().unwrap_or(n).to_string();
                let mut node = Node { name: short(&tag[..cut]), ..Default::default() };
                let mut a = &tag[cut..];
                while let Some(eq) = a.find('=') {
                    let key = a[..eq].trim().to_string();
                    let v = a[eq + 1..].trim_start();
                    let Some(q) = v.chars().next().filter(|q| matches!(q, '"' | '\'')) else { break };
                    let Some(close) = v[1..].find(q) else { break };
                    // `r:id` and `id` can stand side by side: prefixes stay.
                    node.attrs.push((key, plain(&v[1..1 + close])));
                    a = &v[close + 2..];
                }
                if empty {
                    open.last_mut()?.kids.push(node);
                } else if open.len() < 200 {
                    open.push(node);
                } else {
                    return None;
                }
            }
        }
        (open.len() == 1).then(|| open.pop()).flatten()
    }

    /// The first element inside with this name, at any depth.
    pub fn find(&self, name: &str) -> Option<&Node> {
        self.kids.iter().find_map(|k| if k.name == name { Some(k) } else { k.find(name) })
    }
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.kids.iter().filter(move |k| k.name == name)
    }
    pub fn kid(&self, name: &str) -> Option<&Node> {
        self.kids.iter().find(|k| k.name == name)
    }
    /// Every element with this name, at any depth.
    pub fn every<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for k in &self.kids {
            if k.name == name {
                out.push(k);
            }
            k.every(name, out);
        }
    }
    /// With or without a prefix.
    pub fn attr(&self, name: &str) -> Option<&str> {
        let same = |k: &str| k == name || (!name.contains(':') && k.rsplit(':').next() == Some(name));
        self.attrs.iter().find(|a| a.0 == name).or_else(|| self.attrs.iter().find(|a| same(&a.0))).map(|a| a.1.as_str())
    }
    pub fn words(&self) -> String {
        if self.name.is_empty() && self.kids.is_empty() {
            return self.text.clone();
        }
        self.kids.iter().map(Node::words).collect()
    }
}

// ---------------------------------------------------------------- packages

pub const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const DOC: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

pub fn part(z: &[u8], name: &str) -> Option<Node> {
    Node::read(std::str::from_utf8(&unzip(z, name)?).ok()?.trim_start_matches('\u{feff}'))
}

/// `_rels/X.rels` of part `name`: (id, target as a path in the zip).
pub fn links(z: &[u8], name: &str) -> Vec<(String, String)> {
    let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
    let Some(n) = part(z, &format!("{dir}/_rels/{file}.rels")) else { return Vec::new() };
    let mut rels = Vec::new();
    n.every("Relationship", &mut rels);
    let path = |t: &str| {
        let mut at: Vec<&str> = if t.starts_with('/') { Vec::new() } else { dir.split('/').collect() };
        for p in t.split('/').filter(|p| !p.is_empty()) {
            if p == ".." {
                at.pop();
            } else {
                at.push(p);
            }
        }
        at.join("/")
    };
    rels.iter().filter_map(|r| Some((r.attr("Id")?.to_string(), path(r.attr("Target")?)))).collect()
}

/// An Office file being written.
pub struct Package {
    zip: Zip,
    kinds: String,
}

impl Package {
    /// `main`: the part everything starts from, with its content type.
    pub fn new(main: &str, kind: &str) -> Package {
        let mut p = Package { zip: Zip::default(), kinds: String::new() };
        p.kind(main, kind);
        let rels = format!("{XML}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{DOC}/officeDocument\" Target=\"{main}\"/></Relationships>");
        p.zip.press("_rels/.rels", rels.as_bytes());
        p
    }
    fn kind(&mut self, name: &str, kind: &str) {
        self.kinds += &format!("<Override PartName=\"/{name}\" ContentType=\"application/vnd.openxmlformats-officedocument.{kind}+xml\"/>");
    }
    /// A part; `kind` empty: one that has no type of its own.
    pub fn add(&mut self, name: &str, kind: &str, xml: &str) {
        if !kind.is_empty() {
            self.kind(name, kind);
        }
        self.zip.press(name, format!("{XML}{xml}").as_bytes());
    }
    pub fn raw(&mut self, name: &str, data: &[u8]) {
        self.zip.add(name, data);
    }
    /// What part `name` points to: (type, target), numbered `rId1`…
    pub fn links(&mut self, name: &str, all: &[(&str, String)]) {
        let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
        let list: String = all.iter().enumerate().map(|(i, (t, to))| format!("<Relationship Id=\"rId{}\" Type=\"{DOC}/{t}\" Target=\"{}\"/>", i + 1, escape(to))).collect();
        let xml = format!("{XML}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{list}</Relationships>");
        self.zip.press(&format!("{dir}/_rels/{file}.rels"), xml.as_bytes());
    }
    pub fn save(mut self, path: &Path) -> std::io::Result<()> {
        let types = format!(
            "{XML}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"jpg\" ContentType=\"image/jpeg\"/><Default Extension=\"txt\" ContentType=\"text/plain\"/>{}</Types>",
            self.kinds
        );
        self.zip.press("[Content_Types].xml", types.as_bytes());
        leafy_core::fsio::save(path, &self.zip.end())
    }
}

// ---------------------------------------------------------------- fonts

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Face {
    #[default]
    Sans,
    Serif,
    Mono,
}

impl Face {
    pub const ALL: [Face; 3] = [Face::Sans, Face::Serif, Face::Mono];
    /// Names as wide as Arial, Times New Roman and Courier New, so a document
    /// breaks its lines where it does elsewhere.
    pub fn name(self) -> &'static str {
        ["Liberation Sans", "Liberation Serif", "Liberation Mono"][self as usize]
    }
    /// The one meant by a name in a file.
    pub fn of(name: &str) -> Face {
        let n = name.to_lowercase();
        if ["mono", "courier", "consol", "code"].iter().any(|k| n.contains(k)) {
            Face::Mono
        } else if ["times", "georgia", "garamond", "cambria", "roman", "book"].iter().any(|k| n.contains(k)) || (n.contains("serif") && !n.contains("sans")) {
            Face::Serif
        } else {
            Face::Sans
        }
    }
}

const FIRST: u8 = 60;

/// The engine's number of a document font, loaded when first asked for. A
/// system without it writes in the desktop's own font.
pub fn font(text: &mut TextEngine, face: Face, bold: bool, italic: bool) -> u8 {
    let id = FIRST + face as u8 * 4 + bold as u8 + 2 * italic as u8;
    if text.has_font(id) {
        return id;
    }
    if let Some((n, data)) = font_path(face, bold, italic).and_then(|p| Some((p.display().to_string(), std::fs::read(p).ok()?))) {
        if text.load_font(id, &n, data).is_ok() {
            return id;
        }
    }
    match (face, bold) {
        (Face::Mono, _) => leafy_shell::fonts::MONO,
        (_, true) => crate::ui::BOLD,
        _ => crate::ui::REGULAR,
    }
}

/// Words as wide as a document says: the engine draws letters in whole
/// pixels, which would make 14.7 px text 2 % too long.
#[allow(clippy::too_many_arguments)]
pub fn words(ui: &mut crate::app::Ui, s: &str, font: u8, px: f32, x: f32, base: f32, c: Color, clip: leafy_core::layout::Rect) {
    ui.quads.clear();
    ui.text.layout(s, font, px, x, base.round(), c, ui.quads);
    let k = px / px.round().max(1.0);
    for q in ui.quads.iter_mut() {
        q.x = (x + (q.x - x) * k).round();
    }
    ui.scene.push_text(ui.quads, Some(clip));
}

/// The file a document font is read from.
pub fn font_path(face: Face, bold: bool, italic: bool) -> Option<std::path::PathBuf> {
    let style = ["Regular", "Bold", "Italic", "BoldItalic"][(bold as usize) + 2 * italic as usize];
    let old = ["", "-Bold", "-Oblique", "-BoldOblique"][(bold as usize) + 2 * italic as usize];
    let names = match face {
        Face::Sans => [format!("LiberationSans-{style}"), format!("NotoSans-{style}"), format!("DejaVuSans{old}")],
        Face::Serif => [format!("LiberationSerif-{style}"), format!("NotoSerif-{style}"), "DejaVuSerif".into()],
        Face::Mono => [format!("LiberationMono-{style}"), format!("NotoSansMono-{style}"), format!("DejaVuSansMono{old}")],
    };
    names.iter().find_map(|n| font_file(n))
}

/// A font file by its name without an ending.
fn font_file(name: &str) -> Option<std::path::PathBuf> {
    fn look(dir: &Path, name: &str, deep: u32) -> Option<std::path::PathBuf> {
        let mut dirs = Vec::new();
        for e in std::fs::read_dir(dir).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                dirs.push(p);
            } else if p.file_stem().is_some_and(|s| s == name) && p.extension().is_some_and(|x| x == "ttf" || x == "otf") {
                return Some(p);
            }
        }
        dirs.iter().filter(|_| deep > 0).find_map(|d| look(d, name, deep - 1))
    }
    let home = leafy_core::paths::home().join(".local/share/fonts");
    [home, "/usr/share/fonts".into(), "/usr/local/share/fonts".into()].iter().find_map(|d| look(d, name, 4))
}

pub fn hex(c: Color) -> String {
    format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

pub fn color(hex: &str) -> Option<Color> {
    let h = hex.trim_start_matches('#');
    // (`FFRRGGBB` in spreadsheets.)
    let h = if h.len() == 8 { &h[2..] } else { h };
    let v = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)?;
    Some(Color::rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Colours offered for text and cells: greys, then hues in two strengths.
pub const INKS: [Color; 14] = [
    Color::rgb(0, 0, 0),
    Color::rgb(102, 102, 102),
    Color::rgb(255, 255, 255),
    Color::rgb(196, 43, 58),
    Color::rgb(201, 98, 18),
    Color::rgb(150, 116, 0),
    Color::rgb(40, 124, 62),
    Color::rgb(0, 110, 140),
    Color::rgb(46, 92, 200),
    Color::rgb(122, 66, 190),
    Color::rgb(255, 214, 214),
    Color::rgb(255, 240, 184),
    Color::rgb(212, 240, 214),
    Color::rgb(210, 228, 255),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_is_read_with_everything_people_put_in_it() {
        let n = Node::read("<?xml version=\"1.0\"?><!-- a > b --><w:a x=\"1 &gt; 0\" r:id='q'><b/>t &amp; &#x105;<c>1</c><![CDATA[<z>]]></w:a>").unwrap();
        let a = n.kid("a").unwrap();
        assert_eq!((a.attr("x"), a.attr("id"), a.words().as_str()), (Some("1 > 0"), Some("q"), "t & ą1<z>"));
        assert!(Node::read("<a><b></a>").is_none() && Node::read("</a>").is_none() && Node::read("<a").is_none());
        assert_eq!(plain(&escape("<\"ż\" & 'x'>")), "<\"ż\" & 'x'>");
    }

    #[test]
    fn a_package_is_read_back() {
        let f = std::env::temp_dir().join(format!("leafy-office-{}.zip", std::process::id()));
        let mut p = Package::new("a/main.xml", "test.main");
        p.add("a/main.xml", "", "<x>ż</x>");
        p.links("a/main.xml", &[("image", "../b/c.png".into())]);
        p.save(&f).unwrap();
        let z = std::fs::read(&f).unwrap();
        assert_eq!(part(&z, "a/main.xml").unwrap().words().trim(), "ż");
        assert_eq!(links(&z, "a/main.xml"), [("rId1".to_string(), "b/c.png".to_string())]);
        std::fs::remove_file(f).unwrap();
    }
}
