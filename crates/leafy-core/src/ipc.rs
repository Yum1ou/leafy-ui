//! Control protocol between `leafyctl` and the running compositor.
//!
//! One request per line, one JSON reply per line, over a `SOCK_SEQPACKET`
//! unix socket in `$XDG_RUNTIME_DIR`. No HTTP, no DBus, no async runtime, no
//! authentication beyond the socket's 0600 permissions.

use crate::json::J;

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Ping,
    Version,
    Reload,
    Quit,
    Stats,
    ThemeGet,
    ThemeSeed(String),
    ThemeMode(String),
    ThemeVariant(String),
    ThemeDynamic(bool),
    GlassGet,
    GlassSet {
        key: String,
        value: f32,
    },
    BarGet(String),
    BarSet {
        bar: String,
        key: String,
        value: String,
    },
    LayoutGet,
    LayoutPreset(String),
    WindowMode(String),
    Modules,
    ModuleSet {
        kind: String,
        enabled: bool,
    },
    Workspace(u8),
    Spawn(String),
    Launcher(Option<String>),
    Settings(Option<String>),
    Files(Option<String>),
    Notes(Option<String>),
    Calc(Option<String>),
    Tasks(Option<String>),
    Gallery(Option<String>),
    Game(Option<String>),
    Lock,
    /// `screenshot` (the screen the pointer is on) or `screenshot area`.
    Screenshot(Option<String>),
    Music(Option<String>),
    /// `app NAME [ARG]`: one of the `leafy-app` windows.
    App(String, Option<String>),
    /// `macro set|speed|click|record|play|stop|save|load|status …`: the auto
    /// clicker and macros (`leafy-compositor/src/macros.rs`).
    Macro(String),
    /// Files that came out of the Sandbox (`leafy-appwin/src/gate.rs`).
    Dropped(Vec<std::path::PathBuf>),
    /// `auto NAME`: run an automation (its trigger "only when I run it" has a
    /// name; `#3` is the third of the list).
    Auto(String),
    /// The window of shortcuts waits for a key: everything goes to it.
    KeysRaw(bool),
    /// The recorder: on | paused | off.
    Recording(String),
    /// Show the volume, brightness, caps or mic card (0..1), changing nothing.
    Osd(String, f32),
    Search(Option<String>),
    Cc(Option<String>),
    /// `tray [open|close|menu N|pick ID]`.
    Tray(Option<String>),
    /// The files a Files window is dragging out (`leafy-files-drag`).
    Drag,
    AltTab(Option<String>),
    DecorCfg {
        key: String,
        value: String,
    },
    FrameShadow(bool),
    Decorkick,
    /// `window minimize` (the focused one) or `window restore` (the last
    /// minimized one).
    Window(String),
    /// Open a shell surface by name (power, calendar, bars, start,
    /// cursor, lock, clear-notifications): what the settings window asks for.
    Open(String),
    Notify {
        title: String,
        body: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpcError(pub String);

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IpcError {}

impl Request {
    /// Parse one request line. Unknown verbs are rejected with a message that
    /// lists nothing (keeps the protocol cheap and the surface small).
    pub fn parse(line: &str) -> Result<Request, IpcError> {
        let mut parts = line.split_whitespace();
        let Some(verb) = parts.next() else {
            return Err(IpcError("empty request".into()));
        };
        let rest: Vec<&str> = parts.collect();
        let need = |n: usize| -> Result<(), IpcError> {
            if rest.len() < n {
                Err(IpcError(format!("`{verb}` needs {n} argument(s)")))
            } else {
                Ok(())
            }
        };
        Ok(match verb {
            "ping" => Request::Ping,
            "version" => Request::Version,
            "reload" => Request::Reload,
            "quit" => Request::Quit,
            "stats" => Request::Stats,
            "theme" => match rest.first().copied() {
                None | Some("get") => Request::ThemeGet,
                Some("seed") => {
                    need(2)?;
                    Request::ThemeSeed(rest[1].to_string())
                }
                Some("mode") => {
                    need(2)?;
                    Request::ThemeMode(rest[1].to_string())
                }
                Some("variant") => {
                    need(2)?;
                    Request::ThemeVariant(rest[1].to_string())
                }
                Some("dynamic") => {
                    need(2)?;
                    Request::ThemeDynamic(parse_bool(rest[1])?)
                }
                Some(other) => return Err(IpcError(format!("unknown theme key `{other}`"))),
            },
            "glass" => match rest.first().copied() {
                None | Some("get") => Request::GlassGet,
                Some(key) => {
                    need(2)?;
                    let value: f32 = rest[1]
                        .parse()
                        .map_err(|_| IpcError(format!("`{key}` needs a number")))?;
                    Request::GlassSet {
                        key: key.to_string(),
                        value,
                    }
                }
            },
            "bar" => match rest.first().copied() {
                None => Request::BarGet(String::new()),
                Some("get") => Request::BarGet(rest.get(1).unwrap_or(&"").to_string()),
                Some(bar) => {
                    need(3)?;
                    Request::BarSet {
                        bar: bar.to_string(),
                        key: rest[1].to_string(),
                        value: rest[2..].join(" "),
                    }
                }
            },
            "layout" => match rest.first().copied() {
                None | Some("get") => Request::LayoutGet,
                Some("preset") => {
                    need(2)?;
                    Request::LayoutPreset(rest[1].to_string())
                }
                Some(other) => return Err(IpcError(format!("unknown layout action `{other}`"))),
            },
            "wm" => {
                need(2)?;
                if rest[0] != "mode" {
                    return Err(IpcError(format!("unknown wm key `{}`", rest[0])));
                }
                Request::WindowMode(rest[1].to_string())
            }
            "modules" => Request::Modules,
            "module" => {
                need(2)?;
                let enabled = match rest[0] {
                    "on" | "enable" => true,
                    "off" | "disable" => false,
                    other => return Err(IpcError(format!("unknown module action `{other}`"))),
                };
                Request::ModuleSet {
                    kind: rest[1].to_string(),
                    enabled,
                }
            }
            "workspace" => {
                need(1)?;
                let ws: u8 = rest[0]
                    .parse()
                    .map_err(|_| IpcError("workspace must be 1..32".into()))?;
                Request::Workspace(ws.clamp(1, 32))
            }
            "spawn" => {
                need(1)?;
                Request::Spawn(rest.join(" "))
            }
            "launcher" => Request::Launcher(rest.first().map(|s| s.to_string())),
            "settings" => Request::Settings(rest.first().map(|s| s.to_string())),
            "files" => Request::Files(if rest.is_empty() { None } else { Some(rest.join(" ")) }),
            "notes" => Request::Notes(if rest.is_empty() { None } else { Some(rest.join(" ")) }),
            "calc" => Request::Calc(rest.first().map(|s| s.to_string())),
            "tasks" => Request::Tasks(if rest.is_empty() { None } else { Some(rest.join(" ")) }),
            "gallery" => Request::Gallery(if rest.is_empty() { None } else { Some(rest.join(" ")) }),
            "game" => Request::Game(if rest.is_empty() { None } else { Some(rest.join(" ")) }),
            "lock" => Request::Lock,
            "screenshot" => Request::Screenshot(rest.first().map(|s| s.to_string())),
            "macro" => Request::Macro(rest.join(" ")),
            "auto" => Request::Auto(rest.join(" ")),
            "keys" => Request::KeysRaw(rest.first().is_some_and(|w| *w == "raw")),
            "recording" => {
                need(1)?;
                Request::Recording(rest[0].to_string())
            }
            "drag" => Request::Drag,
            "dropped" => Request::Dropped(line.trim_start().strip_prefix("dropped ").unwrap_or("").trim_end_matches('\n').split('\t').filter(|p| p.starts_with('/')).map(Into::into).collect()),
            "osd" => {
                need(2)?;
                let v: f32 = rest[1].parse().map_err(|_| IpcError("osd KIND 0..100".into()))?;
                Request::Osd(rest[0].to_string(), v / 100.0)
            }
            "app" => match rest.split_first() {
                Some((name, arg)) if name.bytes().all(|b| b.is_ascii_lowercase()) => Request::App(name.to_string(), (!arg.is_empty()).then(|| arg.join(" "))),
                _ => return Err(IpcError("`app` needs a name".into())),
            },
            "music" => Request::Music(rest.first().map(|s| s.to_string())),
            "search" => Request::Search((!rest.is_empty()).then(|| rest.join(" "))),
            "cc" => Request::Cc(rest.first().map(|s| s.to_string())),
            "tray" => Request::Tray((!rest.is_empty()).then(|| rest.join(" "))),
            "alttab" => Request::AltTab(rest.first().map(|s| s.to_string())),
            "decorcfg" => {
                if rest.is_empty() {
                    Request::DecorCfg { key: String::new(), value: String::new() }
                } else {
                    need(2)?;
                    Request::DecorCfg { key: rest[0].to_string(), value: rest[1..].join(" ") }
                }
            }
            "frameshadow" => {
                if rest.is_empty() || rest[0] == "get" {
                    Request::FrameShadow(false)
                } else {
                    Request::FrameShadow(parse_bool(rest[0])?)
                }
            }
            "decorkick" => Request::Decorkick,
            "window" => Request::Window(rest.first().map_or_else(String::new, |s| s.to_string())),
            "open" => Request::Open(rest.first().map_or_else(String::new, |s| s.to_string())),
            "notify" => {
                need(2)?;
                Request::Notify {
                    title: rest[0].to_string(),
                    body: rest[1..].join(" "),
                }
            }
            other => return Err(IpcError(format!("unknown command `{other}`"))),
        })
    }

    /// Only used by tests and by scripts injecting fake requests.
    pub fn to_line(&self) -> String {
        match self {
            Request::Ping => "ping".into(),
            Request::Version => "version".into(),
            Request::Reload => "reload".into(),
            Request::Quit => "quit".into(),
            Request::Stats => "stats".into(),
            Request::ThemeGet => "theme get".into(),
            Request::ThemeSeed(s) => format!("theme seed {s}"),
            Request::ThemeMode(s) => format!("theme mode {s}"),
            Request::ThemeVariant(s) => format!("theme variant {s}"),
            Request::ThemeDynamic(b) => format!("theme dynamic {b}"),
            Request::GlassGet => "glass get".into(),
            Request::GlassSet { key, value } => format!("glass {key} {value}"),
            Request::BarGet(bar) => {
                if bar.is_empty() {
                    "bar".into()
                } else {
                    format!("bar get {bar}")
                }
            }
            Request::BarSet { bar, key, value } => format!("bar {bar} {key} {value}"),
            Request::LayoutGet => "layout get".into(),
            Request::LayoutPreset(name) => format!("layout preset {name}"),
            Request::WindowMode(mode) => format!("wm mode {mode}"),
            Request::Modules => "modules".into(),
            Request::ModuleSet { kind, enabled } => {
                format!("module {} {kind}", if *enabled { "on" } else { "off" })
            }
            Request::Workspace(ws) => format!("workspace {ws}"),
            Request::Spawn(cmd) => format!("spawn {cmd}"),
            Request::Launcher(q) => match q {
                Some(q) => format!("launcher {q}"),
                None => "launcher".into(),
            },
            Request::Settings(action) => match action {
                Some(action) => format!("settings {action}"),
                None => "settings".into(),
            },
            Request::Files(action) => match action {
                Some(action) => format!("files {action}"),
                None => "files".into(),
            },
            Request::Notes(action) => match action {
                Some(action) => format!("notes {action}"),
                None => "notes".into(),
            },
            Request::Calc(action) => match action {
                Some(action) => format!("calc {action}"),
                None => "calc".into(),
            },
            Request::Tasks(action) => match action {
                Some(action) => format!("tasks {action}"),
                None => "tasks".into(),
            },
            Request::Gallery(action) => match action {
                Some(action) => format!("gallery {action}"),
                None => "gallery".into(),
            },
            Request::Game(action) => match action {
                Some(action) => format!("game {action}"),
                None => "game".into(),
            },
            Request::Lock => "lock".into(),
            Request::Screenshot(mode) => match mode {
                Some(mode) => format!("screenshot {mode}"),
                None => "screenshot".into(),
            },
            Request::Macro(line) => format!("macro {line}"),
            Request::Auto(name) => format!("auto {name}"),
            Request::KeysRaw(on) => format!("keys {}", if *on { "raw" } else { "free" }),
            Request::Recording(w) => format!("recording {w}"),
            Request::Osd(kind, v) => format!("osd {kind} {}", v * 100.0),
            Request::App(name, arg) => match arg {
                Some(arg) => format!("app {name} {arg}"),
                None => format!("app {name}"),
            },
            Request::Music(action) => match action {
                Some(action) => format!("music {action}"),
                None => "music".into(),
            },
            Request::Search(action) => match action {
                Some(action) => format!("search {action}"),
                None => "search".into(),
            },
            Request::Cc(action) => match action {
                Some(action) => format!("cc {action}"),
                None => "cc".into(),
            },
            Request::Drag => "drag".into(),
            Request::Dropped(files) => format!("dropped {}", files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\t")),
            Request::Tray(action) => match action {
                Some(action) => format!("tray {action}"),
                None => "tray".into(),
            },
            Request::AltTab(action) => match action {
                Some(action) => format!("alttab {action}"),
                None => "alttab".into(),
            },
            Request::DecorCfg { key, value } => {
                if key.is_empty() { "decorcfg".into() } else { format!("decorcfg {key} {value}") }
            }
            Request::FrameShadow(on) => format!("frameshadow {}", if *on { "on" } else { "off" }),
            Request::Decorkick => "decorkick".into(),
            Request::Window(action) => format!("window {action}"),
            Request::Open(what) => format!("open {what}"),
            Request::Notify { title, body } => format!("notify {title} {body}"),
        }
    }

    /// True when handling this request changes the persisted configuration.
    /// The compositor saves the config only for these, not for `stats` polls.
    pub fn mutates_config(&self) -> bool {
        matches!(
            self,
            Request::ThemeSeed(_)
                | Request::ThemeMode(_)
                | Request::ThemeVariant(_)
                | Request::ThemeDynamic(_)
                | Request::GlassSet { .. }
                | Request::BarSet { .. }
                | Request::LayoutPreset(_)
                | Request::WindowMode(_)
                | Request::ModuleSet { .. }
        )
    }

    /// Glass keys exposed on the CLI. Kept here so the compositor, the settings
    /// UI and `leafyctl` cannot drift apart.
    pub const GLASS_KEYS: &'static [&'static str] = &[
        "blur_radius",
        "blur_passes",
        "refraction",
        "dispersion",
        "thickness",
        "tint_strength",
        "opacity",
        "saturation",
        "brightness",
        "contrast",
        "noise",
        "edge_softness",
        "squircle",
    ];

    pub fn glass_value(&self, key: &str) -> Option<f32> {
        if let Request::GlassSet { key: k, value } = self {
            if k == key {
                return Some(*value);
            }
        }
        None
    }
}

fn parse_bool(s: &str) -> Result<bool, IpcError> {
    match s {
        "1" | "true" | "on" | "yes" => Ok(true),
        "0" | "false" | "off" | "no" => Ok(false),
        _ => Err(IpcError(format!("expected on/off, got `{s}`"))),
    }
}

/// Reply framing. `data` is always an object so clients can rely on `.field`.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub ok: bool,
    pub data: J,
}

