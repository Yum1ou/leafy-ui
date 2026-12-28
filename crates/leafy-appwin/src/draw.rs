//! Two apps on one engine (`raster`): the sketchbook (`leafy-app draw`:
//! brush, layers, smoothing, hold for a straight line) and the picture
//! editor (`leafy-app edit`: pixels, selection, text, gradient,
//! adjustments, effects, resizing, after Paint.NET; Minecraft textures).

use crate::app::{sym, App, Cursor, Cx, Ev, Finger, Key, Pen, Tip, Ui, BTN_LEFT, BTN_RIGHT};
use crate::kit::{self, Browse, Browsed, Hits, Line, Scroll};
use crate::mine::{self, Game, Model};
use crate::raster::{meet, sane, Area, Doc, Effect, Ink, Rgba, Shape, BLENDS, FORMS};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::png::{encode_png, Image};
use leafy_render::text::TextEngine;
use leafy_render::Scene;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Brush,
    Pixel,
    Eraser,
    Bucket,
    Gradient,
    Pick,
    Line,
    Rect,
    Ellipse,
    Text,
    Select,
    Lasso,
    Wand,
    Move,
    Clone,
    Recolour,
    Hand,
}

/// (tool, icon, name, shortcut)
const TOOLS: [(Tool, char, &str, char); 17] = [
    (Tool::Brush, '\u{e6f0}', "Brush", 'b'),
    (Tool::Pixel, glyph::PENCIL, "Pixels", 'p'),
    (Tool::Eraser, '\u{e21e}', "Eraser", 'e'),
    (Tool::Bucket, '\u{e392}', "Bucket", 'g'),
    (Tool::Gradient, '\u{eb42}', "Gradient", 'd'),
    (Tool::Pick, '\u{e568}', "Eyedropper", 'i'),
    (Tool::Line, '\u{e6d2}', "Line", 'l'),
    (Tool::Rect, '\u{e3f0}', "Rectangle", 'r'),
    (Tool::Ellipse, '\u{e18a}', "Ellipse", 'o'),
    (Tool::Text, '\u{e48a}', "Text", 't'),
    (Tool::Select, '\u{e69a}', "Selection", 's'),
    (Tool::Lasso, '\u{edc6}', "Lasso", 'q'),
    (Tool::Wand, '\u{e6b6}', "Magic wand", 'w'),
    (Tool::Move, '\u{e0a4}', "Move", 'm'),
    (Tool::Clone, '\u{ea48}', "Clone stamp", 'c'),
    (Tool::Recolour, '\u{e6c8}', "Recolour", 'k'),
    (Tool::Hand, '\u{e298}', "Hand", 'h'),
];
const SKETCH: [Tool; 8] = [Tool::Brush, Tool::Eraser, Tool::Bucket, Tool::Pick, Tool::Line, Tool::Rect, Tool::Ellipse, Tool::Hand];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    New,
    Open,
    Save,
    SaveAs,
    Undo,
    Redo,
    In,
    Out,
    Fit,
    Panel,
    Swap,
    LayerAdd,
    LayerCopy,
    LayerUp,
    LayerDown,
    LayerMerge,
    LayerDelete,
    Flatten,
    Insert,
    Cut,
    Copy,
    Paste,
    SelectAll,
    SelectNone,
    Clear,
    FillAll,
    CropTo,
    Turn(u8),
    Flip(bool),
    Resize,
    Canvas,
    Scale(u8),
    Fx(u8),
    FxDone,
    FxNot,
    Filled,
    Sharp,
    Tiled,
    Everywhere,
    Lock,
    SelectRest,
    LayerName,
    Hex,
    Game,
    NewBlock(u8),
    NewSkin,
    FrameAdd,
    FrameDrop,
    /// Of the animator.
    Reel(Do),
    Animate,
}

const SELECTION: [(&str, Act); 10] = [
    ("Copy", Act::Copy),
    ("Cut", Act::Cut),
    ("Paste", Act::Paste),
    ("Select all", Act::SelectAll),
    ("Deselect", Act::SelectNone),
    ("Select the rest", Act::SelectRest),
    ("Clear", Act::Clear),
    ("Fill with the main colour", Act::FillAll),
    ("Crop to the selection", Act::CropTo),
    ("Insert a picture", Act::Insert),
];
const PICTURE: [(&str, Act); 13] = [
    ("Turn right", Act::Turn(1)),
    ("Turn left", Act::Turn(3)),
    ("Turn 180°", Act::Turn(2)),
    ("Flip horizontally", Act::Flip(false)),
    ("Flip vertically", Act::Flip(true)),
    ("Resize", Act::Resize),
    ("Canvas size", Act::Canvas),
    ("50%", Act::Scale(0)),
    ("200%", Act::Scale(1)),
    ("×2 sharp", Act::Scale(2)),
    ("×4 sharp", Act::Scale(4)),
    ("×8 sharp", Act::Scale(8)),
    ("Flatten", Act::Flatten),
];
/// An effect with a slider (`lo` = `hi`: without one). `make` gets its value
/// and the main colour.
struct Fx {
    name: &'static str,
    lo: f32,
    hi: f32,
    at: f32,
    make: fn(f32, Rgba) -> Effect,
}
const fn fx(name: &'static str, lo: f32, hi: f32, at: f32, make: fn(f32, Rgba) -> Effect) -> Fx {
    Fx { name, lo, hi, at, make }
}
const EFFECTS: [Fx; 25] = [
    fx("Brightness", -100.0, 100.0, 10.0, |v, _| Effect::Brightness(v / 200.0)),
    fx("Contrast", -100.0, 100.0, 20.0, |v, _| Effect::Contrast(1.0 + v / 100.0)),
    fx("Saturation", -100.0, 100.0, 25.0, |v, _| Effect::Saturation(1.0 + v / 100.0)),
    fx("Hue", -180.0, 180.0, 30.0, |v, _| Effect::Hue(v)),
    fx("Warmth", -100.0, 100.0, 30.0, |v, _| Effect::Warmth(v / 100.0)),
    fx("Middle tones", 20.0, 300.0, 130.0, |v, _| Effect::Gamma(v / 100.0)),
    fx("Auto levels", 0.0, 0.0, 0.0, |_, _| Effect::AutoLevels),
    fx("Greyscale", 0.0, 0.0, 0.0, |_, _| Effect::Grey),
    fx("Sepia", 0.0, 0.0, 0.0, |_, _| Effect::Sepia),
    fx("Negative", 0.0, 0.0, 0.0, |_, _| Effect::Invert),
    fx("Black and white", 1.0, 255.0, 128.0, |v, _| Effect::Threshold(v as i32)),
    fx("Fewer shades", 2.0, 32.0, 6.0, |v, _| Effect::Posterize(v as i32)),
    fx("Fewer colours", 2.0, 64.0, 16.0, |v, _| Effect::Colours(v as i32)),
    fx("Blur", 1.0, 60.0, 4.0, |v, _| Effect::Blur(v as i32)),
    fx("Smear", 1.0, 60.0, 8.0, |v, _| Effect::Motion(v as i32)),
    fx("Sharpen", 0.0, 0.0, 0.0, |_, _| Effect::Sharpen),
    fx("Glow", 5.0, 100.0, 50.0, |v, _| Effect::Glow(v / 100.0)),
    fx("Find edges", 0.0, 0.0, 0.0, |_, _| Effect::Edges),
    fx("Emboss", 5.0, 200.0, 60.0, |v, _| Effect::Emboss(v / 100.0)),
    fx("Pixelate", 2.0, 64.0, 8.0, |v, _| Effect::Pixelate(v as i32)),
    fx("Noise", 1.0, 128.0, 25.0, |v, _| Effect::Noise(v as i32, true)),
    fx("Grain", 1.0, 128.0, 16.0, |v, _| Effect::Noise(v as i32, false)),
    fx("Vignette", 5.0, 100.0, 60.0, |v, _| Effect::Vignette(v / 100.0)),
    fx("Outline", 1.0, 20.0, 2.0, |v, c| Effect::Outline(v as i32, c)),
    fx("Shadow", 1.0, 60.0, 8.0, |v, _| Effect::Shadow(v as i32)),
];
const SIZES: [(&str, i32, i32); 15] = [
    ("1920×1080", 1920, 1080),
    ("1600×1000", 1600, 1000),
    ("1280×800", 1280, 800),
    ("2048×2048", 2048, 2048),
    ("1024×1024", 1024, 1024),
    ("A4 150 dpi", 1240, 1754),
    ("Avatar 512×512", 512, 512),
    ("Logo 1000×1000", 1000, 1000),
    ("YouTube 2560×1440", 2560, 1440),
    ("YouTube 1280×720", 1280, 720),
    ("Twitch 1200×480", 1200, 480),
    ("Discord 960×540", 960, 540),
    ("Minecraft 64×64", 64, 64),
    ("16×16", 16, 16),
    ("32×32", 32, 32),
];
const SWATCHES: [&str; 14] = ["#000000", "#5f6368", "#ffffff", "#d93025", "#f29900", "#fdd663", "#1e8e3e", "#81c995", "#12b5cb", "#1a73e8", "#8ab4f8", "#9334e6", "#f538a0", "#8d5524"];

#[derive(Clone, Copy, PartialEq, Debug)]
enum Knob {
    Size,
    Opacity,
    Hard,
    Smooth,
    Tolerance,
    Letters,
    Layer,
    Hue,
    /// Saturation across, brightness down.
    Shade,
    /// The effect being tried.
    Fx,
    Ticks,
    /// Of the animator: speed and the onion skin.
    Fps,
    Before,
    After,
    Skin,
    /// Turning the model.
    Spin,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Tool(usize),
    Act(Act),
    Knob(Knob),
    Swatch(usize),
    /// A colour of the picture, a shade of the main one.
    Mine(usize),
    Tint(usize),
    Step(usize),
    Blend(usize),
    Form(usize),
    Mirror(usize),
    Press(usize),
    Fingers(usize),
    Model(usize),
    Texture(usize),
    Layer(usize),
    Eye(usize),
    Tab(usize),
    Size(usize),
    Frame(usize),
    Ok,
    Cancel,
    Panel,
}

enum Dialog {
    New(Line),
    Size(Line, bool),
    Text(Line, (f32, f32)),
    Open(Browse),
    Insert(Browse),
    Save(Browse),
    Name(Line),
    Hex(Line),
    Game(Box<Textures>),
}

/// Choosing one of the game's textures.
struct Textures {
    line: Line,
    found: Vec<usize>,
    scroll: Scroll,
    small: std::collections::HashMap<usize, Arc<Image>>,
    game: Option<Game>,
    finding: Option<std::sync::Mutex<Receiver<Option<Game>>>>,
}

/// A part of the layer lifted by the Move tool: moved, stretched and turned
/// until it is put down.
struct Piece {
    img: Image,
    from: Area,
    shape: Option<Arc<Vec<u8>>>,
    selected: bool,
    at: Pose,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Pose {
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    angle: f32,
}

impl Pose {
    fn of(a: Area) -> Pose {
        Pose { cx: (a[0] + a[2]) as f32 * 0.5, cy: (a[1] + a[3]) as f32 * 0.5, w: (a[2] - a[0]) as f32, h: (a[3] - a[1]) as f32, angle: 0.0 }
    }
    /// A point of it, both −1..1, on the picture.
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        let (s, c) = self.angle.sin_cos();
        let (x, y) = (x * self.w * 0.5, y * self.h * 0.5);
        (self.cx + x * c - y * s, self.cy + x * s + y * c)
    }
    /// A point of the picture, from its middle, unturned.
    fn within(&self, p: (f32, f32)) -> (f32, f32) {
        let (s, c) = self.angle.sin_cos();
        let (x, y) = (p.0 - self.cx, p.1 - self.cy);
        (x * c + y * s, y * c - x * s)
    }
}

/// The handles of a piece, −1..1.
const GRIPS: [(f32, f32); 8] = [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (-1.0, 1.0), (-1.0, 0.0)];

enum Drag {
    /// Last point laid, and the smoothed pointer.
    Stroke { from: (f32, f32), last: (f32, f32), still: Instant, straight: bool },
    Shape((f32, f32)),
    Select((f32, f32)),
    Lasso(Vec<(f32, f32)>),
    Carry((f32, f32), Pose),
    Stretch(usize, Pose),
    Turn,
    Pan { from: (f32, f32), pan: (f32, f32) },
    Knob(Knob, Rect),
    /// A frame along the strip: from where, and whether it moved yet.
    Frame(f32, bool),
}

mod reel;
use reel::Do;

const TILE: i32 = 256;

/// The fingers that move, zoom and turn the picture.
#[derive(Default)]
struct Hands {
    down: Vec<(i32, (f32, f32))>,
    /// Where the first two were, and the view, when their number changed.
    from: [(f32, f32); 2],
    view: (f32, (f32, f32), f32),
    /// The view before the first came down.
    first: (f32, (f32, f32), f32),
    began: Option<Instant>,
    /// Turned far enough that it is meant.
    turning: bool,
}

/// Quarter turns hold on to a turned picture.
fn settle(a: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI, TAU};
    let a = (a + PI).rem_euclid(TAU) - PI;
    let near = (a / FRAC_PI_2).round() * FRAC_PI_2;
    if (a - near).abs() < 0.07 { near } else { a }
}

pub struct Draw {
    prefs: leafy_core::appset::Mine,
    editor: bool,
    /// The frames, in the animator.
    reel: Option<reel::Reel>,
    doc: Doc,
    path: Option<PathBuf>,
    tool: Tool,
    size: f32,
    opacity: f32,
    hard: f32,
    smooth: f32,
    tolerance: f32,
    letters: f32,
    filled: bool,
    sharp: bool,
    tiled: bool,
    /// Hue 0..360, saturation, value; the second colour as is.
    hsv: (f32, f32, f32),
    second: Rgba,
    shade: Option<(u32, Arc<Image>)>,
    rainbow: Arc<Image>,
    tab: usize,
    panel: bool,
    scroll: Scroll,
    hits: Hits<Hit>,
    dialog: Option<Dialog>,
    drag: Option<Drag>,
    space: bool,
    pointer: Option<(f32, f32)>,
    /// Where the canvas is, how big a pixel is, where its corner is.
    view: Rect,
    zoom: f32,
    pan: (f32, f32),
    /// The picture turned under the hand (radians, about its corner).
    turn: f32,
    fitted: bool,
    follow: bool,
    hands: Hands,
    /// How hard the pen presses, while it draws.
    pressure: Option<f32>,
    /// Radius of the stroke where it is now.
    wide: f32,
    by_pressure: bool,
    /// `draw_touch`: automatic, draw, move the picture.
    fingers: usize,
    pen_there: bool,
    /// The tool to go back to after the pen's eraser end.
    back: Option<Tool>,
    tiles: Vec<Option<Arc<Image>>>,
    /// The tiles just replaced: a new one never gets the same address, which
    /// is how the window tells that it changed.
    old: Vec<Arc<Image>>,
    /// View of the tiles: zoom, pan, size, sharp, tiled.
    seen: (f32, f32, f32, f32, i32, i32, bool, bool),
    clip: Option<Image>,
    status: Option<(String, Instant)>,
    scale: f32,
    shift: bool,
    ctrl: bool,
    /// The right button paints with the second colour.
    other: bool,
    form: usize,
    everywhere: bool,
    /// Bit 0: the left side draws the right one, bit 1: the top the bottom.
    mirror: usize,
    piece: Option<Piece>,
    clone_from: Option<(f32, f32)>,
    clone_by: Option<(i32, i32)>,
    recolour: Rgba,
    /// Where the last stroke ended: Shift goes on from there.
    ended: Option<(f32, f32)>,
    tune: Option<(usize, f32)>,
    /// The slider moved since the effect was last shown.
    retune: bool,
    /// Grows with every change of what is seen.
    version: u64,
    mine: (u64, Vec<Rgba>),
    thumbs: Vec<(usize, Arc<Image>)>,
    model: Model,
    spin: (f32, f32),
    ticks: i32,
    frame: i32,
    cube: Option<((u64, i32, i32, i32, i32, u8), Arc<Image>)>,
    born: Instant,
    /// What the resource pack needs besides the texture.
    beside: Vec<(PathBuf, Vec<u8>)>,
    warned: Option<Instant>,
}

