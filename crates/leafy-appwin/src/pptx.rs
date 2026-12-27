//! PowerPoint files: slides out of `.pptx` and into it.

use crate::canvas::{Fill, Form, Page, Pixels, Shape, M, P, PAD};
use crate::docs::{Doc, List, Look, Para};
use crate::office::{self, escape, hex, Face, Node, Package};
use crate::pdfout::Seg;
use leafy_core::Color;
use std::collections::HashMap;
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const TREE: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";

fn emu(v: f32) -> i64 {
    (v as f64 * 12700.0).round() as i64
}

fn ink(c: Color) -> String {
    if c.a == 255 { format!("<a:srgbClr val=\"{}\"/>", hex(c)) } else { format!("<a:srgbClr val=\"{}\"><a:alpha val=\"{}\"/></a:srgbClr>", hex(c), c.a as u32 * 100_000 / 255) }
}

fn fill_xml(f: Option<Fill>) -> String {
    match f {
        None => "<a:noFill/>".into(),
        Some(Fill { a, b: None, .. }) => format!("<a:solidFill>{}</a:solidFill>", ink(a)),
        Some(Fill { a, b: Some(b), angle }) => format!("<a:gradFill rotWithShape=\"1\"><a:gsLst><a:gs pos=\"0\">{}</a:gs><a:gs pos=\"100000\">{}</a:gs></a:gsLst><a:lin ang=\"{}\" scaled=\"0\"/></a:gradFill>", ink(a), ink(b), (angle.rem_euclid(360.0) * 60000.0) as i64),
    }
}

fn text_xml(d: &Doc, anchor: u8, page: Color) -> String {
    let mut s = format!("<p:txBody><a:bodyPr wrap=\"square\" lIns=\"{0}\" tIns=\"{1}\" rIns=\"{0}\" bIns=\"{1}\" anchor=\"{2}\"><a:noAutofit/></a:bodyPr><a:lstStyle/>", emu(PAD), emu(PAD * 0.5), ["t", "ctr", "b"][anchor.min(2) as usize]);
    for p in &d.paras {
        let step = emu(p.step());
        let left = step * (p.level as i64 + (p.list != List::No) as i64);
        let _ = write!(s, "<a:p><a:pPr marL=\"{}\" indent=\"{}\" lvl=\"{}\" algn=\"{}\">", left, if p.list == List::No { 0 } else { -step }, p.level, ["l", "ctr", "r", "just"][p.align.min(3) as usize]);
        s += match p.list { List::No => "<a:buNone/>", List::Dots => "<a:buChar char=\"•\"/>", List::Numbers => "<a:buAutoNum type=\"arabicPeriod\"/>" };
        s += "</a:pPr>";
        let look = |l: &Look, tag: &str| {
            let mut o = format!("<a:{tag} lang=\"en-US\" sz=\"{}\" b=\"{}\" i=\"{}\"{}{}><a:solidFill>{}</a:solidFill>", (l.size * 100.0).round() as i64, l.bold as u8, l.italic as u8, if l.under { " u=\"sng\"" } else { "" }, if l.strike { " strike=\"sngStrike\"" } else { "" }, ink(l.ink.unwrap_or(page)));
            if let Some(m) = l.mark {
                let _ = write!(o, "<a:highlight>{}</a:highlight>", ink(m));
            }
            let _ = write!(o, "<a:latin typeface=\"{}\"/></a:{tag}>", l.face.name());
            o
        };
        let mut at = 0;
        for (n, l) in &p.runs {
            for (i, part) in p.text[at..at + n].split('\n').enumerate() {
                if i > 0 {
                    s += &format!("<a:br>{}</a:br>", look(l, "rPr"));
                }
                if !part.is_empty() {
                    let _ = write!(s, "<a:r>{}<a:t>{}</a:t></a:r>", look(l, "rPr"), escape(part));
                }
            }
            at += n;
        }
        s += &p.runs.last().map(|r| look(&r.1, "endParaRPr")).unwrap_or_default();
        s += "</a:p>";
    }
    s + "</p:txBody>"
}