impl Reply {
    pub fn ok(data: J) -> Self {
        Self { ok: true, data }
    }

    pub fn error(msg: impl Into<String>) -> Self {
        Self {
            ok: false,
            data: J::obj_from([("error", J::s(msg.into()))]),
        }
    }

    pub fn to_json(&self) -> String {
        J::obj_from([("ok", J::Bool(self.ok)), ("data", self.data.clone())]).to_json()
    }

    pub fn parse(line: &str) -> Option<Reply> {
        let v = crate::json::parse(line)?;
        Some(Reply {
            ok: v.get("ok")?.bool()?,
            data: v.get("data").cloned().unwrap_or(J::Null),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_glass_commands() {
        let r = Request::parse("glass refraction 0.42").unwrap();
        assert_eq!(
            r,
            Request::GlassSet {
                key: "refraction".into(),
                value: 0.42
            }
        );
        assert_eq!(Request::parse("glass").unwrap(), Request::GlassGet);
    }

    #[test]
    fn rejects_bad_numbers() {
        assert!(Request::parse("glass refraction fast").is_err());
        assert!(Request::parse("glass").is_ok());
    }

    #[test]
    fn parses_theme_and_bars() {
        assert_eq!(
            Request::parse("theme seed #22cc88").unwrap(),
            Request::ThemeSeed("#22cc88".into())
        );
        let bar = Request::parse("bar main edge left").unwrap();
        assert_eq!(
            bar,
            Request::BarSet {
                bar: "main".into(),
                key: "edge".into(),
                value: "left".into()
            }
        );
        assert_eq!(
            Request::parse("bar main autohide on").unwrap(),
            Request::BarSet {
                bar: "main".into(),
                key: "autohide".into(),
                value: "on".into()
            }
        );
    }

    #[test]
    fn spawn_keeps_arguments_with_spaces() {
        assert_eq!(
            Request::parse("spawn foot -e htop").unwrap(),
            Request::Spawn("foot -e htop".into())
        );
    }

    #[test]
    fn round_trips_every_request() {
        let samples = [
            Request::Ping,
            Request::Quit,
            Request::ThemeSeed("#123456".into()),
            Request::BarSet {
                bar: "main".into(),
                key: "align".into(),
                value: "start".into(),
            },
            Request::ModuleSet {
                kind: "clock".into(),
                enabled: false,
            },
            Request::Workspace(3),
            Request::Spawn("kitty".into()),
            Request::Notify {
                title: "Hi".into(),
                body: "there".into(),
            },
        ];
        for r in samples {
            assert_eq!(Request::parse(&r.to_line()).unwrap(), r, "{}", r.to_line());
        }
    }

    #[test]
    fn unknown_verbs_are_errors() {
        assert!(Request::parse("").is_err());
        assert!(Request::parse("frobnicate").is_err());
        assert!(Request::parse("theme brightness 3").is_err());
    }

    #[test]
    fn reply_frame_round_trip() {
        let r = Reply::ok(J::obj_from([("version", J::s("0.1.0"))]));
        let text = r.to_json();
        let back = Reply::parse(&text).unwrap();
        assert!(back.ok);
        assert_eq!(back.data.get("version").unwrap().str(), Some("0.1.0"));
        let err = Reply::error("nope");
        assert!(!Reply::parse(&err.to_json()).unwrap().ok);
    }

    #[test]
    fn glass_key_list_matches_set_handler() {
        let all = Request::GLASS_KEYS
            .iter()
            .filter(|k| Request::parse(&format!("glass {k} 1")).is_ok())
            .count();
        assert_eq!(all, Request::GLASS_KEYS.len());
    }
}