/// `img` in at most n × n, with its pixels left square.
fn small(img: &[u8], w: i32, h: i32, n: i32) -> Image {
    let k = n as f32 / w.max(h) as f32;
    let (nw, nh) = (((w as f32 * k) as i32).max(1), ((h as f32 * k) as i32).max(1));
    let mut rgba = Vec::with_capacity((nw * nh * 4) as usize);
    for y in 0..nh {
        for x in 0..nw {
            let o = ((y * h / nh * w + x * w / nw) * 4) as usize;
            rgba.extend_from_slice(&img[o..o + 4]);
        }
    }
    Image { width: nw as u32, height: nh as u32, rgba }
}

fn hsv(h: f32, s: f32, v: f32) -> Rgba {
    let f = |n: f32| {
        let k = (n + h / 60.0) % 6.0;
        ((v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)) * 255.0 + 0.5) as u8
    };
    [f(5.0), f(3.0), f(1.0), 255]
}

fn to_hsv(c: Rgba) -> (f32, f32, f32) {
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| v as f32 / 255.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let d = hi - lo;
    let h = if d == 0.0 { 0.0 } else if hi == r { 60.0 * ((g - b) / d).rem_euclid(6.0) } else if hi == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
    (h, if hi == 0.0 { 0.0 } else { d / hi }, hi)
}

/// Darker and lighter ones of a colour; shadows lean to blue and lights to
/// yellow, as painters of small textures do it.
fn tints((h, s, v): (f32, f32, f32)) -> [Rgba; 7] {
    std::array::from_fn(|i| {
        let k = i as f32 / 3.0 - 1.0;
        let to = if k < 0.0 { 240.0 } else { 60.0 };
        let turn = ((to - h + 540.0) % 360.0 - 180.0).clamp(-14.0, 14.0) * k.abs();
        let v2 = if k < 0.0 { v * (1.0 + k * 0.65) } else { v + (1.0 - v) * k * 0.8 };
        let s2 = if s == 0.0 { 0.0 } else { (s * (1.0 - k.max(0.0) * 0.5) + (-k).max(0.0) * 0.12).min(1.0) };
        if i == 3 { hsv(h, s, v) } else { hsv((h + if s == 0.0 { 0.0 } else { turn }).rem_euclid(360.0), s2, v2) }
    })
}

/// "800x600", "800 600".
fn parse_size(s: &str) -> Option<(i32, i32)> {
    let mut n = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse::<i32>().ok());
    let (w, h) = (n.next()??, n.next()??);
    (n.next().is_none() && sane(w, h)).then_some((w, h))
}

impl Draw {
    pub fn new(editor: bool, file: Option<PathBuf>) -> Draw {
        let mut d = Draw::blank(editor);
        d.begin(file);
        d
    }

    fn blank(editor: bool) -> Draw {
        let mine = crate::kit::mine();
        let (smooth, sharp) = (mine.num("draw_smooth"), mine.on("edit_grid"));
        let (by_pressure, fingers) = (mine.on("draw_pressure"), mine.index("draw_touch"));
        Draw {
            prefs: mine,
            editor,
            reel: None,
            doc: if editor { Doc::new(1280, 800, Some([255; 4])) } else { Doc::new(1600, 1000, Some([255; 4])) },
            path: None,
            tool: Tool::Brush,
            size: 8.0,
            opacity: 1.0,
            hard: if editor { 0.9 } else { 1.0 },
            smooth: if editor { 0.0 } else { smooth },
            tolerance: 24.0,
            letters: 48.0,
            filled: false,
            sharp,
            tiled: false,
            hsv: (0.0, 0.0, 0.0),
            second: [255; 4],
            shade: None,
            rainbow: Arc::new(Image { width: 360, height: 1, rgba: (0..360).flat_map(|h| hsv(h as f32, 1.0, 1.0)).collect() }),
            tab: 0,
            panel: true,
            scroll: Scroll::default(),
            hits: Hits::new(),
            dialog: None,
            drag: None,
            space: false,
            pointer: None,
            view: Rect::default(),
            zoom: 1.0,
            pan: (0.0, 0.0),
            turn: 0.0,
            fitted: false,
            follow: true,
            hands: Hands::default(),
            pressure: None,
            wide: 4.0,
            by_pressure,
            fingers,
            pen_there: false,
            back: None,
            tiles: Vec::new(),
            old: Vec::new(),
            seen: (0.0, 0.0, 0.0, 0.0, 0, 0, false, false),
            clip: None,
            status: None,
            scale: 1.0,
            shift: false,
            ctrl: false,
            other: false,
            form: 0,
            everywhere: false,
            mirror: 0,
            piece: None,
            clone_from: None,
            clone_by: None,
            recolour: [0; 4],
            ended: None,
            tune: None,
            retune: false,
            version: 0,
            mine: (u64::MAX, Vec::new()),
            thumbs: Vec::new(),
            model: Model::Block,
            spin: (-0.6, -0.4),
            ticks: 4,
            frame: 0,
            cube: None,
            born: Instant::now(),
            beside: Vec::new(),
            warned: None,
        }
    }

    fn begin(&mut self, file: Option<PathBuf>) {
        if let Some(p) = file {
            return self.open(&p);
        }
        // What was not saved when the window closed.
        let Ok(b) = std::fs::read(self.kept()) else { return };
        if self.reel.is_some() {
            if self.open_reel(&b, None) {
                self.doc.changed = true;
                self.say(t("Unsaved animation restored").into());
            }
        } else if let Some(doc) = Doc::open_ora(&b) {
            self.doc = doc;
            self.doc.changed = true;
            self.say(t("Unsaved picture restored").into());
        }
    }

    fn kept(&self) -> PathBuf {
        leafy_core::paths::data_dir().join(if self.reel.is_some() { "animate-unsaved.leafyanim" } else if self.editor { "edit-unsaved.ora" } else { "draw-unsaved.ora" })
    }
    fn folder(&self) -> PathBuf {
        let dir = leafy_core::paths::user_dir("PICTURES", "Pictures");
        if self.reel.is_some() { dir.join("Animations") } else if self.editor { dir } else { dir.join("Drawings") }
    }
    fn say(&mut self, s: String) {
        self.status = Some((s, Instant::now()));
    }
    fn color(&self) -> Rgba {
        hsv(self.hsv.0, self.hsv.1, self.hsv.2)
    }
    fn set_color(&mut self, c: Rgba) {
        let new = to_hsv(c);
        // Greys have no hue of their own: keep the slider where it is.
        self.hsv = (if new.1 == 0.0 { self.hsv.0 } else { new.0 }, new.1, new.2);
    }
    fn ink(&self) -> Ink {
        let a = (self.opacity * 255.0).round() as u8;
        let c = if self.other { self.second } else { self.color() };
        match self.tool {
            Tool::Eraser => return Ink::Erase(a),
            Tool::Clone => {
                let (dx, dy) = self.clone_by.unwrap_or_default();
                return Ink::Clone(dx, dy, a);
            }
            Tool::Recolour => return Ink::Recolour(self.recolour, [c[0], c[1], c[2], a], self.tolerance as u8),
            _ => {}
        }
        Ink::Paint([c[0], c[1], c[2], a])
    }

    /// Another picture in the place of this one.
    fn change(&mut self, d: Doc, path: Option<PathBuf>) {
        self.doc = d;
        self.path = path;
        (self.piece, self.tune, self.drag, self.dialog) = (None, None, None, None);
        (self.ended, self.clone_from, self.clone_by) = (None, None, None);
        self.beside.clear();
        self.thumbs.clear();
        self.fitted = false;
        self.version += 1;
        self.thread_reel();
        let (w, h) = (self.doc.w, self.doc.h);
        if w <= 128 && self.editor {
            self.sharp = true;
            if matches!(self.tool, Tool::Brush) {
                (self.tool, self.size) = (Tool::Pixel, 1.0);
            }
            if w == 64 && (h == 64 || h == 32) {
                self.model = Model::Skin(false);
            } else if mine::frames(w, h) > 1 || w == h {
                self.model = Model::Block;
            }
        }
    }

    // ---- the piece under the Move tool

    fn lift(&mut self) {
        self.land();
        let selected = self.doc.selection.is_some();
        let from = if selected { self.doc.bounds() } else { self.doc.content() };
        if from[2] <= from[0] || !self.doc.layer().visible {
            return;
        }
        let shape = self.doc.chosen.clone();
        self.doc.select(Some(from), shape.clone());
        let img = self.doc.copy();
        self.doc.select(None, None);
        self.doc.label = "Move";
        self.doc.begin();
        self.piece = Some(Piece { img, from, shape, selected, at: Pose::of(from) });
    }

    fn show_piece(&mut self) {
        let Some(p) = self.piece.as_ref() else { return };
        self.doc.restart();
        self.doc.select(Some(p.from), p.shape.clone());
        self.doc.clear();
        self.doc.select(None, None);
        let q = p.at;
        self.doc.stamp_turned(&p.img, q.cx, q.cy, q.w, q.h, q.angle, self.sharp && self.doc.w.max(self.doc.h) <= 256);
    }

    /// Put the piece down, and keep the effect being tried.
    fn land(&mut self) {
        self.tune = None;
        let Some(p) = self.piece.take() else { return self.doc.finish() };
        if p.at == Pose::of(p.from) {
            self.doc.cancel();
            return self.doc.select(p.selected.then_some(p.from), p.shape);
        }
        self.doc.finish();
        let q = p.at;
        if !p.selected || q.angle != 0.0 {
            return;
        }
        let a = [(q.cx - q.w * 0.5).round() as i32, (q.cy - q.h * 0.5).round() as i32, (q.cx + q.w * 0.5).round() as i32, (q.cy + q.h * 0.5).round() as i32];
        match p.shape {
            // The shape goes along.
            Some(m) if (q.w, q.h) == (p.img.width as f32, p.img.height as f32) => {
                let (dx, dy) = (a[0] - p.from[0], a[1] - p.from[1]);
                let mut to = vec![0; m.len()];
                let r = meet([p.from[0] + dx, p.from[1] + dy, p.from[2] + dx, p.from[3] + dy], self.doc.full());
                for y in r[1]..r[3] {
                    for x in r[0]..r[2] {
                        to[(y * self.doc.w + x) as usize] = m[((y - dy) * self.doc.w + x - dx) as usize];
                    }
                }
                self.doc.select_mask(to);
            }
            Some(_) => {}
            None => self.doc.select(Some(a), None),
        }
    }

    fn set_tool(&mut self, tool: Tool) {
        self.land();
        self.tool = tool;
        if tool == Tool::Move {
            self.lift();
        }
    }

    fn to_view(&self, p: (f32, f32)) -> (f32, f32) {
        let (s, c) = self.spun();
        let (x, y) = (p.0 * self.zoom, p.1 * self.zoom);
        (self.view.x + self.pan.0 + x * c - y * s, self.view.y + self.pan.1 + x * s + y * c)
    }
    /// Sine and cosine of the turn; exactly 0 and 1 when upright.
    fn spun(&self) -> (f32, f32) {
        if self.turn == 0.0 { (0.0, 1.0) } else { self.turn.sin_cos() }
    }
    /// Move the picture so that its point `p` is at (x, y).
    fn put(&mut self, p: (f32, f32), x: f32, y: f32) {
        self.pan = (0.0, 0.0);
        let at = self.to_view(p);
        self.pan = ((x - at.0).round(), (y - at.1).round());
        (self.fitted, self.follow) = (true, false);
    }
    /// The handle for turning, in the window.
    fn turner(&self, q: &Pose) -> (f32, f32) {
        let p = self.to_view(q.point(0.0, -1.0));
        let (s, c) = (q.angle + self.turn).sin_cos();
        (p.0 + s * 30.0 * self.scale, p.1 - c * 30.0 * self.scale)
    }

    fn grab_piece(&mut self, x: f32, y: f32) -> bool {
        let Some(q) = self.piece.as_ref().map(|p| p.at) else { return false };
        let far = |p: (f32, f32)| (p.0 - x).hypot(p.1 - y);
        let p = self.to_doc(x, y);
        let (u, v) = q.within(p);
        let inside = u.abs() <= q.w * 0.5 && v.abs() <= q.h * 0.5;
        // The middle of a small piece stays free for moving it.
        let near = 14.0 * self.scale;
        let near = if inside { near.min(q.w.min(q.h) * self.zoom * 0.3) } else { near };
        let grip = (0..GRIPS.len()).map(|i| (far(self.to_view(q.point(GRIPS[i].0, GRIPS[i].1))), i)).min_by(|a, b| a.0.total_cmp(&b.0));
        if far(self.turner(&q)) < near {
            self.drag = Some(Drag::Turn);
        } else if let Some((_, i)) = grip.filter(|g| g.0 <= near) {
            self.drag = Some(Drag::Stretch(i, q));
        } else {
            if !inside {
                return false;
            }
            self.drag = Some(Drag::Carry(p, q));
        }
        true
    }

    fn open(&mut self, p: &Path) {
        if self.reel.is_some() && p.extension().is_some_and(|e| e == reel::EXT) {
            if !std::fs::read(p).is_ok_and(|b| self.open_reel(&b, Some(p.to_path_buf()))) {
                self.say(format!("{}: {}", t("Cannot open"), p.display()));
            }
            return;
        }
        match Doc::open(p) {
            // Under the frames, not something to write over.
            Some(d) => self.change(d, self.reel.is_none().then(|| p.to_path_buf())),
            None => self.say(format!("{}: {}", t("Cannot open"), p.display())),
        }
    }

    fn save(&mut self, p: PathBuf) {
        self.land();
        let p = if p.extension().is_none() { p.with_extension(if self.reel.is_some() { reel::EXT } else if self.editor { "png" } else { "ora" }) } else { p };
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let _ = p.parent().map(std::fs::create_dir_all);
        if self.reel.is_some() && matches!(ext.as_str(), "gif" | "mp4" | "webm" | "png") {
            return self.export(p);
        }
        // Whatever else was typed: the project.
        let p = if self.reel.is_some() && ext != reel::EXT { PathBuf::from(format!("{}.{}", p.display(), reel::EXT)) } else { p };
        let done = match ext.as_str() {
            _ if self.reel.is_some() => leafy_core::fsio::save(&p, &self.reel_bytes()).is_ok(),
            "ora" => leafy_core::fsio::save(&p, &self.doc.ora()).is_ok(),
            "png" => leafy_core::fsio::save(&p, &self.doc.png()).is_ok(),
            _ => {
                // Other formats through ImageMagick, into place only when whole.
                let tmp = p.with_file_name(format!(".leafy-{}.{ext}", std::process::id()));
                let src = tmp.with_extension("png");
                let ok = std::fs::write(&src, self.doc.png()).is_ok()
                    && std::process::Command::new("magick").arg(&src).args(["-background", "white", "-alpha", "remove", "-quality", &format!("{:.0}", self.prefs.num("edit_quality"))]).arg(&tmp).status().is_ok_and(|s| s.success())
                    && std::fs::read(&tmp).is_ok_and(|b| leafy_core::fsio::save(&p, &b).is_ok());
                let _ = (std::fs::remove_file(&src), std::fs::remove_file(&tmp));
                ok
            }
        };
        if done {
            // Only a project holds the layers; the picture counts as saved
            // either way.
            self.doc.changed = false;
            let _ = std::fs::remove_file(self.kept());
            if p.starts_with(mine::pack()) {
                for (file, text) in std::mem::take(&mut self.beside) {
                    if !file.exists() {
                        let _ = leafy_core::fsio::save(&file, &text);
                    }
                }
            }
            self.say(format!("{}{}", t("Saved: "), p.display()));
            self.path = Some(p);
        } else {
            self.say(format!("{}: {}", t("Cannot save"), p.display()));
        }
    }

    // ---- the view

    fn to_doc(&self, x: f32, y: f32) -> (f32, f32) {
        let (s, c) = self.spun();
        let (x, y) = (x - self.view.x - self.pan.0, y - self.view.y - self.pan.1);
        ((x * c + y * s) / self.zoom, (y * c - x * s) / self.zoom)
    }
    fn fit(&mut self) {
        self.turn = 0.0;
        let k = ((self.view.w - 24.0) / self.doc.w as f32).min((self.view.h - 24.0) / self.doc.h as f32).max(0.01);
        // Small pictures grow by whole steps.
        self.zoom = if k > 1.0 { if self.editor { k.floor().min(32.0) } else { 1.0 } } else { k };
        self.pan = (((self.view.w - self.doc.w as f32 * self.zoom) * 0.5).round(), ((self.view.h - self.doc.h as f32 * self.zoom) * 0.5).round());
        (self.fitted, self.follow) = (true, true);
    }
    /// Zoom, keeping what is at (x, y) there.
    fn zoom_at(&mut self, k: f32, x: f32, y: f32) {
        let p = self.to_doc(x, y);
        self.zoom = (self.zoom * k).clamp(0.02, 64.0);
        self.put(p, x, y);
    }