fn geometry(s: &Shape) -> String {
    let preset = |name: &str, gd: &[(&str, f32)]| format!("<a:prstGeom prst=\"{name}\"><a:avLst>{}</a:avLst></a:prstGeom>", gd.iter().map(|(n, v)| format!("<a:gd name=\"{n}\" fmla=\"val {}\"/>", v.round() as i64)).collect::<String>());
    match &s.form {
        Form::Rect(r) if *r > 0.0 => preset("roundRect", &[("adj", r * 100_000.0)]),
        Form::Rect(_) | Form::Picture(_) => preset("rect", &[]),
        Form::Ellipse => preset("ellipse", &[]),
        Form::Triangle => preset("triangle", &[]),
        Form::Arrow => preset("rightArrow", &[("adj1", 50_000.0), ("adj2", 60_000.0)]),
        Form::Line(..) => preset("line", &[]),
        Form::Star(..) | Form::Path(_) => {
            let k = |x: f32, y: f32| format!("<a:pt x=\"{}\" y=\"{}\"/>", emu(x - s.x), emu(y - s.y));
            let segs: String = s.outline().iter().map(|g| match *g {
                Seg::Move(x, y) => format!("<a:moveTo>{}</a:moveTo>", k(x, y)),
                Seg::Line(x, y) => format!("<a:lnTo>{}</a:lnTo>", k(x, y)),
                Seg::Curve(a, b, c, d, x, y) => format!("<a:cubicBezTo>{}{}{}</a:cubicBezTo>", k(a, b), k(c, d), k(x, y)),
                Seg::Close => "<a:close/>".into(),
            }).collect();
            format!("<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l=\"0\" t=\"0\" r=\"r\" b=\"b\"/><a:pathLst><a:path w=\"{}\" h=\"{}\">{segs}</a:path></a:pathLst></a:custGeom>", emu(s.w), emu(s.h))
        }
    }
}

fn shape_xml(s: &Shape, id: usize, page: Color, pic: Option<usize>) -> String {
    let (fx, fy) = if let Form::Line(_, x, y) = s.form { (x, y) } else { (false, false) };
    let place = format!(
        "<a:xfrm rot=\"{}\"{}{}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>",
        (s.turn.rem_euclid(360.0) * 60000.0).round() as i64, if fx { " flipH=\"1\"" } else { "" }, if fy { " flipV=\"1\"" } else { "" }, emu(s.x), emu(s.y), emu(s.w), emu(s.h)
    );
    let line = match s.line {
        None => "<a:ln><a:noFill/></a:ln>".into(),
        Some(c) => format!("<a:ln w=\"{}\" cap=\"rnd\">{}<a:round/>{}</a:ln>", emu(s.thick), fill_xml(Some(c.into())), if matches!(s.form, Form::Line(true, ..)) { "<a:tailEnd type=\"triangle\"/>" } else { "" }),
    };
    let name = format!("<p:cNvPr id=\"{id}\" name=\"{id}\"/>");
    if let Some(r) = pic {
        return format!("<p:pic><p:nvPicPr>{name}<p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed=\"rId{r}\"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{place}{}{line}</p:spPr></p:pic>", geometry(s));
    }
    if s.is_line() {
        return format!("<p:cxnSp><p:nvCxnSpPr>{name}<p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr>{place}{}{line}</p:spPr></p:cxnSp>", geometry(s));
    }
    let empty = crate::canvas::words("", 18.0, false, 1, None);
    let plain = s.fill.is_none() && s.line.is_none() && s.text.is_some();
    format!("<p:sp><p:nvSpPr>{name}<p:cNvSpPr{}/><p:nvPr/></p:nvSpPr><p:spPr>{place}{}{}{line}</p:spPr>{}</p:sp>", if plain { " txBox=\"1\"" } else { "" }, geometry(s), fill_xml(s.fill), text_xml(s.text.as_ref().unwrap_or(&empty), s.anchor, page))
}

fn theme() -> String {
    let c = |n: &str, v: &str| format!("<a:{n}><a:srgbClr val=\"{v}\"/></a:{n}>");
    let colors: String = [("dk1", "18181C"), ("lt1", "FFFFFF"), ("dk2", "3A3A46"), ("lt2", "ECECF4"), ("accent1", "2E5CC8"), ("accent2", "C42B3A"), ("accent3", "287C3E"), ("accent4", "C96212"), ("accent5", "7A42BE"), ("accent6", "006E8C"), ("hlink", "2E5CC8"), ("folHlink", "7A42BE")].iter().map(|(a, b)| c(a, b)).collect();
    let font = format!("<a:latin typeface=\"{}\"/><a:ea typeface=\"\"/><a:cs typeface=\"\"/>", Face::Sans.name());
    let own = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    let line = |w: u32| format!("<a:ln w=\"{w}\">{own}</a:ln>");
    format!(
        "<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"Leafy\"><a:themeElements><a:clrScheme name=\"Leafy\">{colors}</a:clrScheme><a:fontScheme name=\"Leafy\"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name=\"Leafy\"><a:fillStyleLst>{own}{own}{own}</a:fillStyleLst><a:lnStyleLst>{}{}{}</a:lnStyleLst><a:effectStyleLst>{}</a:effectStyleLst><a:bgFillStyleLst>{own}{own}{own}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>",
        line(6350), line(12700), line(19050), "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3)
    )
}

