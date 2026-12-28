//! The settings of Leafy's own apps, all in one table: the Settings window
//! shows them on one page, the apps read them when they start and write back
//! what is changed inside them. Kept in `[apps]`; only what differs from the
//! default is written.

use crate::config::Config;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Switch(bool),
    /// (value, name), and which one it is at first.
    Pick(&'static [(&'static str, &'static str)], usize),
    /// From, to, step, at first, unit.
    Slide(f32, f32, f32, f32, &'static str),
}

pub struct Pref {
    pub key: &'static str,
    /// Heading on the settings page.
    pub app: &'static str,
    pub label: &'static str,
    pub kind: Kind,
}

impl Pref {
    /// Its app is installed (some come from the Store).
    pub fn is_there(&self) -> bool {
        let own = |n| crate::extras::have(n);
        match self.app {
            "Recorder" => own("record"),
            "Drawing and pictures" => own(if self.key.starts_with("draw_") { "draw" } else { "edit" }),
            "Film editor" => own("cut"),
            "Beat Studio" => own("studio"),
            "AI" => own("ai"),
            _ => true,
        }
    }
}

const fn p(app: &'static str, key: &'static str, label: &'static str, kind: Kind) -> Pref {
    Pref { key, app, label, kind }
}

use Kind::{Pick, Slide, Switch};

pub const PREFS: &[Pref] = &[
    p("Files", "files_view", "Show files as", Pick(&[("grid", "Grid"), ("list", "List")], 0)),
    p("Files", "files_sort", "Sort by", Pick(&[("name", "Name"), ("size", "Size"), ("date", "Date")], 0)),
    p("Files", "files_hidden", "Show hidden files", Switch(false)),
    p("Gallery", "gallery_cell", "Size of the thumbnails", Slide(90.0, 420.0, 6.0, 168.0, " px")),
    p("Music", "music_lyrics", "Start with the lyrics", Switch(false)),
    p("Recorder", "record_size", "Resolution", Pick(&[("screen", "Like the screen"), ("1080", "1080p"), ("720", "720p"), ("1440", "1440p"), ("full", "Every pixel"), ("tall", "1080×1920")], 0)),
    p("Recorder", "record_fps", "Frames per second", Pick(&[("24", "24"), ("30", "30"), ("50", "50"), ("60", "60")], 1)),
    p("Recorder", "record_quality", "Quality", Pick(&[("small", "Small file"), ("good", "Good"), ("best", "Best")], 1)),
    p("Recorder", "record_file", "File", Pick(&[("mkv", "MKV"), ("mp4", "MP4")], 0)),
    p("Recorder", "record_hevc", "H.265, half the size", Switch(false)),
    p("Recorder", "record_replay", "How much of the replay to keep", Pick(&[("15", "15 s"), ("30", "30 s"), ("60", "60 s"), ("120", "120 s")], 1)),
    p("Drawing and pictures", "draw_smooth", "Line smoothing in the sketchbook", Slide(0.0, 0.95, 0.05, 0.4, "%")),
    p("Drawing and pictures", "draw_pressure", "Pen pressure changes the thickness", Switch(true)),
    p("Drawing and pictures", "draw_touch", "Fingers in the sketchbook", Pick(&[("auto", "Automatic"), ("draw", "Draw"), ("move", "Move the picture")], 0)),
    p("Drawing and pictures", "edit_grid", "Sharp pixels and grid", Switch(true)),
    p("Drawing and pictures", "edit_quality", "Quality of saved JPG and WebP", Slide(50.0, 100.0, 1.0, 92.0, "")),
    p("Film editor", "cut_snap", "Edges stick to one another", Switch(true)),
    p("Film editor", "cut_card", "Export on the graphics card (faster)", Switch(false)),
    p("Beat Studio", "studio_view", "Opens on", Pick(&[("0", "Channels"), ("1", "Piano roll"), ("2", "Playlist"), ("3", "Mixer")], 0)),
    p("Beat Studio", "studio_click", "Metronome", Switch(false)),
    p("Beat Studio", "studio_scale", "Only notes of the scale", Switch(true)),
    p("Notes", "notes_size", "Text size", Slide(11.0, 24.0, 1.0, 15.0, " px")),
    p("Calculator", "calc_mode", "Opens as", Pick(&[("basic", "Basic"), ("scientific", "Scientific"), ("convert", "Converter")], 0)),
    p("Calculator", "calc_angle", "Angles in", Pick(&[("deg", "Degrees"), ("rad", "Radians")], 0)),
    p("AI", "ai_mini", "The mini chat opens", Pick(&[("chat", "Chat with a model"), ("chatgpt", "ChatGPT"), ("claude", "Claude"), ("gemini", "Gemini"), ("deepseek", "DeepSeek"), ("copilot", "Copilot"), ("mistral", "Le Chat (Mistral)"), ("grok", "Grok"), ("perplexity", "Perplexity"), ("kimi", "Kimi"), ("qwen", "Qwen"), ("duck", "Duck.ai"), ("huggingchat", "HuggingChat")], 0)),
    p("AI", "ai_history", "Keep the chats on this computer", Switch(true)),
    p("Task manager", "monitor_every", "Refresh every", Pick(&[("1", "1 s"), ("2", "2 s"), ("5", "5 s")], 1)),
    p("Task manager", "monitor_all", "Show system processes", Switch(false)),
];

/// AI pages that open as web apps: id, name, address.
pub const AI_SITES: &[(&str, &str, &str)] = &[
    ("chatgpt", "ChatGPT", "https://chatgpt.com/"),
    ("claude", "Claude", "https://claude.ai/new"),
    ("gemini", "Gemini", "https://gemini.google.com/app"),
    ("deepseek", "DeepSeek", "https://chat.deepseek.com/"),
    ("copilot", "Copilot", "https://copilot.microsoft.com/"),
    ("mistral", "Le Chat (Mistral)", "https://chat.mistral.ai/chat"),
    ("grok", "Grok", "https://grok.com/"),
    ("perplexity", "Perplexity", "https://www.perplexity.ai/"),
    ("kimi", "Kimi", "https://www.kimi.com/"),
    ("qwen", "Qwen", "https://chat.qwen.ai/"),
    ("duck", "Duck.ai", "https://duck.ai/"),
    ("huggingchat", "HuggingChat", "https://huggingface.co/chat/"),
];

pub fn find(key: &str) -> Option<&'static Pref> {
    PREFS.iter().find(|p| p.key == key)
}