    fn update_tiles(&mut self) {
        self.old.clear();
        let (w, h) = (self.view.w as i32, self.view.h as i32);
        let (nx, ny) = ((w + TILE - 1) / TILE, (h + TILE - 1) / TILE);
        let now = (self.zoom, self.turn, self.pan.0, self.pan.1, w, h, self.sharp, self.tiled);
        let dirty = self.doc.take_dirty();
        if dirty != [0; 4] {
            self.version += 1;
        }
        let mut todo: Vec<i32> = Vec::new();
        if now != self.seen || self.tiles.len() as i32 != nx * ny || (self.tiled && dirty != [0; 4]) {
            self.seen = now;
            self.old = self.tiles.drain(..).flatten().collect();
            self.tiles = vec![None; (nx * ny).max(0) as usize];
            todo.extend(0..nx * ny);
        } else if dirty != [0; 4] {
            let at = |v: f32| (v / TILE as f32).floor() as i32;
            let r = self.seen_at(dirty);
            let (x0, x1) = (at(r.x - self.view.x - 2.0).max(0), at(r.right() - self.view.x + 2.0).min(nx - 1));
            let (y0, y1) = (at(r.y - self.view.y - 2.0).max(0), at(r.bottom() - self.view.y + 2.0).min(ny - 1));
            for y in y0..=y1 {
                todo.extend((x0..=x1).map(|x| y * nx + x));
            }
        }
        if todo.is_empty() {
            return;
        }
        let make = |i: i32| {
            let (x, y) = (i % nx * TILE, i / nx * TILE);
            (i, self.tile(x, y, TILE.min(w - x), TILE.min(h - y)))
        };
        let made: Vec<(i32, Option<Image>)> = if todo.len() < 3 {
            todo.iter().map(|i| make(*i)).collect()
        } else {
            let n = std::thread::available_parallelism().map_or(2, |n| n.get()).min(6);
            std::thread::scope(|s| {
                let parts: Vec<_> = todo.chunks(todo.len().div_ceil(n)).map(|c| s.spawn(move || c.iter().map(|i| make(*i)).collect::<Vec<_>>())).collect();
                parts.into_iter().flat_map(|p| p.join().unwrap_or_default()).collect()
            })
        };
        for (i, img) in made {
            let old = std::mem::replace(&mut self.tiles[i as usize], img.map(Arc::new));
            self.old.extend(old);
        }
    }