pub fn save(pages: &[Page], size: P, path: &Path) -> std::io::Result<()> {
    let mut z = Package::new("ppt/presentation.xml", "presentationml.presentation.main");
    let mut links = vec![("slideMaster", "slideMasters/slideMaster1.xml".to_string())];
    let mut list = String::new();
    let mut media: HashMap<*const Vec<u8>, String> = HashMap::new();
    for (i, p) in pages.iter().enumerate() {
        let i = i + 1;
        links.push(("slide", format!("slides/slide{i}.xml")));
        let _ = write!(list, "<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 255 + i, i + 1);
        let mut own = vec![("slideLayout", "../slideLayouts/slideLayout1.xml".to_string())];
        let mut body = String::new();
        let mut group = 0;
        for (k, s) in p.shapes.iter().enumerate() {
            let pic = if let Form::Picture(d) = &s.form {
                let count = media.len() + 1;
                let name = media.entry(Arc::as_ptr(&d.0)).or_insert_with(|| {
                    let name = format!("image{count}.{}", if d.0.starts_with(&[0xff, 0xd8]) { "jpg" } else { "png" });
                    z.raw(&format!("ppt/media/{name}"), &d.0);
                    name
                });
                own.push(("image", format!("../media/{name}")));
                Some(own.len())
            } else {
                None
            };
            // Neighbours of one group stay one.
            if s.group != group {
                if group != 0 {
                    body += "</p:grpSp>";
                }
                group = s.group;
                if group != 0 {
                    let all = p.shapes[k..].iter().take_while(|o| o.group == group);
                    let (mut l, mut t, mut r, mut b) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
                    for o in all {
                        (l, t, r, b) = (l.min(o.x), t.min(o.y), r.max(o.x + o.w), b.max(o.y + o.h));
                    }
                    let (x, y, w, h) = (emu(l), emu(t), emu(r - l), emu(b - t));
                    let _ = write!(body, "<p:grpSp><p:nvGrpSpPr><p:cNvPr id=\"{0}\" name=\"{0}\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"{x}\" y=\"{y}\"/><a:ext cx=\"{w}\" cy=\"{h}\"/><a:chOff x=\"{x}\" y=\"{y}\"/><a:chExt cx=\"{w}\" cy=\"{h}\"/></a:xfrm></p:grpSpPr>", 5000 + k);
                }
            }
            body += &shape_xml(s, k + 2, p.ink(), pic);
        }
        if group != 0 {
            body += "</p:grpSp>";
        }
        let back = p.back.map(|f| format!("<p:bg><p:bgPr>{}<a:effectLst/></p:bgPr></p:bg>", fill_xml(Some(f)))).unwrap_or_default();
        z.add(&format!("ppt/slides/slide{i}.xml"), "presentationml.slide", &format!("<p:sld {NS}><p:cSld>{back}<p:spTree>{TREE}{body}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr><p:transition><p:fade/></p:transition></p:sld>"));
        z.links(&format!("ppt/slides/slide{i}.xml"), &own);
    }
    links.push(("theme", "theme/theme1.xml".into()));
    z.add("ppt/presentation.xml", "", &format!("<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst><p:sldIdLst>{list}</p:sldIdLst><p:sldSz cx=\"{}\" cy=\"{}\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>", emu(size.0), emu(size.1)));
    z.links("ppt/presentation.xml", &links);
    z.add("ppt/theme/theme1.xml", "theme", &theme());
    z.add("ppt/slideMasters/slideMaster1.xml", "presentationml.slideMaster", &format!("<p:sldMaster {NS}><p:cSld><p:bg><p:bgPr><a:solidFill><a:schemeClr val=\"bg1\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree>{TREE}</p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst></p:sldMaster>"));
    z.links("ppt/slideMasters/slideMaster1.xml", &[("slideLayout", "../slideLayouts/slideLayout1.xml".into()), ("theme", "../theme/theme1.xml".into())]);
    z.add("ppt/slideLayouts/slideLayout1.xml", "presentationml.slideLayout", &format!("<p:sldLayout {NS} type=\"blank\"><p:cSld name=\"Blank\"><p:spTree>{TREE}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"));
    z.links("ppt/slideLayouts/slideLayout1.xml", &[("slideMaster", "../slideMasters/slideMaster1.xml".into())]);
    z.save(path)
}

// ---------------------------------------------------------------- reading

struct Reader<'a> {
    zip: &'a [u8],
    colors: HashMap<String, Color>,
    pics: HashMap<String, Pixels>,
    out: Vec<Rc<Shape>>,
    group: u32,
}

/// Where a slide's placeholders get what they do not say themselves.
#[derive(Clone, Copy)]
struct Above<'a> {
    layout: Option<&'a Node>,
    master: Option<&'a Node>,
}

fn tree(n: &Node) -> Option<&Node> {
    n.kids.iter().find_map(|k| k.find("cSld"))?.find("spTree")
}

fn deep<'a>(n: &'a Node, path: &[&str]) -> Option<&'a Node> {
    path.iter().try_fold(n, |n, p| n.find(p))
}

fn holder(sp: &Node) -> Option<(String, String)> {
    let ph = sp.kids.iter().find(|k| k.name.starts_with("nv"))?.find("nvPr")?.find("ph")?;
    Some((ph.attr("type").unwrap_or("body").to_string(), ph.attr("idx").unwrap_or("0").to_string()))
}

