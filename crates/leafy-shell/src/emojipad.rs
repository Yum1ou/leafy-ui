//! The on-screen keyboard's emoji page (Gboard's): kinds along the bottom,
//! a list that scrolls, the ones used last first. The pictures come from the
//! system's Noto Color Emoji and are kept only while the page is shown.

use leafy_render::{emoji::EmojiFont, png::Image, Rect, Scene};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Sign (Phosphor) and what is in it. (One character each: no flags, no
/// skin tones.)
pub const KINDS: [(char, &str); 9] = [
    ('\u{e19a}', ""),
    ('\u{e436}', "😀😃😄😁😆😅🤣😂🙂🙃🫠😉😊😇🥰😍🤩😘😗😚😙🥲😋😛😜🤪😝🤑🤗🤭🫢🫣🤫🤔🫡🤐🤨😐😑😶🫥😏😒🙄😬🤥🫨😌😔😪🤤😴😷🤒🤕🤢🤮🤧🥵🥶🥴😵🤯🤠🥳🥸😎🤓🧐😕🫤😟🙁😮😯😲😳🥺🥹😦😧😨😰😥😢😭😱😖😣😞😓😩😫🥱😤😡😠🤬😈👿💀💩🤡👹👺👻👽👾🤖😺😸😹😻😼😽🙀😿😾🙈🙉🙊"),
    ('\u{e580}', "👋🤚🖐✋🖖🫱🫲🫳🫴👌🤌🤏✌🤞🫰🤟🤘🤙👈👉👆🖕👇☝🫵👍👎✊👊🤛🤜👏🙌🫶👐🤲🤝🙏✍💅🤳💪🦾🦿🦵🦶👂🦻👃🧠🫀🫁🦷🦴👀👁👅👄🫦👶🧒👦👧🧑👱👨🧔👩🧓👴👵🙍🙎🙅🙆💁🙋🧏🙇🤦🤷👮🕵💂🥷👷🫅🤴👸👳👲🧕🤵👰🤰🤱👼🎅🤶🦸🦹🧙🧚🧛🧜🧝🧞🧟💆💇🚶🧍🧎🏃💃🕺👯🧖🧗🛀🛌👭👫👬💏💑🗣👤👥🫂👣"),
    ('\u{e648}', "🐵🐒🦍🦧🐶🐕🦮🐩🐺🦊🦝🐱🐈🦁🐯🐅🐆🐴🐎🦄🦓🦌🦬🐮🐂🐃🐄🐷🐖🐗🐽🐏🐑🐐🐪🐫🦙🦒🐘🦣🦏🦛🐭🐁🐀🐹🐰🐇🐿🦫🦔🦇🐻🐨🐼🦥🦦🦨🦘🦡🐾🦃🐔🐓🐣🐤🐥🐦🐧🕊🦅🦆🦢🦉🦤🪶🦩🦚🦜🐸🐊🐢🦎🐍🐲🐉🦕🦖🐳🐋🐬🦭🐟🐠🐡🦈🐙🐚🪸🐌🦋🐛🐜🐝🪲🐞🦗🪳🕷🕸🦂🦟🪰🪱🦠💐🌸💮🪷🏵🌹🥀🌺🌻🌼🌷🌱🪴🌲🌳🌴🌵🌾🌿☘🍀🍁🍂🍃🍄"),
    ('\u{e1c2}', "🍇🍈🍉🍊🍋🍌🍍🥭🍎🍏🍐🍑🍒🍓🫐🥝🍅🫒🥥🥑🍆🥔🥕🌽🌶🫑🥒🥬🥦🧄🧅🥜🫘🌰🍞🥐🥖🫓🥨🥯🥞🧇🧀🍖🍗🥩🥓🍔🍟🍕🌭🥪🌮🌯🫔🥙🧆🥚🍳🥘🍲🫕🥣🥗🍿🧈🧂🥫🍱🍘🍙🍚🍛🍜🍝🍠🍢🍣🍤🍥🥮🍡🥟🥠🥡🦀🦞🦐🦑🦪🍦🍧🍨🍩🍪🎂🍰🧁🥧🍫🍬🍭🍮🍯🍼🥛☕🫖🍵🍶🍾🍷🍸🍹🍺🍻🥂🥃🫗🥤🧋🧃🧉🧊🥢🍽🍴🥄🔪"),
    ('\u{e002}', "🌍🌎🌏🌐🗺🧭🏔⛰🌋🗻🏕🏖🏜🏝🏞🏟🏛🏗🧱🪨🪵🛖🏘🏚🏠🏡🏢🏣🏤🏥🏦🏨🏩🏪🏫🏬🏭🏯🏰💒🗼🗽⛪🕌🛕🕍⛩🕋⛲⛺🌁🌃🏙🌄🌅🌆🌇🌉♨🎠🛝🎡🎢💈🎪🚂🚃🚄🚅🚆🚇🚈🚉🚊🚝🚞🚋🚌🚍🚎🚐🚑🚒🚓🚔🚕🚖🚗🚘🚙🛻🚚🚛🚜🏎🏍🛵🛺🚲🛴🛹🛼🚏🛣⛽🚨🚥🚦🛑🚧⚓🛟⛵🛶🚤🛳⛴🚢✈🛩🛫🛬🪂💺🚁🚟🚠🚡🛰🚀🛸🌑🌒🌓🌔🌕🌖🌗🌘🌙🌚🌛🌜☀🌝🌞🪐⭐🌟🌠🌌☁⛅⛈🌤🌥🌦🌧🌨🌩🌪🌫🌬🌀🌈🌂☂☔⚡❄☃⛄☄🔥💧🌊"),
    ('\u{e724}', "🎃🎄🎆🎇🧨✨🎈🎉🎊🎋🎍🎎🎏🎐🎑🧧🎀🎁🎗🎟🎫🎖🏆🏅🥇🥈🥉⚽⚾🥎🏀🏐🏈🏉🎾🥏🎳🏏🏑🏒🥍🏓🏸🥊🥋🥅⛳⛸🎣🤿🎽🎿🛷🥌🎯🪀🪁🔫🎱🔮🪄🎮🕹🎰🎲🧩🧸🪅🪩🪆♠♥♦♣♟🃏🀄🎴🎭🖼🎨🧵🪡🧶🪢🎼🎵🎶🎙🎚🎛🎤🎧📻🎷🪗🎸🎹🎺🎻🪕🥁🪘🎬🏹🏄🏊🏋🚴🚵🤸🤼🤽🤾🤹🧘"),
    ('\u{e2dc}', "👓🕶🥽🥼🦺👔👕👖🧣🧤🧥🧦👗👘🥻🩱🩲🩳👙👚👛👜👝🛍🎒🩴👞👟🥾🥿👠👡🩰👢👑👒🎩🎓🧢🪖⛑📿💄💍💎🔇🔈🔉🔊📢📣📯🔔🔕📱📲☎📞📟📠🔋🪫🔌💻🖥🖨⌨🖱🖲💽💾💿📀🧮🎥🎞📽📺📷📸📹📼🔍🔎🕯💡🔦🏮🪔📔📕📖📗📘📙📚📓📒📃📜📄📰🗞📑🔖🏷💰🪙💴💵💶💷💸💳🧾💹✉📧📨📩📤📥📦📫📮🗳✏✒🖋🖊🖌🖍📝💼📁📂🗂📅📆🗒🗓📇📈📉📊📋📌📍📎🖇📏📐✂🗃🗄🗑🔒🔓🔏🔐🔑🗝🔨🪓⛏⚒🛠🗡⚔💣🪃🛡🪚🔧🪛🔩⚙🗜⚖🦯🔗⛓🪝🧰🧲🪜⚗🧪🧫🧬🔬🔭📡💉🩸💊🩹🩼🩺🩻🚪🛗🪞🪟🛏🛋🪑🚽🪠🚿🛁🪤🪒🧴🧷🧹🧺🧻🪣🧼🫧🪥🧽🧯🛒🚬⚰🪦⚱🧿🪬🗿🪪⌚⏰⏱⏲🕰⌛⏳"),
    ('\u{e2a8}', "💋💌💘💝💖💗💓💞💕💟❣💔❤🩷🧡💛💚💙🩵💜🤎🖤🩶🤍💯💢💥💫💦💨🕳💬🗨🗯💭💤🏧🚮🚰♿🚹🚺🚻🚼🚾⚠🚸⛔🚫🚳🚭🚯🚱🚷📵🔞☢☣⬆↗➡↘⬇↙⬅↖↕↔↩↪⤴⤵🔃🔄🔙🔚🔛🔜🔝🛐⚛🕉✡☸☯✝☦☪☮🕎🔯♈♉♊♋♌♍♎♏♐♑♒♓⛎🔀🔁🔂▶⏩⏭⏯◀⏪⏮🔼⏫🔽⏬⏸⏹⏺⏏🎦🔅🔆📶📳📴♀♂⚧✖➕➖➗🟰♾‼⁉❓❔❕❗〰💱💲⚕♻⚜🔱📛🔰⭕✅☑✔❌❎➰➿〽✳✴❇🔟🔠🔡🔢🔣🔤🅰🆎🅱🆑🆒🆓ℹ🆔Ⓜ🆕🆖🅾🆗🅿🆘🆙🆚🔴🟠🟡🟢🔵🟣🟤⚫⚪🟥🟧🟨🟩🟦🟪🟫⬛⬜🔶🔷🔸🔹🔺🔻💠🔘🔳🔲🏁🚩🎌🏴🏳"),
];
const KEEP: usize = 40;

#[derive(Clone, Copy, Debug)]
struct Drag {
    id: i32,
    from: (f32, f32),
    y: f32,
    at: Instant,
    moved: bool,
}

#[derive(Default)]
pub struct EmojiPad {
    pub kind: usize,
    scroll: f32,
    speed: f32,
    drag: Option<Drag>,
    /// The ones used last.
    last: Option<String>,
    pub area: Rect,
    cell: f32,
    cols: usize,
    font: RefCell<Option<EmojiFont>>,
    pics: RefCell<HashMap<char, Option<Arc<Image>>>>,
    /// What was looked for by name; `None`: the kind chosen.
    found: Option<String>,
    /// The one the arrows are on.
    mark: Option<usize>,
    /// The pointer over the page.
    pub over: Option<(f32, f32)>,
}

/// Emoji, its words in English and in Polish (Unicode CLDR).
const NAMES: &str = include_str!("../assets/emoji-names.tsv");

fn file() -> std::path::PathBuf {
    leafy_core::paths::data_dir().join("emoji")
}

impl EmojiPad {
    /// The page comes up: what was used last, or faces when nothing was.
    pub fn open(&mut self) {
        if self.last.is_none() {
            self.last = Some(if cfg!(test) { String::new() } else { std::fs::read_to_string(file()).unwrap_or_default().trim().chars().take(KEEP).collect() });
        }
        self.found = None;
        self.pick(if self.list(0).is_empty() { 1 } else { 0 });
    }

    /// Off the screen: nothing of it stays in memory.
    pub fn sleep(&mut self) {
        if self.font.get_mut().take().is_some() {
            *self.pics.get_mut() = HashMap::new();
        }
        self.drag = None;
    }

    pub fn pick(&mut self, kind: usize) {
        (self.kind, self.scroll, self.speed) = (kind.min(KINDS.len() - 1), 0.0, 0.0);
        self.mark = None;
        self.found = None;
    }

    /// Emoji whose words begin with the ones written; nothing written: back
    /// to the kinds.
    pub fn find(&mut self, query: &str) {
        let asked = query.to_lowercase();
        let asked: Vec<&str> = asked.split_whitespace().collect();
        (self.scroll, self.speed) = (0.0, 0.0);
        self.mark = (!asked.is_empty()).then_some(0);
        self.found = (!asked.is_empty()).then(|| {
            let has = |line: &str| asked.iter().all(|a| line.split(['\t', ' ']).any(|w| w.starts_with(a)));
            NAMES.lines().filter(|l| has(l)).filter_map(|l| l.chars().next()).collect()
        });
    }

    pub fn is_empty(&self) -> bool {
        self.shown().is_empty()
    }

    fn shown(&self) -> &str {
        self.found.as_deref().unwrap_or_else(|| self.list(self.kind))
    }

    /// The arrows: the first press only shows where they are.
    pub fn step(&mut self, dx: i32, dy: i32) {
        let n = self.shown().chars().count() as i32;
        if n == 0 {
            return;
        }
        let cols = self.cols.max(1) as i32;
        let to = self.mark.map_or((self.scroll / self.cell.max(1.0)).ceil() as i32 * cols, |m| {
            let to = m as i32 + dx + dy * cols;
            if (0..n).contains(&to) { to } else { m as i32 }
        });
        self.mark = Some(to.min(n - 1) as usize);
        let y = (to / cols) as f32 * self.cell;
        self.scroll = self.scroll.min(y).max(y + self.cell - self.area.h).clamp(0.0, self.most());
    }

    /// The one the arrows are on, as typed.
    pub fn take_marked(&mut self) -> Option<String> {
        let ch = self.shown().chars().nth(self.mark?)?;
        Some(self.used(ch))
    }

    fn list(&self, kind: usize) -> &str {
        if kind == 0 { self.last.as_deref().unwrap_or("") } else { KINDS[kind].1 }
    }

    pub fn place(&mut self, area: Rect, cell: f32) {
        self.area = area;
        self.cols = ((area.w / cell) as usize).max(1);
        self.cell = area.w / self.cols as f32;
        self.scroll = self.scroll.clamp(0.0, self.most());
    }

    fn most(&self) -> f32 {
        (self.shown().chars().count().div_ceil(self.cols.max(1)) as f32 * self.cell - self.area.h).max(0.0)
    }

    pub fn press(&mut self, id: i32, x: f32, y: f32, now: Instant) -> bool {
        let on = self.area.contains(x, y);
        if on {
            self.speed = 0.0;
            self.drag = Some(Drag { id, from: (x, y), y, at: now, moved: false });
        }
        on
    }

    pub fn motion(&mut self, id: i32, x: f32, y: f32, now: Instant) {
        let (most, slop) = (self.most(), self.cell * 0.2);
        let Some(d) = self.drag.as_mut().filter(|d| d.id == id) else { return };
        if !d.moved && (x - d.from.0).hypot(y - d.from.1) > slop {
            d.moved = true;
        }
        if d.moved {
            let dt = now.duration_since(d.at).as_secs_f32().max(0.004);
            self.speed = self.speed * 0.6 + (d.y - y) / dt * 0.4;
            self.scroll = (self.scroll + d.y - y).clamp(0.0, most);
        }
        (d.y, d.at) = (y, now);
    }

    /// Let go: the emoji that was tapped.
    pub fn release(&mut self, id: i32, x: f32, y: f32, now: Instant) -> Option<String> {
        let d = self.drag.take_if(|d| d.id == id)?;
        if d.moved {
            if now.duration_since(d.at).as_secs_f32() > 0.08 {
                self.speed = 0.0;
            }
            return None;
        }
        let ch = self.at(x, y)?;
        Some(self.used(ch))
    }

    /// Remembers it among the last ones; how it is typed.
    fn used(&mut self, ch: char) -> String {
        let mut last: String = std::iter::once(ch).chain(self.list(0).chars().filter(|c| *c != ch)).take(KEEP).collect();
        // (The page of these does not jump about under the finger.)
        if self.kind == 0 && self.found.is_none() {
            last = self.list(0).to_string();
        }
        if !cfg!(test) && self.last.as_ref() != Some(&last) {
            let _ = leafy_core::fsio::save(&file(), last.as_bytes());
        }
        self.last = Some(last);
        // Old text signs need to be told they are pictures.
        if (ch as u32) < 0x1f000 || "🖐🖕🕵👁🗣".contains(ch) { format!("{ch}\u{fe0f}") } else { ch.to_string() }
    }

    fn at(&self, x: f32, y: f32) -> Option<char> {
        if !self.area.contains(x, y) {
            return None;
        }
        let (c, r) = (((x - self.area.x) / self.cell) as usize, ((y - self.area.y + self.scroll) / self.cell) as usize);
        self.shown().chars().nth(r * self.cols + c.min(self.cols - 1))
    }

    pub fn wheel(&mut self, notches: f32) {
        self.scroll = (self.scroll + notches * self.cell * 1.5).clamp(0.0, self.most());
    }

    pub fn is_moving(&self) -> bool {
        self.speed.abs() > 20.0 && self.drag.is_none()
    }

    pub fn tick(&mut self, dt: f32) {
        if self.is_moving() {
            self.scroll += self.speed * dt;
            self.speed *= (-dt * 3.2).exp();
            if self.scroll < 0.0 || self.scroll > self.most() {
                (self.scroll, self.speed) = (self.scroll.clamp(0.0, self.most()), 0.0);
            }
        }
    }

    pub fn paint(&self, scene: &mut Scene, tint: leafy_core::Color) {
        let start = scene.cmds.len();
        let d = self.cell * 0.72;
        let first = (self.scroll / self.cell) as usize;
        let rows = (self.area.h / self.cell).ceil() as usize + 1;
        for (i, ch) in self.shown().chars().enumerate().skip(first * self.cols).take(rows * self.cols) {
            let cell = Rect::new(self.area.x + (i % self.cols) as f32 * self.cell, self.area.y + (i / self.cols) as f32 * self.cell - self.scroll, self.cell, self.cell);
            let under = |p: (f32, f32)| self.area.contains(p.0, p.1) && cell.contains(p.0, p.1);
            if self.drag.is_some_and(|p| !p.moved && under(p.from)) || self.mark == Some(i) || self.over.is_some_and(under) {
                scene.push_solid(cell, cell.h * 0.3, tint);
            }
            if let Some(img) = self.picture(ch, d) {
                scene.push_image(Rect::new((cell.x + (cell.w - d) * 0.5).round(), (cell.y + (cell.h - d) * 0.5).round(), d, d), 0.0, img);
            }
        }
        scene.clip_from(start, self.area);
    }

    fn picture(&self, ch: char, d: f32) -> Option<Arc<Image>> {
        let mut font = self.font.borrow_mut();
        if font.is_none() {
            *font = EmojiFont::open(&leafy_render::emoji::system_font()?);
        }
        let font = font.as_mut()?;
        let make = || {
            // (Twice the size for a screen of 200 %.)
            let px = ((d * 2.0) as u32).clamp(24, 128);
            font.picture(ch).map(|i| Arc::new(leafy_render::png::resize_cover(&i, px, px)))
        };
        self.pics.borrow_mut().entry(ch).or_insert_with(make).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_types_and_a_drag_scrolls() {
        let mut p = EmojiPad::default();
        p.open();
        assert_eq!(p.kind, 1, "nothing used yet: faces");
        p.place(Rect::new(0.0, 0.0, 400.0, 150.0), 50.0);
        let now = Instant::now();
        assert!(p.press(1, 60.0, 10.0, now));
        assert_eq!(p.release(1, 60.0, 10.0, now).as_deref(), Some("😃"));
        p.press(1, 60.0, 140.0, now);
        p.motion(1, 60.0, 40.0, now);
        assert_eq!(p.release(1, 60.0, 40.0, now), None);
        assert_eq!(p.scroll, 100.0);
        p.wheel(1000.0);
        assert_eq!(p.scroll, p.most());
        p.open();
        assert_eq!((p.kind, p.at(5.0, 5.0)), (0, Some('😃')));
    }

    #[test]
    fn emoji_are_found_by_name_in_both_languages() {
        let mut p = EmojiPad::default();
        p.open();
        p.place(Rect::new(0.0, 0.0, 400.0, 150.0), 50.0);
        for (word, is) in [("kot", '🐈'), ("serce czerw", '❤'), ("pizza", '🍕'), ("fire", '🔥')] {
            p.find(word);
            assert!(p.shown().contains(is), "{word}: {}", p.shown());
        }
        p.find("pizza");
        assert_eq!(p.take_marked().as_deref(), Some("🍕"));
        p.find("");
        assert_eq!(p.shown(), KINDS[1].1);
        assert_eq!(NAMES.lines().count(), KINDS.iter().map(|k| k.1.chars().count()).sum::<usize>());
    }

    #[test]
    fn every_emoji_is_there_once_and_has_a_picture() {
        let all: Vec<char> = KINDS.iter().flat_map(|k| k.1.chars()).collect();
        let mut once = all.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), all.len());
        let Some(path) = leafy_render::emoji::system_font() else { return };
        let mut font = EmojiFont::open(&path).unwrap();
        let none: String = all.into_iter().filter(|c| font.picture(*c).is_none()).collect();
        assert_eq!(none, "");
    }
}