    /// The part of the window a part of the picture is in.
    fn seen_at(&self, a: Area) -> Rect {
        let [x0, y0, x1, y1] = a.map(|v| v as f32);
        let c = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|p| self.to_view(p));
        let (l, t) = c.iter().fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
        let (r, b) = c.iter().fold((f32::MIN, f32::MIN), |m, p| (m.0.max(p.0), m.1.max(p.1)));
        Rect::new(l, t, r - l, b - t)
    }

    /// The part of the view at (vx, vy); `None` when no picture is there.
    fn tile(&self, vx: i32, vy: i32, w: i32, h: i32) -> Option<Image> {
        let (dw, dh) = (self.doc.w, self.doc.h);
        let px = &self.doc.flat.rgba;
        let k = 1.0 / self.zoom;
        let turned = self.turn != 0.0;
        let (sin, cos) = self.spun();
        let nearest = self.zoom >= 1.0 && (self.sharp || (self.zoom == 1.0 && !turned));
        let reach = if self.tiled { 1 } else { 0 };
        let chosen = self.doc.chosen.as_deref();
        let inside = |x: f32, y: f32| {
            let (x, y) = (x.floor() as i32, y.floor() as i32);
            chosen.is_some_and(|c| x >= 0 && y >= 0 && x < dw && y < dh && c[(y * dw + x) as usize] > 0)
        };
        let mut out = vec![0u8; (w * h * 4) as usize];
        let mut any = false;
        for y in 0..h {
            let sy = ((vy + y) as f32 - self.pan.1) * k;
            let my = sy + k * 0.5;
            if !turned && (my < (-reach * dh) as f32 || my >= ((1 + reach) * dh) as f32) {
                continue;
            }
            for x in 0..w {
                let sx = ((vx + x) as f32 - self.pan.0) * k;
                let mx = sx + k * 0.5;
                let (mx, my) = if turned { (mx * cos + my * sin, my * cos - mx * sin) } else { (mx, my) };
                let (sx, sy) = if turned { (mx - k * 0.5, my - k * 0.5) } else { (sx, sy) };
                if turned && (my < (-reach * dh) as f32 || my >= ((1 + reach) * dh) as f32) {
                    continue;
                }
                if mx < (-reach * dw) as f32 || mx >= ((1 + reach) * dw) as f32 {
                    continue;
                }
                any = true;
                let c = if nearest || self.tiled {
                    let i = (((my.floor() as i32).rem_euclid(dh) * dw + (mx.floor() as i32).rem_euclid(dw)) * 4) as usize;
                    [px[i], px[i + 1], px[i + 2], px[i + 3]]
                } else {
                    crate::raster::sample(px, dw, dh, sx, sy, k, k)
                };
                // The usual chequerboard under clear pixels.
                let under = if ((vx + x) / 12 + (vy + y) / 12) % 2 == 0 { 232 } else { 204 };
                let a = c[3] as u32;
                let o = ((y * w + x) * 4) as usize;
                for i in 0..3 {
                    out[o + i] = ((c[i] as u32 * a + under * (255 - a) + 127) / 255) as u8;
                }
                out[o + 3] = 255;
                if chosen.is_some() {
                    let here = inside(mx, my);
                    if here != inside(mx - k, my) || here != inside(mx, my - k) || here != inside(mx - 2.0 * k, my) || here != inside(mx, my - 2.0 * k) {
                        let dash = if (vx + x + vy + y) / 8 % 2 == 0 { 255 } else { 0 };
                        out[o..o + 3].fill(dash);
                    }
                }
            }
        }
        any.then_some(Image { width: w as u32, height: h as u32, rgba: out })
    }

    // ---- doing things

    fn act(&mut self, a: Act) {
        if a == Act::FxNot {
            self.tune = None;
            return self.doc.cancel();
        }
        if matches!(a, Act::In | Act::Out | Act::Fit | Act::Panel | Act::Hex | Act::Reel(_)) {
            // These leave the picture alone.
        } else {
            self.land();
        }
        self.drag = None;
        if let Act::Reel(d) = a {
            return self.reel_do(d);
        }
        if self.reel.is_some() && !matches!(a, Act::In | Act::Out | Act::Fit | Act::Panel | Act::Hex | Act::Swap) {
            self.halt();
        }
        if matches!(a, Act::New | Act::Open | Act::Game | Act::NewBlock(_) | Act::NewSkin) && self.doc.changed && self.warned.is_none_or(|w| w.elapsed() > Duration::from_secs(5)) {
            self.warned = Some(Instant::now());
            return self.say(t("The picture is not saved. Press once more to drop it").into());
        }
        self.doc.label = SELECTION.iter().chain(&PICTURE).find(|x| x.1 == a).map_or("Layers", |x| x.0);
        let mid = (self.view.x + self.view.w * 0.5, self.view.y + self.view.h * 0.5);
        let size = (self.doc.w, self.doc.h);
        match a {
            Act::New => {
                let mut l = Line::new("", "Your own size, e.g. 800x600", glyph::PENCIL);
                l.focused = true;
                self.dialog = Some(Dialog::New(l));
            }
            Act::Open | Act::Insert => {
                let dir = self.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_else(|| self.folder());
                let mut exts = kit::PICTURES.to_vec();
                if a == Act::Open {
                    exts.push("ora");
                    exts.extend(self.reel.is_some().then_some(reel::EXT));
                    self.dialog = Some(Dialog::Open(Browse::open("Open a picture or project", &dir, exts)));
                } else {
                    self.dialog = Some(Dialog::Insert(Browse::open("Insert a picture", &dir, exts)));
                }
            }
            Act::Save if self.path.is_some() => self.save(self.path.clone().unwrap_or_default()),
            Act::Save | Act::SaveAs => {
                let _ = std::fs::create_dir_all(self.folder());
                let dir = self.path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf).unwrap_or_else(|| self.folder());
                let name = match &self.path {
                    Some(p) => p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                    None => {
                        let free = leafy_core::fsio::free_copy_path(&dir, &match (&self.reel, self.editor) {
                            (Some(_), _) => format!("{}.{}", t("Animation"), reel::EXT),
                            (_, true) => format!("{}.png", t("Picture")),
                            _ => format!("{}.ora", t("Drawing")),
                        });
                        free.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
                    }
                };
                self.dialog = Some(Dialog::Save(Browse::save(if self.reel.is_some() { "Save as (.gif, .mp4, .webm; .png: a folder of pictures)" } else { "Save as (.ora keeps layers; .png, .jpg, .webp)" }, &dir, &name)));
            }
            Act::Reel(_) => {}
            Act::Undo => self.step_back(false),
            Act::Redo => self.step_back(true),
            Act::In => self.zoom_at(1.25, mid.0, mid.1),
            Act::Out => self.zoom_at(0.8, mid.0, mid.1),
            Act::Fit => self.fit(),
            Act::Panel => self.panel = !self.panel,
            Act::Swap => {
                let c = self.color();
                self.set_color(self.second);
                self.second = c;
            }
            Act::LayerAdd => self.doc.add_layer(),
            Act::LayerCopy => self.doc.copy_layer(),
            Act::LayerUp => self.doc.move_layer(true),
            Act::LayerDown => self.doc.move_layer(false),
            Act::LayerMerge => self.doc.merge_down(),
            Act::LayerDelete => self.doc.remove_layer(),
            Act::Flatten => self.doc.flatten_all(),
            Act::Copy | Act::Cut => {
                let img = self.doc.copy();
                copy_png(encode_png(img.width, img.height, &img.rgba));
                self.clip = Some(img);
                if a == Act::Cut {
                    self.doc.clear();
                }
                self.say(t(if a == Act::Cut { "Cut" } else { "Copied" }).into());
            }
            Act::Paste => match paste_png().or_else(|| self.clip.clone()) {
                Some(img) if self.reel.is_some() => self.paste_here(&img),
                Some(img) => {
                    self.doc.add_image(&img);
                    self.set_tool(Tool::Move);
                }
                None => self.say(t("The clipboard has no picture").into()),
            },
            Act::SelectAll => self.doc.select(Some(self.doc.full()), None),
            Act::SelectNone => self.doc.select(None, None),
            Act::SelectRest => self.doc.select_rest(),
            Act::Clear => self.doc.clear(),
            Act::FillAll => self.doc.fill_all(self.color()),
            Act::CropTo => match self.doc.selection {
                Some(s) => self.doc.crop(meet(s, self.doc.full())),
                None => self.say(t("Select an area first").into()),
            },
            Act::Turn(q) => self.doc.rotate(q),
            Act::Flip(v) => self.doc.flip(v),
            Act::Resize | Act::Canvas => {
                let mut l = Line::new(&format!("{}x{}", size.0, size.1), "Width x height", glyph::PENCIL);
                l.focused = true;
                self.dialog = Some(Dialog::Size(l, a == Act::Resize));
            }
            Act::Scale(k) => {
                let (w, h) = match k {
                    0 => ((size.0 / 2).max(1), (size.1 / 2).max(1)),
                    1 => (size.0 * 2, size.1 * 2),
                    k => (size.0 * k as i32, size.1 * k as i32),
                };
                if sane(w, h) { self.doc.resize(w, h, k > 1) } else { self.say(t("The picture would be too big").into()) }
            }
            Act::Fx(i) => {
                let f = &EFFECTS[i as usize];
                self.doc.label = f.name;
                self.doc.begin();
                self.doc.try_effect((f.make)(f.at, self.color()));
                if f.lo == f.hi {
                    self.doc.finish();
                } else {
                    self.tune = Some((i as usize, f.at));
                    self.scroll.at = 0.0;
                }
            }
            Act::FxDone | Act::FxNot => {}
            Act::Everywhere => self.everywhere = !self.everywhere,
            Act::Lock => self.doc.locked = !self.doc.locked,
            Act::LayerName => {
                let mut l = Line::new(&self.doc.layer().name, "Name", glyph::PENCIL);
                l.focused = true;
                self.dialog = Some(Dialog::Name(l));
            }
            Act::Hex => {
                let c = self.color();
                let mut l = Line::new(&format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]), "#rrggbb", glyph::PENCIL);
                l.focused = true;
                self.dialog = Some(Dialog::Hex(l));
            }
            Act::Game => {
                let mut line = Line::new("", "Search, e.g. diamond sword", '\u{e30c}');
                line.focused = true;
                self.dialog = Some(Dialog::Game(Box::new(Textures { line, found: Vec::new(), scroll: Scroll::default(), small: Default::default(), game: None, finding: Some(kit::background(Game::find).into()) })));
            }
            Act::NewBlock(n) => {
                self.change(Doc::new(n as i32, n as i32, None), None);
                self.model = Model::Block;
            }
            Act::NewSkin => {
                self.change(Doc::from_image(mine::plain_skin(), "1"), None);
                self.model = Model::Skin(false);
            }
            Act::FrameAdd => {
                // Another square under the last one, a copy of it.
                let (w, h) = (self.doc.w, self.doc.h);
                if sane(w, h + w) {
                    let top = (h - w).max(0);
                    let last: Vec<Vec<u8>> = self.doc.layers.iter().map(|l| l.px[(top * w * 4) as usize..].to_vec()).collect();
                    self.doc.crop([0, 0, w, h + w]);
                    for (l, px) in self.doc.layers.iter_mut().zip(last) {
                        let at = (h * w * 4) as usize;
                        Arc::make_mut(&mut l.px)[at..at + px.len()].copy_from_slice(&px);
                    }
                    self.doc.refresh();
                }
            }
            Act::FrameDrop => {
                let (w, h) = (self.doc.w, self.doc.h);
                if mine::frames(w, h) > 1 {
                    self.doc.crop([0, 0, w, h - w]);
                }
            }
            Act::Animate => match self.path.clone().filter(|p| p.extension().is_some_and(|e| e == "png")) {
                Some(p) => match mine::save_animation(&p, self.ticks) {
                    Ok(()) => self.say(format!("{}{}.mcmeta", t("Saved: "), p.display())),
                    Err(e) => self.say(e.to_string()),
                },
                None => self.say(t("Save the picture as .png first").into()),
            },
            Act::Filled => self.filled = !self.filled,
            Act::Sharp => self.sharp = !self.sharp,
            Act::Tiled => self.tiled = !self.tiled,
        }
        if (self.doc.w, self.doc.h) != size {
            self.fit();
        }
    }

    fn turn_knob(&mut self, k: Knob, r: Rect, x: f32, y: f32) {
        let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
        match k {
            // Finer at the thin end.
            Knob::Size => self.size = (1.0 + 199.0 * f * f).round(),
            Knob::Opacity => self.opacity = f.max(0.01),
            Knob::Hard => self.hard = f,
            Knob::Smooth => self.smooth = f * 0.95,
            Knob::Tolerance => self.tolerance = (f * 128.0).round(),
            Knob::Letters => self.letters = (8.0 + f * 232.0).round(),
            Knob::Hue => self.hsv.0 = f * 359.9,
            Knob::Shade => (self.hsv.1, self.hsv.2) = (f, 1.0 - ((y - r.y) / r.h).clamp(0.0, 1.0)),
            Knob::Fx => {
                if let Some((i, v)) = self.tune.as_mut() {
                    let e = &EFFECTS[*i];
                    let new = (e.lo + (e.hi - e.lo) * f).round();
                    self.retune |= *v != new;
                    *v = new;
                }
            }
            Knob::Ticks => self.ticks = (1.0 + f * 39.0).round() as i32,
            Knob::Spin => {}
            Knob::Fps | Knob::Before | Knob::After | Knob::Skin => {
                let Some(r) = self.reel.as_mut() else { return };
                match k {
                    Knob::Fps => return r.fps = (1.0 + f * 29.0).round() as u32,
                    Knob::Before => r.before = (f * 5.0).round() as usize,
                    Knob::After => r.after = (f * 5.0).round() as usize,
                    _ => r.strength = (f * 20.0).round().max(1.0) / 20.0,
                }
                self.redo_skin();
            }
            Knob::Layer => {
                let a = self.doc.active;
                self.doc.layers[a].opacity = (f * 100.0).round() / 100.0;
                self.doc.refresh();
                self.doc.changed = true;
            }
        }
    }

    /// Shift: squares, circles and lines at 45°.
    fn snap(&self, p: (f32, f32), q: (f32, f32), shift: bool) -> (f32, f32) {
        if !shift {
            return q;
        }
        let (dx, dy) = (q.0 - p.0, q.1 - p.1);
        if self.tool == Tool::Line {
            let step = std::f32::consts::FRAC_PI_4 / 3.0;
            let a = (dy.atan2(dx) / step).round() * step;
            let l = dx.hypot(dy);
            return (p.0 + a.cos() * l, p.1 + a.sin() * l);
        }
        let m = dx.abs().max(dy.abs());
        (p.0 + m.copysign(dx), p.1 + m.copysign(dy))
    }

    /// The brush under the pen (or finger, or mouse) now.
    fn radius(&self) -> f32 {
        let k = self.pressure.filter(|_| self.by_pressure).map_or(1.0, |p| p.clamp(0.0, 1.0).powf(0.85).max(0.12));
        (self.size * 0.5 * k).max(0.4)
    }

    /// A press: the stroke begins as wide as the pen is pressed.
    fn stroke_to(&mut self, last: (f32, f32), to: (f32, f32)) {
        let r = self.radius();
        let ink = self.ink();
        let (w, h) = (self.doc.w as f32, self.doc.h as f32);
        let mut lines = vec![(last, to)];
        if self.tool != Tool::Clone {
            if self.mirror & 1 != 0 {
                lines.push(((w - last.0, last.1), (w - to.0, to.1)));
            }
            if self.mirror & 2 != 0 {
                for i in 0..lines.len() {
                    let (a, b) = lines[i];
                    lines.push(((a.0, h - a.1), (b.0, h - b.1)));
                }
            }
            if self.tiled {
                // Over an edge and in again on the other side.
                let one = lines.clone();
                for (dx, dy) in (-1..=1).flat_map(|x| (-1..=1).map(move |y| (x as f32 * w, y as f32 * h))).filter(|d| *d != (0.0, 0.0)) {
                    lines.extend(one.iter().map(|(a, b)| ((a.0 + dx, a.1 + dy), (b.0 + dx, b.1 + dy))));
                }
            }
        }
        for (a, b) in lines {
            if self.tool == Tool::Pixel {
                self.doc.pixels(a, b, self.size as i32, ink);
            } else {
                self.doc.segment((a.0, a.1, self.wide), (b.0, b.1, r), self.hard, ink);
            }
        }
        self.wide = r;
        self.ended = Some(to);
    }

    fn press(&mut self, x: f32, y: f32, button: u32) {
        self.halt();
        let p = self.to_doc(x, y);
        self.other = button == BTN_RIGHT && self.editor;
        if !(button == BTN_LEFT || self.other) || self.space || self.tool == Tool::Hand {
            self.follow = false;
            self.drag = Some(Drag::Pan { from: (x, y), pan: self.pan });
            return;
        }
        let (ix, iy) = (p.0.floor() as i32, p.1.floor() as i32);
        self.doc.label = TOOLS.iter().find(|w| w.0 == self.tool).map_or("", |w| w.2);
        match self.tool {
            Tool::Clone if self.ctrl || self.clone_from.is_none() => {
                (self.clone_from, self.clone_by) = (Some(p), None);
                self.say(t("Now paint where it should appear").into());
            }
            Tool::Brush | Tool::Eraser | Tool::Pixel | Tool::Clone | Tool::Recolour => {
                if !self.doc.layer().visible {
                    self.say(t("This layer is hidden").into());
                    return;
                }
                if let (Tool::Clone, Some(c), None) = (self.tool, self.clone_from, self.clone_by) {
                    self.clone_by = Some(((c.0 - p.0).round() as i32, (c.1 - p.1).round() as i32));
                }
                if self.tool == Tool::Recolour {
                    let Some(c) = self.doc.pick(ix, iy) else { return };
                    self.recolour = c;
                }
                self.doc.begin();
                self.wide = self.radius();
                let from = self.ended.filter(|_| self.shift && self.tool != Tool::Recolour).unwrap_or(p);
                self.stroke_to(from, p);
                self.drag = Some(Drag::Stroke { from: p, last: p, still: Instant::now(), straight: false });
            }
            Tool::Bucket => {
                let mut c = if self.other { self.second } else { self.color() };
                c[3] = (self.opacity * 255.0) as u8;
                self.doc.fill(ix, iy, self.tolerance as u8, self.everywhere, c);
            }
            Tool::Wand => {
                self.doc.wand(ix, iy, self.tolerance as u8, self.everywhere, self.shift);
            }
            Tool::Lasso => {
                self.doc.select(None, None);
                self.drag = Some(Drag::Lasso(vec![p]));
            }
            Tool::Pick => {
                match self.doc.pick(ix, iy) {
                    Some(c) if self.other => self.second = c,
                    Some(c) => self.set_color(c),
                    None => {}
                }
            }
            Tool::Line | Tool::Rect | Tool::Ellipse | Tool::Gradient => {
                self.doc.begin();
                self.drag = Some(Drag::Shape(p));
            }
            Tool::Text => {
                let mut l = Line::new("", "Your text, then Enter", '\u{e48a}');
                l.focused = true;
                self.dialog = Some(Dialog::Text(l, p));
            }
            Tool::Select => {
                self.doc.select(None, None);
                self.drag = Some(Drag::Select(p));
            }
            Tool::Move => {
                if self.piece.is_none() {
                    self.lift();
                }
                if self.piece.is_none() {
                    self.say(t("There is nothing to move on this layer").into());
                } else if !self.grab_piece(x, y) {
                    self.land();
                }
            }
            Tool::Hand => {}
        }
    }

    fn moved(&mut self, x: f32, y: f32, shift: bool) {
        let q = self.to_doc(x, y);
        // The model turns with the hand.
        if let Some(Drag::Knob(Knob::Spin, r)) = self.drag {
            let k = 0.011 / self.scale;
            self.spin = (self.spin.0 + (x - r.x) * k, (self.spin.1 - (y - r.y) * k).clamp(-1.5, 1.5));
            self.drag = Some(Drag::Knob(Knob::Spin, Rect::new(x, y, 0.0, 0.0)));
            return;
        }
        match self.drag.take() {
            Some(Drag::Stroke { from, last, still, straight }) => {
                if straight {
                    let to = self.snap(from, q, shift);
                    self.doc.restart();
                    self.wide = self.radius();
                    self.stroke_to(from, to);
                    self.drag = Some(Drag::Stroke { from, last: to, still, straight });
                    return;
                }
                // The brush trails the hand by the smoothing.
                let k = if self.tool == Tool::Pixel { 1.0 } else { 1.0 - self.smooth };
                let to = (last.0 + (q.0 - last.0) * k, last.1 + (q.1 - last.1) * k);
                self.stroke_to(last, to);
                let still = if (q.0 - last.0).hypot(q.1 - last.1) * self.zoom > 3.0 { Instant::now() } else { still };
                self.drag = Some(Drag::Stroke { from, last: to, still, straight });
            }
            Some(Drag::Frame(from, moved)) => self.carry_frame(from, moved, x),
            Some(Drag::Shape(p)) => {
                let q = self.snap(p, q, shift);
                self.doc.restart();
                let ink = self.ink();
                match self.tool {
                    Tool::Gradient if self.other => self.doc.gradient(p, q, self.second, self.color()),
                    Tool::Gradient => self.doc.gradient(p, q, self.color(), self.second),
                    Tool::Rect => self.doc.shape(if self.form == 0 { Shape::Rect } else { Shape::Form(self.form as u8 - 1) }, p, q, self.size, self.filled, ink),
                    Tool::Ellipse => self.doc.shape(Shape::Ellipse, p, q, self.size, self.filled, ink),
                    _ => self.doc.shape(Shape::Line, p, q, self.size, false, ink),
                }
                self.drag = Some(Drag::Shape(p));
            }
            Some(Drag::Select(p)) => {
                let a: Area = [p.0.min(q.0).round() as i32, p.1.min(q.1).round() as i32, p.0.max(q.0).round() as i32, p.1.max(q.1).round() as i32];
                let a = meet(a, self.doc.full());
                self.doc.select((a != [0; 4]).then_some(a), None);
                self.drag = Some(Drag::Select(p));
            }
            Some(Drag::Lasso(mut line)) => {
                if line.last().is_none_or(|l| (l.0 - q.0).hypot(l.1 - q.1) * self.zoom > 2.0) {
                    line.push(q);
                    self.doc.select_line(&line);
                }
                self.drag = Some(Drag::Lasso(line));
            }
            Some(Drag::Carry(from, was)) => {
                let (dx, dy) = ((q.0 - from.0).round(), (q.1 - from.1).round());
                if let Some(p) = self.piece.as_mut() {
                    (p.at.cx, p.at.cy) = (was.cx + dx, was.cy + dy);
                }
                self.show_piece();
                self.drag = Some(Drag::Carry(from, was));
            }
            Some(Drag::Turn) => {
                if let Some(p) = self.piece.as_mut() {
                    let quarter = std::f32::consts::FRAC_PI_2;
                    let a = (q.1 - p.at.cy).atan2(q.0 - p.at.cx) + quarter;
                    let step = if shift { quarter / 6.0 } else { quarter };
                    let near = (a / step).round() * step;
                    p.at.angle = if shift || (a - near).abs() < 0.04 { near } else { a };
                    if p.at.angle.abs() < 1e-4 {
                        p.at.angle = 0.0;
                    }
                }
                self.show_piece();
                self.drag = Some(Drag::Turn);
            }
            Some(Drag::Stretch(i, was)) => {
                let g = GRIPS[i];
                let u = was.within(q);
                // The far side stays where it was.
                let far = (-g.0 * was.w * 0.5, -g.1 * was.h * 0.5);
                let mut w = if g.0 == 0.0 { was.w } else { ((u.0 - far.0) * g.0).max(1.0) };
                let mut h = if g.1 == 0.0 { was.h } else { ((u.1 - far.1) * g.1).max(1.0) };
                if g.0 != 0.0 && g.1 != 0.0 && !shift {
                    let k = (w / was.w).max(h / was.h);
                    (w, h) = (was.w * k, was.h * k);
                }
                (w, h) = (w.round().max(1.0), h.round().max(1.0));
                let mid = (if g.0 == 0.0 { 0.0 } else { far.0 + g.0 * w * 0.5 }, if g.1 == 0.0 { 0.0 } else { far.1 + g.1 * h * 0.5 });
                let (s, c) = was.angle.sin_cos();
                if let Some(p) = self.piece.as_mut() {
                    p.at = Pose { cx: was.cx + mid.0 * c - mid.1 * s, cy: was.cy + mid.0 * s + mid.1 * c, w, h, angle: was.angle };
                }
                self.show_piece();
                self.drag = Some(Drag::Stretch(i, was));
            }
            Some(Drag::Pan { from, pan }) => {
                self.pan = ((pan.0 + x - from.0).round(), (pan.1 + y - from.1).round());
                self.drag = Some(Drag::Pan { from, pan });
            }
            Some(Drag::Knob(k, r)) => {
                self.turn_knob(k, r, x, y);
                self.drag = Some(Drag::Knob(k, r));
            }
            None => {}
        }
    }

    /// The button, the finger or the pen came up.
    fn let_go(&mut self, x: f32, y: f32, shift: bool) {
        if self.drag.is_some() {
            self.moved(x, y, shift);
            self.drag = None;
            if self.piece.is_none() && self.tune.is_none() {
                self.doc.finish();
            }
        }
    }

    /// What a finger or a pen was doing is as if it never was.
    fn undo_drag(&mut self) {
        if self.drag.take().is_some() && self.piece.is_none() && self.tune.is_none() {
            self.doc.cancel();
        }
    }

    // ---- fingers

    /// One finger draws; else it moves the picture, as two always do.
    fn finger_draws(&self) -> bool {
        match self.fingers {
            0 => !self.pen_there,
            n => n == 1,
        }
    }

    fn look(&self) -> (f32, (f32, f32), f32) {
        (self.zoom, self.pan, self.turn)
    }

    /// Their number changed: go on from here.
    fn hold_view(&mut self) {
        let p = |i: usize| self.hands.down.get(i).or(self.hands.down.first()).map_or((0.0, 0.0), |f| f.1);
        self.hands.from = [p(0), p(1)];
        (self.hands.view, self.hands.turning) = (self.look(), false);
    }

    fn finger_at(&mut self, f: &Finger, shift: bool) {
        let p = (f.x, f.y);
        match f.tip {
            Tip::Down => {
                if self.hands.down.is_empty() {
                    (self.hands.first, self.hands.began) = (self.look(), Some(Instant::now()));
                    if self.finger_draws() {
                        self.press(p.0, p.1, BTN_LEFT);
                    }
                } else if self.hands.down.len() == 1 {
                    // Not a stroke after all.
                    self.undo_drag();
                }
                self.hands.down.push((f.id, p));
                self.hold_view();
            }
            Tip::Move => {
                let Some(i) = self.hands.down.iter().position(|h| h.0 == f.id) else { return };
                self.hands.down[i].1 = p;
                if self.drag.is_some() {
                    return self.moved(p.0, p.1, shift);
                }
                if i > 1 || (self.hands.down.len() == 1 && self.finger_draws()) {
                    return;
                }
                let [a, b] = self.hands.from;
                (self.zoom, self.pan, self.turn) = self.hands.view;
                if self.hands.down.len() == 1 {
                    let q = self.to_doc(a.0, a.1);
                    return self.put(q, p.0, p.1);
                }
                let (c, d) = (self.hands.down[0].1, self.hands.down[1].1);
                let mid = |p: (f32, f32), q: (f32, f32)| ((p.0 + q.0) * 0.5, (p.1 + q.1) * 0.5);
                let (was, now) = ((b.0 - a.0, b.1 - a.1), (d.0 - c.0, d.1 - c.1));
                let (m, n) = (mid(a, b), mid(c, d));
                let q = self.to_doc(m.0, m.1);
                self.zoom = (self.zoom * now.0.hypot(now.1).max(1.0) / was.0.hypot(was.1).max(1.0)).clamp(0.02, 64.0);
                // A pinch is never quite straight: it turns only once meant.
                let by = (was.0 * now.1 - was.1 * now.0).atan2(was.0 * now.0 + was.1 * now.1);
                self.hands.turning |= by.abs() > 0.14;
                if self.hands.turning {
                    self.turn = settle(self.turn + by);
                }
                self.put(q, n.0, n.1);
            }
            Tip::Up => {
                let one = self.hands.down.len() == 1;
                self.hands.down.retain(|h| h.0 != f.id);
                if one {
                    self.let_go(p.0, p.1, shift);
                    self.pointer = None;
                }
                self.hold_view();
            }
            Tip::Cancel => {
                // A palm that came down just before the pen moved nothing.
                self.undo_drag();
                self.hands.down.clear();
                if self.hands.began.take().is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
                    (self.zoom, self.pan, self.turn) = self.hands.first;
                }
            }
        }
    }

    fn dialog_event(&mut self, cx: &mut Cx, ev: &Ev) {
        let Some(d) = self.dialog.as_mut() else { return };
        cx.redraw();
        let line = match d {
            Dialog::Game(g) => {
                if g.scroll.event(cx, ev) {
                    return;
                }
                match ev {
                    Ev::Key(k) if k.sym == sym::ESCAPE => self.dialog = None,
                    Ev::Key(k) => {
                        if g.line.key(cx, k) {
                            g.scroll.at = 0.0;
                            g.found = g.game.as_ref().map(|x| x.search(g.line.text())).unwrap_or_default();
                        }
                    }
                    Ev::Up { x, y, .. } if !g.scroll.dragged() => match self.hits.at(*x, *y) {
                        Some(Hit::Texture(i)) => self.take_texture(i),
                        Some(Hit::Cancel) => self.dialog = None,
                        _ => {}
                    },
                    _ => {}
                }
                return;
            }
            Dialog::Open(b) | Dialog::Insert(b) | Dialog::Save(b) => {
                match b.event(cx, ev) {
                    Browsed::No => {}
                    Browsed::Cancel => self.dialog = None,
                    Browsed::Path(p) => match self.dialog.take() {
                        Some(Dialog::Open(_)) => self.open(&p),
                        Some(Dialog::Save(_)) => self.save(p),
                        _ => match Doc::open(&p) {
                            Some(d) if self.reel.is_some() => self.paste_here(&d.flat),
                            Some(d) => {
                                self.doc.add_image(&d.flat);
                                self.set_tool(Tool::Move);
                            }
                            None => self.say(format!("{}: {}", t("Cannot open"), p.display())),
                        },
                    },
                }
                return;
            }
            Dialog::New(l) | Dialog::Size(l, _) | Dialog::Text(l, _) | Dialog::Name(l) | Dialog::Hex(l) => l,
        };
        match ev {
            Ev::Down { x, y, .. } => {
                line.press(cx, *x, *y);
                line.focused = true;
            }
            Ev::Key(k) if k.sym == sym::ESCAPE => self.dialog = None,
            Ev::Key(k) if matches!(k.sym, sym::RETURN | sym::KP_ENTER) => self.accept(cx.text),
            Ev::Key(k) => {
                line.key(cx, k);
            }
            Ev::Up { x, y, .. } => match self.hits.at(*x, *y) {
                Some(Hit::Ok) => self.accept(cx.text),
                Some(Hit::Cancel) => self.dialog = None,
                Some(Hit::Size(i)) => self.start((SIZES[i].1, SIZES[i].2)),
                _ => {}
            },
            _ => {}
        }
    }

    fn take_texture(&mut self, i: usize) {
        let Some(Dialog::Game(g)) = self.dialog.take() else { return };
        let Some((game, img)) = g.game.as_ref().and_then(|x| Some((x, x.image(i)?))) else {
            return self.say(t("Cannot open").into());
        };
        let name = game.list[i].name.clone();
        self.change(Doc::from_image(img, name.rsplit('/').next().unwrap_or("1")), game.target(i));
        self.beside = game.beside(i);
        // Once painted over in the pack: go on with that.
        if let Some(d) = self.path.as_ref().filter(|p| p.exists()).and_then(|p| Doc::open(p)) {
            let (path, beside) = (self.path.take(), std::mem::take(&mut self.beside));
            self.change(d, path);
            self.beside = beside;
        }
        self.model = if name.starts_with("entity/player") { Model::Skin(name.contains("slim")) } else { Model::Block };
        (self.tab, self.panel) = (3, true);
        self.say(format!("{name}: {}", t("saving puts it into the resource pack")));
    }

    fn start(&mut self, (w, h): (i32, i32)) {
        self.change(Doc::new(w, h, if w <= 128 && self.reel.is_none() { None } else { Some([255; 4]) }), None);
        self.fit();
    }

    fn accept(&mut self, text: &mut TextEngine) {
        match &self.dialog {
            Some(Dialog::Text(l, at)) => {
                let (s, at) = (l.text().to_string(), *at);
                let img = letters(text, &s, self.letters, self.color());
                self.dialog = None;
                if let Some(img) = img {
                    // On its own layer, still to be moved, stretched or turned.
                    self.doc.label = "Text";
                    self.doc.add_image_at(&img, at.0 as i32, (at.1 - self.letters) as i32, Some(&s));
                    self.set_tool(Tool::Move);
                }
            }
            Some(Dialog::Name(l)) => {
                let (name, i) = (l.text().trim().to_string(), self.doc.active);
                if !name.is_empty() {
                    self.doc.layers[i].name = name;
                    self.doc.changed = true;
                }
                self.dialog = None;
            }
            Some(Dialog::Hex(l)) => match Color::from_hex(&format!("#{}", l.text().trim().trim_start_matches('#'))) {
                Some(c) => {
                    self.set_color([c.r, c.g, c.b, 255]);
                    self.dialog = None;
                }
                None => self.say(t("Type a colour like #ff8800").into()),
            },
            Some(Dialog::New(l)) => match parse_size(l.text()) {
                Some(size) => self.start(size),
                None => self.say(t("Type a size like 800x600").into()),
            },
            Some(Dialog::Size(l, scale)) => match (parse_size(l.text()), *scale) {
                (Some((w, h)), scale) => {
                    self.dialog = None;
                    if scale { self.doc.resize(w, h, false) } else { self.doc.crop([0, 0, w, h]) }
                    self.fit();
                }
                _ => self.say(t("Type a size like 800x600").into()),
            },
            _ => {}
        }
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        let c = char::from_u32(k.sym).map(|c| c.to_ascii_lowercase()).unwrap_or(' ');
        if k.ctrl {
            let a = match c {
                'z' if k.shift => Act::Redo,
                'z' => Act::Undo,
                'y' => Act::Redo,
                's' if k.shift => Act::SaveAs,
                's' => Act::Save,
                'o' => Act::Open,
                'n' => Act::New,
                '0' => Act::Fit,
                '+' | '=' => Act::In,
                '-' => Act::Out,
                'c' if self.editor || self.reel.is_some() => Act::Copy,
                'x' if self.editor || self.reel.is_some() => Act::Cut,
                'v' => Act::Paste,
                'a' if self.editor || self.reel.is_some() => Act::SelectAll,
                'd' => Act::SelectNone,
                'i' if self.editor => Act::SelectRest,
                _ => return,
            };
            return self.act(a);
        }
        match (k.sym, c) {
            (sym::ESCAPE, _) => {
                if self.drag.take().is_some() | self.tune.take().is_some() {
                    self.doc.cancel();
                } else {
                    self.doc.select(None, None);
                }
                if let Some(p) = self.piece.take() {
                    self.doc.cancel();
                    self.doc.select(p.selected.then_some(p.from), p.shape);
                }
            }
            (sym::RETURN | sym::KP_ENTER, _) if self.reel.is_some() && self.piece.is_none() => self.act(Act::Reel(Do::Play)),
            (sym::RETURN | sym::KP_ENTER, _) => self.land(),
            (sym::LEFT | sym::RIGHT, _) if self.reel.is_some() && self.piece.is_none() => self.act(Act::Reel(Do::Step(if k.sym == sym::LEFT { -1 } else { 1 }))),
            // Insert.
            (0xff63, _) if self.reel.is_some() => self.act(Act::Reel(Do::Add)),
            (sym::LEFT | sym::RIGHT | sym::UP | sym::DOWN, _) if self.tool == Tool::Move && self.drag.is_none() => {
                if self.piece.is_none() {
                    self.lift();
                }
                let n = if k.shift { 10.0 } else { 1.0 };
                if let Some(p) = self.piece.as_mut() {
                    match k.sym {
                        sym::LEFT => p.at.cx -= n,
                        sym::RIGHT => p.at.cx += n,
                        sym::UP => p.at.cy -= n,
                        _ => p.at.cy += n,
                    }
                    self.show_piece();
                }
            }
            (sym::DELETE, _) => self.act(Act::Clear),
            (_, '[') => self.size = (self.size - (self.size * 0.1).max(1.0)).max(1.0).round(),
            (_, ']') => self.size = (self.size + (self.size * 0.1).max(1.0)).min(200.0).round(),
            (_, 'x') => self.act(Act::Swap),
            (_, '+') | (_, '=') => self.act(Act::In),
            (_, '-') => self.act(Act::Out),
            (_, ' ') if k.sym == 0x20 => self.space = !self.space,
            _ => {
                if let Some(i) = TOOLS.iter().position(|w| w.3 == c && self.offers(w.0)) {
                    self.set_tool(TOOLS[i].0);
                }
            }
        }
        cx.redraw();
    }

    /// Whether an animated texture runs on the model.
    fn playing(&self) -> bool {
        self.editor && self.panel && self.tab == 3 && mine::frames(self.doc.w, self.doc.h) > 1
    }

    fn offers(&self, tool: Tool) -> bool {
        self.editor || SKETCH.contains(&tool) || (self.reel.is_some() && matches!(tool, Tool::Move | Tool::Select | Tool::Lasso))
    }

    // ---- painting

    fn paint_panel(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(24.0 * s), ui.theme.card());
        self.hits.add(r, Hit::Panel);
        let pad = 14.0 * s;
        let tabs = Rect::new(r.x + pad, r.y + pad, r.w - 2.0 * pad, 36.0 * s);
        let mut names = vec![(t("Tool"), '\0'), (t("Layers"), '\0')];
        if self.reel.is_some() {
            names[1].0 = t("Animation");
        }
        if self.editor {
            names = vec![("", '\u{e6f0}'), ("", '\u{e466}'), ("", '\u{e434}'), ("", '\u{e1da}')];
        }
        for (i, b) in ui::segmented(ui, "tab", tabs, &names, self.tab).into_iter().enumerate() {
            self.hits.add(b, Hit::Tab(i));
        }
        let area = Rect::new(tabs.x, tabs.bottom() + 12.0 * s, tabs.w, r.bottom() - tabs.bottom() - 20.0 * s);
        let start = ui.scene.cmds.len();
        let mut y = area.y - self.scroll.at;
        let mut hits = std::mem::replace(&mut self.hits, Hits::new());
        let knob = |hits: &mut Hits<Hit>, ui: &mut Ui, y: &mut f32, k: Knob, name: &str, value: String, f: f32| {
            let track = kit::slider(ui, area, *y, t(name), &value, f);
            hits.add_in(Rect::new(track.x, track.y - 6.0 * s, track.w, track.h + 12.0 * s), area, Hit::Knob(k));
            *y += 54.0 * s;
        };
        let percent = |f: f32| format!("{:.0}%", f * 100.0);
        let dots = |hits: &mut Hits<Hit>, ui: &mut Ui, y: &mut f32, id: &str, list: &[Rgba], now: Rgba, hit: fn(usize) -> Hit| {
            let d = (area.w - 6.0 * 6.0 * s) / 7.0;
            for (i, c) in list.iter().enumerate() {
                let r = Rect::new(area.x + (i % 7) as f32 * (d + 6.0 * s), *y + (i / 7) as f32 * (d + 6.0 * s), d, d);
                let k = ui.press_scale(&format!("{id}{i}"), r);
                leafy_shell::pane(ui.scene, ui.theme, ui::scaled(r, k), leafy_render::Corners::uniform(d * k * if *c == now { 0.3 } else { 0.5 }), Color::rgb(c[0], c[1], c[2]));
                hits.add_in(r, area, hit(i));
            }
            *y += list.len().div_ceil(7) as f32 * (d + 6.0 * s) + 8.0 * s;
        };
        let head = |ui: &mut Ui, y: &mut f32, text: &str| {
            ui::label(ui, t(text), ui::REGULAR, 12.0, area.x, *y + 8.0 * s, c.on_surface_variant, area);
            *y += 22.0 * s;
        };
        match self.tab {
            0 => {
                let square = Rect::new(area.x, y, area.w, 120.0 * s);
                let hue = self.hsv.0 as u32;
                if self.shade.as_ref().map(|v| v.0) != Some(hue) {
                    let rgba = (0..48 * 48).flat_map(|i| hsv(self.hsv.0, (i % 48) as f32 / 47.0, 1.0 - (i / 48) as f32 / 47.0)).collect();
                    let old = self.shade.replace((hue, Arc::new(Image { width: 48, height: 48, rgba })));
                    self.old.extend(old.map(|o| o.1));
                }
                if let Some((_, img)) = &self.shade {
                    ui.scene.push_image(square, 16.0 * s, img.clone());
                }
                let [r8, g8, b8, _] = self.color();
                let now = Color::rgb(r8, g8, b8);
                let dot = |ui: &mut Ui, x: f32, y: f32| {
                    let d = 18.0 * s;
                    ui.scene.push_solid(Rect::new(x - d * 0.5, y - d * 0.5, d, d), d * 0.5, Color::WHITE);
                    ui.scene.push_solid(Rect::new(x - d * 0.36, y - d * 0.36, d * 0.72, d * 0.72), d * 0.36, now);
                };
                dot(ui, square.x + square.w * self.hsv.1, square.y + square.h * (1.0 - self.hsv.2));
                hits.add_in(square, area, Hit::Knob(Knob::Shade));
                y += 130.0 * s;
                let strip = Rect::new(area.x, y, area.w, 16.0 * s);
                ui.scene.push_image(strip, 8.0 * s, self.rainbow.clone());
                dot(ui, strip.x + strip.w * self.hsv.0 / 360.0, strip.y + strip.h * 0.5);
                hits.add_in(strip, area, Hit::Knob(Knob::Hue));
                y += 28.0 * s;
                // The two colours, the hex, and swapping them.
                let b = self.second;
                ui.scene.push_solid(Rect::new(area.x + 20.0 * s, y + 8.0 * s, 28.0 * s, 28.0 * s), 14.0 * s, Color::rgb(b[0], b[1], b[2]));
                ui.scene.push_solid(Rect::new(area.x - 2.0 * s, y - 2.0 * s, 34.0 * s, 34.0 * s), 17.0 * s, c.container);
                leafy_shell::pane(ui.scene, ui.theme, Rect::new(area.x, y, 30.0 * s, 30.0 * s), leafy_render::Corners::uniform(15.0 * s), now);
                let hex = Rect::new(area.x + 54.0 * s, y + 1.0 * s, area.w - 96.0 * s, 34.0 * s);
                let hov = ui.hover_mix("hex", hex);
                ui.scene.push_solid(hex, 17.0 * s, c.container_highest.with_alpha(hov));
                ui::label(ui, &now.to_hex(), ui::REGULAR, 13.0, area.x + 64.0 * s, y + 18.0 * s, c.on_surface, area);
                hits.add_in(hex, area, Hit::Act(Act::Hex));
                let swap = Rect::new(area.right() - 34.0 * s, y + 1.0 * s, 34.0 * s, 34.0 * s);
                ui::icon_button(ui, "swap", swap, '\u{e83c}', false, true);
                hits.add_in(swap, area, Hit::Act(Act::Swap));
                y += 48.0 * s;
                let now = [r8, g8, b8, 255];
                let fixed: Vec<Rgba> = SWATCHES.iter().filter_map(|h| Color::from_hex(h)).map(|c| [c.r, c.g, c.b, 255]).collect();
                dots(&mut hits, ui, &mut y, "sw", &fixed, now, Hit::Swatch);
                if self.editor {
                    head(ui, &mut y, "Shades");
                    dots(&mut hits, ui, &mut y, "tint", &tints(self.hsv), now, Hit::Tint);
                }
                if !self.mine.1.is_empty() {
                    head(ui, &mut y, "Colours of the picture");
                    let list = self.mine.1.clone();
                    dots(&mut hits, ui, &mut y, "mine", &list, now, Hit::Mine);
                }
                let shape = matches!(self.tool, Tool::Line | Tool::Rect | Tool::Ellipse);
                let paints = matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Clone | Tool::Recolour);
                if self.tool == Tool::Rect && self.editor {
                    let names: Vec<&str> = std::iter::once(t("Rectangle")).chain(FORMS.iter().map(|f| t(f.0))).collect();
                    y = kit::chips(ui, &mut hits, "form", area, y, t("Shape"), &names, Some(self.form), Hit::Form);
                }
                if paints || shape || self.tool == Tool::Pixel {
                    knob(&mut hits, ui, &mut y, Knob::Size, "Size", format!("{:.0} px", self.size), ((self.size - 1.0) / 199.0).sqrt());
                }
                if paints || shape || matches!(self.tool, Tool::Pixel | Tool::Bucket) {
                    knob(&mut hits, ui, &mut y, Knob::Opacity, "Opacity", percent(self.opacity), self.opacity);
                }
                if paints {
                    knob(&mut hits, ui, &mut y, Knob::Hard, "Hardness", percent(self.hard), self.hard);
                    knob(&mut hits, ui, &mut y, Knob::Smooth, "Line smoothing", percent(self.smooth), self.smooth / 0.95);
                    if !self.editor {
                        ui::label(ui, t("Hold still for a straight line"), ui::REGULAR, 12.0, area.x, y + 6.0 * s, c.on_surface_variant, area);
                        y += 24.0 * s;
                    }
                }
                if matches!(self.tool, Tool::Bucket | Tool::Wand | Tool::Recolour) {
                    knob(&mut hits, ui, &mut y, Knob::Tolerance, "Tolerance", format!("{:.0}", self.tolerance), self.tolerance / 128.0);
                }
                if self.tool == Tool::Text {
                    knob(&mut hits, ui, &mut y, Knob::Letters, "Text size", format!("{:.0} px", self.letters), (self.letters - 8.0) / 232.0);
                }
                let mut toggles: Vec<(&str, bool, Act)> = Vec::new();
                if matches!(self.tool, Tool::Rect | Tool::Ellipse) {
                    toggles.push(("Filled shapes", self.filled, Act::Filled));
                }
                if matches!(self.tool, Tool::Bucket | Tool::Wand) {
                    toggles.push(("Everywhere, not only here", self.everywhere, Act::Everywhere));
                }
                if self.editor {
                    toggles.push(("Leave clear pixels clear", self.doc.locked, Act::Lock));
                    toggles.push(("Sharp pixels and grid", self.sharp, Act::Sharp));
                    toggles.push(("3×3 tile preview", self.tiled, Act::Tiled));
                }
                for (name, on, act) in toggles {
                    let r = kit::chip(ui, name, area.x, y, t(name), on);
                    hits.add_in(r, area, Hit::Act(act));
                    y += 38.0 * s;
                }
                if matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Pixel) {
                    y = kit::chips(ui, &mut hits, "mirror", area, y + 4.0 * s, t("Mirror"), &[t("Off"), t("Sideways"), t("Upright"), t("Both ways")], Some(self.mirror), Hit::Mirror);
                }
                if paints {
                    y = kit::chips(ui, &mut hits, "press", area, y + 4.0 * s, t("Pen pressure"), &[t("On"), t("Off")], Some(!self.by_pressure as usize), Hit::Press);
                    y = kit::chips(ui, &mut hits, "fingers", area, y + 4.0 * s, t("Fingers"), &[t("Automatic"), t("Draw"), t("Move the picture")], Some(self.fingers), Hit::Fingers);
                }
                let tip = match self.tool {
                    Tool::Wand => "Shift adds to what is selected.",
                    Tool::Clone => "Ctrl and a click: what to copy from.",
                    Tool::Move => "Pull the corners to resize, the round handle to turn. Enter puts it down, Escape puts it back.",
                    Tool::Brush | Tool::Pixel if self.editor => "Shift: a straight line from the last point. The right button paints with the second colour.",
                    Tool::Recolour => "Paints only over the colour you start on, and keeps its shades.",
                    _ => "",
                };
                if !tip.is_empty() {
                    y = crate::video::lines(ui, t(tip), Rect::new(area.x, y + 2.0 * s, area.w, 200.0 * s), 12.0);
                }
            }
            1 if self.reel.is_some() => y = self.paint_reel(ui, &mut hits, area, y),
            1 => {
                let w = 34.0 * s;
                let n = self.doc.layers.len();
                let acts = [
                    (glyph::PLUS, Act::LayerAdd, true),
                    (glyph::COPY, Act::LayerCopy, true),
                    (glyph::ARROW_UP, Act::LayerUp, self.doc.active + 1 < n),
                    ('\u{e03e}', Act::LayerDown, self.doc.active > 0),
                    ('\u{e05c}', Act::LayerMerge, self.doc.active > 0),
                    (glyph::TRASH, Act::LayerDelete, n > 1),
                ];
                let gap = ((area.w - 6.0 * w) / 5.0).min(8.0 * s);
                for (i, (ic, act, on)) in acts.into_iter().enumerate() {
                    let r = Rect::new(area.x + i as f32 * (w + gap), y, w, w);
                    ui::icon_button(ui, &format!("la{i}"), r, ic, false, on);
                    if on {
                        hits.add_in(r, area, Hit::Act(act));
                    }
                }
                y += 46.0 * s;
                knob(&mut hits, ui, &mut y, Knob::Layer, "Opacity", percent(self.doc.layer().opacity), self.doc.layer().opacity);
                for (row, i) in (0..n).rev().enumerate() {
                    let r = Rect::new(area.x, y, area.w, 46.0 * s);
                    let on = i == self.doc.active;
                    let hov = ui.hover_mix(&format!("layer{i}"), r);
                    let bg = if on { c.primary_container } else { ui.theme.card().mix(c.container_highest, hov) };
                    let fg = if on { c.on_primary_container } else { c.on_surface };
                    ui::pane(ui.scene, ui.theme, r, ui::row_corners(row, n, 18.0 * s, 6.0 * s), bg);
                    let l = &self.doc.layers[i];
                    let name = if l.name.parse::<u32>().is_ok() { format!("{} {}", t("Layer"), l.name) } else { l.name.clone() };
                    let name = ui::fit(ui, &name, ui::BOLD, 14.0, r.w - 100.0 * s);
                    let key = Arc::as_ptr(&l.px) as usize;
                    let img = match self.thumbs.iter().find(|x| x.0 == key) {
                        Some(x) => x.1.clone(),
                        None => {
                            let img = Arc::new(small(&l.px, self.doc.w, self.doc.h, (34.0 * s) as i32));
                            self.thumbs.push((key, img.clone()));
                            img
                        }
                    };
                    let (iw, ih) = (img.width as f32, img.height as f32);
                    let pic = Rect::new((r.x + 23.0 * s - iw * 0.5).round(), (r.y + (r.h - ih) * 0.5).round(), iw, ih);
                    ui.scene.push_solid(pic, 4.0 * s, Color::rgb(218, 218, 218));
                    ui.scene.push_image(pic, 4.0 * s, img);
                    ui::label(ui, &name, ui::BOLD, 14.0, r.x + 48.0 * s, r.y + r.h * 0.5, fg, area);
                    let eye = Rect::new(r.right() - 42.0 * s, r.y + 5.0 * s, 36.0 * s, 36.0 * s);
                    ui::icon(ui, eye, if l.visible { glyph::EYE } else { glyph::EYE_SLASH }, 18.0, fg.with_alpha(if l.visible { 1.0 } else { 0.5 }));
                    hits.add_in(r, area, Hit::Layer(i));
                    hits.add_in(eye, area, Hit::Eye(i));
                    y += 49.0 * s;
                }
                y += 8.0 * s;
                y = kit::chips(ui, &mut hits, "lname", area, y, "", &[t("Change the name")], None, |_| Hit::Act(Act::LayerName)) - 4.0 * s;
                let names: Vec<&str> = BLENDS.iter().map(|b| t(b.1)).collect();
                y = kit::chips(ui, &mut hits, "blend", area, y, t("How it mixes"), &names, Some(self.doc.layer().blend as usize), Hit::Blend);
                let (steps, done) = self.doc.history();
                head(ui, &mut y, "History");
                let first = done.saturating_sub(16).min(steps.len().saturating_sub(20));
                let rows: Vec<(usize, &str)> = (first == 0).then_some((0, "Beginning")).into_iter().chain(steps.iter().enumerate().skip(first).map(|(i, n)| (i + 1, *n))).collect();
                let n = rows.len();
                for (row, (i, name)) in rows.into_iter().enumerate() {
                    let r = Rect::new(area.x, y, area.w, 30.0 * s);
                    let hov = ui.hover_mix(&format!("step{i}"), r);
                    let on = i == done;
                    let bg = if on { c.primary_container } else { ui.theme.card().mix(c.container_highest, hov) };
                    ui::pane(ui.scene, ui.theme, r, ui::row_corners(row, n, 14.0 * s, 5.0 * s), bg);
                    let fg = if on { c.on_primary_container } else { c.on_surface.with_alpha(if i > done { 0.45 } else { 1.0 }) };
                    let text = ui::fit(ui, t(if name.is_empty() { "Change" } else { name }), ui::REGULAR, 13.0, r.w - 24.0 * s);
                    ui::label(ui, &text, ui::REGULAR, 13.0, r.x + 12.0 * s, r.y + r.h * 0.5, fg, area);
                    hits.add_in(r, area, Hit::Step(i));
                    y += 32.0 * s;
                }
            }
            3 => {
                let side = area.w;
                let box_ = Rect::new(area.x, y, side, side);
                ui::pane(ui.scene, ui.theme, box_, leafy_render::Corners::uniform(20.0 * s), c.container_lowest.with_alpha(0.5));
                // Kept light: at most 360 points, stretched.
                let n = (side as i32).min(360);
                let deg = |v: f32| (v * 100.0) as i32;
                let look = match self.model { Model::Block => 0, Model::Skin(slim) => 1 + slim as u8 };
                let key = (self.version, deg(self.spin.0), deg(self.spin.1), self.frame, n, look);
                if self.cube.as_ref().map(|x| x.0) != Some(key) {
                    let img = Arc::new(mine::paint(&self.doc.flat, self.model, self.spin.0, self.spin.1, self.frame, n as usize));
                    let old = self.cube.replace((key, img));
                    self.old.extend(old.map(|o| o.1));
                }
                if let Some((_, img)) = &self.cube {
                    ui.scene.push_image(box_, 0.0, img.clone());
                }
                hits.add_in(box_, area, Hit::Knob(Knob::Spin));
                y += side + 14.0 * s;
                y = kit::chips(ui, &mut hits, "model", area, y, t("Look at it as"), &[t("Block"), t("Game character"), t("Character, thin arms")], Some(look as usize), Hit::Model);
                let new = [("Textures from the game", Act::Game), ("Block 16×16", Act::NewBlock(16)), ("Block 32×32", Act::NewBlock(32)), ("Game character", Act::NewSkin)];
                y = kit::chips(ui, &mut hits, "new", area, y, t("New"), &new.map(|x| t(x.0)), None, |i| Hit::Act(new[i].1));
                for (name, on, act) in [("3×3 tile preview", self.tiled, Act::Tiled), ("Leave clear pixels clear", self.doc.locked, Act::Lock)] {
                    let r = kit::chip(ui, name, area.x, y, t(name), on);
                    hits.add_in(r, area, Hit::Act(act));
                    y += 38.0 * s;
                }
                y += 6.0 * s;
                let n = mine::frames(self.doc.w, self.doc.h);
                let act = [("Add a frame", Act::FrameAdd), ("Remove the last", Act::FrameDrop), ("Save the animation", Act::Animate)];
                let shown = if n > 1 { 3 } else { 1 };
                let title = if n > 1 { format!("{}: {} / {n}", t("Frame"), self.frame + 1) } else { t("Animation").to_string() };
                y = kit::chips(ui, &mut hits, "frames", area, y, &title, &act.map(|x| t(x.0))[..shown], None, |i| Hit::Act(act[i].1));
                if n > 1 {
                    knob(&mut hits, ui, &mut y, Knob::Ticks, "Every frame lasts", format!("{:.2} s", self.ticks as f32 / 20.0), (self.ticks - 1) as f32 / 39.0);
                }
                y = crate::video::lines(ui, t("Turn the model with the mouse. A texture taken from the game is saved into the pack “Leafy”: turn it on in the game under Options, Resource Packs. F3+T loads the changes."), Rect::new(area.x, y, area.w, 300.0 * s), 12.0);
            }
            _ => {
                if let Some((i, v)) = self.tune {
                    let f = &EFFECTS[i];
                    knob(&mut hits, ui, &mut y, Knob::Fx, f.name, format!("{v:.0}"), (v - f.lo) / (f.hi - f.lo));
                    y = kit::chips(ui, &mut hits, "tune", area, y, "", &[t("Apply"), t("Cancel")], Some(0), |i| Hit::Act([Act::FxDone, Act::FxNot][i])) + 6.0 * s;
                }
                let names = |l: &[(&'static str, Act)]| l.iter().map(|a| t(a.0)).collect::<Vec<&str>>();
                y = kit::chips(ui, &mut hits, "sel", area, y, t("Edit"), &names(&SELECTION), None, |i| Hit::Act(SELECTION[i].1));
                y = kit::chips(ui, &mut hits, "pic", area, y, t("Picture"), &names(&PICTURE), None, |i| Hit::Act(PICTURE[i].1));
                let fx: Vec<&str> = EFFECTS.iter().map(|e| t(e.name)).collect();
                y = kit::chips(ui, &mut hits, "fx", area, y, t("Adjustments and effects"), &fx, self.tune.map(|x| x.0), |i| Hit::Act(Act::Fx(i as u8)));
            }
        }
        self.hits = hits;
        let height = y + self.scroll.at - area.y;
        ui.scene.clip_from(start, area);
        self.scroll.fit(area, height);
        self.scroll.bar(ui);
    }

    fn paint_game(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        self.hits.clear();
        let Some(Dialog::Game(g)) = self.dialog.as_mut() else { return };
        ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.4));
        let (w, h) = ((760.0 * s).min(area.w - 32.0 * s), (560.0 * s).min(area.h - 32.0 * s));
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(28.0 * s), c.container_high);
        let inner = Rect::new(card.x + 20.0 * s, card.y + 18.0 * s, w - 40.0 * s, h - 36.0 * s);
        let close = Rect::new(inner.right() - 40.0 * s, inner.y, 40.0 * s, 40.0 * s);
        ui::icon_button(ui, "gclose", close, glyph::X, false, true);
        self.hits.add(close, Hit::Cancel);
        g.line.paint(ui, "gline", Rect::new(inner.x, inner.y, inner.w - 48.0 * s, 42.0 * s));
        let list = Rect::new(inner.x, inner.y + 54.0 * s, inner.w, inner.h - 54.0 * s);
        let Some(game) = &g.game else {
            let text = if g.finding.is_some() { "Looking for the game…" } else { "Minecraft was not found" };
            return ui::label_centered(ui, t(text), ui::REGULAR, 15.0, list, c.on_surface_variant);
        };
        let gap = 6.0 * s;
        let n = ((list.w + gap) / (112.0 * s)).floor().max(1.0);
        let (cw, ch) = ((list.w - 10.0 * s + gap) / n - gap, 104.0 * s);
        let start = ui.scene.cmds.len();
        for (k, i) in g.found.iter().enumerate() {
            let r = Rect::new(list.x + (k % n as usize) as f32 * (cw + gap), list.y + (k / n as usize) as f32 * (ch + gap) - g.scroll.at, cw, ch);
            if r.bottom() < list.y || r.y > list.bottom() {
                continue;
            }
            let name = &game.list[*i].name;
            let hov = ui.hover_mix(&format!("tx{i}"), r);
            ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(16.0 * s), ui.theme.card().mix(c.container_highest, hov));
            let side = (60.0 * s) as i32;
            let img = g.small.entry(*i).or_insert_with(|| Arc::new(game.image(*i).map_or_else(|| Image { width: 1, height: 1, rgba: vec![0; 4] }, |m| {
                // One frame of an animated one.
                let h = if mine::frames(m.width as i32, m.height as i32) > 1 { m.width } else { m.height };
                small(&m.rgba, m.width as i32, h as i32, side)
            })));
            let (iw, ih) = (img.width as f32, img.height as f32);
            ui.scene.push_image(Rect::new((r.x + (r.w - iw) * 0.5).round(), (r.y + 9.0 * s + (60.0 * s - ih) * 0.5).round(), iw, ih), 0.0, img.clone());
            let file = ui::fit(ui, name.rsplit('/').next().unwrap_or(name), ui::REGULAR, 12.0, r.w - 12.0 * s);
            ui::label_centered(ui, &file, ui::REGULAR, 12.0, Rect::new(r.x, r.bottom() - 30.0 * s, r.w, 24.0 * s), c.on_surface);
            self.hits.add_in(r, list, Hit::Texture(*i));
        }
        crate::ui::clip_page(ui, start, list);
        g.scroll.fit(list, (g.found.len() as f32 / n).ceil() * (ch + gap));
        g.scroll.bar(ui);
        // Those far away are forgotten.
        if g.small.len() > 400 {
            g.small.clear();
        }
    }

    fn paint_dialog(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let (title, sizes, line) = match self.dialog.as_mut() {
            Some(Dialog::Open(b) | Dialog::Insert(b) | Dialog::Save(b)) => return b.paint(ui, area),
            Some(Dialog::New(l)) => ("New picture", true, l),
            Some(Dialog::Size(l, true)) => ("Resize", false, l),
            Some(Dialog::Size(l, false)) => ("Canvas size", false, l),
            Some(Dialog::Text(l, _)) => ("Text", false, l),
            Some(Dialog::Name(l)) => ("Name of the layer", false, l),
            Some(Dialog::Hex(l)) => ("Colour", false, l),
            Some(Dialog::Game(_)) => return self.paint_game(ui, area),
            None => return,
        };
        self.hits.clear();
        ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.4));
        let (w, h) = ((480.0 * s).min(area.w - 32.0 * s), if sizes { 400.0 } else { 188.0 } * s);
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners::uniform(28.0 * s), c.container_high);
        let inner = Rect::new(card.x + 24.0 * s, card.y, w - 48.0 * s, h);
        ui::label(ui, t(title), ui::BOLD, 20.0, inner.x, card.y + 36.0 * s, c.on_surface, card);
        let mut y = card.y + 64.0 * s;
        if sizes {
            let names: Vec<&str> = SIZES.iter().map(|z| z.0).collect();
            y = kit::chips(ui, &mut self.hits, "size", inner, y, "", &names, None, Hit::Size);
        }
        line.paint(ui, "dialog", Rect::new(inner.x, y, inner.w, 44.0 * s));
        let by = card.bottom() - 58.0 * s;
        let mut right = inner.right();
        for (hit, label, filled) in [(Hit::Ok, t(if sizes { "Create" } else { "Apply" }), true), (Hit::Cancel, t("Cancel"), false)] {
            let bw = kit::text_width(ui, label, ui::BOLD, 14.0) + 40.0 * s;
            let r = Rect::new(right - bw, by, bw, 38.0 * s);
            ui::pill_button(ui, label, r, None, label, filled);
            self.hits.add(r, hit);
            right -= bw + 8.0 * s;
        }
    }
}