impl<'a> Reader<'a> {
    fn color(&self, n: &Node, own: Option<Color>) -> Option<Color> {
        let k = n.kids.iter().find(|k| k.name.ends_with("Clr"))?;
        let val = k.attr("val").unwrap_or("");
        let mut c = match k.name.as_str() {
            "srgbClr" => office::color(val)?,
            "sysClr" => k.attr("lastClr").and_then(office::color).unwrap_or(if val.contains("indow") && !val.contains("Text") { Color::WHITE } else { Color::BLACK }),
            "schemeClr" if val == "phClr" => own?,
            "schemeClr" => *self.colors.get(val)?,
            "prstClr" => match val { "white" => Color::WHITE, "red" => Color::rgb(255, 0, 0), "blue" => Color::rgb(0, 0, 255), "green" => Color::rgb(0, 128, 0), "yellow" => Color::rgb(255, 255, 0), _ => Color::BLACK },
            _ => return None,
        };
        for m in &k.kids {
            let v = m.attr("val").and_then(|v| v.parse::<f32>().ok()).unwrap_or(100_000.0) / 100_000.0;
            let each = |f: &dyn Fn(f32) -> f32| Color::rgba(f(c.r as f32) as u8, f(c.g as f32) as u8, f(c.b as f32) as u8, c.a);
            c = match m.name.as_str() {
                "lumMod" | "shade" => each(&|x| (x * v).min(255.0)),
                "lumOff" => each(&|x| (x + 255.0 * v).min(255.0)),
                "tint" => each(&|x| x * v + 255.0 * (1.0 - v)),
                "alpha" => c.with_alpha(v),
                _ => c,
            };
        }
        Some(c)
    }

    /// `None`: says nothing. `Some(None)`: says there is none.
    fn fill(&self, n: &Node, own: Option<Color>) -> Option<Option<Fill>> {
        for k in &n.kids {
            match k.name.as_str() {
                "noFill" => return Some(None),
                "solidFill" => return Some(self.color(k, own).map(Fill::from)),
                "gradFill" => {
                    let mut stops: Vec<(f32, Color)> = k.find("gsLst")?.all("gs").filter_map(|g| Some((g.attr("pos")?.parse().ok()?, self.color(g, own)?))).collect();
                    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                    let angle = k.find("lin").and_then(|l| l.attr("ang")).and_then(|a| a.parse::<f32>().ok()).unwrap_or(5_400_000.0) / 60_000.0;
                    let (a, b) = (stops.first()?.1, stops.last()?.1);
                    return Some(Some(Fill { a, b: (stops.len() > 1).then_some(b), angle }));
                }
                _ => {}
            }
        }
        None
    }

    fn pic(&mut self, blip: &Node, links: &[(String, String)]) -> Option<Pixels> {
        let id = blip.attr("r:embed")?;
        let to = &links.iter().find(|l| l.0 == id)?.1;
        if let Some(p) = self.pics.get(to) {
            return Some(p.clone());
        }
        let data = crate::raster::unzip(self.zip, to)?;
        let p = Pixels(Arc::new(data));
        self.pics.insert(to.clone(), p.clone());
        Some(p)
    }

    fn text(&self, body: &Node, styles: &[&Node], whole: usize, base: Option<Color>, scale: f32) -> Doc {
        let mut paras = Vec::new();
        let num = |n: &Node, k: &str| n.attr(k).and_then(|v| v.parse::<f32>().ok());
        let look = |l: &mut Look, r: &Node| {
            l.size = num(r, "sz").map_or(l.size, |v| v / 100.0 * scale);
            l.bold = r.attr("b").map_or(l.bold, |v| v == "1" || v == "true");
            l.italic = r.attr("i").map_or(l.italic, |v| v == "1" || v == "true");
            l.under = r.attr("u").map_or(l.under, |v| v != "none");
            l.strike = r.attr("strike").map_or(l.strike, |v| v != "noStrike");
            if let Some(f) = self.fill(r, None).flatten() {
                l.ink = Some(f.a);
            }
            l.mark = r.find("highlight").and_then(|h| self.color(h, None)).or(l.mark);
            if let Some(f) = r.find("latin").and_then(|f| f.attr("typeface")).filter(|f| !f.starts_with('+')) {
                l.face = Face::of(f);
            }
        };
        for p in body.all("p") {
            let own = p.find("pPr");
            let level = own.and_then(|o| num(o, "lvl")).unwrap_or(0.0) as u8;
            let mut out = Para { level: level.min(8), ..Para::default() };
            let mut l = Look { size: 18.0 * scale, ..Look::default() };
            let name = format!("lvl{}pPr", level.min(8) + 1);
            // The master's style first, over it what the shape's look says.
            for (i, s) in styles.iter().rev().map(Some).chain([None]).enumerate() {
                if i == whole {
                    l.ink = base.or(l.ink);
                }
                let Some(q) = s.map_or(own, |s| s.find(&name)) else { continue };
                if let Some(a) = q.attr("algn") {
                    out.align = match a { "ctr" => 1, "r" => 2, "just" | "dist" => 3, _ => 0 };
                }
                for k in &q.kids {
                    match k.name.as_str() {
                        "buNone" => out.list = List::No,
                        "buChar" | "buBlip" => out.list = List::Dots,
                        "buAutoNum" => out.list = List::Numbers,
                        "defRPr" => look(&mut l, k),
                        _ => {}
                    }
                }
            }
            out.runs = vec![(0, l)];
            let mut any = false;
            for k in &p.kids {
                let mut q = l;
                if let Some(r) = k.find("rPr") {
                    look(&mut q, r);
                }
                let words = match k.name.as_str() {
                    "r" | "fld" => k.find("t").map(Node::words).unwrap_or_default(),
                    "br" => "\n".into(),
                    "endParaRPr" if !any => { look(&mut q, k); out.runs = vec![(0, q)]; continue }
                    _ => continue,
                };
                if !any {
                    out.runs = vec![(0, q)];
                }
                any = true;
                out.insert(out.text.len(), &words, q);
            }
            if out.text.is_empty() {
                out.list = List::No;
            }
            paras.push(Rc::new(out));
        }
        if paras.is_empty() {
            paras.push(Rc::default());
        }
        Doc { paras, loose: false, ..Doc::default() }
    }