impl Pref {
    pub fn on(&self, c: &Config) -> bool {
        let Switch(first) = self.kind else { return false };
        c.apps.get(self.key).map_or(first, |v| v == "true")
    }
    pub fn index(&self, c: &Config) -> usize {
        let Pick(list, first) = self.kind else { return 0 };
        c.apps.get(self.key).and_then(|v| list.iter().position(|x| x.0 == v)).unwrap_or(first)
    }
    pub fn num(&self, c: &Config) -> f32 {
        let Slide(lo, hi, _, first, _) = self.kind else { return 0.0 };
        c.apps.get(self.key).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(first).clamp(lo, hi)
    }
    /// Take a value; the default one is not kept.
    fn put(&self, c: &mut Config, v: String) {
        let first = match self.kind {
            Switch(b) => b.to_string(),
            Pick(l, i) => l[i].0.to_string(),
            Slide(.., first, _) => first.to_string(),
        };
        if v == first {
            c.apps.remove(self.key);
        } else {
            c.apps.insert(self.key.to_string(), v);
        }
    }
    pub fn set_on(&self, c: &mut Config, on: bool) {
        self.put(c, on.to_string());
    }
    pub fn set_index(&self, c: &mut Config, i: usize) {
        if let Pick(l, _) = self.kind {
            self.put(c, l[i.min(l.len() - 1)].0.to_string());
        }
    }
    pub fn set_num(&self, c: &mut Config, v: f32) {
        if let Slide(lo, hi, step, ..) = self.kind {
            let v = ((v - lo) / step).round() * step + lo;
            self.put(c, ((v.clamp(lo, hi) * 1000.0).round() / 1000.0).to_string());
        }
    }
    /// The value as the settings show it (to be translated).
    pub fn text(&self, c: &Config) -> String {
        match self.kind {
            Switch(_) => if self.on(c) { "On" } else { "Off" }.into(),
            Pick(l, _) => l[self.index(c)].1.into(),
            Slide(.., "%") => format!("{:.0}%", self.num(c) * 100.0),
            Slide(.., unit) => format!("{:.0}{unit}", self.num(c)),
        }
    }
}

/// What an app asks for when it starts.
pub struct Mine(Config);

/// The settings as they are on the disk now.
pub fn read() -> Mine {
    Mine(Config::load(&crate::paths::config_file()).unwrap_or_default())
}

impl Mine {
    pub fn on(&self, key: &str) -> bool {
        find(key).is_some_and(|p| p.on(&self.0))
    }
    pub fn index(&self, key: &str) -> usize {
        find(key).map_or(0, |p| p.index(&self.0))
    }
    pub fn num(&self, key: &str) -> f32 {
        find(key).map_or(0.0, |p| p.num(&self.0))
    }
}

impl Default for Mine {
    /// As if nothing was ever changed (tests).
    fn default() -> Self {
        Mine(Config::default())
    }
}

impl Mine {
    /// Keep what differs from what the app started with; the rest may have
    /// been changed in the settings meanwhile, and stays.
    pub fn keep(&self, now: &[(&str, Change)]) {
        let differ: Vec<_> = now
            .iter()
            .filter_map(|(key, v)| find(key).map(|p| (p, v)))
            .filter(|(p, v)| match v {
                Change::On(b) => p.on(&self.0) != *b,
                Change::Index(i) => p.index(&self.0) != *i,
                Change::Num(n) => (p.num(&self.0) - n).abs() > 0.001,
            })
            .collect();
        if differ.is_empty() {
            return;
        }
        // A config that cannot be read must not be replaced by the defaults.
        let file = crate::paths::config_file();
        let Ok(mut c) = Config::load(&file) else { return };
        for (p, v) in differ {
            match v {
                Change::On(b) => p.set_on(&mut c, *b),
                Change::Index(i) => p.set_index(&mut c, *i),
                Change::Num(n) => p.set_num(&mut c, *n),
            }
        }
        let _ = c.save(&file);
    }
}

#[derive(Clone, Copy)]
pub enum Change {
    On(bool),
    Index(usize),
    Num(f32),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changes_are_kept_and_they_survive() {
        let mut c = Config::default();
        let (files, size, notes) = (find("files_hidden").unwrap(), find("record_size").unwrap(), find("notes_size").unwrap());
        assert_eq!((files.on(&c), size.index(&c), notes.num(&c)), (false, 0, 15.0));
        files.set_on(&mut c, true);
        size.set_index(&mut c, 2);
        notes.set_num(&mut c, 18.3);
        let back = Config::from_doc(&crate::config::Doc::parse(&c.to_doc().to_string()).unwrap());
        assert_eq!((files.on(&back), size.index(&back), notes.num(&back)), (true, 2, 18.0));
        files.set_on(&mut c, false);
        size.set_index(&mut c, 0);
        notes.set_num(&mut c, 15.0);
        assert!(c.apps.is_empty());
        let mut keys: Vec<&str> = PREFS.iter().map(|p| p.key).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), PREFS.len());
    }
}