/// `s` as a picture in `c`.
pub(crate) fn letters(text: &mut TextEngine, s: &str, px: f32, c: Rgba) -> Option<Image> {
    if s.is_empty() {
        return None;
    }
    let (w, h) = ((text.measure(s, ui::BOLD, px).ceil() as u32 + 4).min(8192), (px * 1.4).ceil() as u32);
    let mut quads = Vec::new();
    text.layout(s, ui::BOLD, px, 2.0, px, Color::WHITE, &mut quads);
    let mut scene = Scene::new();
    scene.push_text(&quads, None);
    let mut canvas = leafy_render::software::Canvas::new(w, h);
    canvas.fill(Color::BLACK);
    canvas.paint(&scene, text.atlas());
    let rgba = canvas.pixels.chunks_exact(4).flat_map(|p| [c[0], c[1], c[2], p[0]]).collect();
    Some(Image { width: w, height: h, rgba })
}

fn copy_png(png: Vec<u8>) {
    use std::process::{Command, Stdio};
    std::thread::spawn(move || {
        let child = Command::new("wl-copy").args(["-t", "image/png"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        if let Ok(mut child) = child {
            if let Some(mut i) = child.stdin.take() {
                let _ = std::io::Write::write_all(&mut i, &png);
            }
            let _ = child.wait();
        }
    });
}

fn paste_png() -> Option<Image> {
    let out = std::process::Command::new("wl-paste").args(["-t", "image/png"]).stderr(std::process::Stdio::null()).output().ok()?;
    let img = leafy_render::png::decode_png_limit(&out.stdout, crate::raster::MAX_PIXELS, 300 << 20)?;
    Some(img)
}

impl App for Draw {
    fn app_id(&self) -> &'static str {
        if self.reel.is_some() { "leafy-animate" } else if self.editor { "leafy-edit" } else { "leafy-draw" }
    }
    fn title(&self) -> String {
        let app = t(if self.reel.is_some() { "Animator" } else if self.editor { "Picture editor" } else { "Sketchbook" });
        match self.path.as_ref().and_then(|p| p.file_name()) {
            Some(n) => format!("{}{} — {app}", if self.doc.changed { "• " } else { "" }, n.to_string_lossy()),
            None => app.into(),
        }
    }
    fn size(&self) -> (u32, u32) {
        (1180, 760)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 12.0 * s;
        self.hits.clear();
        let bar_h = 40.0 * s;
        let rail_w = 48.0 * s;
        let narrow = area.w < 560.0 * s;
        self.scale = s;
        let panel_w = if self.panel { 262.0 * s } else { 0.0 };
        let top = area.y + pad;
        let body = top + bar_h + 10.0 * s;
        let right = area.right() - pad - if self.panel && !narrow { panel_w + 10.0 * s } else { 0.0 };
        let strip_h = if self.reel.is_some() { 126.0 * s } else { 0.0 };
        let below = area.bottom() - pad - if strip_h > 0.0 { strip_h + 10.0 * s } else { 0.0 };
        self.view = Rect::new((area.x + pad + rail_w + 10.0 * s).round(), body.round(), (right - area.x - pad - rail_w - 10.0 * s).floor().max(1.0), (below - body).floor().max(1.0));
        if self.reel.is_some() {
            self.paint_strip(ui, Rect::new(area.x + pad, area.bottom() - pad - strip_h, right - area.x - pad, strip_h));
        }
        // Follows the window until the user zooms or moves the picture.
        if !self.fitted || (self.follow && (self.view.w as i32, self.view.h as i32) != (self.seen.4, self.seen.5)) {
            self.fit();
        }
        self.update_tiles();
        if self.reel.is_none() && self.mine.0 != self.version && self.drag.is_none() && self.tab == 0 && self.panel {
            self.mine = (self.version, self.doc.palette(21));
        }
        // Small pictures of layers that are gone or changed.
        self.thumbs.retain(|x| self.doc.layers.iter().any(|l| Arc::as_ptr(&l.px) as usize == x.0));
        if self.drag.is_some() || self.piece.is_some() {
            self.thumbs.retain(|x| Arc::as_ptr(&self.doc.layer().px) as usize != x.0);
        }

        let v = self.view;
        ui::pane(ui.scene, ui.theme, v, leafy_render::Corners::uniform(20.0 * s), c.container_lowest.with_alpha(0.35));
        let start = ui.scene.cmds.len();
        let nx = (v.w as i32 + TILE - 1) / TILE;
        for (i, tile) in self.tiles.iter().enumerate() {
            if let Some(img) = tile {
                let (x, y) = (i as i32 % nx * TILE, i as i32 / nx * TILE);
                ui.scene.push_image(Rect::new(v.x + x as f32, v.y + y as f32, img.width as f32, img.height as f32), 0.0, img.clone());
            }
        }
        let z = self.zoom;
        let at = |x: f32, y: f32| self.to_view((x, y));
        if self.editor && self.sharp && z >= 8.0 && self.turn == 0.0 {
            let line = Color::BLACK.with_alpha(0.12);
            let (o, e) = (at(0.0, 0.0), at(self.doc.w as f32, self.doc.h as f32));
            let (x0, x1, y0, y1) = (o.0.max(v.x), e.0.min(v.right()), o.1.max(v.y), e.1.min(v.bottom()));
            for i in 0..=self.doc.w {
                let x = o.0 + i as f32 * z;
                if x >= x0 && x <= x1 {
                    ui.scene.push_solid(Rect::new(x, y0, 1.0, y1 - y0), 0.0, line);
                }
            }
            for i in 0..=self.doc.h {
                let y = o.1 + i as f32 * z;
                if y >= y0 && y <= y1 {
                    ui.scene.push_solid(Rect::new(x0, y, x1 - x0, 1.0), 0.0, line);
                }
            }
        }
        if let Some(a) = self.doc.selection.filter(|_| self.doc.chosen.is_none()) {
            let (p, q) = (at(a[0] as f32, a[1] as f32), at(a[2] as f32, a[3] as f32));
            if self.turn == 0.0 {
                let r = Rect::new(p.0, p.1, q.0 - p.0, q.1 - p.1);
                frame(ui.scene, r, 3.0, Color::BLACK.with_alpha(0.5));
                frame(ui.scene, Rect::new(r.x + 1.0, r.y + 1.0, r.w - 2.0, r.h - 2.0), 1.0, Color::WHITE);
            } else {
                let (r, l) = (at(a[2] as f32, a[1] as f32), at(a[0] as f32, a[3] as f32));
                for (a, b) in [(p, r), (r, q), (q, l), (l, p)] {
                    dots(ui.scene, a, b, s, c.primary);
                }
            }
        }
        if let (Some((x, y)), true) = (self.pointer, self.dialog.is_none() && matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Pixel | Tool::Clone | Tool::Recolour)) {
            let r = self.size * 0.5 * z;
            if v.contains(x, y) && r > 3.0 {
                for (g, col) in [(1.0, Color::BLACK.with_alpha(0.55)), (0.0, Color::WHITE.with_alpha(0.9))] {
                    let d = Rect::new(x - r - g, y - r - g, 2.0 * (r + g), 2.0 * (r + g));
                    let k = if self.tool == Tool::Pixel { 0.0 } else { r + g };
                    let hole = Rect::new(d.x + 1.0, d.y + 1.0, d.w - 2.0, d.h - 2.0);
                    ui.scene.push_ring_corners(d, leafy_render::Corners::uniform(k), hole, leafy_render::Corners::uniform((k - 1.0).max(0.0)), col);
                }
            }
        }
        let line = |ui: &mut Ui, x: f32, y: f32, w: f32, h: f32| ui.scene.push_solid(Rect::new(x, y, w, h), 0.0, c.primary.with_alpha(0.8));
        if self.mirror != 0 && matches!(self.tool, Tool::Brush | Tool::Eraser | Tool::Pixel) {
            let (w, h) = (self.doc.w as f32, self.doc.h as f32);
            if self.mirror & 1 != 0 {
                dots(ui.scene, at(w * 0.5, 0.0), at(w * 0.5, h), s, c.primary);
            }
            if self.mirror & 2 != 0 {
                dots(ui.scene, at(0.0, h * 0.5), at(w, h * 0.5), s, c.primary);
            }
        }
        if let (Tool::Clone, Some(from)) = (self.tool, self.clone_from) {
            // What is being copied: beside the pointer once painting.
            let p = match (self.clone_by, self.pointer) {
                (Some(d), Some(q)) => {
                    let q = self.to_doc(q.0, q.1);
                    at(q.0 + d.0 as f32, q.1 + d.1 as f32)
                }
                _ => at(from.0, from.1),
            };
            line(ui, p.0 - 9.0 * s, p.1 - s, 18.0 * s, 2.0 * s);
            line(ui, p.0 - s, p.1 - 9.0 * s, 2.0 * s, 18.0 * s);
        }
        if let Some(q) = self.piece.as_ref().map(|p| p.at) {
            // The frame as dots along its sides, for it may be turned.
            for i in 0..4 {
                let (a, b) = (self.to_view(q.point(GRIPS[i * 2].0, GRIPS[i * 2].1)), self.to_view(q.point(GRIPS[(i * 2 + 2) % 8].0, GRIPS[(i * 2 + 2) % 8].1)));
                dots(ui.scene, a, b, s, c.primary);
            }
            let turn = self.turner(&q);
            for (i, p) in GRIPS.iter().map(|g| self.to_view(q.point(g.0, g.1))).chain([turn]).enumerate() {
                let m = if i == 8 { 8.0 } else { 6.0 } * s;
                ui.scene.push_solid(Rect::new(p.0 - m, p.1 - m, 2.0 * m, 2.0 * m), m, c.on_primary);
                let m = m - 2.0 * s;
                ui.scene.push_solid(Rect::new(p.0 - m, p.1 - m, 2.0 * m, 2.0 * m), if i == 8 { m } else { m * 0.6 }, if i == 8 { c.tertiary } else { c.primary });
            }
        }
        ui.scene.clip_from(start, v);

        // The bar.
        let mut x = area.x + pad;
        let mut zoom = format!("{:.0}%", self.zoom * 100.0);
        if self.turn != 0.0 {
            zoom += &format!("  ·  {:.0}°", self.turn.to_degrees());
        }
        let groups: [&[(char, Act, bool)]; 3] = [
            &[(glyph::PLUS, Act::New, true), ('\u{e256}', Act::Open, true), ('\u{e248}', Act::Save, true)],
            &[(glyph::UNDO, Act::Undo, self.can(false) || self.doc.busy()), ('\u{e036}', Act::Redo, self.can(true))],
            &[(glyph::ZOOM_OUT, Act::Out, true), (glyph::ARROWS_OUT, Act::Fit, true), (glyph::ZOOM_IN, Act::In, true)],
        ];
        for (gi, g) in groups.into_iter().enumerate() {
            for (i, (ic, act, on)) in g.iter().enumerate() {
                let r = Rect::new(x, top, 40.0 * s, bar_h);
                ui::icon_button(ui, &format!("bar{gi}{i}"), r, *ic, false, *on);
                if *on {
                    self.hits.add(r, Hit::Act(*act));
                }
                x += 43.0 * s;
            }
            x += 10.0 * s;
        }
        let toggle = Rect::new(area.right() - pad - 40.0 * s, top, 40.0 * s, bar_h);
        ui::icon_button(ui, "panel", toggle, '\u{e434}', self.panel, true);
        self.hits.add(toggle, Hit::Act(Act::Panel));
        let said = self.status.as_ref().filter(|m| m.1.elapsed() < Duration::from_secs(4)).map(|m| m.0.clone());
        let place = self.pointer.filter(|p| v.contains(p.0, p.1)).map(|p| self.to_doc(p.0, p.1)).filter(|p| p.0 >= 0.0 && p.1 >= 0.0 && p.0 < self.doc.w as f32 && p.1 < self.doc.h as f32);
        let place = place.map_or(String::new(), |p| format!("  ·  {}, {}", p.0 as i32, p.1 as i32));
        let text = said.unwrap_or_else(|| format!("{zoom}  ·  {}×{}{place}", self.doc.w, self.doc.h));
        let room = toggle.x - x - 12.0 * s;
        if room > 40.0 * s {
            let text = ui::fit(ui, &text, ui::REGULAR, 13.0, room);
            ui::label(ui, &text, ui::REGULAR, 13.0, x, top + bar_h * 0.5, c.on_surface_variant, area);
        }

        // The tools, in as many columns as they need.
        let offered: Vec<usize> = (0..TOOLS.len()).filter(|i| self.offers(TOOLS[*i].0)).collect();
        let step = (v.h / offered.len() as f32).min(46.0 * s);
        let d = step - 4.0 * s;
        for (row, i) in offered.into_iter().enumerate() {
            let r = Rect::new(area.x + pad + (rail_w - d) * 0.5, v.y + row as f32 * step, d, d);
            ui::icon_button(ui, &format!("tool{i}"), r, TOOLS[i].1, self.tool == TOOLS[i].0, true);
            self.hits.add(r, Hit::Tool(i));
        }
        if self.panel {
            let r = Rect::new(area.right() - pad - panel_w, body, panel_w, area.bottom() - pad - body);
            if narrow {
                ui::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(24.0 * s), c.container);
            }
            self.paint_panel(ui, r);
        }
        // The name of the tool under the pointer.
        if let Some(Hit::Tool(i)) = ui.hover.and_then(|(x, y)| self.hits.at(x, y)) {
            let name = format!("{} ({})", t(TOOLS[i].2), TOOLS[i].3.to_ascii_uppercase());
            let w = kit::text_width(ui, &name, ui::BOLD, 13.0) + 24.0 * s;
            let y = ui.hover.map_or(0.0, |p| p.1);
            let r = Rect::new(v.x + 4.0 * s, y - 15.0 * s, w, 30.0 * s);
            ui.scene.push_solid(r, r.h * 0.5, c.inverse_surface);
            ui::label_centered(ui, &name, ui::BOLD, 13.0, r, c.inverse_on_surface);
        }
        self.paint_dialog(ui, area);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        (self.shift, self.ctrl) = (cx.shift, cx.ctrl);
        if self.dialog.is_some() {
            return self.dialog_event(cx, ev);
        }
        match ev {
            Ev::Move(x, y) => {
                self.pointer = Some((*x, *y));
                cx.cursor = match self.drag {
                    Some(Drag::Pan { .. }) => Cursor::Grabbing,
                    None if self.view.contains(*x, *y) && (self.tool == Tool::Hand || self.space) => Cursor::Grab,
                    _ => Cursor::Default,
                };
                if self.drag.is_none() && self.panel && self.scroll.event(cx, ev) {
                    return;
                }
                self.moved(*x, *y, cx.shift);
            }
            Ev::DragOver(..) | Ev::Drop { .. } => {}
            Ev::Leave => self.pointer = None,
            Ev::Down { x, y, button } => {
                let hit = self.hits.at(*x, *y);
                match hit {
                    Some(Hit::Knob(Knob::Spin)) if *button == BTN_LEFT => self.drag = Some(Drag::Knob(Knob::Spin, Rect::new(*x, *y, 0.0, 0.0))),
                    Some(Hit::Knob(k)) if *button == BTN_LEFT => {
                        if let Some(r) = self.hits.rect(|h| *h == Hit::Knob(k)) {
                            self.turn_knob(k, r, *x, *y);
                            self.drag = Some(Drag::Knob(k, r));
                        }
                    }
                    Some(Hit::Frame(i)) if *button == BTN_LEFT && !self.past_end(i) => self.take_frame(i, *x),
                    None if self.view.contains(*x, *y) => {
                        self.pointer = Some((*x, *y));
                        self.press(*x, *y, *button);
                    }
                    _ => {
                        self.scroll.event(cx, ev);
                    }
                }
            }
            Ev::Up { x, y, .. } => {
                let scrolled = self.scroll.dragged();
                self.scroll.event(cx, ev);
                if self.drag.is_some() {
                    self.let_go(*x, *y, cx.shift);
                } else if !scrolled {
                    match self.hits.at(*x, *y) {
                        Some(Hit::Tool(i)) => self.set_tool(TOOLS[i].0),
                        Some(Hit::Act(a)) => self.act(a),
                        Some(Hit::Frame(_)) => self.act(Act::Reel(Do::Add)),
                        Some(Hit::Swatch(i)) => {
                            if let Some(c) = Color::from_hex(SWATCHES[i]) {
                                self.set_color([c.r, c.g, c.b, 255]);
                            }
                        }
                        Some(Hit::Mine(i)) => {
                            if let Some(c) = self.mine.1.get(i).copied() {
                                self.set_color(c);
                            }
                        }
                        Some(Hit::Tint(i)) => self.set_color(tints(self.hsv)[i]),
                        Some(Hit::Step(i)) => {
                            self.land();
                            self.doc.go(i);
                        }
                        Some(Hit::Blend(i)) => {
                            self.land();
                            let a = self.doc.active;
                            self.doc.label = "How it mixes";
                            self.doc.remember();
                            self.doc.layers[a].blend = BLENDS[i].0;
                            self.doc.refresh();
                        }
                        Some(Hit::Form(i)) => self.form = i,
                        Some(Hit::Mirror(i)) => self.mirror = i,
                        Some(Hit::Press(i)) => self.by_pressure = i == 0,
                        Some(Hit::Fingers(i)) => self.fingers = i,
                        Some(Hit::Model(i)) => self.model = [Model::Block, Model::Skin(false), Model::Skin(true)][i],
                        Some(Hit::Layer(i)) => {
                            self.land();
                            self.doc.active = i;
                        }
                        Some(Hit::Eye(i)) => {
                            self.land();
                            self.doc.layers[i].visible = !self.doc.layers[i].visible;
                            self.doc.refresh();
                        }
                        Some(Hit::Tab(i)) => {
                            self.tab = i;
                            self.scroll.at = 0.0;
                        }
                        _ => {}
                    }
                }
            }
            Ev::Scroll { x, y, dx, dy } => {
                if self.view.contains(*x, *y) && !matches!(self.hits.at(*x, *y), Some(_)) {
                    if cx.ctrl {
                        self.zoom_at(1.15f32.powf(-dy), *x, *y);
                    } else {
                        self.follow = false;
                        let k = 60.0 * cx.scale;
                        let (dx, dy) = if cx.shift { (dx + dy, 0.0) } else { (*dx, *dy) };
                        self.pan = ((self.pan.0 - dx * k).round(), (self.pan.1 - dy * k).round());
                    }
                } else if self.reel.is_some() && *y > self.view.bottom() && self.hits.rect(|h| *h == Hit::Tab(0)).is_none_or(|r| *x < r.x - 20.0 * cx.scale) {
                    self.slide((dx + dy) * 90.0 * cx.scale);
                } else {
                    self.scroll.event(cx, ev);
                }
            }
            Ev::Key(k) => self.key(cx, k),
        }
        cx.redraw();
    }

    fn wakeup(&self) -> Option<Duration> {
        if let Some(d) = self.reel_wakeup() {
            return Some(d);
        }
        if matches!(self.drag, Some(Drag::Stroke { straight: false, .. })) {
            return Some(Duration::from_millis(100));
        }
        if self.retune || matches!(&self.dialog, Some(Dialog::Game(g)) if g.finding.is_some()) {
            return Some(Duration::from_millis(15));
        }
        if self.playing() {
            return Some(Duration::from_millis(self.ticks as u64 * 50));
        }
        self.status.as_ref().map(|_| Duration::from_millis(500))
    }
    fn poll(&mut self) -> bool {
        if self.reel_poll() {
            return true;
        }
        if let (true, Some((i, v))) = (std::mem::take(&mut self.retune), self.tune) {
            self.doc.try_effect((EFFECTS[i].make)(v, self.color()));
            return true;
        }
        if let Some(Dialog::Game(g)) = self.dialog.as_mut() {
            if let Some(found) = g.finding.as_ref().and_then(|r| r.lock().ok()?.try_recv().ok()) {
                (g.game, g.finding) = (found, None);
                g.found = g.game.as_ref().map(|x| x.search(g.line.text())).unwrap_or_default();
                return true;
            }
        }
        let frame = if self.playing() { (self.born.elapsed().as_millis() / (self.ticks as u128 * 50)) as i32 % mine::frames(self.doc.w, self.doc.h) } else { 0 };
        if frame != self.frame {
            self.frame = frame;
            return true;
        }
        // Holding still ends the freehand line as a straight one.
        if let Some(Drag::Stroke { from, last, still, straight: false }) = self.drag {
            let far = (last.0 - from.0).hypot(last.1 - from.1) * self.zoom > 40.0;
            if !self.editor && self.tool == Tool::Brush && far && still.elapsed() > Duration::from_millis(600) {
                let to = self.pointer.map_or(last, |p| self.to_doc(p.0, p.1));
                self.doc.restart();
                self.wide = self.radius();
                self.stroke_to(from, to);
                self.drag = Some(Drag::Stroke { from, last: to, still, straight: true });
                return true;
            }
        }
        if self.status.as_ref().is_some_and(|m| m.1.elapsed() > Duration::from_secs(4)) {
            self.status = None;
            return true;
        }
        false
    }
    fn touch_drags(&self) -> bool {
        true
    }
    fn takes_pen(&self) -> bool {
        true
    }
    fn pen_there(&mut self, there: bool) {
        self.pen_there = there;
    }
    fn canvas(&self, x: f32, y: f32) -> bool {
        self.dialog.is_none() && self.view.contains(x, y) && self.hits.at(x, y).is_none()
    }
    fn finger(&mut self, cx: &mut Cx, f: &Finger) {
        self.finger_at(f, cx.shift);
        cx.redraw();
    }
    fn pen(&mut self, cx: &mut Cx, p: &Pen) {
        self.pointer = Some((p.x, p.y));
        match p.tip {
            Tip::Down => {
                self.pressure = Some(p.pressure);
                if p.eraser && self.tool != Tool::Eraser {
                    self.back = Some(self.tool);
                    self.set_tool(Tool::Eraser);
                }
                self.press(p.x, p.y, if p.barrel { BTN_RIGHT } else { BTN_LEFT });
            }
            Tip::Move => {
                self.pressure = Some(p.pressure);
                self.moved(p.x, p.y, cx.shift);
            }
            Tip::Up | Tip::Cancel => {
                self.let_go(p.x, p.y, cx.shift);
                self.pressure = None;
                if let Some(t) = self.back.take() {
                    self.set_tool(t);
                }
            }
        }
        cx.redraw();
    }
    fn closing(&mut self) {
        use leafy_core::appset::Change;
        let own = if self.editor { ("edit_grid", Change::On(self.sharp)) } else { ("draw_smooth", Change::Num(self.smooth)) };
        crate::kit::keep(&self.prefs, &[own, ("draw_pressure", Change::On(self.by_pressure)), ("draw_touch", Change::Index(self.fingers))]);
        self.land();
        if self.doc.changed {
            let p = self.kept();
            let _ = p.parent().map(std::fs::create_dir_all);
            let bytes = if self.reel.is_some() { self.reel_bytes() } else { self.doc.ora() };
            let _ = leafy_core::fsio::save(&p, &bytes);
        }
        self.wait_export();
    }
}