    /// Off, size, turn and mirrors, through the groups it is in.
    fn place(x: &Node, m: (f32, f32, f32, f32)) -> Option<Shape> {
        let v = |n: &str, a: &str| x.find(n)?.attr(a)?.parse::<f32>().ok();
        let on = |a: &str| matches!(x.attr(a), Some("1" | "true"));
        let pt = |v: f32| v / 12700.0;
        Some(Shape {
            form: Form::Line(false, on("flipH"), on("flipV")),
            x: pt(v("off", "x")? * m.0 + m.2),
            y: pt(v("off", "y")? * m.1 + m.3),
            w: pt(v("ext", "cx")? * m.0),
            h: pt(v("ext", "cy")? * m.1),
            turn: x.attr("rot").and_then(|r| r.parse::<f32>().ok()).unwrap_or(0.0) / 60_000.0,
            ..Shape::default()
        })
    }

    fn form(sp: &Node, s: &Shape) -> Form {
        let Form::Line(_, fx, fy) = s.form else { return Form::Rect(0.0) };
        if let Some(c) = sp.find("custGeom").and_then(|c| c.find("pathLst")) {
            let mut segs = Vec::new();
            for p in c.all("path") {
                let side = |k: &str, d: f32| p.attr(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| *v > 0.0).unwrap_or(d);
                let (w, h) = (side("w", s.w * 12700.0).max(1.0), side("h", s.h * 12700.0).max(1.0));
                let m = M([if fx { -1.0 } else { 1.0 } / w, 0.0, 0.0, if fy { -1.0 } else { 1.0 } / h, fx as u8 as f32, fy as u8 as f32]);
                let mut one = Vec::new();
                for k in &p.kids {
                    let v: Vec<P> = k.all("pt").filter_map(|p| Some((p.attr("x")?.parse().ok()?, p.attr("y")?.parse().ok()?))).collect();
                    match (k.name.as_str(), v.as_slice()) {
                        ("moveTo", [a]) => one.push(Seg::Move(a.0, a.1)),
                        ("lnTo", [a]) => one.push(Seg::Line(a.0, a.1)),
                        ("cubicBezTo", [a, b, c]) => one.push(Seg::Curve(a.0, a.1, b.0, b.1, c.0, c.1)),
                        ("quadBezTo", [a, b]) => one.push(Seg::Curve(a.0, a.1, a.0, a.1, b.0, b.1)),
                        ("close", _) => one.push(Seg::Close),
                        _ => {}
                    }
                }
                segs.extend(crate::canvas::moved(&one, m));
            }
            if matches!(segs.first(), Some(Seg::Move(..))) {
                return Form::Path(segs);
            }
        }
        let g = sp.find("prstGeom");
        let adj = |n: usize, d: f32| g.and_then(|g| g.find("avLst")).and_then(|a| a.all("gd").nth(n)).and_then(|a| a.attr("fmla")).and_then(|f| f.trim_start_matches("val ").parse::<f32>().ok()).unwrap_or(d) / 100_000.0;
        match g.and_then(|g| g.attr("prst")).unwrap_or("rect") {
            "roundRect" | "round2SameRect" | "flowChartAlternateProcess" | "wedgeRoundRectCallout" => Form::Rect(adj(0, 16_667.0).clamp(0.0, 0.5)),
            "flowChartTerminator" => Form::Rect(0.5),
            "ellipse" | "flowChartConnector" | "circle" | "donut" => Form::Ellipse,
            "triangle" | "flowChartExtract" => Form::Triangle,
            "rightArrow" => Form::Arrow,
            "star5" => Form::Star(5, 0.4),
            "star4" => Form::Star(4, 0.4),
            "star6" | "star7" | "star8" => Form::Star(8, 0.7),
            "diamond" | "flowChartDecision" => Form::Star(2, 1.0),
            n if n == "line" || n.contains("Connector") => Form::Line(deep(sp, &["ln", "tailEnd"]).and_then(|t| t.attr("type")).is_some_and(|t| t != "none"), fx, fy),
            _ => Form::Rect(0.0),
        }
    }

