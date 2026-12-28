//! Control Center — port of the Glitter `CcGrid` popup (Popups.qml).
//!
//! 392 px card, radius 32, 4-column grid (gap 8, row 66). Tiles are pills that
//! morph to a rounded square when on; sliders are 58 px pills; the media card
//! is 4×2. Header: settings / edit / power round buttons. Edit mode lets the
//! user drag tiles, resize them, remove them and add the missing ones; the
//! layout is stored in `~/.config/leafyui/control-center`.

use leafy_core::spring::ease_out_cubic;
use crate::iconfont::{self, glyph};
use leafy_core::config::{Config, IconWeight, ModeSetting};
use leafy_core::layout::Rect;
use leafy_core::media::Media;
use leafy_core::spring::SpringState;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};

pub use crate::settings::RowKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Wifi,
    Bt,
    Mute,
    Theme,
    Anim,
    Floating,
    Autohide,
    Layout,
    Lock,
    Shot,
    Bright,
    Vol,
    Media,
    Rotate,
    /// Tablet mode on or off.
    Tablet,
    Night,
    /// Do not disturb.
    Dnd,
    /// The screen stays on.
    Awake,
    /// Timer, pomodoro or stopwatch (`leafy_core::clock`).
    Timer,
    /// Everything flat and light (`leafy_core::ultra`).
    Ultra,
    /// The gamepad's screen (`console.rs`).
    Console,
    /// Pomodoro alone; the next alarm.
    Pomo,
    Alarm,
    Mic,
    Saver,
    Plane,
    Zoom,
    Invert,
    Osk,
    Clips,
    Picker,
    Record,
    Calc,
    /// A tile of an addon (`addons`), by its number.
    Addon(u8),
}

pub const ALL: [Kind; 33] = [
    Kind::Wifi,
    Kind::Bt,
    Kind::Mute,
    Kind::Theme,
    Kind::Anim,
    Kind::Floating,
    Kind::Autohide,
    Kind::Layout,
    Kind::Lock,
    Kind::Shot,
    Kind::Bright,
    Kind::Vol,
    Kind::Media,
    Kind::Rotate,
    Kind::Night,
    Kind::Tablet,
    Kind::Dnd,
    Kind::Awake,
    Kind::Timer,
    Kind::Ultra,
    Kind::Console,
    Kind::Pomo,
    Kind::Alarm,
    Kind::Mic,
    Kind::Saver,
    Kind::Plane,
    Kind::Zoom,
    Kind::Invert,
    Kind::Osk,
    Kind::Clips,
    Kind::Picker,
    Kind::Record,
    Kind::Calc,
];

impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Kind::Wifi => "wifi",
            Kind::Bt => "bt",
            Kind::Mute => "mute",
            Kind::Theme => "theme",
            Kind::Anim => "anim",
            Kind::Floating => "floating",
            Kind::Autohide => "autohide",
            Kind::Layout => "layout",
            Kind::Lock => "lock",
            Kind::Shot => "shot",
            Kind::Bright => "bright",
            Kind::Vol => "vol",
            Kind::Media => "media",
            Kind::Rotate => "rotate",
            Kind::Tablet => "tablet",
            Kind::Night => "night",
            Kind::Dnd => "dnd",
            Kind::Awake => "awake",
            Kind::Timer => "timer",
            Kind::Ultra => "ultra",
            Kind::Console => "console",
            Kind::Pomo => "pomo",
            Kind::Alarm => "alarm",
            Kind::Mic => "mic",
            Kind::Saver => "saver",
            Kind::Plane => "plane",
            Kind::Zoom => "zoom",
            Kind::Invert => "invert",
            Kind::Osk => "osk",
            Kind::Clips => "clips",
            Kind::Picker => "picker",
            Kind::Record => "record",
            Kind::Calc => "calc",
            Kind::Addon(n) => crate::addons::slot_id(n),
        }
    }

    pub fn from_id(s: &str) -> Option<Kind> {
        ALL.iter().copied().find(|k| k.id() == s).or_else(|| crate::addons::slot_of(s).map(Kind::Addon))
    }

    pub fn label(self) -> &'static str {
        leafy_core::i18n::t(match self {
            Kind::Wifi => "Wi-Fi",
            Kind::Bt => "Bluetooth",
            Kind::Mute => "Mute",
            Kind::Theme => "Dark mode",
            Kind::Anim => "Animations",
            Kind::Floating => "Floating bar",
            Kind::Autohide => "Autohide bar",
            Kind::Layout => "Windows",
            Kind::Lock => "Lock",
            Kind::Shot => "Screenshot",
            Kind::Bright => "Brightness",
            Kind::Vol => "Volume",
            Kind::Media => "Player",
            Kind::Rotate => "Auto-rotate",
            Kind::Tablet => "Tablet mode",
            Kind::Night => "Night light",
            Kind::Dnd => "Do not disturb",
            Kind::Awake => "Keep the screen on",
            Kind::Timer => "Timer",
            Kind::Ultra => "Ultra Leafy",
            Kind::Console => "Console screen",
            Kind::Pomo => "Pomodoro",
            Kind::Alarm => "Alarm",
            Kind::Mic => "Mute the microphone",
            Kind::Saver => "Battery saver",
            Kind::Plane => "Aeroplane mode",
            Kind::Zoom => "Magnifier",
            Kind::Invert => "Inverted colours",
            Kind::Osk => "On-screen keyboard",
            Kind::Clips => "Clipboard",
            Kind::Picker => "Colour picker",
            Kind::Record => "Recorder",
            Kind::Calc => "Calculator",
            Kind::Addon(n) => crate::addons::tile(n).map_or("", |t| t.label),
        })
    }

    /// Allowed (w, h) sizes in grid cells; the first one is the default.
    pub fn sizes(self) -> &'static [(u8, u8)] {
        match self {
            Kind::Wifi | Kind::Bt => &[(2, 1), (1, 1)],
            Kind::Mute => &[(1, 1)],
            Kind::Addon(_) => &[(2, 1), (1, 1)],
            // Glitter: sliders turn upright (1×2, 1×3), the player grows.
            Kind::Bright | Kind::Vol => &[(4, 1), (3, 1), (2, 1), (1, 2), (1, 3)],
            Kind::Media => &[(4, 2), (3, 2), (2, 2), (4, 1), (3, 1), (2, 1), (2, 3), (4, 3)],
            _ => &[(1, 1), (2, 1)],
        }
    }

    pub fn is_slider(self) -> bool {
        matches!(self, Kind::Bright | Kind::Vol)
    }

    fn glyph(self, on: bool, volume: f32) -> char {
        match self {
            Kind::Wifi => if on { glyph::WIFI_HIGH } else { glyph::WIFI_SLASH },
            Kind::Bt => if on { glyph::BLUETOOTH } else { glyph::BLUETOOTH_SLASH },
            Kind::Mute | Kind::Vol => {
                if self == Kind::Mute && on || volume <= 0.001 {
                    glyph::SPEAKER_SLASH
                } else if volume < 0.4 {
                    glyph::SPEAKER_LOW
                } else {
                    glyph::SPEAKER_HIGH
                }
            }
            Kind::Theme => glyph::MOON,
            Kind::Anim => glyph::PLAY,
            Kind::Floating => glyph::SQUARES,
            Kind::Autohide => glyph::CARET_DOWN,
            Kind::Layout => glyph::SQUARES,
            Kind::Lock => glyph::LOCK,
            Kind::Shot => glyph::CAMERA,
            Kind::Bright => glyph::SUN,
            Kind::Media => glyph::MUSIC_NOTES,
            Kind::Rotate => glyph::DEVICE_ROTATE,
            // Drawn with shapes (`tile_icon`): no tablet in the icon fonts.
            Kind::Tablet => glyph::DEVICE_ROTATE,
            Kind::Night => glyph::MOON_STARS,
            Kind::Dnd => glyph::BELL_SLASH,
            Kind::Awake => glyph::COFFEE,
            Kind::Timer => '\u{e2b2}',
            Kind::Ultra => glyph::LEAF,
            Kind::Console => glyph::GAME_CONTROLLER,
            // An orange stands in for the tomato.
            Kind::Pomo => '\u{ee40}',
            Kind::Alarm => '\u{e006}',
            Kind::Mic => '\u{e328}',
            Kind::Saver => '\u{e808}',
            Kind::Plane => glyph::AIRPLANE,
            Kind::Zoom => '\u{e310}',
            Kind::Invert => glyph::CIRCLE_HALF,
            Kind::Osk => '\u{e2d8}',
            Kind::Clips => glyph::CLIPBOARD,
            Kind::Picker => glyph::EYEDROPPER,
            Kind::Record => '\u{e4da}',
            Kind::Calc => '\u{e538}',
            Kind::Addon(n) => crate::addons::tile(n).and_then(|t| crate::addons::glyph(&t.icon)).unwrap_or(glyph::SPARKLE),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub kind: Kind,
    pub w: u8,
    pub h: u8,
}

impl Item {
    fn new(kind: Kind) -> Item {
        let (w, h) = kind.sizes()[0];
        Item { kind, w, h }
    }
}

pub fn default_items() -> Vec<Item> {
    let it = |k: Kind, w: u8, h: u8| Item { kind: k, w, h };
    vec![
        it(Kind::Wifi, 2, 1),
        it(Kind::Bt, 2, 1),
        it(Kind::Mute, 1, 1),
        it(Kind::Theme, 1, 1),
        it(Kind::Anim, 1, 1),
        it(Kind::Lock, 1, 1),
        it(Kind::Rotate, 2, 1),
        it(Kind::Night, 2, 1),
        it(Kind::Tablet, 2, 1),
        it(Kind::Ultra, 2, 1),
        it(Kind::Timer, 2, 1),
        it(Kind::Pomo, 2, 1),
        it(Kind::Awake, 2, 1),
        it(Kind::Saver, 2, 1),
        it(Kind::Bright, 4, 1),
        it(Kind::Vol, 4, 1),
        it(Kind::Media, 4, 2),
    ]
}

/// The tablet's short panel, before it is pulled further down.
pub fn default_short() -> Vec<Item> {
    let it = |k: Kind, w: u8, h: u8| Item { kind: k, w, h };
    vec![
        it(Kind::Wifi, 2, 1),
        it(Kind::Bt, 2, 1),
        it(Kind::Mute, 1, 1),
        it(Kind::Theme, 1, 1),
        it(Kind::Rotate, 1, 1),
        it(Kind::Night, 1, 1),
        it(Kind::Bright, 4, 1),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    None,
    /// The tablet's sheet pushed up or down from this y.
    Sheet(f32),
    /// Edit mode: the page held at this y.
    Page(f32),
    /// The player, pushed sideways from this x to the next one.
    Player(f32),
    /// The song being sought through: where, 0..1.
    Seek(f32),
    Slider(Kind),
    /// Edit mode: tile being carried. `from` is its index; `x`,`y` is the
    /// pointer, `ox`,`oy` the grab offset inside the tile.
    Tile { from: usize, x: f32, y: f32, ox: f32, oy: f32, moved: bool },
    /// Edit mode: the resize handle of tile `idx` held since (`sx`, `sy`);
    /// `bw`×`bh` is the tile's size then. A click without a drag cycles.
    /// `x`, `y` is the pointer: the tile stretches with it.
    Resize { idx: usize, sx: f32, sy: f32, x: f32, y: f32, bw: f32, bh: f32, moved: bool },
}

/// What is on the other end of Wi-Fi and Bluetooth.
struct Links {
    ssid: String,
    bt_on: bool,
    bt_name: String,
    mic_off: bool,
    plane: bool,
}

/// Asks the system, so not on the caller's thread. Only what a tile shows.
fn read_links(mic: bool, plane: bool) -> Links {
    let run = |cmd: &str, args: &[&str]| {
        let out = std::process::Command::new(cmd).env("LC_ALL", "C").args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    };
    let wifi = run("nmcli", &["-t", "-f", "ACTIVE,SSID", "device", "wifi", "list", "--rescan", "no"]);
    let ssid = wifi.lines().find_map(|l| l.strip_prefix("yes:")).unwrap_or("").replace("\\:", ":");
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let bt_on = std::fs::read_dir("/sys/class/rfkill").into_iter().flatten().flatten().map(|e| e.path()).any(|p| read(p.join("type")) == "bluetooth" && read(p.join("state")) == "1")
        && std::fs::read_dir("/sys/class/bluetooth").is_ok_and(|mut d| d.next().is_some());
    // "Device 00:11:22:33:44:55 Name"
    let bt_name = if bt_on { run("bluetoothctl", &["devices", "Connected"]).lines().find_map(|l| l.strip_prefix("Device ")?.split_once(' ').map(|x| x.1.trim().to_string())).unwrap_or_default() } else { String::new() };
    Links {
        mic_off: mic && crate::sysstate::mic_muted(),
        plane: plane && !bt_on && run("nmcli", &["radio", "wifi"]).trim() == "disabled",
        ssid,
        bt_on,
        bt_name,
    }
}

/// The Wi-Fi network and the Bluetooth device in use ("": none).
pub(crate) fn link_names() -> (String, String) {
    let l = read_links(false, false);
    (l.ssid, l.bt_name)
}

pub struct ControlCenter {
    pub open: bool,
    pub editing: bool,
    pub items: Vec<Item>,
    /// 0 = closed, 1 = open.
    pub spring: SpringState,
    /// The bar element it grows out of (`morph::emerge`, set by the shell
    /// each frame); without one it fades and slides down.
    pub emerge_from: Option<Rect>,
    /// Per-kind "on" morph 0..1.
    on_t: [f32; ALL.len() + crate::addons::TILES],
    pub bt_on: bool,
    /// The network joined and the Bluetooth device in use, as the tiles say.
    pub ssid: String,
    pub bt_name: String,
    /// What counts time: its digits, and whether it runs.
    pub timer: Option<(String, bool)>,
    pub pomo: Option<(String, bool)>,
    /// The next alarm; empty: none is set.
    pub alarm: String,
    pub mic_off: bool,
    pub saver: bool,
    pub plane: bool,
    /// The on-screen keyboard is up.
    pub osk: bool,
    /// Nothing plays: the player leaves the grid (it stays while editing).
    pub no_media: bool,
    /// Players there are, and which one is shown.
    pub players: (usize, usize),
    /// What plays can be sought through.
    pub can_seek: bool,
    /// The progress waves while it plays and lies flat while paused (0..1).
    wave: f32,
    links: Option<std::sync::mpsc::Receiver<Links>>,
    links_at: Option<std::time::Instant>,
    pub muted: bool,
    /// Local brightness 0..1 (no portable way to read it back).
    pub bright: f32,
    /// Volume while dragging (the audio source lags behind the slider).
    pub vol_drag: Option<f32>,
    pub drag: Drag,
    /// The badge a tile was taken by: it acts when the tile was not moved.
    pub badge: Option<CcHit>,
    pub pressed: Option<Kind>,
    /// Edit-mode float phase (radians), advanced only while editing.
    pub phase: f32,
    /// Where each tile is drawn, relative to the grid's corner: glides to
    /// its slot when tiles are moved, resized, added or removed.
    shown: Vec<(Kind, Rect)>,
    /// Grid height as drawn (the card grows and shrinks with it).
    grid_h: f32,
    /// Edit mode on: tiles lift and the badges pop in (0..1).
    edit_t: f32,
    /// Tablet: one sheet pulled down from the status bar (centred, with
    /// the notifications under it) instead of the popover.
    pub sheet: bool,
    /// Sheet under the finger: its open fraction, followed 1:1.
    pub pull: Option<f32>,
    /// The short panel is shown: `items` are its tiles and `other` waits
    /// with the long one's (or the other way round).
    pub short: bool,
    /// How far a panel longer than the screen is scrolled.
    pub scroll: f32,
    other: Vec<Item>,
    /// Between the short (0) and the long panel (1), and the finger on it.
    grow: SpringState,
    pub grow_pull: Option<f32>,
    /// While between them: tiles the current panel lacks, and how visible
    /// each tile is.
    ghosts: Vec<Item>,
    seen: Vec<(Kind, f32)>,
}

impl Default for ControlCenter {
    fn default() -> Self {
        Self {
            open: false,
            badge: None,
            editing: false,
            items: default_items(),
            spring: SpringState::at(0.0),
            emerge_from: None,
            on_t: [0.0; ALL.len() + crate::addons::TILES],
            bt_on: false,
            ssid: String::new(),
            bt_name: String::new(),
            timer: None,
            pomo: None,
            alarm: String::new(),
            mic_off: false,
            saver: false,
            plane: false,
            osk: false,
            no_media: false,
            players: (0, 0),
            can_seek: false,
            wave: 0.0,
            links: None,
            links_at: None,
            muted: false,
            bright: 0.6,
            vol_drag: None,
            drag: Drag::None,
            pressed: None,
            phase: 0.0,
            shown: Vec::new(),
            grid_h: 0.0,
            edit_t: 0.0,
            sheet: false,
            pull: None,
            short: false,
            scroll: 0.0,
            other: default_short(),
            grow: SpringState::at(1.0),
            grow_pull: None,
            ghosts: Vec::new(),
            seen: Vec::new(),
        }
    }
}

/// Ours and those of addons that are on.
fn all() -> Vec<Kind> {
    ALL.into_iter().chain(crate::addons::tile_slots().into_iter().map(Kind::Addon)).collect()
}

fn idx(k: Kind) -> usize {
    if let Kind::Addon(n) = k {
        return ALL.len() + n as usize % crate::addons::TILES;
    }
    ALL.iter().position(|x| *x == k).unwrap_or(0)
}

/// Read-only world state the panel shows.
pub struct Ctx<'a> {
    pub config: &'a Config,
    pub online: bool,
    pub volume: f32,
    pub media: &'a Media,
    /// Sheet header: time and date.
    pub clock: Option<(&'a str, &'a str)>,
    /// Seconds, for the wavy progress; and whether it waves at all.
    pub time: f32,
    pub wavy: bool,
    /// Its buttons, just pressed.
    pub press: crate::mediapop::Press,
}

impl ControlCenter {
    /// Tiles of addons that were just turned on.
    pub fn add_tiles(&mut self, slots: Vec<u8>) {
        let new: Vec<Item> = slots.into_iter().map(Kind::Addon).filter(|k| !self.present(*k)).map(Item::new).collect();
        if !new.is_empty() {
            self.items.extend(new);
            self.save();
        }
    }

    fn path(short: bool) -> std::path::PathBuf {
        leafy_core::paths::config_dir().join(if short { "control-center-short" } else { "control-center" })
    }

    /// Short or long; each has its own tiles.
    pub fn set_short(&mut self, short: bool) {
        if self.short != short {
            self.short = short;
            std::mem::swap(&mut self.items, &mut self.other);
            if short {
                self.scroll = 0.0;
            }
        }
        if !self.sheet || self.spring.position <= 0.01 {
            self.grow.reset_to(!short as u8 as f32);
        }
    }

    /// How far apart the short and the long panel's bottoms are.
    pub fn grow_travel(&self, layout: &Layout) -> f32 {
        let h = |items: &[Item]| self.slots(items, layout.cell_w, layout.row_h, layout.gap).1;
        (h(&self.items) - h(&self.other)).abs().max(1.0)
    }

    /// Where `items` go on the grid (relative to its corner; empty: hidden)
    /// and the grid's height.
    fn slots(&self, items: &[Item], cell_w: f32, row_h: f32, gap: f32) -> (Vec<Rect>, f32) {
        // What is hidden takes no room.
        let seen: Vec<Item> = items.iter().copied().filter(|i| !self.hidden(i.kind)).collect();
        let (packed, rows) = pack(&seen);
        let mut packed = packed.into_iter();
        let rects = items.iter().map(|it| {
            let Some((cx, cy)) = (!self.hidden(it.kind)).then(|| packed.next()).flatten() else { return Rect::default() };
            Rect::new(cx as f32 * (cell_w + gap), cy as f32 * (row_h + gap), it.w as f32 * (cell_w + gap) - gap, it.h as f32 * (row_h + gap) - gap)
        });
        let rows = rows as f32;
        (rects.collect(), rows * row_h + (rows - 1.0).max(0.0) * gap)
    }

    /// Between the short and the long panel: shared tiles travel from one
    /// place to the other, the rest come out as the panel's edge passes them.
    fn blend(&mut self, layout: &Layout, g: f32) {
        use leafy_core::spring::{lerp, smoothstep};
        let (short, long) = if self.short { (&self.items, &self.other) } else { (&self.other, &self.items) };
        let (sr, sh) = self.slots(short, layout.cell_w, layout.row_h, layout.gap);
        let (lr, lh) = self.slots(long, layout.cell_w, layout.row_h, layout.gap);
        let h = lerp(sh, lh, g);
        let (mut shown, mut seen) = (Vec::new(), Vec::new());
        let small = |r: &Rect, k: f32, dy: f32| {
            let d = (1.0 - k) * 0.06;
            Rect::new(r.x + r.w * d, r.y + r.h * d + dy, r.w * (1.0 - 2.0 * d), r.h * (1.0 - 2.0 * d))
        };
        for (it, a) in short.iter().zip(&sr) {
            match long.iter().position(|l| l.kind == it.kind) {
                Some(j) => {
                    let b = &lr[j];
                    shown.push((it.kind, Rect::new(lerp(a.x, b.x, g), lerp(a.y, b.y, g), lerp(a.w, b.w, g), lerp(a.h, b.h, g))));
                    seen.push((it.kind, 1.0));
                }
                None => {
                    let k = 1.0 - smoothstep(0.0, 1.0, g * 2.2);
                    shown.push((it.kind, small(a, k, 0.0)));
                    seen.push((it.kind, k));
                }
            }
        }
        for (it, b) in long.iter().zip(&lr).filter(|(it, _)| !short.iter().any(|s| s.kind == it.kind)) {
            let k = smoothstep(0.0, 1.0, (h - b.y) / b.h.max(1.0)) * smoothstep(0.5, 0.95, g);
            shown.push((it.kind, small(b, k, (k - 1.0) * layout.gap * 2.0)));
            seen.push((it.kind, k));
        }
        self.ghosts = self.other.iter().copied().filter(|o| !self.present(o.kind) && !self.hidden(o.kind)).collect();
        (self.shown, self.seen, self.grid_h) = (shown, seen, h);
    }

    pub fn scroll_by(&mut self, screen: Rect, scale: f32, dy: f32) {
        let to = std::mem::take(&mut self.scroll) + dy;
        self.scroll = to.clamp(0.0, over(&layout_for(screen, scale, self, None), screen, scale));
    }

    pub fn reset(&mut self) {
        self.items = if self.short { default_short() } else { default_items() };
        self.save();
    }

    pub fn load() -> Self {
        let mut cc = Self::default();
        for (short, to) in [(false, &mut cc.items), (true, &mut cc.other)] {
            if let Some(items) = std::fs::read_to_string(Self::path(short)).ok().and_then(|s| parse_items(&s)) {
                *to = items;
            }
        }
        cc
    }

    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let path = Self::path(self.short);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, serialize_items(&self.items));
    }

    pub fn visible(&self) -> bool {
        self.open || self.spring.position > 0.01 || self.spring.is_moving()
    }

    pub fn is_moving(&self) -> bool {
        self.editing
            || self.spring.is_moving()
            || self.grow.is_moving()
            || self.on_t.iter().any(|v| *v > 0.0 && *v < 1.0)
            || (self.edit_t > 0.0 && self.edit_t < 1.0)
    }

    /// Tile `kind` as drawn now, inside a grid whose corner is (`gx`, `gy`).
    fn shown_rect(&self, kind: Kind, gx: f32, gy: f32) -> Option<Rect> {
        self.shown.iter().find(|(k, _)| *k == kind).map(|(_, r)| Rect::new(gx + r.x, gy + r.y, r.w, r.h))
    }

    /// Glide the drawn tiles (and the card's height) toward `layout`.
    /// Returns true while anything still moves.
    pub fn animate_cells(&mut self, layout: &Layout, dt: f32, animate: bool) -> bool {
        let (gx, gy) = (layout.grid.x, layout.grid.y);
        let settled = !self.short as u8 as f32;
        if self.sheet && (self.grow_pull.is_some() || self.grow.is_moving() || self.grow.position != settled) {
            self.blend(layout, self.grow.position);
            return true;
        }
        self.ghosts.clear();
        self.seen.clear();
        self.shown.retain(|(k, _)| self.items.iter().any(|i| i.kind == *k));
        let k = if animate { 1.0 - (-dt * 15.0).exp() } else { 1.0 };
        let mut moving = false;
        for (i, (it, cell)) in self.items.iter().zip(layout.cells.iter()).enumerate() {
            if self.hidden(it.kind) {
                self.shown.retain(|(k, _)| *k != it.kind);
                continue;
            }
            let target = Rect::new(cell.x - gx, cell.y - gy, cell.w, cell.h);
            if let Drag::Resize { idx, sx, sy, x, y, bw, bh, moved: true } = self.drag {
                if idx == i {
                    // Held by its corner: as big as it is pulled, with some
                    // give past its smallest and largest size.
                    let px = |n: u8, one: f32| n as f32 * one + (n as f32 - 1.0) * layout.gap;
                    let sizes = it.kind.sizes();
                    let span = |f: fn(&(u8, u8)) -> u8, one: f32| (px(sizes.iter().map(f).min().unwrap_or(1), one), px(sizes.iter().map(f).max().unwrap_or(1), one));
                    let give = |v: f32, (lo, hi): (f32, f32)| {
                        let over = v - v.clamp(lo, hi);
                        v - over + over.signum() * 26.0 * (1.0 - (-over.abs() / 90.0).exp())
                    };
                    let (w, h) = (give(bw + x - sx, span(|s| s.0, layout.cell_w)), give(bh + y - sy, span(|s| s.1, layout.row_h)));
                    if let Some((_, r)) = self.shown.iter_mut().find(|(kind, _)| *kind == it.kind) {
                        *r = Rect::new(r.x + (target.x - r.x) * k, r.y + (target.y - r.y) * k, w, h);
                        moving |= (r.x - target.x).abs() + (r.y - target.y).abs() > 0.4;
                        continue;
                    }
                }
            }
            match self.shown.iter_mut().find(|(kind, _)| *kind == it.kind) {
                Some((_, r)) => {
                    let step = |a: f32, b: f32| if (b - a).abs() < 0.3 { b } else { a + (b - a) * k };
                    *r = Rect::new(step(r.x, target.x), step(r.y, target.y), step(r.w, target.w), step(r.h, target.h));
                    moving |= *r != target;
                }
                // A new tile starts where it belongs (it pops in by itself).
                None => self.shown.push((it.kind, target)),
            }
        }
        let h = layout.grid.h;
        self.grid_h = if self.grid_h <= 0.0 || (self.grid_h - h).abs() < 0.3 { h } else { self.grid_h + (h - self.grid_h) * k };
        moving |= self.grid_h != h;
        let target = if self.editing { 1.0 } else { 0.0 };
        self.edit_t = if animate { self.edit_t + (target - self.edit_t) * (1.0 - (-dt * 12.0).exp()) } else { target };
        if (self.edit_t - target).abs() < 0.004 {
            self.edit_t = target;
        }
        moving | (self.edit_t != target)
    }

    pub fn close(&mut self) {
        self.open = false;
        self.editing = false;
        self.scroll = 0.0;
        self.drag = Drag::None;
        self.pressed = None;
        self.vol_drag = None;
    }

    /// Read the network's and the headphones' names while the panel is open.
    /// `true` when something new came.
    pub fn poll_links(&mut self, now: std::time::Instant) -> bool {
        if cfg!(test) {
            return false;
        }
        if !self.open {
            self.links_at = None;
        } else if self.links.is_none() && self.links_at.is_none_or(|t| now.duration_since(t).as_secs() >= 4) {
            self.links_at = Some(now);
            let (tx, rx) = std::sync::mpsc::channel();
            let (mic, plane) = (self.present(Kind::Mic), self.present(Kind::Plane));
            std::thread::spawn(move || {
                let _ = tx.send(read_links(mic, plane));
            });
            self.links = Some(rx);
        }
        let Some(rx) = &self.links else { return false };
        match rx.try_recv() {
            Ok(l) => {
                let state = |c: &Self| (c.ssid.clone(), c.bt_on, c.bt_name.clone(), c.mic_off, c.saver, c.plane);
                let was = state(self);
                self.links = None;
                (self.ssid, self.bt_on, self.bt_name) = (l.ssid, l.bt_on, l.bt_name);
                (self.mic_off, self.plane) = (l.mic_off, l.plane);
                was != state(self)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.links = None;
                false
            }
        }
    }

    /// Not on the grid for now.
    fn hidden(&self, k: Kind) -> bool {
        match k {
            Kind::Media => self.no_media && !self.editing,
            // Its addon is off.
            Kind::Addon(n) => crate::addons::tile(n).is_none(),
            _ => false,
        }
    }

    pub fn present(&self, k: Kind) -> bool {
        self.items.iter().any(|i| i.kind == k)
    }

    /// Advance springs and on/off morphs. Returns true while animating.
    pub fn tick(&mut self, dt: f32, ctx: &Ctx, animate: bool) -> bool {
        use leafy_core::spring::{tokens, Spring};
        self.spring.set_target(if self.open { 1.0 } else { 0.0 });
        if let Some(v) = self.pull {
            self.spring.reset_to(v);
        } else if animate {
            // As the other popups (`morph`); the tall tablet sheet travels too
            // far for any bounce.
            let spring = match (self.open, self.sheet) {
                (false, _) => Spring::new(700.0, 1.0),
                (true, true) => Spring::new(tokens::SPATIAL_DEFAULT.0, 0.95),
                (true, false) => Spring::token(tokens::SPATIAL_DEFAULT),
            };
            self.spring.update(spring, dt);
        } else {
            self.spring.reset_to(if self.open { 1.0 } else { 0.0 });
        }
        let long = !self.short as u8 as f32;
        self.grow.set_target(long);
        match self.grow_pull {
            Some(v) => self.grow.reset_to(v),
            None if animate && self.sheet && self.visible() => {
                self.grow.update(Spring::new(420.0, 0.92), dt);
            }
            None => self.grow.reset_to(long),
        }
        let mut moving = self.spring.is_moving() || self.grow.is_moving();
        let flow = ctx.media.playing as u8 as f32;
        self.wave += (flow - self.wave) * (1.0 - (-dt * 9.0).exp());
        if !animate || (self.wave - flow).abs() < 0.002 {
            self.wave = flow;
        }
        self.can_seek = ctx.media.length > 0.0;
        if self.visible() {
            moving |= self.wave != flow || (animate && ctx.wavy && ctx.media.playing && !self.no_media && self.present(Kind::Media));
        }
        if self.editing && self.open {
            self.phase = (self.phase + dt * 2.4) % (std::f32::consts::TAU * 60.0);
            moving = true;
        }
        for k in all() {
            let target = if is_on(self, ctx, k) { 1.0 } else { 0.0 };
            let v = &mut self.on_t[idx(k)];
            if animate {
                let next = *v + (target - *v) * (1.0 - (-dt * 16.0).exp());
                *v = if (target - next).abs() < 0.004 { target } else { next };
            } else {
                *v = target;
            }
            if *v != target {
                moving = true;
            }
        }
        moving
    }
}