/// A dotted line, for things that may be turned.
fn dots(scene: &mut Scene, a: (f32, f32), b: (f32, f32), s: f32, c: Color) {
    let n = (((b.0 - a.0).hypot(b.1 - a.1) / (6.0 * s)) as usize).clamp(1, 400);
    for k in 0..n {
        let f = k as f32 / n as f32;
        let (x, y) = (a.0 + (b.0 - a.0) * f, a.1 + (b.1 - a.1) * f);
        scene.push_solid(Rect::new(x - s, y - s, 2.0 * s, 2.0 * s), s, c);
    }
}

fn frame(scene: &mut Scene, r: Rect, w: f32, c: Color) {
    scene.push_solid(Rect::new(r.x, r.y, r.w, w), 0.0, c);
    scene.push_solid(Rect::new(r.x, r.bottom() - w, r.w, w), 0.0, c);
    scene.push_solid(Rect::new(r.x, r.y + w, w, r.h - 2.0 * w), 0.0, c);
    scene.push_solid(Rect::new(r.right() - w, r.y + w, w, r.h - 2.0 * w), 0.0, c);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> Draw {
        let mut d = Draw::new(true, Some(PathBuf::from("/nonexistent")));
        d.view = Rect::new(0.0, 0.0, 400.0, 300.0);
        d.doc = Doc::new(100, 80, None);
        d.fitted = true;
        (d.zoom, d.pan) = (2.0, (10.0, 20.0));
        d.smooth = 0.0;
        d
    }

    #[test]
    fn colours_go_there_and_back() {
        for c in [[255, 0, 0, 255], [12, 200, 99, 255], [7, 7, 7, 255], [130, 20, 250, 255]] {
            let (h, s, v) = to_hsv(c);
            let b = hsv(h, s, v);
            assert!((0..3).all(|i| b[i].abs_diff(c[i]) <= 1), "{c:?} {b:?}");
        }
        assert_eq!((parse_size("800x600"), parse_size("16 × 16"), parse_size("0x5"), parse_size("99999x99999")), (Some((800, 600)), Some((16, 16)), None, None));
    }

    #[test]
    fn only_tiles_under_the_brush_change() {
        let mut d = app();
        d.view = Rect::new(0.0, 0.0, 600.0, 500.0);
        d.doc = Doc::new(300, 240, None);
        d.update_tiles();
        let before = d.tiles.clone();
        d.press(30.0, 40.0, BTN_LEFT);
        d.moved(60.0, 40.0, false);
        d.doc.finish();
        d.update_tiles();
        let same: Vec<bool> = d.tiles.iter().zip(&before).map(|(a, b)| match (a, b) { (Some(a), Some(b)) => Arc::ptr_eq(a, b), _ => true }).collect();
        assert_eq!(same.iter().filter(|s| !**s).count(), 1);
        assert!(!same[0]);
    }

    #[test]
    fn two_fingers_zoom_and_turn_and_a_pen_ignores_the_palm() {
        let mut d = app();
        d.pen_there = true;
        let f = |id, tip, x, y| Finger { id, tip, x, y };
        // One moves it, for there is a pen to draw with.
        d.finger_at(&f(1, Tip::Down, 100.0, 100.0), false);
        d.finger_at(&f(1, Tip::Move, 110.0, 95.0), false);
        assert_eq!((d.pan, d.zoom, d.turn), ((20.0, 15.0), 2.0, 0.0));
        // Two, spread twice as far and a quarter round.
        d.finger_at(&f(2, Tip::Down, 210.0, 95.0), false);
        let mid = d.to_doc(160.0, 95.0);
        d.finger_at(&f(1, Tip::Move, 160.0, -5.0), false);
        d.finger_at(&f(2, Tip::Move, 160.0, 195.0), false);
        assert!((d.zoom - 4.0).abs() < 1e-3 && (d.turn - std::f32::consts::FRAC_PI_2).abs() < 1e-3, "{} {}", d.zoom, d.turn);
        let v = d.to_view(mid);
        assert!((v.0 - 160.0).abs() < 1.0 && (v.1 - 95.0).abs() < 1.0);
        let back = d.to_doc(v.0, v.1);
        assert!((back.0 - mid.0).abs() < 1e-3 && (back.1 - mid.1).abs() < 1e-3);
        // The pen came: what the palm did is undone.
        d.finger_at(&f(1, Tip::Cancel, 0.0, 0.0), false);
        assert_eq!((d.pan, d.zoom, d.turn), ((10.0, 20.0), 2.0, 0.0));
        assert!(d.doc.flat.rgba.iter().all(|b| *b == 0));
    }

    #[test]
    fn a_pen_draws_as_thick_as_it_is_pressed_wherever_the_picture_is_turned() {
        for turn in [0.0, 0.7] {
            let mut d = app();
            (d.size, d.turn, d.pan) = (20.0, turn, (90.0, 40.0));
            let tall = |d: &Draw, x: i32| (0..80).filter(|y| d.doc.pick(x, *y).is_some_and(|c| c[3] > 128)).count();
            let to = |d: &mut Draw, x: f32, p: f32, first: bool| {
                let v = d.to_view((x, 40.0));
                d.pressure = Some(p);
                if first { d.press(v.0, v.1, BTN_LEFT) } else { d.moved(v.0, v.1, false) }
            };
            to(&mut d, 20.0, 0.1, true);
            to(&mut d, 40.0, 0.1, false);
            to(&mut d, 60.0, 1.0, false);
            to(&mut d, 80.0, 1.0, false);
            let (thin, thick) = (tall(&d, 30), tall(&d, 70));
            assert!(thin <= 4 && (18..=22).contains(&thick), "{thin} {thick}");
            d.update_tiles();
            assert!(d.tiles.iter().any(|t| t.is_some()));
        }
    }

    #[test]
    fn moving_a_selection_takes_only_it() {
        let mut d = app();
        d.doc.selection = Some([10, 10, 20, 20]);
        d.doc.fill_all([255, 0, 0, 255]);
        d.tool = Tool::Move;
        d.press(40.0, 50.0, BTN_LEFT);
        d.moved(60.0, 50.0, false);
        d.moved(80.0, 50.0, false);
        d.drag = None;
        d.land();
        assert_eq!(d.doc.selection, Some([30, 10, 40, 20]));
        assert_eq!((d.doc.pick(35, 15), d.doc.pick(15, 15), d.doc.pick(25, 15)), (Some([255, 0, 0, 255]), None, None));
        d.doc.undo();
        assert_eq!(d.doc.pick(15, 15), Some([255, 0, 0, 255]));
    }

    #[test]
    fn a_piece_is_stretched_by_its_corner_and_put_back() {
        let mut d = app();
        d.doc.selection = Some([10, 10, 20, 20]);
        d.doc.fill_all([255, 0, 0, 255]);
        d.set_tool(Tool::Move);
        // The lower right corner, at (50, 60) in the window.
        d.press(50.0, 60.0, BTN_LEFT);
        assert!(matches!(d.drag, Some(Drag::Stretch(4, _))));
        d.moved(70.0, 80.0, false);
        d.drag = None;
        assert_eq!((d.doc.pick(29, 29), d.doc.pick(31, 31)), (Some([255, 0, 0, 255]), None));
        d.land();
        assert_eq!(d.doc.selection, Some([10, 10, 30, 30]));
        d.doc.undo();
        assert_eq!(d.doc.pick(25, 25), None);
        // Lifted and not moved: nothing happened.
        let steps = d.doc.history().1;
        d.lift();
        d.land();
        assert_eq!(d.doc.history().1, steps);
    }

    #[test]
    fn mirrored_and_tiled_strokes() {
        let mut d = app();
        d.doc = Doc::new(16, 16, None);
        (d.tool, d.size, d.mirror) = (Tool::Pixel, 1.0, 3);
        d.doc.begin();
        d.stroke_to((2.5, 3.5), (2.5, 3.5));
        (d.mirror, d.tiled) = (0, true);
        d.stroke_to((-1.0, 8.5), (0.5, 8.5));
        d.doc.finish();
        let full: Vec<(i32, i32)> = (0..256).map(|i| (i % 16, i / 16)).filter(|p| d.doc.pick(p.0, p.1).is_some()).collect();
        assert_eq!(full, [(2, 3), (13, 3), (0, 8), (15, 8), (2, 12), (13, 12)]);
        assert_eq!(tints((0.0, 0.0, 0.5))[3], hsv(0.0, 0.0, 0.5));
    }
}