    fn shapes(&mut self, node: &Node, m: (f32, f32, f32, f32), above: Option<Above>, links: &[(String, String)]) {
        for sp in &node.kids {
            match sp.name.as_str() {
                "grpSp" => {
                    let x = sp.find("grpSpPr").and_then(|g| g.find("xfrm"));
                    let v = |n: &str, a: &str| x.and_then(|x| x.find(n)?.attr(a)?.parse::<f32>().ok());
                    let to = match (v("off", "x"), v("off", "y"), v("ext", "cx"), v("ext", "cy"), v("chOff", "x"), v("chOff", "y"), v("chExt", "cx"), v("chExt", "cy")) {
                        (Some(x), Some(y), Some(w), Some(h), Some(a), Some(b), Some(c), Some(d)) if c > 0.0 && d > 0.0 => {
                            let (kx, ky) = (w / c, h / d);
                            (m.0 * kx, m.1 * ky, m.2 + m.0 * (x - a * kx), m.3 + m.1 * (y - b * ky))
                        }
                        _ => m,
                    };
                    let outer = self.group;
                    if outer == 0 {
                        self.group = self.out.len() as u32 + 1;
                    }
                    self.shapes(sp, to, above, links);
                    self.group = outer;
                }
                "AlternateContent" => {
                    if let Some(c) = sp.find("Fallback").or(sp.find("Choice")) {
                        self.shapes(c, m, above, links);
                    }
                }
                "graphicFrame" => self.table(sp, m),
                "sp" | "pic" | "cxnSp" => {
                    let hold = holder(sp);
                    // On a master or a layout: only what every slide shows.
                    if above.is_none() && hold.is_some() {
                        continue;
                    }
                    let same = |t: Option<&'_ Node>| -> Vec<Node> {
                        let (Some(t), Some((kind, idx))) = (t, &hold) else { return Vec::new() };
                        let all: Vec<&Node> = t.all("sp").collect();
                        let plain = |k: &str| if k == "ctrTitle" { "title".to_string() } else if k == "subTitle" { "body".to_string() } else { k.to_string() };
                        all.iter().find(|s| holder(s).is_some_and(|h| h.1 == *idx && *idx != "0")).or(all.iter().find(|s| holder(s).is_some_and(|h| h.0 == *kind))).or(all.iter().find(|s| holder(s).is_some_and(|h| plain(&h.0) == plain(kind)))).map(|s| vec![(*s).clone()]).unwrap_or_default()
                    };
                    let (layout, master) = above.map_or((Vec::new(), Vec::new()), |a| (same(a.layout.and_then(tree)), same(a.master.and_then(tree))));
                    let chain: Vec<&Node> = std::iter::once(sp).chain(&layout).chain(&master).collect();
                    let Some(mut s) = chain.iter().enumerate().find_map(|(i, n)| Self::place(deep(n, &["spPr", "xfrm"])?, if i == 0 { m } else { (1.0, 1.0, 0.0, 0.0) })) else { continue };
                    let Some(pr) = sp.find("spPr") else { continue };
                    s.form = Self::form(pr, &s);
                    s.group = self.group;
                    let style = |n: &str| sp.find("style").and_then(|t| t.find(n)).filter(|r| r.attr("idx") != Some("0")).and_then(|r| self.color(r, None));
                    s.fill = chain.iter().find_map(|n| self.fill(n.find("spPr")?, None)).unwrap_or_else(|| style("fillRef").map(Fill::from));
                    let ln = chain.iter().find_map(|n| deep(n, &["spPr", "ln"]));
                    s.line = ln.and_then(|l| self.fill(l, None)).unwrap_or_else(|| style("lnRef").map(Fill::from)).map(|f| f.a);
                    s.thick = ln.and_then(|l| l.attr("w")).and_then(|w| w.parse::<f32>().ok()).map_or(1.0, |w| w / 12700.0);
                    let font = style("fontRef");
                    let blip = sp.find("blipFill").or(pr.find("blipFill")).and_then(|b| b.find("blip"));
                    if let Some(p) = blip.and_then(|b| self.pic(b, links)) {
                        (s.form, s.fill) = (Form::Picture(p), None);
                    } else if let Some(t) = sp.find("txBody") {
                        let kind = hold.as_ref().map(|h| h.0.as_str());
                        let group = match kind { Some("title" | "ctrTitle") => "titleStyle", Some(_) => "bodyStyle", None => "otherStyle" };
                        let whole = above.and_then(|a| a.master).and_then(|m| m.kids.iter().find_map(|k| k.find("txStyles"))).and_then(|t| t.find(group));
                        let styles: Vec<&Node> = chain.iter().filter_map(|n| deep(n, &["txBody", "lstStyle"])).chain(whole).collect();
                        let fit = deep(t, &["bodyPr", "normAutofit"]).and_then(|f| f.attr("fontScale")).and_then(|v| v.parse::<f32>().ok()).unwrap_or(100_000.0) / 100_000.0;
                        let d = self.text(t, &styles, whole.is_some() as usize, font, fit);
                        let anchor = chain.iter().find_map(|n| deep(n, &["txBody", "bodyPr"])?.attr("anchor"));
                        s.anchor = match anchor { Some("ctr") => 1, Some("b") => 2, _ => 0 };
                        if d.end() != (0, 0) {
                            s.text = Some(d);
                        }
                    }
                    if s.fill.is_some() || s.line.is_some() || s.text.is_some() || matches!(s.form, Form::Picture(_)) {
                        self.out.push(Rc::new(s));
                    }
                }
                _ => {}
            }
        }
    }

    /// A table: boxes that move together.
    fn table(&mut self, n: &Node, m: (f32, f32, f32, f32)) {
        let mut all = Vec::new();
        n.every("tbl", &mut all);
        let (Some(t), Some(at)) = (all.first(), n.find("xfrm").and_then(|x| Self::place(x, m))) else { return };
        let len = |v: Option<&str>| v.and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0) / 12700.0;
        let cols: Vec<f32> = t.find("tblGrid").iter().flat_map(|g| g.all("gridCol")).map(|c| len(c.attr("w"))).collect();
        let group = if self.group != 0 { self.group } else { self.out.len() as u32 + 1 };
        let mut y = at.y;
        for r in t.all("tr") {
            let h = len(r.attr("h"));
            let mut x = at.x;
            for (c, w) in r.all("tc").zip(&cols) {
                let fill = c.find("tcPr").and_then(|p| self.fill(p, None)).flatten();
                let text = c.find("txBody").map(|b| self.text(b, &[], 0, None, 1.0));
                self.out.push(Rc::new(Shape { x, y, w: *w, h, fill, line: Some(Color::rgb(150, 150, 150)), thick: 0.75, text, anchor: 1, group, ..Shape::default() }));
                x += w;
            }
            y += h;
        }
    }
}