fn serialize_items(items: &[Item]) -> String {
    items
        .iter()
        .map(|i| format!("{}:{}x{}", i.kind.id(), i.w, i.h))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

pub fn parse_items(s: &str) -> Option<Vec<Item>> {
    let mut out: Vec<Item> = Vec::new();
    for line in s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (id, size) = line.split_once(':')?;
        let Some(kind) = Kind::from_id(id.trim()) else {
            // Of an addon that is off or gone.
            if id.trim().starts_with("addon/") {
                continue;
            }
            return None;
        };
        let (w, h) = size.split_once('x')?;
        let (w, h): (u8, u8) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
        if !kind.sizes().contains(&(w, h)) || out.iter().any(|i| i.kind == kind) {
            return None;
        }
        out.push(Item { kind, w, h });
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Glitter's "first free rectangle" packer. Returns (col, row) per item and
/// the number of rows used.
pub fn pack(items: &[Item]) -> (Vec<(u8, u8)>, u8) {
    let mut used = [[false; 4]; 32];
    let mut out = Vec::with_capacity(items.len());
    let mut rows = 0u8;
    for it in items {
        let w = it.w.min(4) as usize;
        let h = it.h as usize;
        let mut placed = None;
        'search: for y in 0..(32 - h) {
            for x in 0..=(4 - w) {
                if (0..w).all(|i| (0..h).all(|j| !used[y + j][x + i])) {
                    for i in 0..w {
                        for j in 0..h {
                            used[y + j][x + i] = true;
                        }
                    }
                    placed = Some((x as u8, y as u8));
                    rows = rows.max((y + h) as u8);
                    break 'search;
                }
            }
        }
        out.push(placed.unwrap_or((0, 0)));
    }
    (out, rows)
}

#[derive(Clone, Debug, PartialEq)]
pub enum CcHit {
    Tile(Kind),
    Slider(Kind, f32),
    MediaPrev,
    MediaPlay,
    MediaNext,
    /// The player's card, and the dots under its title.
    Player,
    Seek(f32),
    PlayerDot(usize),
    Settings,
    Power,
    ToggleEdit,
    /// The sheet short or long.
    ToggleShort,
    Reset,
    Add(Kind),
    Remove(usize),
    Resize(usize),
    /// Slider turned upright or back (Glitter's rotate badge).
    Rotate(usize),
    DragStart(usize, f32, f32),
    Outside,
    Chrome,
}

pub struct Layout {
    pub panel: Rect,
    pub grid: Rect,
    pub btn_settings: Rect,
    pub btn_edit: Rect,
    pub btn_power: Rect,
    pub reset: Rect,
    /// The sheet's arrow (empty in the popover).
    pub more: Rect,
    pub cells: Vec<Rect>,
    pub adds: Vec<(Kind, Rect)>,
    pub cell_w: f32,
    pub gap: f32,
    pub row_h: f32,
}

impl Layout {
    fn shift(&mut self, dx: f32, dy: f32) {
        let fixed = [&mut self.panel, &mut self.grid, &mut self.btn_settings, &mut self.btn_edit, &mut self.btn_power, &mut self.reset, &mut self.more];
        for r in fixed.into_iter().chain(self.cells.iter_mut()).chain(self.adds.iter_mut().map(|(_, r)| r)) {
            r.x += dx;
            r.y += dy;
        }
    }
}

const PILL_FONT: f32 = 12.0;
/// Room for the title over the tiles that can be added.
const ADD_HEAD: f32 = 38.0;

pub fn layout_for(screen: Rect, scale: f32, cc: &ControlCenter, text: Option<&TextEngine>) -> Layout {
    let s = scale;
    let sheet = cc.sheet;
    let w = if sheet { (screen.w - 32.0 * s).min(640.0 * s) } else { (392.0 * s).min(screen.w * 0.94) };
    let pad = if sheet { 20.0 * s } else { 16.0 * s };
    let gap = 8.0 * s;
    let row_h = if sheet { 70.0 * s } else { 66.0 * s };
    let head_h = if sheet { 58.0 * s } else { 38.0 * s };
    let grid_w = w - pad * 2.0;
    let cell_w = (grid_w - gap * 3.0) / 4.0;
    let (cells, grid_h) = cc.slots(&cc.items, cell_w, row_h, gap);
    let (px, py) = if sheet {
        (screen.x + (screen.w - w) * 0.5, screen.y + 40.0 * s)
    } else {
        (screen.right() - w - 12.0 * s, screen.y + 52.0 * s)
    };
    let gx = px + pad;
    let gy = py + pad + head_h + 12.0 * s;
    let cells = cells.into_iter().map(|r| if r.is_empty() { r } else { Rect::new(gx + r.x, gy + r.y, r.w, r.h) }).collect();

    // Small tiles under a title for everything not on the grid (edit mode
    // only), three in a row.
    let mut adds = Vec::new();
    let mut add_h = 0.0;
    if cc.editing {
        let (ph, sp) = (42.0 * s, 6.0 * s);
        let pw = (grid_w - sp * 2.0) / 3.0;
        let top = gy + grid_h + ADD_HEAD * s;
        for (i, k) in all().into_iter().filter(|k| !cc.present(*k)).enumerate() {
            adds.push((k, Rect::new(gx + (i % 3) as f32 * (pw + sp), top + (i / 3) as f32 * (ph + sp), pw, ph)));
        }
        if let Some((_, last)) = adds.last() {
            add_h = last.bottom() - gy - grid_h;
        }
    }
    // The card follows the grid as drawn, so it grows and shrinks smoothly.
    let shown_h = if cc.grid_h > 0.0 { cc.grid_h } else { grid_h };
    let panel = Rect::new(px, py, w, pad + head_h + 12.0 * s + shown_h + add_h + pad);

    let bw = 44.0 * s;
    let bh = 38.0 * s;
    let by = py + pad + (head_h - bh) * 0.5;
    let n = if sheet { 4.0 } else { 3.0 };
    let bx = px + w - pad - bw * n - 3.0 * s * (n - 1.0);
    let btn_settings = Rect::new(bx, by, bw, bh);
    let btn_edit = Rect::new(bx + bw + 3.0 * s, by, bw, bh);
    let btn_power = Rect::new(bx + (bw + 3.0 * s) * 2.0, by, bw, bh);
    let more = if sheet { Rect::new(bx + (bw + 3.0 * s) * 3.0, by, bw, bh) } else { Rect::default() };
    let rw = text.map_or(80.0 * s, |t| t.measure(leafy_core::i18n::t("Reset"), 1, PILL_FONT * s)) + 28.0 * s;
    let reset = Rect::new(bx - 8.0 * s - rw, by + (bh - 32.0 * s) * 0.5, rw, 32.0 * s);
    let mut out = Layout {
        panel,
        grid: Rect::new(gx, gy, grid_w, grid_h),
        btn_settings,
        btn_edit,
        btn_power,
        reset,
        more,
        cells,
        adds,
        cell_w,
        gap,
        row_h,
    };
    if !sheet {
        let at = crate::pop::place(crate::pop::Pop::ControlCenter, out.panel, screen, scale);
        out.shift(at.x - out.panel.x, at.y - out.panel.y);
    }
    if cc.scroll > 0.0 {
        out.shift(0.0, -cc.scroll.min(over(&out, screen, s)));
    }
    out
}

/// What does not fit above the screen's bottom.
fn over(l: &Layout, screen: Rect, scale: f32) -> f32 {
    (l.panel.bottom() - screen.bottom() + 44.0 * scale).max(0.0)
}

/// A tile that is off: a shade under the panel's own tone, as in Android 17
/// (lighter ones looked switched on). The rim makes it something to press.
fn off_fill(r: &leafy_core::color::Roles) -> Color {
    r.container_lowest.with_alpha(0.4)
}

/// The disc under its icon: a step lighter still.
fn off_disc(r: &leafy_core::color::Roles) -> Color {
    r.primary.with_alpha(0.10)
}

/// The corners a tile is drawn with (the resize handle follows them).
fn tile_radius(cc: &ControlCenter, kind: Kind, cell: Rect, s: f32) -> f32 {
    let on = (26.0 * s).min(cell.h * 0.5);
    match kind {
        Kind::Media => on,
        k if k.is_slider() => cell.w.min(cell.h) * 0.45,
        k => cell.h * 0.5 + (on - cell.h * 0.5) * cc.on_t[idx(k)],
    }
}

/// An upright slider: a cell taller than it is wide (1×2, 1×3).
pub fn is_vertical(cell: Rect) -> bool {
    cell.h > cell.w * 1.2
}

fn slider_inset(cell: Rect) -> f32 {
    cell.w.min(cell.h) * 0.09
}

/// Fraction along a slider (bottom → top when upright); the 58 px pill is
/// inset like Glitter's.
pub fn slider_value(cell: Rect, x: f32, y: f32) -> f32 {
    let inset = slider_inset(cell);
    if is_vertical(cell) {
        ((cell.bottom() - inset - y) / (cell.h - inset * 2.0).max(1.0)).clamp(0.0, 1.0)
    } else {
        ((x - cell.x - inset) / (cell.w - inset * 2.0).max(1.0)).clamp(0.0, 1.0)
    }
}

fn slider_rect(cell: Rect, scale: f32) -> Rect {
    if is_vertical(cell) {
        let w = (60.0 * scale).min(cell.w);
        return Rect::new(cell.x + (cell.w - w) * 0.5, cell.y, w, cell.h);
    }
    let h = (60.0 * scale).min(cell.h);
    Rect::new(cell.x, cell.y + (cell.h - h) * 0.5, cell.w, h)
}

/// The player's look for its size: a narrow (2-wide) card packs tighter,
/// a tall (3-high) one gets bigger type, times and buttons.
fn media_metrics(cell: Rect, scale: f32) -> (bool, bool) {
    let narrow = cell.w < 250.0 * scale;
    let tall = cell.h > 180.0 * scale;
    (narrow, tall)
}

/// One tile high: a line of its own, text and buttons side by side.
fn media_short(cell: Rect, scale: f32) -> bool {
    cell.h < 90.0 * scale
}

fn media_buttons(cell: Rect, scale: f32) -> [Rect; 3] {
    let (narrow, tall) = media_metrics(cell, scale);
    if media_short(cell, scale) {
        let (d, wide, gap) = (38.0 * scale, 52.0 * scale, 6.0 * scale);
        let y = cell.y + (cell.h - d) * 0.5;
        let right = cell.right() - 14.0 * scale;
        // Two tiles wide there is room for play alone.
        if narrow {
            return [Rect::default(), Rect::new(right - wide + 2.0 * scale, y, wide, d), Rect::default()];
        }
        return [
            Rect::new(right - d * 2.0 - wide - gap * 2.0, y, d, d),
            Rect::new(right - d - gap - wide, y, wide, d),
            Rect::new(right - d, y, d, d),
        ];
    }
    let (d, wide, gap) = match (narrow, tall) {
        (true, false) => (38.0, 54.0, 7.0),
        (true, true) => (44.0, 62.0, 8.0),
        (false, true) => (54.0, 86.0, 12.0),
        (false, false) => (44.0, 68.0, 10.0),
    };
    let (d, wide, gap) = (d * scale, wide * scale, gap * scale);
    let total = d * 2.0 + wide + gap * 2.0;
    let cy = cell.bottom() - (if tall { 18.0 } else { 14.0 }) * scale - d;
    let x0 = cell.x + (cell.w - total) * 0.5;
    [
        Rect::new(x0, cy, d, d),
        Rect::new(x0 + d + gap, cy, wide, d),
        Rect::new(x0 + d + gap + wide + gap, cy, d, d),
    ]
}

/// Where the song's progress is (the wave needs some height).
fn media_bar(cell: Rect, scale: f32) -> Rect {
    let (narrow, tall) = media_metrics(cell, scale);
    if media_short(cell, scale) {
        return Rect::default();
    }
    let pad = if narrow { 14.0 } else { 18.0 } * scale;
    let y = cell.y + if tall { 84.0 } else { 61.0 } * scale;
    Rect::new(cell.x + pad, y, cell.w - pad * 2.0, 12.0 * scale)
}

pub fn media_seek(cell: Rect, scale: f32, x: f32) -> f32 {
    let b = media_bar(cell, scale);
    ((x - b.x) / b.w.max(1.0)).clamp(0.0, 1.0)
}

/// A dot for every player, top right; the one shown is a pill.
fn player_dot(cell: Rect, scale: f32, i: usize, (n, at): (usize, usize)) -> Rect {
    let (d, long, gap) = (7.0 * scale, 18.0 * scale, 7.0 * scale);
    let total = (n - 1) as f32 * (d + gap) + long;
    let x = cell.right() - 18.0 * scale - total + i as f32 * (d + gap) + if i > at { long - d } else { 0.0 };
    Rect::new(x, cell.y + 14.0 * scale, if i == at { long } else { d }, d)
}

/// Edit-mode badges on a tile's corners: remove (top left), rotate a
/// slider (top right) and resize (bottom right), one size and look.
const BADGE: f32 = 26.0;

fn remove_badge(cell: Rect, scale: f32) -> Rect {
    let d = BADGE * scale;
    Rect::new(cell.x - 7.0 * scale, cell.y - 7.0 * scale, d, d)
}

fn rotate_badge(cell: Rect, scale: f32) -> Rect {
    let d = BADGE * scale;
    Rect::new(cell.right() - d + 7.0 * scale, cell.y - 7.0 * scale, d, d)
}

fn resize_handle(cell: Rect, scale: f32) -> Rect {
    let d = BADGE * scale;
    Rect::new(cell.right() - d + 7.0 * scale, cell.bottom() - d + 7.0 * scale, d, d)
}

/// A badge's touch area: a little bigger than it looks.
fn grow(r: Rect, by: f32) -> Rect {
    Rect::new(r.x - by, r.y - by, r.w + by * 2.0, r.h + by * 2.0)
}

pub fn hit(cc: &ControlCenter, l: &Layout, scale: f32, x: f32, y: f32) -> CcHit {
    if !l.panel.contains(x, y) {
        return CcHit::Outside;
    }
    if l.btn_settings.contains(x, y) {
        return CcHit::Settings;
    }
    if l.btn_edit.contains(x, y) {
        return CcHit::ToggleEdit;
    }
    if l.more.contains(x, y) {
        return CcHit::ToggleShort;
    }
    if l.btn_power.contains(x, y) {
        return CcHit::Power;
    }
    if cc.editing {
        if l.reset.contains(x, y) {
            return CcHit::Reset;
        }
        for (k, r) in &l.adds {
            if r.contains(x, y) {
                return CcHit::Add(*k);
            }
        }
        let touch = 5.0 * scale;
        for (i, (it, cell)) in cc.items.iter().zip(l.cells.iter()).enumerate() {
            if grow(remove_badge(*cell, scale), touch).contains(x, y) {
                return CcHit::Remove(i);
            }
            if it.kind.is_slider() && grow(rotate_badge(*cell, scale), touch).contains(x, y) {
                return CcHit::Rotate(i);
            }
            if it.kind.sizes().len() > 1 && grow(resize_handle(*cell, scale), touch).contains(x, y) {
                return CcHit::Resize(i);
            }
        }
        for (i, cell) in l.cells.iter().enumerate() {
            if cell.contains(x, y) {
                return CcHit::DragStart(i, x - cell.x, y - cell.y);
            }
        }
        return CcHit::Chrome;
    }
    for (it, cell) in cc.items.iter().zip(l.cells.iter()) {
        if !cell.contains(x, y) {
            continue;
        }
        return match it.kind {
            Kind::Bright | Kind::Vol => CcHit::Slider(it.kind, slider_value(*cell, x, y)),
            Kind::Media => {
                let b = media_buttons(*cell, scale);
                if b[0].contains(x, y) {
                    CcHit::MediaPrev
                } else if b[1].contains(x, y) {
                    CcHit::MediaPlay
                } else if b[2].contains(x, y) {
                    CcHit::MediaNext
                } else if cc.can_seek && !media_short(*cell, scale) && grow(media_bar(*cell, scale), 7.0 * scale).contains(x, y) {
                    CcHit::Seek(media_seek(*cell, scale, x))
                } else if let Some(i) = (0..cc.players.0).find(|i| cc.players.0 > 1 && !media_short(*cell, scale) && grow(player_dot(*cell, scale, *i, cc.players), 7.0 * scale).contains(x, y)) {
                    CcHit::PlayerDot(i)
                } else {
                    CcHit::Player
                }
            }
            k => CcHit::Tile(k),
        };
    }
    CcHit::Chrome
}

/// Index of the grid cell under (x, y), for drop targets.
pub fn cell_at(l: &Layout, x: f32, y: f32) -> Option<usize> {
    l.cells.iter().position(|c| c.contains(x, y))
}

pub fn value_label(config: &Config, kind: Kind, online: bool, cc: &ControlCenter) -> String {
    let value = value_label_en(config, kind, online, cc);
    leafy_core::i18n::t(&value).to_string()
}

fn value_label_en(config: &Config, kind: Kind, online: bool, cc: &ControlCenter) -> String {
    match kind {
        // As Android: the name of what it is joined to, never on or off.
        Kind::Wifi => if online { cc.ssid.clone() } else { String::new() },
        Kind::Bt => if cc.bt_on { cc.bt_name.clone() } else { String::new() },
        Kind::Timer => cc.timer.as_ref().map_or(String::new(), |t| t.0.clone()),
        Kind::Pomo => cc.pomo.as_ref().map_or(String::new(), |t| t.0.clone()),
        Kind::Alarm => cc.alarm.clone(),
        Kind::Theme => match config.theme.mode {
            ModeSetting::Dark => "Dark".into(),
            ModeSetting::Light => "Light".into(),
            ModeSetting::Auto => "Auto".into(),
        },
        Kind::Layout => config.window_mode.name().to_string(),
        _ => String::new(),
    }
}

fn is_on(cc: &ControlCenter, ctx: &Ctx, kind: Kind) -> bool {
    let c = ctx.config;
    match kind {
        Kind::Wifi => ctx.online,
        Kind::Bt => cc.bt_on,
        Kind::Mute => cc.muted || ctx.volume <= 0.001,
        Kind::Theme => c.theme.mode == ModeSetting::Dark,
        Kind::Anim => c.theme.animations,
        Kind::Floating => c.bars.first().map_or(false, |b| b.floating),
        Kind::Autohide => c.bars.first().map_or(false, |b| b.autohide),
        Kind::Rotate => c.output.auto_rotate,
        Kind::Tablet => c.theme.tablet_mode,
        Kind::Night => c.output.night_light,
        Kind::Dnd => c.theme.dnd,
        Kind::Awake => c.output.awake,
        Kind::Timer => cc.timer.as_ref().is_some_and(|t| t.1),
        Kind::Ultra => c.ultra.is_some(),
        Kind::Pomo => cc.pomo.as_ref().is_some_and(|t| t.1),
        Kind::Alarm => !cc.alarm.is_empty(),
        Kind::Mic => cc.mic_off,
        Kind::Saver => cc.saver,
        Kind::Plane => cc.plane,
        Kind::Osk => cc.osk,
        Kind::Zoom => c.access.zoom > 1.0,
        Kind::Invert => c.access.filter == "invert",
        Kind::Addon(n) => crate::addons::tile_on(n),
        _ => false,
    }
}

/// Settings row a tile flips, when it is a plain config toggle.
pub fn row_kind(kind: Kind) -> Option<RowKind> {
    Some(match kind {
        Kind::Theme => RowKind::ThemeMode,
        Kind::Anim => RowKind::Animations,
        Kind::Floating => RowKind::BarFloating,
        Kind::Autohide => RowKind::BarAutohide,
        Kind::Layout => RowKind::WindowMode,
        Kind::Rotate => RowKind::AutoRotate,
        Kind::Tablet => RowKind::TabletMode,
        Kind::Night => RowKind::NightLight,
        Kind::Dnd => RowKind::Dnd,
        Kind::Awake => RowKind::Awake,
        Kind::Ultra => RowKind::Ultra,
        _ => return None,
    })
}

/// A tile's icon. The tablet is drawn (a landscape slate, bezel and
/// camera dot) since neither icon font has one.
#[allow(clippy::too_many_arguments)]
fn tile_icon(scene: &mut Scene, text: &mut TextEngine, area: Rect, k: Kind, on: bool, volume: f32, weight: IconWeight, color: Color) {
    if k == Kind::Rotate {
        iconfont::draw_android(scene, text, area, if on { '\u{e003}' } else { '\u{e004}' }, color);
        return;
    }
    if k == Kind::Saver {
        iconfont::draw_android(scene, text, area, '\u{e005}', color);
        return;
    }
    if k != Kind::Tablet {
        iconfont::draw(scene, text, area, k.glyph(on, volume), weight, color);
        return;
    }
    let u = area.w / 24.0;
    let body = Rect::new(area.x + 2.0 * u, area.y + 5.0 * u, 20.0 * u, 14.0 * u);
    let t = 2.0 * u;
    let hole = Rect::new(body.x + t, body.y + t, body.w - 2.0 * t, body.h - 2.0 * t);
    scene.push_ring_corners(body, Corners::uniform(3.0 * u), hole, Corners::uniform(1.2 * u), color);
    if on {
        // On: the screen lit, a hair inside the bezel.
        let lit = Rect::new(hole.x + 1.2 * u, hole.y + 1.2 * u, hole.w - 2.4 * u, hole.h - 2.4 * u);
        scene.push_solid(lit, 0.6 * u, color.with_alpha(color.a as f32 / 255.0 * 0.5));
    }
}

/// The tablet sheet's slide (down from above the screen, no
/// bounce) and its fade.
pub fn sheet_motion(cc: &ControlCenter, screen: Rect, scale: f32, panel: Rect) -> (f32, f32) {
    let p = cc.spring.position.clamp(0.0, 1.1);
    let travel = panel.bottom() - screen.y + 30.0 * scale;
    (-(1.0 - p) * travel, (p * 3.0).clamp(0.0, 1.0))
}

/// How far a finger pulls the sheet from closed to open.
pub fn sheet_travel(screen: Rect, scale: f32, cc: &ControlCenter) -> f32 {
    let panel = layout_for(screen, scale, cc, None).panel;
    (panel.bottom() - screen.y).max(1.0)
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    cc: &ControlCenter,
    ctx: &Ctx,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !cc.visible() {
        return;
    }
    let s = scale;
    let p = cc.spring.position;
    let l0 = layout_for(screen, s, cc, Some(text));
    // Growing out of the bar: `morph::emerge` moves and fades it instead.
    // The tablet sheet slides down from under the status bar.
    let (dy, fade) = if cc.sheet {
        sheet_motion(cc, screen, s, l0.panel)
    } else if cc.emerge_from.is_some() {
        (0.0, 1.0)
    } else {
        ((1.0 - p.min(1.0)) * -14.0 * s, ease_out_cubic(p))
    };
    let shift = |r: Rect| Rect::new(r.x, r.y + dy, r.w, r.h);
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * fade);
    let r = &theme.roles;
    let icon_w: IconWeight = ctx.config.theme.icon_weight;

    let panel = shift(l0.panel);
    let corner = (32.0 * s).min(panel.h * 0.5);
    // The sheet sits on the shell's full-screen backdrop: no card of its own.
    if !cc.sheet {
        scene.push_shadow_off(panel, 10.0 * s, corner, Color::BLACK.with_alpha(0.30 * fade), 24.0 * s);
        scene.push_glass(panel, corner, crate::panel_glass(theme, r.container, 0.96 * fade));
    }

    // ---- header buttons: segmented round buttons like Glitter's RoundBtn ----
    let big = 19.0 * s;
    let small = 6.0 * s;
    let seg = |_rect: Rect, first: bool, last: bool| Corners {
        tl: if first { big } else { small },
        bl: if first { big } else { small },
        tr: if last { big } else { small },
        br: if last { big } else { small },
    };
    let btn_bg = a(r.container_low.with_alpha(0.7));
    let ib = |scene: &mut Scene, text: &mut TextEngine, rect: Rect, ch: char, col: Color| {
        let d = 22.0 * s;
        let area = Rect::new(rect.x + (rect.w - d) * 0.5, rect.y + (rect.h - d) * 0.5, d, d);
        iconfont::draw(scene, text, area, ch, icon_w, col);
    };
    if cc.editing {
        let reset = shift(l0.reset);
        crate::pane(scene, theme, reset, leafy_render::Corners::uniform(reset.h * 0.5), btn_bg);
        quads.clear();
        let tw = text.measure(leafy_core::i18n::t("Reset"), 1, PILL_FONT * s);
        text.layout(leafy_core::i18n::t("Reset"), 1, PILL_FONT * s, reset.x + (reset.w - tw) * 0.5, reset.y + reset.h * 0.5 + 4.5 * s, a(r.on_surface), quads);
        scene.push_text(quads, Some(reset));
    }
    if let (true, Some((time, date))) = (cc.sheet, ctx.clock) {
        // Android's shade header: a big clock, the date beside it.
        let head = shift(Rect::new(panel.x, l0.btn_settings.y, panel.w, l0.btn_settings.h));
        let tpx = 30.0 * s;
        let x0 = panel.x + 24.0 * s;
        let base = head.y + head.h * 0.5 + tpx * 0.36;
        quads.clear();
        text.layout(time, crate::fonts::MEDIUM, tpx, x0, base, a(r.on_surface), quads);
        let tw = text.measure(time, crate::fonts::MEDIUM, tpx);
        text.layout(date, crate::fonts::MEDIUM, 14.0 * s, x0 + tw + 12.0 * s, base, a(r.on_surface_variant), quads);
        scene.push_text(quads, Some(panel));
    }
    let bs = shift(l0.btn_settings);
    let be = shift(l0.btn_edit);
    let bp = shift(l0.btn_power);
    scene.push_solid_corners(bs, seg(bs, true, false), btn_bg);
    crate::rim(scene, theme, bs, seg(bs, true, false), fade);
    ib(scene, text, bs, glyph::GEAR, a(r.on_surface));
    let edit_bg = if cc.editing { a(r.primary) } else { btn_bg };
    scene.push_solid_corners(be, seg(be, false, false), edit_bg);
    crate::rim(scene, theme, be, seg(be, false, false), fade);
    ib(scene, text, be, if cc.editing { glyph::CHECK } else { glyph::PENCIL }, a(if cc.editing { r.on_primary } else { r.on_surface }));
    let ends = !cc.sheet;
    scene.push_solid_corners(bp, seg(bp, false, ends), btn_bg);
    crate::rim(scene, theme, bp, seg(bp, false, ends), fade);
    ib(scene, text, bp, glyph::POWER, a(r.on_surface));
    if cc.sheet {
        let m = shift(l0.more);
        scene.push_solid_corners(m, seg(m, false, true), btn_bg);
        crate::rim(scene, theme, m, seg(m, false, true), fade);
        ib(scene, text, m, if cc.short { glyph::CARET_DOWN } else { leafy_apps::icon::CARET_UP }, a(r.on_surface));
    }

    // ---- grid ----
    let carried = match cc.drag {
        Drag::Tile { from, moved: true, .. } => Some(from),
        _ => None,
    };
    let resizing = match cc.drag {
        Drag::Resize { idx, moved: true, .. } => Some(idx),
        _ => None,
    };
    let et = cc.edit_t;
    if let Some(slot) = resizing.and_then(|i| l0.cells.get(i)) {
        // Where the tile being pulled will land, and how big it will be.
        let slot = shift(*slot);
        let rad = (26.0 * s).min(slot.h * 0.5);
        let w = 2.0 * s;
        scene.push_solid(slot, rad, a(r.primary.with_alpha(0.16)));
        let hole = Rect::new(slot.x + w, slot.y + w, slot.w - w * 2.0, slot.h - w * 2.0);
        scene.push_ring_corners(slot, Corners::uniform(rad), hole, Corners::uniform((rad - w).max(0.0)), a(r.primary.with_alpha(0.75)));
    }
    // The held one last, over its neighbours.
    let mut order: Vec<usize> = (0..cc.items.len().min(l0.cells.len())).collect();
    if let Some(i) = resizing {
        order.retain(|n| *n != i);
        order.push(i);
    }
    let seen = |k: Kind| cc.seen.iter().find(|(o, _)| *o == k).map_or(1.0, |(_, a)| *a);
    for it in &cc.ghosts {
        if let (Some(cell), k @ 0.004..) = (cc.shown_rect(it.kind, l0.grid.x, l0.grid.y), seen(it.kind)) {
            paint_cell(cc, ctx, theme, text, quads, scene, *it, shift(cell), s, icon_w, fade * k);
        }
    }
    for i in order {
        let (it, cell0) = (&cc.items[i], &l0.cells[i]);
        if cc.hidden(it.kind) {
            continue;
        }
        // Drawn where it is gliding to its slot (moved, resized, reflowed).
        let mut cell = shift(cc.shown_rect(it.kind, l0.grid.x, l0.grid.y).unwrap_or(*cell0));
        if cc.pressed == Some(it.kind) && !cc.editing {
            let k = 0.03;
            cell = Rect::new(cell.x + cell.w * k * 0.5, cell.y + cell.h * k * 0.5, cell.w * (1.0 - k), cell.h * (1.0 - k));
        }
        if et > 0.0 && carried != Some(i) && resizing != Some(i) {
            // Edit mode: tiles shrink a hair so the badges have room, and
            // float on their own phase (an iOS jiggle, slowed to a sway).
            let ph = cc.phase + i as f32 * 1.7;
            let k = 1.0 - 0.03 * et;
            cell = Rect::new(
                cell.x + (ph * 0.7).sin() * 0.9 * s * et + cell.w * (1.0 - k) * 0.5,
                cell.y + ph.sin() * 1.6 * s * et + cell.h * (1.0 - k) * 0.5,
                cell.w * k,
                cell.h * k,
            );
        }
        let dim = if carried == Some(i) { 0.25 } else { seen(it.kind) };
        if dim <= 0.004 {
            continue;
        }
        if resizing == Some(i) {
            scene.push_shadow_off(cell, 5.0 * s, (26.0 * s).min(cell.h * 0.5), Color::BLACK.with_alpha(0.28 * fade), 14.0 * s);
        }
        // A different size in the other panel: the wide look fades over the
        // small one.
        let twin = cc.other.iter().find(|o| !cc.seen.is_empty() && o.kind == it.kind && (o.w >= 2) != (it.w >= 2) && !it.kind.is_slider() && it.kind != Kind::Media);
        if let Some(o) = twin {
            let g = cc.grow.position.clamp(0.0, 1.0);
            let own = if cc.short { 1.0 - g } else { g };
            let (thin, wide, k) = if it.w >= 2 { (*o, *it, own) } else { (*it, *o, 1.0 - own) };
            paint_cell(cc, ctx, theme, text, quads, scene, thin, cell, s, icon_w, fade * (1.0 - k));
            paint_cell(cc, ctx, theme, text, quads, scene, wide, cell, s, icon_w, fade * k);
            continue;
        }
        paint_cell(cc, ctx, theme, text, quads, scene, *it, cell, s, icon_w, fade * dim);
        // While one is held the others put their marks away.
        if et > 0.01 && carried != Some(i) && (resizing.is_none() || resizing == Some(i)) {
            paint_edit_marks(theme, text, scene, *it, cell, tile_radius(cc, it.kind, cell, s), s, icon_w, fade, et, resizing == Some(i));
        }
    }
    // Carried tile follows the pointer above everything else.
    if let Drag::Tile { from, x, y, ox, oy, moved: true } = cc.drag {
        if let (Some(it), Some(c)) = (cc.items.get(from), l0.cells.get(from)) {
            let cell = Rect::new(x - ox, y - oy + dy, c.w, c.h);
            scene.push_shadow_off(cell, 6.0 * s, 26.0 * s, Color::BLACK.with_alpha(0.3 * fade), 14.0 * s);
            paint_cell(cc, ctx, theme, text, quads, scene, *it, cell, s, icon_w, fade * 0.96);
        }
    }

    // ---- what can be added ----
    if let Some((_, first)) = l0.adds.first() {
        let first = shift(*first);
        quads.clear();
        text.layout(leafy_core::i18n::t("Add tiles"), 1, 13.0 * s, first.x + 4.0 * s, first.y - 11.0 * s, a(r.on_surface_variant), quads);
        scene.push_text(quads, Some(panel));
    }
    for (k, rect0) in &l0.adds {
        let rect = shift(*rect0);
        scene.push_solid(rect, rect.h * 0.5, a(off_fill(r)));
        crate::rim(scene, theme, rect, Corners::uniform(rect.h * 0.5), fade);
        let d = rect.h - 12.0 * s;
        let disc = Rect::new(rect.x + 6.0 * s, rect.y + 6.0 * s, d, d);
        scene.push_solid(disc, d * 0.5, a(off_disc(r)));
        let g = 17.0 * s;
        iconfont::draw(scene, text, Rect::new(disc.x + (d - g) * 0.5, disc.y + (d - g) * 0.5, g, g), k.glyph(false, 0.6), icon_w, a(r.on_surface));
        let x = disc.right() + 8.0 * s;
        let label = clip_text(text, k.label(), 1, PILL_FONT * s, rect.right() - x - 8.0 * s);
        quads.clear();
        text.layout(&label, 1, PILL_FONT * s, x, rect.y + rect.h * 0.5 + 4.3 * s, a(r.on_surface), quads);
        scene.push_text(quads, Some(rect));
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_cell(
    cc: &ControlCenter,
    ctx: &Ctx,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    it: Item,
    cell: Rect,
    s: f32,
    icon_w: IconWeight,
    alpha: f32,
) {
    let r = &theme.roles;
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * alpha);
    let off_bg = off_fill(r);
    match it.kind {
        Kind::Bright | Kind::Vol if is_vertical(cell) => {
            let track = slider_rect(cell, s);
            let v = match it.kind {
                Kind::Bright => crate::display::brightness(),
                _ => cc.vol_drag.unwrap_or(ctx.volume),
            }
            .clamp(0.0, 1.0);
            let full = track.w * 0.5;
            let gap = 6.0 * s;
            let inset = slider_inset(cell);
            let hy = track.bottom() - inset - v * (track.h - inset * 2.0);
            // Active part from the bottom up to the handle.
            let act_h = track.bottom() - (hy + gap);
            if act_h > 2.0 * s {
                scene.push_solid_corners(Rect::new(track.x, hy + gap, track.w, act_h), Corners::uniform(track.w * 0.3), a(r.primary));
                crate::rim(scene, theme, Rect::new(track.x, hy + gap, track.w, act_h), Corners::uniform(track.w * 0.3), alpha);
            }
            let rest_h = (hy - gap) - track.y;
            if rest_h > 2.0 * s {
                scene.push_solid_corners(Rect::new(track.x, track.y, track.w, rest_h), Corners::uniform(full), a(off_fill(r)));
                crate::rim(scene, theme, Rect::new(track.x, track.y, track.w, rest_h), Corners::uniform(full), alpha);
                if rest_h > 28.0 * s {
                    let dot = 5.0 * s;
                    scene.push_solid(Rect::new(track.x + (track.w - dot) * 0.5, track.y + 14.0 * s, dot, dot), dot * 0.5, a(r.primary));
                }
            }
            let hh = 5.0 * s;
            scene.push_solid(Rect::new(track.x - 4.0 * s, hy - hh * 0.5, track.w + 8.0 * s, hh), hh * 0.5, a(r.primary));
            let col = if act_h > 46.0 * s { r.on_primary } else { r.on_secondary_container };
            let d = 24.0 * s;
            let area = Rect::new(track.x + (track.w - d) * 0.5, track.bottom() - 17.0 * s - d, d, d);
            iconfont::draw(scene, text, area, it.kind.glyph(false, v), icon_w, a(col));
        }
        Kind::Bright | Kind::Vol => {
            // Material 3 Expressive slider: tall pill split in two by a thin
            // handle with a gap on both sides; the inner ends are nearly
            // square (4 px) and the outer ends fully round.
            let track = slider_rect(cell, s);
            let v = match it.kind {
                Kind::Bright => crate::display::brightness(),
                _ => cc.vol_drag.unwrap_or(ctx.volume),
            }
            .clamp(0.0, 1.0);
            let full = track.h * 0.5;
            let inner = full; // inner ends as round as the outer ones
            let gap = 6.0 * s;
            let inset = cell.h * 0.09;
            let hx = track.x + inset + v * (track.w - inset * 2.0);
            let ax = hx - gap;
            let bx = hx + gap;
            let act_w = ax - track.x;
            if act_w > 2.0 * s {
                let c = Corners::uniform(track.h * 0.3);
                scene.push_solid_corners(Rect::new(track.x, track.y, act_w, track.h), c, a(r.primary));
                crate::rim(scene, theme, Rect::new(track.x, track.y, act_w, track.h), c, alpha);
            }
            let rest_w = track.right() - bx;
            if rest_w > 2.0 * s {
                let c = Corners { tl: inner, bl: inner, tr: full, br: full };
                scene.push_solid_corners(Rect::new(bx, track.y, rest_w, track.h), c, a(off_fill(r)));
                crate::rim(scene, theme, Rect::new(bx, track.y, rest_w, track.h), c, alpha);
                if rest_w > 28.0 * s {
                    let dot = 5.0 * s;
                    scene.push_solid(Rect::new(track.right() - 16.0 * s, track.y + (track.h - dot) * 0.5, dot, dot), dot * 0.5, a(r.primary));
                }
            }
            let hw = 5.0 * s;
            let hh = track.h + 8.0 * s;
            scene.push_solid(Rect::new(hx - hw * 0.5, track.y - 4.0 * s, hw, hh), hw * 0.5, a(r.primary));
            let on_active = act_w > 46.0 * s;
            let col = if on_active { r.on_primary } else { r.on_secondary_container };
            let d = 24.0 * s;
            let area = Rect::new(track.x + 17.0 * s, track.y + (track.h - d) * 0.5, d, d);
            iconfont::draw(scene, text, area, it.kind.glyph(false, v), icon_w, a(col));
        }
        Kind::Media => paint_media(cc, ctx, theme, text, quads, scene, cell, s, icon_w, alpha),
        k => {
            let t = cc.on_t[idx(k)];
            let radius_off = cell.h * 0.5;
            let radius_on = (26.0 * s).min(cell.h * 0.5);
            let rad = radius_off + (radius_on - radius_off) * t;
            // A wide tile keeps its veil when on; what lights up is the plate
            // under its icon (Android 17).
            let wide = it.w >= 2;
            let bg = if wide { off_bg } else { off_bg.mix(r.primary, t) };
            scene.push_solid(cell, rad, a(bg));
            crate::rim(scene, theme, cell, Corners::uniform(rad), alpha);
            let on = is_on(cc, ctx, k);
            let fg = r.on_surface.mix(r.on_primary, t);
            if it.w >= 2 {
                // Nearly as tall as the tile, its corners inside the tile's.
                let inset = 7.0 * s;
                let d = cell.h - 2.0 * inset;
                let disc = Rect::new(cell.x + inset, cell.y + inset, d, d);
                let plate = d * 0.5 + (d * 0.3 - d * 0.5) * t;
                scene.push_solid(disc, plate, a(off_disc(r).mix(r.primary, t)));
                crate::rim(scene, theme, disc, Corners::uniform(plate), alpha);
                let ia = 24.0 * s;
                let area = Rect::new(disc.x + (d - ia) * 0.5, disc.y + (d - ia) * 0.5, ia, ia);
                tile_icon(scene, text, area, k, on, ctx.volume, icon_w, a(fg));
                let sub = value_label(ctx.config, k, ctx.online, cc);
                let tx = disc.right() + 12.0 * s;
                let max_w = cell.right() - tx - 10.0 * s;
                quads.clear();
                let (ly, sy) = if sub.is_empty() { (cell.y + cell.h * 0.5 + 5.0 * s, 0.0) } else { (cell.y + cell.h * 0.5 - 2.0 * s, cell.y + cell.h * 0.5 + 15.0 * s) };
                let whole = text.measure(k.label(), 1, 14.0 * s) <= max_w;
                if sub.is_empty() && !whole {
                    // A long name alone takes both lines.
                    let lines = crate::desk::two_lines(text, k.label(), 13.0 * s, max_w);
                    let top = if lines.len() > 1 { cell.y + cell.h * 0.5 - 3.5 * s } else { ly };
                    for (i, line) in lines.iter().enumerate() {
                        text.layout(line, 1, 13.0 * s, tx, top + i as f32 * 16.0 * s, a(r.on_surface), quads);
                    }
                } else {
                    let label = clip_text(text, k.label(), 1, 14.0 * s, max_w);
                    text.layout(&label, 1, 14.0 * s, tx, ly, a(r.on_surface), quads);
                }
                if !sub.is_empty() {
                    let sub = clip_text(text, &sub, 0, 12.0 * s, max_w);
                    text.layout(&sub, 0, 12.0 * s, tx, sy, a(r.on_surface_variant), quads);
                }
                scene.push_text(quads, Some(cell));
            } else {
                let ia = 26.0 * s;
                let area = Rect::new(cell.x + (cell.w - ia) * 0.5, cell.y + (cell.h - ia) * 0.5, ia, ia);
                tile_icon(scene, text, area, k, on, ctx.volume, icon_w, a(fg));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_media(
    cc: &ControlCenter,
    ctx: &Ctx,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    cell: Rect,
    s: f32,
    icon_w: IconWeight,
    alpha: f32,
) {
    let r = &theme.roles;
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * alpha);
    scene.push_solid(cell, (26.0 * s).min(cell.h * 0.5), a(off_fill(r)));
    crate::rim(scene, theme, cell, Corners::uniform((26.0 * s).min(cell.h * 0.5)), alpha);
    let (narrow, tall) = media_metrics(cell, s);
    let b = media_buttons(cell, s);
    let m = ctx.media;
    let empty = m.is_empty();
    let dim = if empty { 0.45 } else { 1.0 };
    let pad = if narrow { 14.0 * s } else { 18.0 * s };
    let inner_w = cell.w - pad * 2.0;
    quads.clear();
    let short = media_short(cell, s);
    if short {
        let left = b.iter().filter(|b| !b.is_empty()).map(|b| b.x).fold(cell.right(), f32::min);
        let x = cell.x + 18.0 * s;
        let room = left - 10.0 * s - x;
        let mid = cell.y + cell.h * 0.5;
        let (title, artist) = if empty { (leafy_core::i18n::t("Nothing playing"), "") } else { (m.title.as_str(), m.artist.as_str()) };
        let two = !artist.is_empty();
        let line = clip_text(text, title, 1, 14.0 * s, room);
        text.layout(&line, 1, 14.0 * s, x, mid + if two { -3.0 } else { 5.0 } * s, a(if empty { r.on_surface_variant } else { r.on_surface }), quads);
        if two {
            let line = clip_text(text, artist, 0, 12.0 * s, room);
            text.layout(&line, 0, 12.0 * s, x, mid + 14.0 * s, a(r.on_surface_variant), quads);
        }
        scene.push_text(quads, Some(cell));
    } else if empty {
        // Centred hint in the room above the buttons.
        let room = b[0].y - cell.y;
        let d = if tall { 56.0 * s } else { 40.0 * s };
        let block = d + 26.0 * s;
        let top = cell.y + ((room - block) * 0.5).max(10.0 * s);
        let disc = Rect::new(cell.x + (cell.w - d) * 0.5, top, d, d);
        scene.push_solid(disc, d * 0.5, a(r.tertiary_container));
        let ia = d * 0.55;
        iconfont::draw(scene, text, Rect::new(disc.x + (d - ia) * 0.5, disc.y + (d - ia) * 0.5, ia, ia), glyph::MUSIC_NOTES, icon_w, a(r.on_tertiary_container));
        let msg = leafy_core::i18n::t("Nothing playing");
        let w = text.measure(msg, 0, 12.0 * s);
        text.layout(msg, 0, 12.0 * s, cell.x + (cell.w - w) * 0.5, disc.bottom() + 18.0 * s, a(r.on_surface_variant), quads);
        scene.push_text(quads, Some(cell));
    } else {
        let (tp, ap) = if tall { (19.0 * s, 13.5 * s) } else { (15.0 * s, 12.0 * s) };
        let title_y = cell.y + if tall { 40.0 * s } else { 28.0 * s };
        let artist_y = title_y + if tall { 23.0 * s } else { 19.0 * s };
        // A narrow tall card centres its text, like a lock-screen player.
        let centred = narrow && tall;
        let place = |text: &TextEngine, line: &str, font: u8, px: f32| -> (String, f32) {
            // Room for the dots beside the title.
            let dots = if cc.players.0 > 1 && font == 1 { cc.players.0 as f32 * 14.0 * s + 14.0 * s } else { 0.0 };
            let fitted = clip_text(text, line, font, px, inner_w - dots);
            let x = if centred { cell.x + (cell.w - text.measure(&fitted, font, px)) * 0.5 } else { cell.x + pad };
            (fitted, x)
        };
        let (title, tx) = place(text, &m.title, 1, tp);
        text.layout(&title, 1, tp, tx, title_y, a(r.on_surface), quads);
        if !m.artist.is_empty() {
            let (artist, ax) = place(text, &m.artist, 0, ap);
            text.layout(&artist, 0, ap, ax, artist_y, a(r.on_surface_variant), quads);
        }
        scene.push_text(quads, Some(cell));
        let bar = media_bar(cell, s);
        if bar.bottom() < b[0].y + 2.0 * s {
            let held = match cc.drag {
                Drag::Seek(v) => Some(v),
                _ => None,
            };
            let start = scene.cmds.len();
            crate::music::paint_wave(scene, bar, held.unwrap_or(m.progress), ctx.time, theme, s * 0.8, if ctx.wavy { cc.wave } else { 0.0 }, held.is_some());
            if alpha < 0.999 {
                scene.fade_from(start, alpha);
            }
            // Tall cards: elapsed and total time under the bar.
            if tall && m.length > 0.0 {
                let fmt = |t: f64| {
                    let t = t.max(0.0) as u64;
                    format!("{}:{:02}", t / 60, t % 60)
                };
                quads.clear();
                let (p0, p1) = (fmt(m.position), fmt(m.length));
                let ty = bar.bottom() + 14.0 * s;
                text.layout(&p0, 0, 11.0 * s, bar.x, ty, a(r.on_surface_variant), quads);
                let w1 = text.measure(&p1, 0, 11.0 * s);
                text.layout(&p1, 0, 11.0 * s, bar.right() - w1, ty, a(r.on_surface_variant), quads);
                scene.push_text(quads, Some(cell));
            }
        }
    }
    if cc.players.0 > 1 && !short {
        for i in 0..cc.players.0 {
            let d = player_dot(cell, s, i, cc.players);
            scene.push_solid(d, d.h * 0.5, a(if i == cc.players.1 { r.primary } else { r.on_surface.with_alpha(0.3) }));
        }
    }
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * alpha * dim);
    let ia = (b[1].h * 0.5).round();
    let push = ctx.press.push();
    let b = ctx.press.spread(b);
    let tight = |i: usize| 0.5 - 0.2 * push[i].clamp(0.0, 1.0);
    let icon = |i: usize| {
        let d = if i == 1 { ia * (1.0 - 0.14 * push[1]) } else { ia };
        Rect::new(b[i].x + (b[i].w - d) * 0.5 + ctx.press.way(i, b[i].h), b[i].y + (b[i].h - d) * 0.5, d, d)
    };
    if !b[0].is_empty() {
        crate::pane(scene, theme, b[0], leafy_render::Corners::uniform(b[0].h * tight(0)), a(r.secondary_container));
        iconfont::draw(scene, text, icon(0), glyph::SKIP_BACK, icon_w, a(r.on_secondary_container));
    }
    // Active control: radius 0.3 × height (the house rule).
    crate::pane(scene, theme, b[1], leafy_render::Corners::uniform(b[1].h * if m.playing { 0.3 } else { tight(1) }), a(r.primary));
    iconfont::draw(scene, text, icon(1), if m.playing { glyph::PAUSE } else { glyph::PLAY }, icon_w, a(r.on_primary));
    if !b[2].is_empty() {
        crate::pane(scene, theme, b[2], leafy_render::Corners::uniform(b[2].h * tight(2)), a(r.secondary_container));
        iconfont::draw(scene, text, icon(2), glyph::SKIP_FORWARD, icon_w, a(r.on_secondary_container));
    }
}

fn clip_text(text: &TextEngine, s: &str, font: u8, px: f32, max_w: f32) -> String {
    if text.measure(s, font, px) <= max_w {
        return s.to_string();
    }
    let mut out = String::new();
    for ch in s.chars() {
        let mut t = out.clone();
        t.push(ch);
        t.push('…');
        if text.measure(&t, font, px) > max_w {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_edit_marks(
    theme: &Theme,
    text: &mut TextEngine,
    scene: &mut Scene,
    it: Item,
    cell: Rect,
    radius: f32,
    s: f32,
    icon_w: IconWeight,
    fade: f32,
    pop: f32,
    resizing: bool,
) {
    let r = &theme.roles;
    let a = |c: Color| c.with_alpha(c.a as f32 / 255.0 * fade);
    // Badges pop in with a little overshoot as edit mode turns on.
    let k = {
        let t = pop.clamp(0.0, 1.0);
        let c1 = 1.70158;
        1.0 + (c1 + 1.0) * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
    };
    let badge = |scene: &mut Scene, text: &mut TextEngine, rect: Rect, bg: Color, fg: Color, ch: Option<char>| {
        let d = rect.w * k;
        let c = Rect::new(rect.x + (rect.w - d) * 0.5, rect.y + (rect.h - d) * 0.5, d, d);
        // A ring in the card's colour cuts it off the tile under it.
        let ring = 2.0 * s * k;
        scene.push_solid(Rect::new(c.x - ring, c.y - ring, c.w + ring * 2.0, c.h + ring * 2.0), c.w * 0.5 + ring, a(r.container));
        scene.push_solid(c, c.w * 0.5, a(bg));
        match ch {
            Some(ch) => {
                let g = c.w * 0.56;
                iconfont::draw(scene, text, Rect::new(c.x + (c.w - g) * 0.5, c.y + (c.h - g) * 0.5, g, g), ch, icon_w, a(fg));
            }
            // The remove mark: a plain bar reads better than a tiny glyph.
            None => {
                let (bw, bh) = (c.w * 0.46, 2.6 * s * k);
                scene.push_solid(Rect::new(c.x + (c.w - bw) * 0.5, c.y + (c.h - bh) * 0.5, bw, bh), bh * 0.5, a(fg));
            }
        }
    };
    if k <= 0.02 {
        return;
    }
    if resizing {
        // The size it has now, on the tile's far corner from the finger.
        let tag = format!("{} × {}", it.w, it.h);
        let tw = text.measure(&tag, 1, 11.5 * s) + 16.0 * s;
        let chip = Rect::new(cell.x + 8.0 * s, cell.y - 11.0 * s, tw, 22.0 * s);
        scene.push_solid(chip, chip.h * 0.5, a(r.on_surface));
        let mut quads = Vec::new();
        text.layout(&tag, 1, 11.5 * s, chip.x + 8.0 * s, chip.y + chip.h * 0.5 + 4.1 * s, a(r.surface), &mut quads);
        scene.push_text(&mut quads, Some(chip));
    } else {
        badge(scene, text, remove_badge(cell, s), r.container_highest, r.on_surface, None);
    }
    if it.kind.is_slider() && !resizing {
        badge(scene, text, rotate_badge(cell, s), r.container_highest, r.on_surface, Some(glyph::ARROW_CLOCKWISE));
    }
    if it.kind.sizes().len() > 1 {
        // A thick bar bent round the tile's own corner, right on its edge:
        // what is pulled is the corner itself. Light with a dark rim, so it
        // reads on a tile that is on as well as on one that is off.
        let thick = if resizing { 7.0 } else { 5.0 } * s * k;
        let rim = 2.0 * s * k;
        let mid = radius.max(8.0 * s);
        let (cx, cy) = (cell.right() - mid, cell.bottom() - mid);
        let turn = std::f32::consts::FRAC_PI_4;
        let half = ((if resizing { 15.0 } else { 12.0 }) * s / mid).min(turn);
        // (Dots side by side: the shell's GPU painter has no arcs.)
        let n = ((half * 2.0 * mid) / (thick * 0.2).max(0.5)).ceil().clamp(4.0, 40.0) as usize;
        for (d, col) in [(thick + rim * 2.0, a(r.container)), (thick, a(r.on_surface))] {
            for i in 0..=n {
                let at = turn - half + 2.0 * half * i as f32 / n as f32;
                let (x, y) = (cx + mid * at.cos(), cy + mid * at.sin());
                scene.push_solid(Rect::new(x - d * 0.5, y - d * 0.5, d, d), d * 0.5, col);
            }
        }
    }
}

/// The allowed size nearest to `w`×`h` cells (the resize handle's drag).
pub fn nearest_size(kind: Kind, w: f32, h: f32) -> (u8, u8) {
    *kind
        .sizes()
        .iter()
        .min_by(|a, b| {
            let da = (a.0 as f32 - w).abs() + (a.1 as f32 - h).abs();
            let db = (b.0 as f32 - w).abs() + (b.1 as f32 - h).abs();
            da.total_cmp(&db)
        })
        .unwrap_or(&kind.sizes()[0])
}

/// A slider turned upright (1×2) or back flat (4×1), like Glitter's badge.
pub fn rotated(item: Item) -> Item {
    if !item.kind.is_slider() {
        return item;
    }
    let (w, h) = if item.w == 1 { (4, 1) } else { (1, 2) };
    Item { w, h, ..item }
}

/// Next allowed size for a tile (edit-mode resize handle).
pub fn next_size(item: Item) -> Item {
    let sizes = item.kind.sizes();
    let i = sizes.iter().position(|s| *s == (item.w, item.h)).unwrap_or(0);
    let (w, h) = sizes[(i + 1) % sizes.len()];
    Item { w, h, ..item }
}

pub fn add_item(cc: &mut ControlCenter, kind: Kind) {
    if !cc.present(kind) {
        cc.items.push(Item::new(kind));
    }
}

/// Where item `from` goes when it is held with its corner at (`x`, `y`): of
/// all places it can take the nearest one, which does not change while the
/// others move out of its way. The one it has is left for a clearly nearer.
pub fn nearest_place(cc: &ControlCenter, l: &Layout, from: usize, x: f32, y: f32) -> usize {
    let far = |to: usize| {
        let mut items = cc.items.clone();
        let it = items.remove(from);
        items.insert(to, it);
        let at = cc.slots(&items, l.cell_w, l.row_h, l.gap).0[to];
        (l.grid.x + at.x - x).hypot(l.grid.y + at.y - y)
    };
    let here = far(from);
    let best = (0..cc.items.len()).filter(|i| !cc.hidden(cc.items[*i].kind)).map(|i| (i, far(i))).min_by(|a, b| a.1.total_cmp(&b.1));
    best.filter(|b| b.1 + 0.2 * l.row_h < here).map_or(from, |b| b.0)
}

/// Move item `from` so that it takes the slot of item `to`.
pub fn reorder(cc: &mut ControlCenter, from: usize, to: usize) {
    if from == to || from >= cc.items.len() || to >= cc.items.len() {
        return;
    }
    let it = cc.items.remove(from);
    cc.items.insert(to, it);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_panel_grows_into_the_long_one() {
        let screen = Rect::new(0.0, 0.0, 754.0, 960.0);
        let mut cc = ControlCenter { items: default_short(), other: default_items(), short: true, ..Default::default() };
        let l = layout_for(screen, 1.0, &cc, None);
        let height = |cc: &mut ControlCenter, g: f32| {
            cc.blend(&l, g);
            assert_eq!(cc.shown.len(), cc.seen.len());
            cc.grid_h
        };
        let hs: Vec<f32> = [0.0, 0.3, 0.6, 1.0].iter().map(|g| height(&mut cc, *g)).collect();
        assert!(hs.windows(2).all(|w| w[0] < w[1]), "{hs:?}");
        // At the end every tile of the long panel is there, in its place.
        let (slots, _) = cc.slots(&default_items(), l.cell_w, l.row_h, l.gap);
        for (it, r) in default_items().iter().zip(slots) {
            let i = cc.shown.iter().position(|s| s.0 == it.kind).unwrap();
            assert!((cc.shown[i].1.x - r.x).abs() < 0.1 && (cc.shown[i].1.y - r.y).abs() < 0.1);
            assert!(cc.seen[i].1 > 0.99);
        }
    }

    #[test]
    fn default_layout_packs_in_four_columns() {
        let (pos, rows) = pack(&default_items());
        assert_eq!(pos[0], (0, 0));
        assert_eq!(pos[1], (2, 0));
        assert_eq!(pos[2], (0, 1));
        assert!(rows >= 6);
        let items = default_items();
        for (i, a) in items.iter().enumerate() {
            for (j, b) in items.iter().enumerate().skip(i + 1) {
                let (ax, ay) = pos[i];
                let (bx, by) = pos[j];
                let overlap = ax < bx + b.w && bx < ax + a.w && ay < by + b.h && by < ay + a.h;
                assert!(!overlap, "{:?} overlaps {:?}", a.kind, b.kind);
            }
        }
    }

    #[test]
    fn what_does_not_fit_is_scrolled_to() {
        let screen = Rect::new(0.0, 0.0, 760.0, 700.0);
        let mut cc = ControlCenter { sheet: true, editing: true, ..Default::default() };
        let last = |cc: &ControlCenter| layout_for(screen, 1.0, cc, None).adds.last().unwrap().1;
        assert!(last(&cc).bottom() > screen.bottom());
        cc.scroll_by(screen, 1.0, 5000.0);
        assert!(last(&cc).bottom() < screen.bottom());
        cc.scroll_by(screen, 1.0, -5000.0);
        assert_eq!(cc.scroll, 0.0);
    }

    #[test]
    fn layout_hits() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let cc = ControlCenter::default();
        let l = layout_for(screen, 1.0, &cc, None);
        assert!((l.panel.w - 392.0).abs() < 0.01);
        assert_eq!(hit(&cc, &l, 1.0, 1.0, 1.0), CcHit::Outside);
        let c = l.cells[0];
        assert_eq!(hit(&cc, &l, 1.0, c.x + 2.0, c.y + 2.0), CcHit::Tile(Kind::Wifi));
        let c = l.cells.iter().zip(cc.items.iter()).find(|(_, i)| i.kind == Kind::Vol).unwrap().0;
        match hit(&cc, &l, 1.0, c.x + c.w * 0.5, c.y + c.h * 0.5) {
            CcHit::Slider(Kind::Vol, v) => assert!((v - 0.5).abs() < 0.01),
            other => panic!("{other:?}"),
        }
        assert_eq!(hit(&cc, &l, 1.0, l.btn_power.x + 3.0, l.btn_power.y + 3.0), CcHit::Power);
    }

    #[test]
    fn items_round_trip() {
        let s = serialize_items(&default_items());
        assert_eq!(parse_items(&s).unwrap(), default_items());
        assert!(parse_items("wifi:3x3").is_none());
        assert!(parse_items("bogus:1x1").is_none());
    }

    #[test]
    fn a_carried_tile_takes_the_nearest_place_and_stays_there() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 1000.0);
        for from in 0..default_items().len() {
            for point in [(0.0, 0.0), (0.5, 0.3), (0.9, 0.6), (0.2, 0.9), (0.6, 1.0)] {
                let mut cc = ControlCenter { editing: true, ..Default::default() };
                let l = layout_for(screen, 1.0, &cc, None);
                let (x, y) = (l.grid.x + l.grid.w * point.0, l.grid.y + l.grid.h * point.1);
                let to = nearest_place(&cc, &l, from, x, y);
                reorder(&mut cc, from, to);
                assert_eq!(nearest_place(&cc, &l, to, x, y), to, "{from} {point:?}");
            }
        }
        // Held over another tile's place, it is there.
        let mut cc = ControlCenter::default();
        let l = layout_for(screen, 1.0, &cc, None);
        let (kind, to) = (cc.items[0].kind, l.cells[1]);
        let place = nearest_place(&cc, &l, 0, to.x + 5.0, to.y - 5.0);
        reorder(&mut cc, 0, place);
        assert_ne!(cc.items[0].kind, kind);
    }

    #[test]
    fn edit_helpers() {
        let mut cc = ControlCenter::default();
        let n = cc.items.len();
        cc.items.retain(|i| i.kind != Kind::Shot);
        add_item(&mut cc, Kind::Shot);
        assert_eq!(cc.items.len(), n + 1);
        reorder(&mut cc, 0, 3);
        assert_eq!(cc.items[3].kind, Kind::Wifi);
        assert_eq!(next_size(Item { kind: Kind::Wifi, w: 2, h: 1 }).w, 1);
    }

    #[test]
    fn sliders_turn_upright_and_media_cards_resize_to_the_nearest_allowed_size() {
        let flat = Item { kind: Kind::Vol, w: 4, h: 1 };
        let up = rotated(flat);
        assert_eq!((up.w, up.h), (1, 2));
        assert_eq!(rotated(up), flat);
        let wifi = Item { kind: Kind::Wifi, w: 2, h: 1 };
        assert_eq!(rotated(wifi), wifi, "only sliders turn");
        // A drag that ends between sizes snaps to the closest allowed one.
        assert_eq!(nearest_size(Kind::Media, 3.8, 2.9), (4, 3));
        assert_eq!(nearest_size(Kind::Media, 2.2, 2.1), (2, 2));
        // One tile high: the buttons sit in the line, the wave has no room.
        assert_eq!(nearest_size(Kind::Media, 3.9, 1.2), (4, 1));
        let cell = Rect::new(10.0, 10.0, 360.0, 66.0);
        assert!(media_buttons(cell, 1.0).iter().all(|b| b.w > 30.0 && b.y > cell.y && b.bottom() < cell.bottom() && b.x > cell.x + 120.0));
        assert!(media_bar(cell, 1.0).is_empty());
        assert_eq!(nearest_size(Kind::Vol, 1.2, 2.8), (1, 3));
    }

    #[test]
    fn an_upright_slider_reads_from_the_bottom_and_its_badges_answer_in_edit_mode() {
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        let mut cc = ControlCenter::default();
        let i = cc.items.iter().position(|it| it.kind == Kind::Vol).unwrap();
        cc.items[i] = Item { kind: Kind::Vol, w: 1, h: 2 };
        let l = layout_for(screen, 1.0, &cc, None);
        let c = l.cells[i];
        assert!(is_vertical(c));
        let low = slider_value(c, c.x + c.w * 0.5, c.bottom() - 2.0);
        let high = slider_value(c, c.x + c.w * 0.5, c.y + 2.0);
        assert!(low < 0.05 && high > 0.95, "bottom {low}, top {high}");
        cc.editing = true;
        let r = rotate_badge(c, 1.0);
        assert_eq!(hit(&cc, &l, 1.0, r.x + r.w * 0.5, r.y + r.h * 0.5), CcHit::Rotate(i));
        let m = cc.items.iter().position(|it| it.kind == Kind::Media).unwrap();
        let h = resize_handle(l.cells[m], 1.0);
        assert_eq!(hit(&cc, &l, 1.0, h.x + h.w * 0.5, h.y + h.h * 0.5), CcHit::Resize(m));
    }
}