pub fn open(zip: &[u8]) -> Option<(Vec<Page>, P)> {
    let root = office::part(zip, "ppt/presentation.xml")?;
    let root = root.find("presentation")?;
    let links = office::links(zip, "ppt/presentation.xml");
    let side = |k: &str| root.find("sldSz")?.attr(k)?.parse::<f32>().ok().map(|v| (v / 12700.0).clamp(50.0, 5000.0));
    let size = (side("cx").unwrap_or(960.0), side("cy").unwrap_or(540.0));
    let mut pages = Vec::new();
    let mut parts: HashMap<String, (Option<Node>, Vec<(String, String)>)> = HashMap::new();
    let mut get = |name: &str| parts.entry(name.to_string()).or_insert_with(|| (office::part(zip, name), office::links(zip, name))).clone();
    let mut pics = HashMap::new();
    for id in root.find("sldIdLst").iter().flat_map(|l| l.all("sldId")) {
        let Some(to) = id.attr("r:id").and_then(|r| links.iter().find(|l| l.0 == r)) else { continue };
        let (Some(slide), own) = get(&to.1) else { continue };
        let up = |l: &[(String, String)], what: &str| l.iter().find(|l| l.1.contains(what)).map(|l| l.1.clone());
        let (layout, layout_links) = up(&own, "slideLayouts/").map(|n| get(&n)).unwrap_or_default();
        let (master, master_links) = up(&layout_links, "slideMasters/").map(|n| get(&n)).unwrap_or_default();
        let (theme, _) = up(&master_links, "theme/").map(|n| get(&n)).unwrap_or_default();
        let mut r = Reader { zip, colors: HashMap::new(), pics: std::mem::take(&mut pics), out: Vec::new(), group: 0 };
        let mut scheme = Vec::new();
        if let Some(t) = &theme {
            t.every("clrScheme", &mut scheme);
        }
        for c in scheme.first().iter().flat_map(|s| &s.kids) {
            if let Some(v) = r.color(c, None) {
                r.colors.insert(c.name.clone(), v);
            }
        }
        let map = master.as_ref().and_then(|m| m.kids.iter().find_map(|k| k.find("clrMap")));
        for (a, b) in [("bg1", "lt1"), ("tx1", "dk1"), ("bg2", "lt2"), ("tx2", "dk2")] {
            if let Some(c) = r.colors.get(map.and_then(|m| m.attr(a)).unwrap_or(b)).copied() {
                r.colors.insert(a.into(), c);
            }
        }
        let mut page = Page::default();
        for (n, l) in [(Some(&slide), &own), (layout.as_ref(), &layout_links), (master.as_ref(), &master_links)] {
            let Some(bg) = n.and_then(|n| n.kids.iter().find_map(|k| k.find("cSld"))).and_then(|c| c.find("bg")) else { continue };
            if let Some(p) = bg.find("bgPr") {
                if let Some(pic) = deep(p, &["blipFill", "blip"]).and_then(|b| r.pic(b, l)) {
                    r.out.push(Rc::new(Shape { form: Form::Picture(pic), w: size.0, h: size.1, ..Shape::default() }));
                }
                page.back = r.fill(p, None).flatten();
            } else {
                page.back = bg.find("bgRef").and_then(|b| r.color(b, None)).map(Fill::from);
            }
            break;
        }
        page.back = page.back.or(Some(Color::WHITE.into()));
        let one = (1.0, 1.0, 0.0, 0.0);
        let hidden = |n: &Node| n.kids.iter().any(|k| k.attr("showMasterSp") == Some("0"));
        if !hidden(&slide) {
            if let Some(t) = master.as_ref().filter(|_| !layout.as_ref().is_some_and(hidden)).and_then(tree) {
                r.shapes(t, one, None, &master_links);
            }
            if let Some(t) = layout.as_ref().and_then(tree) {
                r.shapes(t, one, None, &layout_links);
            }
        }
        if let Some(t) = tree(&slide) {
            r.shapes(t, one, Some(Above { layout: layout.as_ref(), master: master.as_ref() }), &own);
        }
        (page.shapes, pics) = (r.out, r.pics);
        pages.push(page);
    }
    if pages.is_empty() {
        pages.push(Page { back: Some(Color::WHITE.into()), ..Page::default() });
    }
    Some((pages, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_come_back_the_same() {
        let c = Color::rgb(10, 200, 30);
        let mut words = crate::canvas::words("Tytuł & <b>\nDrugi", 40.0, true, 1, Some(c));
        words.para(1).list = List::Dots;
        words.para(0).style(0..3, |l| l.under = true);
        let mut line = Shape { form: Form::Line(true, false, false), line: Some(c), thick: 3.0, ..Shape::default() };
        line.set_ends((50.0, 10.0), (20.0, 90.0));
        let png = leafy_render::png::encode_png(2, 1, &[255; 8]);
        let a = Page {
            sheet: None,
            back: Some(Fill { a: c, b: Some(Color::BLACK), angle: 45.0 }),
            shapes: vec![
                Shape { form: Form::Rect(0.2), x: 10.0, y: 20.0, w: 300.0, h: 80.0, turn: 15.0, fill: Some(c.with_alpha(0.4).into()), text: Some(words), anchor: 1, ..Shape::default() },
                line,
                Shape { form: Form::Ellipse, fill: Some(Color::BLACK.into()), group: 3, ..Shape::default() },
                Shape { form: Form::Arrow, fill: Some(Color::BLACK.into()), group: 3, ..Shape::default() },
                Shape { form: Form::Picture(Pixels(Arc::new(png.clone()))), ..Shape::default() },
                Shape { fill: Some(c.into()), ..Shape::from_path(&[Seg::Move(5.0, 5.0), Seg::Curve(9.0, 5.0, 20.0, 9.0, 30.0, 40.0), Seg::Line(5.0, 40.0), Seg::Close]) },
            ].into_iter().map(Rc::new).collect(),
        };
        let f = std::env::temp_dir().join(format!("leafy-test-{}.pptx", std::process::id()));
        save(&[a.clone(), Page { back: Some(Color::WHITE.into()), ..Page::default() }], (960.0, 540.0), &f).unwrap();
        let z = std::fs::read(&f).unwrap();
        let _ = std::fs::remove_file(&f);
        let (back, size) = open(&z).unwrap();
        assert_eq!((size, back.len(), back[1].shapes.len()), ((960.0, 540.0), 2, 0));
        assert_eq!(back[0].back, a.back);
        for (a, b) in a.shapes.iter().zip(&back[0].shapes) {
            assert_eq!((a.x.round(), a.y.round(), a.w.round(), a.h.round(), a.turn, a.line, a.anchor), (b.x.round(), b.y.round(), b.w.round(), b.h.round(), b.turn, b.line, b.anchor));
            assert_eq!((std::mem::discriminant(&a.form), a.group > 0), (std::mem::discriminant(&b.form), b.group > 0));
            assert_eq!(a.fill.map(|f| f.a), b.fill.map(|f| f.a));
            assert_eq!(a.text.as_ref().map(|t| &t.paras), b.text.as_ref().map(|t| &t.paras));
        }
        assert!(matches!(&back[0].shapes[4].form, Form::Picture(p) if *p.0 == png));
        assert_eq!(back[0].shapes[1].ends(), ((50.0, 10.0), (20.0, 90.0)));
        assert_eq!(back[0].shapes[2].group, back[0].shapes[3].group);
    }
}
