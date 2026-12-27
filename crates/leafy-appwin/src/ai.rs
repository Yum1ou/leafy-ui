//! AI: a chat with a model, over an API (with the user's own key) or one
//! that runs on this computer, and the best known AI pages as web apps in
//! the system's colours. `leafy-app ai mini` is the small window the bar's
//! element opens.
//!
//! Nothing is sent before a message is: no provider is chosen at first, and
//! a model on this computer needs no network at all. Keys and chats stay in
//! `~/.local/share/leafyui/ai`, readable only by the user; a key goes to
//! curl through its standard input, never on a command line.

use crate::app::{session_request, sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Hits, Line, Scroll};
use crate::textedit::{clipboard_set, TextEdit};
use crate::ui::{self, glyph};
use leafy_core::appset::AI_SITES;
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use leafy_core::layout::Rect;
use leafy_render::Corners;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SPARK: char = '\u{e6a2}';
const GLOBE: char = '\u{e288}';
const GEAR: char = '\u{e270}';

// --------------------------------------------------------------- providers

#[derive(Clone, Copy, Debug, PartialEq)]
enum Speaks {
    /// `/chat/completions`: OpenAI and everybody who follows it.
    OpenAi,
    /// `/messages`.
    Anthropic,
}

struct Provider {
    id: &'static str,
    name: &'static str,
    base: &'static str,
    speaks: Speaks,
    /// On this computer: no key, no network.
    local: bool,
}

const fn p(id: &'static str, name: &'static str, base: &'static str) -> Provider {
    Provider { id, name, base, speaks: Speaks::OpenAi, local: false }
}

const PROVIDERS: &[Provider] = &[
    Provider { local: true, ..p("ollama", "Ollama", "http://127.0.0.1:11434/v1") },
    Provider { local: true, ..p("lmstudio", "LM Studio", "http://127.0.0.1:1234/v1") },
    Provider { local: true, ..p("llamacpp", "llama.cpp", "http://127.0.0.1:8080/v1") },
    p("openai", "OpenAI", "https://api.openai.com/v1"),
    Provider { speaks: Speaks::Anthropic, ..p("anthropic", "Claude", "https://api.anthropic.com/v1") },
    p("google", "Gemini", "https://generativelanguage.googleapis.com/v1beta/openai"),
    p("deepseek", "DeepSeek", "https://api.deepseek.com/v1"),
    p("mistral", "Mistral", "https://api.mistral.ai/v1"),
    p("xai", "Grok", "https://api.x.ai/v1"),
    p("groq", "Groq", "https://api.groq.com/openai/v1"),
    p("openrouter", "OpenRouter", "https://openrouter.ai/api/v1"),
    p("own", "Own address", ""),
];

fn provider(id: &str) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|p| p.id == id)
}

/// Plain HTTP only to this computer: a key must not travel unencrypted.
fn safe_base(url: &str) -> bool {
    if url.contains(|c: char| c.is_whitespace() || c.is_control() || c == '"' || c == '\\') {
        return false;
    }
    if url.starts_with("https://") {
        return url.len() > 10;
    }
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let host = rest.split('/').next().unwrap_or("");
    if host.contains('@') {
        return false;
    }
    let name = if let Some(v6) = host.strip_prefix('[') { v6.split(']').next().unwrap_or("") } else { host.split(':').next().unwrap_or("") };
    matches!(name, "127.0.0.1" | "localhost" | "::1")
}

// ------------------------------------------------------------------- files

fn dir() -> PathBuf {
    leafy_core::paths::data_dir().join("ai")
}

/// A file only the user can read, written whole or not at all.
fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    if let Some(d) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d)?;
    }
    let part = path.with_extension("part");
    let _ = std::fs::remove_file(&part);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&part)?.write_all(text.as_bytes())?;
    std::fs::rename(&part, path)
}

#[derive(Clone, Default, Debug, PartialEq)]
struct Setup {
    provider: String,
    /// Per provider: its key and the model last used.
    keys: Vec<(String, String)>,
    models: Vec<(String, String)>,
    own: String,
    /// Said to the model before every chat.
    system: String,
}

fn put(list: &mut Vec<(String, String)>, id: &str, v: &str) {
    list.retain(|k| k.0 != id);
    if !v.is_empty() {
        list.push((id.into(), v.into()));
    }
}

fn look(list: &[(String, String)], id: &str) -> String {
    list.iter().find(|k| k.0 == id).map(|k| k.1.clone()).unwrap_or_default()
}

impl Setup {
    fn from_json(j: &J) -> Setup {
        let s = |k: &str| j.get(k).and_then(J::str).unwrap_or("").to_string();
        let map = |k: &str| j.get(k).and_then(J::obj).map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.str()?.to_string()))).collect()).unwrap_or_default();
        Setup { provider: s("provider"), keys: map("keys"), models: map("models"), own: s("own"), system: s("system") }
    }
    fn to_json(&self) -> J {
        let map = |l: &[(String, String)]| J::Obj(l.iter().map(|(k, v)| (k.clone(), J::s(v.clone()))).collect());
        J::obj_from([("provider", J::s(self.provider.clone())), ("keys", map(&self.keys)), ("models", map(&self.models)), ("own", J::s(self.own.clone())), ("system", J::s(self.system.clone()))])
    }
    fn load() -> Setup {
        if cfg!(test) {
            return Setup::default();
        }
        std::fs::read_to_string(dir().join("setup.json")).ok().and_then(|s| json::parse(&s)).map(|j| Setup::from_json(&j)).unwrap_or_default()
    }
    fn save(&self) {
        if !cfg!(test) {
            if let Err(e) = write_private(&dir().join("setup.json"), &self.to_json().to_json()) {
                eprintln!("leafy-app: ai: {e}");
            }
        }
    }
    fn base(&self) -> String {
        match provider(&self.provider) {
            Some(p) if p.id == "own" => self.own.trim().trim_end_matches('/').to_string(),
            Some(p) => p.base.to_string(),
            None => String::new(),
        }
    }
    fn key(&self) -> String {
        look(&self.keys, &self.provider)
    }
    fn model(&self) -> String {
        look(&self.models, &self.provider)
    }
    fn ready(&self) -> bool {
        safe_base(&self.base()) && !self.model().is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Msg {
    mine: bool,
    text: String,
    /// Not an answer but what went wrong; not sent back to the model.
    failed: bool,
}

#[derive(Clone, Debug, Default)]
struct Chat {
    id: u64,
    msgs: Vec<Msg>,
}

impl Chat {
    fn title(&self) -> String {
        let first = self.msgs.iter().find(|m| m.mine).map(|m| m.text.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
        if first.is_empty() { t("New chat").into() } else { first.chars().take(60).collect() }
    }
    fn parse(id: u64, text: &str) -> Option<Chat> {
        let j = json::parse(text)?;
        let msgs = j.get("msgs")?.arr()?.iter().filter_map(|m| Some(Msg { mine: m.get("mine")?.bool()?, text: m.get("text")?.str()?.to_string(), failed: false })).collect();
        Some(Chat { id, msgs })
    }
    fn write(&self) -> String {
        let msgs = self.msgs.iter().filter(|m| !m.failed).map(|m| J::obj_from([("mine", J::Bool(m.mine)), ("text", J::s(m.text.clone()))])).collect();
        J::obj_from([("msgs", J::Arr(msgs))]).to_json()
    }
}

fn chats_dir() -> PathBuf {
    dir().join("chats")
}

fn load_chats() -> Vec<Chat> {
    if cfg!(test) {
        return Vec::new();
    }
    let mut out: Vec<Chat> = std::fs::read_dir(chats_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let id = e.path().file_stem()?.to_str()?.parse().ok()?;
            Chat::parse(id, &std::fs::read_to_string(e.path()).ok()?)
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.id));
    out
}

// ----------------------------------------------------------------- talking

/// One line of a curl config: `name = "value"`.
fn option(name: &str, value: &str) -> String {
    let v = value.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n").replace('\r', "\\r");
    format!("{name} = \"{v}\"\n")
}

fn headers(speaks: Speaks, key: &str) -> String {
    let mut out = option("header", "Content-Type: application/json");
    if speaks == Speaks::Anthropic {
        out += &option("header", "anthropic-version: 2023-06-01");
    }
    if !key.is_empty() {
        out += &match speaks {
            Speaks::OpenAi => option("header", &format!("Authorization: Bearer {key}")),
            Speaks::Anthropic => option("header", &format!("x-api-key: {key}")),
        };
    }
    out
}

fn body(speaks: Speaks, model: &str, system: &str, msgs: &[Msg]) -> String {
    let one = |role: &str, text: &str| J::obj_from([("role", J::s(role)), ("content", J::s(text))]);
    let mut list: Vec<J> = msgs.iter().filter(|m| !m.failed && !m.text.is_empty()).map(|m| one(if m.mine { "user" } else { "assistant" }, &m.text)).collect();
    let mut top = vec![("model", J::s(model)), ("stream", J::Bool(true))];
    if speaks == Speaks::Anthropic {
        top.push(("max_tokens", J::Num(8192.0)));
        if !system.is_empty() {
            top.push(("system", J::s(system)));
        }
    } else if !system.is_empty() {
        list.insert(0, one("system", system));
    }
    top.push(("messages", J::Arr(list)));
    J::obj_from(top).to_json()
}

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    /// The model thinks before it answers.
    Thinks,
    Failed(String),
}

fn error_in(j: &J) -> Option<String> {
    // Gemini's comes in a list.
    let j = j.arr().and_then(|a| a.first()).unwrap_or(j);
    let e = j.get("error")?;
    if *e == J::Null {
        return None;
    }
    Some(e.get("message").and_then(J::str).or_else(|| e.str()).unwrap_or("error").to_string())
}

/// What one line of the answer brings.
fn piece(speaks: Speaks, line: &str) -> Option<Piece> {
    let data = line.strip_prefix("data:")?.trim();
    if data == "[DONE]" {
        return None;
    }
    let j = json::parse(data)?;
    if let Some(e) = error_in(&j) {
        return Some(Piece::Failed(e));
    }
    let text = |v: Option<&J>| v.and_then(J::str).filter(|s| !s.is_empty()).map(str::to_string);
    match speaks {
        Speaks::OpenAi => {
            let d = j.get("choices")?.arr()?.first()?.get("delta")?;
            text(d.get("content")).map(Piece::Text).or_else(|| text(d.get("reasoning_content")).or_else(|| text(d.get("reasoning"))).map(|_| Piece::Thinks))
        }
        Speaks::Anthropic => {
            let d = j.get("delta")?;
            text(d.get("text")).map(Piece::Text).or_else(|| text(d.get("thinking")).map(|_| Piece::Thinks))
        }
    }
}

enum Heard {
    Line(String),
    End(Option<i32>),
}

/// curl, told what to do through its standard input.
struct Call {
    child: Child,
    rx: mpsc::Receiver<Heard>,
}

impl Call {
    fn start(config: String, seconds: u32) -> std::io::Result<Call> {
        let mut child = Command::new("curl")
            // First: the user's own curlrc stays out of it.
            .args(["-q", "-sS", "-N", "--proto", "=https,http", "--connect-timeout", "15", "--max-time", &seconds.to_string(), "--config", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (tx, rx) = mpsc::channel();
        let (mut stdin, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        std::thread::spawn(move || {
            if let Some(mut s) = stdin.take() {
                let _ = s.write_all(config.as_bytes());
            }
            let send = |line: String| tx.send(Heard::Line(line)).is_ok();
            for line in out.into_iter().flat_map(|o| std::io::BufReader::new(o).split(b'\n')).map_while(Result::ok) {
                if !send(String::from_utf8_lossy(&line).trim_end().to_string()) {
                    return;
                }
            }
            for line in err.into_iter().flat_map(|o| std::io::BufReader::new(o).lines()).map_while(Result::ok) {
                send(line);
            }
            let _ = tx.send(Heard::End(None));
        });
        Ok(Call { child, rx })
    }
    fn next(&mut self) -> Option<Heard> {
        match self.rx.try_recv() {
            Ok(Heard::End(_)) | Err(mpsc::TryRecvError::Disconnected) => Some(Heard::End(self.child.wait().ok().and_then(|s| s.code()))),
            Ok(h) => Some(h),
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ------------------------------------------------------------------ layout

/// A message cut into lines, kept until its text or the width changes.
#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text { lines: Vec<String>, bold: bool, indent: f32 },
    Code { lines: Vec<String>, whole: String },
}

struct Laid {
    len: usize,
    w: f32,
    parts: Vec<Part>,
}

/// Markdown as far as a chat needs it: headings, lists and code.
fn parts(text: &str, wrap: &dyn Fn(&str, bool, f32) -> Vec<String>, wrap_code: &dyn Fn(&str) -> Vec<String>) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    let mut code: Option<Vec<&str>> = None;
    let close = |code: Vec<&str>, out: &mut Vec<Part>| {
        out.push(Part::Code { lines: code.iter().flat_map(|l| wrap_code(l)).collect(), whole: code.join("\n") });
    };
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            match code.take() {
                Some(c) => close(c, &mut out),
                None => code = Some(Vec::new()),
            }
            continue;
        }
        if let Some(c) = &mut code {
            c.push(line);
            continue;
        }
        let bare = line.trim_start();
        if bare.is_empty() {
            continue;
        }
        let deep = ((line.len() - bare.len()) / 2).min(3) as f32;
        let (body, bold, indent) = if let Some(h) = bare.strip_prefix('#') {
            (h.trim_start_matches('#').trim().to_string(), true, 0.0)
        } else if let Some(b) = bare.strip_prefix("- ").or_else(|| bare.strip_prefix("* ")).or_else(|| bare.strip_prefix("• ")) {
            (format!("•  {b}"), false, 1.0 + deep)
        } else {
            (bare.to_string(), false, deep)
        };
        let plain = body.replace("**", "").replace('`', "");
        out.push(Part::Text { lines: wrap(&plain, bold, indent), bold, indent });
    }
    if let Some(c) = code {
        close(c, &mut out);
    }
    out
}

// --------------------------------------------------------------------- app

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Chat,
    Web,
    Model,
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(Tab),
    Chat(usize),
    DropChat(usize),
    New,
    Send,
    Stop,
    Copy(usize),
    CopyCode(usize, usize),
    Again,
    Whole,
    Provider(usize),
    Model(usize),
    Refresh,
    Site(usize),
}

pub struct Ai {
    mini: bool,
    tab: Tab,
    setup: Setup,
    chats: Vec<Chat>,
    at: usize,
    laid: Vec<Option<Laid>>,
    compose: TextEdit,
    typing: bool,
    compose_at: Rect,
    call: Option<Call>,
    speaks: Speaks,
    /// Lines that were no part of an answer: an error told in JSON.
    other: String,
    thinks: bool,
    asked: Instant,
    /// The answer grew: stay at its end.
    follow: bool,
    listing: Option<(Call, String)>,
    models: Vec<String>,
    note: String,
    copied: Option<(Hit, Instant)>,
    key: Line,
    own: Line,
    system: Line,
    find: Line,
    scroll: Scroll,
    side: Scroll,
    hits: Hits<Hit>,
    mine: leafy_core::appset::Mine,
}

impl Ai {
    pub fn new(mini: bool) -> Ai {
        let setup = Setup::load();
        let mut chats = load_chats();
        chats.insert(0, Chat { id: now_id(), msgs: Vec::new() });
        let mut compose = TextEdit::new("", true);
        compose.wrap = true;
        let mut ai = Ai {
            mini,
            tab: if setup.provider.is_empty() { Tab::Model } else { Tab::Chat },
            chats,
            at: 0,
            laid: Vec::new(),
            compose,
            typing: true,
            compose_at: Rect::default(),
            call: None,
            speaks: Speaks::OpenAi,
            other: String::new(),
            thinks: false,
            asked: Instant::now(),
            follow: true,
            listing: None,
            models: Vec::new(),
            note: String::new(),
            copied: None,
            key: Line::new("", "API key", '\u{e2d6}'),
            own: Line::new(&setup.own, "Address, for example http://127.0.0.1:8000/v1", GLOBE),
            system: Line::new(&setup.system, "Instructions for the model (optional)", glyph::PENCIL),
            find: Line::new("", "Find a model", glyph::MAGNIFYING_GLASS),
            scroll: Scroll::default(),
            side: Scroll::default(),
            hits: Hits::new(),
            mine: kit::mine(),
            setup,
        };
        ai.fill_key();
        if ai.tab == Tab::Model {
            ai.typing = false;
        }
        ai
    }

    fn fill_key(&mut self) {
        self.key.edit = TextEdit::new("", false);
    }

    fn chat(&self) -> &Chat {
        &self.chats[self.at]
    }

    fn open_tab(&mut self, tab: Tab) {
        self.keep_fields();
        self.tab = tab;
        self.scroll = Scroll::default();
        self.typing = tab == Tab::Chat;
        self.follow = true;
        self.note.clear();
        if tab == Tab::Model && self.models.is_empty() {
            self.list_models();
        }
    }

    /// Take what was typed on the page of models.
    fn keep_fields(&mut self) {
        let before = self.setup.clone();
        let key: String = self.key.text().chars().filter(|c| c.is_ascii_graphic()).collect();
        if !key.is_empty() {
            let id = self.setup.provider.clone();
            put(&mut self.setup.keys, &id, &key);
            self.fill_key();
        }
        self.setup.own = self.own.text().to_string();
        self.setup.system = self.system.text().to_string();
        if self.setup != before {
            self.setup.save();
        }
    }

    fn list_models(&mut self) {
        self.models.clear();
        self.listing = None;
        let (Some(p), base) = (provider(&self.setup.provider), self.setup.base()) else { return };
        if !safe_base(&base) || (!p.local && p.id != "own" && self.setup.key().is_empty()) {
            return;
        }
        let config = option("url", &format!("{base}/models")) + &headers(p.speaks, &self.setup.key());
        match Call::start(config, 20) {
            Ok(c) => {
                self.listing = Some((c, String::new()));
                self.note = t("Reading the list of models…").into();
            }
            Err(e) => self.note = e.to_string(),
        }
    }

    fn got_models(&mut self, text: &str, code: Option<i32>) {
        let j = json::parse(text);
        let mut ids: Vec<String> = j.as_ref().and_then(|j| j.get("data")).and_then(J::arr).into_iter().flatten().filter_map(|m| m.get("id")?.str()).map(|s| s.trim_start_matches("models/").to_string()).collect();
        ids.sort();
        ids.dedup();
        let local = provider(&self.setup.provider).is_some_and(|p| p.local);
        self.note = match () {
            _ if !ids.is_empty() => String::new(),
            _ if j.as_ref().and_then(error_in).is_some() => j.as_ref().and_then(error_in).unwrap_or_default(),
            _ if local && code == Some(7) => t("It is not running on this computer").into(),
            _ if j.is_some() => t("No models there yet").into(),
            _ => text.lines().last().unwrap_or(t("No answer")).chars().take(200).collect(),
        };
        if self.setup.model().is_empty() && ids.len() == 1 {
            self.pick_model(&ids[0].clone());
        }
        self.models = ids;
    }

    fn pick_model(&mut self, name: &str) {
        let id = self.setup.provider.clone();
        put(&mut self.setup.models, &id, name);
        self.setup.save();
    }

    fn send(&mut self) {
        let text = self.compose.text.trim().to_string();
        if text.is_empty() || self.call.is_some() {
            return;
        }
        if !self.setup.ready() {
            self.open_tab(Tab::Model);
            self.note = t("Choose a model first").into();
            return;
        }
        self.compose.set("");
        self.chats[self.at].msgs.push(Msg { mine: true, text, failed: false });
        self.ask();
    }

    fn ask(&mut self) {
        let Some(p) = provider(&self.setup.provider) else { return };
        self.speaks = p.speaks;
        let url = format!("{}/{}", self.setup.base(), if p.speaks == Speaks::Anthropic { "messages" } else { "chat/completions" });
        let body = body(p.speaks, &self.setup.model(), &self.setup.system, &self.chat().msgs);
        let config = option("url", &url) + &headers(p.speaks, &self.setup.key()) + &option("data-raw", &body);
        self.other.clear();
        self.thinks = false;
        self.asked = Instant::now();
        self.follow = true;
        self.chats[self.at].msgs.push(Msg::default());
        match Call::start(config, 900) {
            Ok(c) => self.call = Some(c),
            Err(e) => self.fail(e.to_string()),
        }
        self.keep_chat();
    }

    fn fail(&mut self, why: String) {
        self.call = None;
        let msgs = &mut self.chats[self.at].msgs;
        if msgs.last().is_some_and(|m| !m.mine && m.text.is_empty()) {
            msgs.pop();
        }
        msgs.push(Msg { mine: false, text: why, failed: true });
    }

    fn stop(&mut self) {
        self.call = None;
        let msgs = &mut self.chats[self.at].msgs;
        if msgs.last().is_some_and(|m| !m.mine && m.text.is_empty()) {
            msgs.pop();
        }
        self.keep_chat();
    }

    fn keep_chat(&self) {
        let c = self.chat();
        if cfg!(test) || c.msgs.is_empty() || !self.mine.on("ai_history") {
            return;
        }
        if let Err(e) = write_private(&chats_dir().join(format!("{}.json", c.id)), &c.write()) {
            eprintln!("leafy-app: ai: {e}");
        }
    }

    fn open_chat(&mut self, i: usize) {
        if self.call.is_some() {
            self.stop();
        }
        self.at = i.min(self.chats.len() - 1);
        self.laid.clear();
        self.scroll = Scroll::default();
        self.follow = true;
        self.tab = Tab::Chat;
        self.typing = true;
    }

    fn new_chat(&mut self) {
        if let Some(i) = self.chats.iter().position(|c| c.msgs.is_empty()) {
            return self.open_chat(i);
        }
        self.chats.insert(0, Chat { id: now_id(), msgs: Vec::new() });
        self.at += 1;
        self.open_chat(0);
    }

    fn drop_chat(&mut self, i: usize) {
        if self.at == i && self.call.is_some() {
            self.call = None;
        }
        let c = self.chats.remove(i);
        if !cfg!(test) {
            let _ = std::fs::remove_file(chats_dir().join(format!("{}.json", c.id)));
        }
        if self.at > i {
            self.at -= 1;
        } else if self.at == i {
            self.laid.clear();
            self.at = i.min(self.chats.len().saturating_sub(1));
        }
        if self.chats.is_empty() {
            self.chats.push(Chat { id: now_id(), msgs: Vec::new() });
            self.at = 0;
        }
    }

    fn act(&mut self, cx: &mut Cx, h: Hit) {
        match h {
            Hit::Tab(tab) => self.open_tab(tab),
            Hit::Chat(i) => self.open_chat(i),
            Hit::DropChat(i) => self.drop_chat(i),
            Hit::New => self.new_chat(),
            Hit::Send => self.send(),
            Hit::Stop => self.stop(),
            Hit::Copy(i) => {
                if let Some(m) = self.chat().msgs.get(i) {
                    clipboard_set(&m.text);
                    self.copied = Some((h, Instant::now()));
                }
            }
            Hit::CopyCode(i, k) => {
                if let Some(Part::Code { whole, .. }) = self.laid.get(i).and_then(|l| l.as_ref()).and_then(|l| l.parts.get(k)) {
                    clipboard_set(whole);
                    self.copied = Some((h, Instant::now()));
                }
            }
            Hit::Again => {
                let msgs = &mut self.chats[self.at].msgs;
                while msgs.last().is_some_and(|m| !m.mine) {
                    msgs.pop();
                }
                self.laid.clear();
                if self.call.is_none() && !self.chat().msgs.is_empty() {
                    self.ask();
                }
            }
            Hit::Whole => {
                self.keep_chat();
                session_request("app ai");
                cx.close = true;
            }
            Hit::Provider(i) => {
                self.keep_fields();
                self.setup.provider = PROVIDERS[i].id.into();
                self.setup.save();
                self.note.clear();
                self.find.edit = TextEdit::new("", false);
                self.list_models();
            }
            Hit::Model(i) => {
                if let Some(m) = self.models.get(i).cloned() {
                    self.pick_model(&m);
                }
            }
            Hit::Refresh => {
                self.keep_fields();
                self.list_models();
            }
            Hit::Site(i) => {
                // Through the shell, which colours the browser first.
                session_request(&format!("app ai {}", AI_SITES[i].0));
            }
        }
    }

    // -------------------------------------------------------------- paint

    fn paint_head(&mut self, ui: &mut Ui, area: Rect) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let (pad, h) = (16.0 * s, 40.0 * s);
        let y = area.y + 12.0 * s;
        if self.mini {
            let model = if self.setup.ready() { self.setup.model() } else { t("AI").to_string() };
            let list = [(glyph::PLUS, t("New chat"), false, true), (GEAR, t("Models"), self.tab == Tab::Model, true), (glyph::ARROWS_OUT, t("The whole app"), false, true)];
            let w = ui::tools_w(ui, h, list.len());
            let rects = ui::tools(ui, "head", area.right() - pad - w, y, h, &list);
            let model = ui::fit(ui, &model, ui::BOLD, 15.0, area.w - w - pad * 3.0 - 30.0 * s);
            ui::icon(ui, Rect::new(area.x + pad, y, 24.0 * s, h), SPARK, 20.0, c.primary);
            ui::label(ui, &model, ui::BOLD, 15.0, area.x + pad + 32.0 * s, y + h * 0.5, c.on_surface, area);
            let next = if self.tab == Tab::Model { Tab::Chat } else { Tab::Model };
            for (r, hit) in rects.into_iter().zip([Hit::New, Hit::Tab(next), Hit::Whole]) {
                self.hits.add(r, hit);
            }
        } else {
            let w = (440.0 * s).min(area.w - pad * 2.0);
            let tabs = [(t("Chat"), SPARK), (t("Web apps"), GLOBE), (t("Models"), GEAR)];
            let picked = [Tab::Chat, Tab::Web, Tab::Model].iter().position(|t| *t == self.tab).unwrap_or(0);
            let rects = ui::segmented(ui, "tabs", Rect::new(area.x + (area.w - w) * 0.5, y, w, h), &tabs, picked);
            for (r, tab) in rects.into_iter().zip([Tab::Chat, Tab::Web, Tab::Model]) {
                self.hits.add(r, Hit::Tab(tab));
            }
        }
        y + h + 12.0 * s
    }

    fn paint_side(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), ui.theme.card());
        let new = Rect::new(r.x + 10.0 * s, r.y + 10.0 * s, r.w - 20.0 * s, 42.0 * s);
        ui::pill_button(ui, "new", new, Some(glyph::PLUS), t("New chat"), true);
        self.hits.add(new, Hit::New);
        let list = Rect::new(r.x + 10.0 * s, new.bottom() + 10.0 * s, r.w - 20.0 * s, r.bottom() - new.bottom() - 20.0 * s);
        let (row, gap) = (40.0 * s, 3.0 * s);
        let shown: Vec<usize> = (0..self.chats.len()).filter(|i| !self.chats[*i].msgs.is_empty()).collect();
        self.side.fit(list, shown.len() as f32 * (row + gap));
        let start = ui.scene.cmds.len();
        for (k, i) in shown.iter().enumerate() {
            let b = Rect::new(list.x, list.y + k as f32 * (row + gap) - self.side.at, list.w, row);
            if b.bottom() < list.y || b.y > list.bottom() {
                continue;
            }
            let on = *i == self.at;
            let hov = ui.hover_mix(&format!("c{i}"), b);
            let corners = if on { Corners::uniform(row * 0.3) } else { ui::row_corners(k, shown.len(), 18.0 * s, 6.0 * s) };
            ui::pane(ui.scene, ui.theme, b, corners, if on { c.primary_container } else { ui.theme.control().mix(c.container_highest, hov) });
            let fg = if on { c.on_primary_container } else { c.on_surface };
            let bin = Rect::new(b.right() - 32.0 * s, b.y, 28.0 * s, b.h);
            let room = b.w - 24.0 * s - if hov > 0.3 { 24.0 * s } else { 0.0 };
            let name = ui::fit(ui, &self.chats[*i].title(), ui::REGULAR, 13.5, room);
            ui::label(ui, &name, ui::REGULAR, 13.5, b.x + 12.0 * s, b.y + b.h * 0.5, fg, list);
            self.hits.add_in(b, list, Hit::Chat(*i));
            if hov > 0.3 {
                ui::icon(ui, bin, glyph::TRASH, 15.0, fg.with_alpha(hov));
                self.hits.add_in(bin, list, Hit::DropChat(*i));
            }
        }
        crate::ui::clip_page(ui, start, list);
        self.side.bar(ui);
    }

    fn lay(&mut self, ui: &Ui, i: usize, w: f32) {
        let m = &self.chats[self.at].msgs[i];
        if self.laid.len() <= i {
            self.laid.resize_with(i + 1, || None);
        }
        if self.laid[i].as_ref().is_some_and(|l| l.len == m.text.len() && (l.w - w).abs() < 0.5) {
            return;
        }
        let s = ui.scale;
        let text = &*ui.text;
        let wrap = |line: &str, bold: bool, indent: f32| leafy_shell::notify::wrap_lines(text, line, if bold { ui::BOLD } else { ui::REGULAR }, 15.0 * s, w - indent * 14.0 * s, 0);
        // Code keeps its spaces: cut by characters.
        let code = |line: &str| {
            let line = line.replace('\t', "    ");
            let per = ((w - 24.0 * s) / text.measure("0", leafy_shell::fonts::MONO, 13.0 * s).max(1.0)).max(8.0) as usize;
            let all: Vec<char> = line.chars().collect();
            if all.is_empty() { vec![String::new()] } else { all.chunks(per).map(|c| c.iter().collect()).collect() }
        };
        let parts = if m.mine || m.failed {
            vec![Part::Text { lines: m.text.lines().flat_map(|l| if l.trim().is_empty() { vec![String::new()] } else { wrap(l, false, 0.0) }).collect(), bold: false, indent: 0.0 }]
        } else {
            parts(&m.text, &wrap, &code)
        };
        self.laid[i] = Some(Laid { len: m.text.len(), w, parts });
    }

    fn paint_chat(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        // The field grows with what is written, up to six lines.
        let line = (15.0 * s * 1.45).round();
        let lines = leafy_shell::notify::wrap_lines(ui.text, &self.compose.text, ui::REGULAR, 15.0 * s, area.w - 100.0 * s, 0).len().max(self.compose.text.matches('\n').count() + 1);
        let field_h = (lines.min(6) as f32 * line + 26.0 * s).max(50.0 * s);
        let field = Rect::new(area.x, area.bottom() - field_h, area.w, field_h);
        let list = Rect::new(area.x, area.y, area.w, field.y - area.y - 10.0 * s);

        let n = self.chat().msgs.len();
        let (px, step) = (15.0, 21.0 * s);
        let widest = (list.w * 0.82).min(720.0 * s);
        let mut heights = Vec::with_capacity(n);
        for i in 0..n {
            let mine = self.chats[self.at].msgs[i].mine;
            self.lay(ui, i, if mine { widest - 32.0 * s } else { (list.w - 8.0 * s).min(760.0 * s) });
            let h: f32 = self.laid[i].as_ref().unwrap().parts.iter().map(|p| part_h(p, step, s)).sum();
            let extra = if mine { 20.0 * s } else { 38.0 * s };
            heights.push(h.max(step) + extra + 14.0 * s);
        }
        let total: f32 = heights.iter().sum();
        self.scroll.fit(list, total);
        if self.follow {
            self.scroll.at = (total - list.h).max(0.0);
        }
        let start = ui.scene.cmds.len();
        if n == 0 {
            let hi = Rect::new(list.x, list.y + list.h * 0.5 - 60.0 * s, list.w, 40.0 * s);
            ui::icon(ui, hi, SPARK, 40.0, c.primary);
            let title = Rect::new(list.x, hi.bottom() + 10.0 * s, list.w, 30.0 * s);
            ui::label_centered(ui, t("What are we doing today?"), ui::BOLD, if self.mini { 18.0 } else { 24.0 }, title, c.on_surface);
            let model = if self.setup.ready() { format!("{} · {}", provider(&self.setup.provider).map_or("", |p| t(p.name)), self.setup.model()) } else { t("Choose a model first").into() };
            let model = ui::fit(ui, &model, ui::REGULAR, 13.0, list.w - 20.0 * s);
            ui::label_centered(ui, &model, ui::REGULAR, 13.0, Rect::new(list.x, title.bottom(), list.w, 24.0 * s), c.on_surface_variant);
        }
        let mut y = list.y - self.scroll.at;
        for i in 0..n {
            let h = heights[i];
            let top = y;
            y += h;
            if top > list.bottom() || y < list.y {
                continue;
            }
            let m = self.chats[self.at].msgs[i].clone();
            let laid = self.laid[i].take().expect("laid out above");
            let (x, ink) = if m.mine {
                let wide = laid.parts.iter().filter_map(|p| if let Part::Text { lines, .. } = p { Some(lines) } else { None }).flatten().map(|l| kit::text_width(ui, l, ui::REGULAR, px)).fold(0.0, f32::max);
                let b = Rect::new(list.right() - wide - 32.0 * s, top, wide + 32.0 * s, h - 14.0 * s);
                let r = (22.0 * s).min(b.h * 0.5);
                ui::pane(ui.scene, ui.theme, b, Corners { tl: r, tr: r, bl: r, br: 6.0 * s }, c.primary_container);
                (b.x + 16.0 * s, c.on_primary_container)
            } else {
                (list.x + 4.0 * s, if m.failed { c.error } else { c.on_surface })
            };
            let mut ty = top + if m.mine { 10.0 * s } else { 0.0 };
            if !m.mine && m.text.is_empty() {
                let wait = if self.thinks { t("Thinking…") } else { t("Writing…") };
                let pulse = 0.55 + 0.45 * (self.asked.elapsed().as_secs_f32() * 4.0).sin().abs();
                ui::icon(ui, Rect::new(x, ty, 20.0 * s, step), SPARK, 16.0, c.primary.with_alpha(pulse));
                ui::label(ui, wait, ui::REGULAR, 14.0, x + 28.0 * s, ty + step * 0.5, c.on_surface_variant, list);
            }
            for (k, p) in laid.parts.iter().enumerate() {
                let ph = part_h(p, step, s);
                match p {
                    Part::Text { lines, bold, indent } => {
                        for (l, line) in lines.iter().enumerate() {
                            let mid = ty + (l as f32 + 0.5) * step;
                            if mid > list.y - step && mid < list.bottom() + step {
                                let hang = if l > 0 && *indent >= 1.0 { 14.0 * s } else { 0.0 };
                                ui::label(ui, line, if *bold { ui::BOLD } else { ui::REGULAR }, px, x + indent * 14.0 * s + hang, mid, ink, list);
                            }
                        }
                    }
                    Part::Code { lines, .. } => {
                        let b = Rect::new(x, ty + 2.0 * s, (list.w - 8.0 * s).min(760.0 * s), ph - 10.0 * s);
                        ui::pane(ui.scene, ui.theme, b, Corners::uniform(16.0 * s), ui.theme.card());
                        for (l, line) in lines.iter().enumerate() {
                            let mid = b.y + 12.0 * s + (l as f32 + 0.5) * 18.0 * s;
                            if mid > list.y - step && mid < list.bottom() + step {
                                ui::label(ui, line, leafy_shell::fonts::MONO, 13.0, b.x + 12.0 * s, mid, c.on_surface, list);
                            }
                        }
                        let hit = Hit::CopyCode(i, k);
                        let done = self.copied.as_ref().is_some_and(|x| x.0 == hit);
                        let r = Rect::new(b.right() - 36.0 * s, b.y + 6.0 * s, 30.0 * s, 30.0 * s);
                        ui::icon_button(ui, &format!("code{i}.{k}"), r, if done { glyph::CHECK } else { glyph::COPY }, done, true);
                        self.hits.add_in(r, list, hit);
                    }
                }
                ty += ph;
            }
            let busy = self.call.is_some() && i + 1 == n;
            if !m.mine && !busy {
                let hit = Hit::Copy(i);
                let done = self.copied.as_ref().is_some_and(|x| x.0 == hit);
                let mut tools = vec![(if done { glyph::CHECK } else { glyph::COPY }, t("Copy"), done, true)];
                let mut acts = vec![hit];
                if i + 1 == n {
                    tools.push((glyph::ROTATE, t("Once more"), false, true));
                    acts.push(Hit::Again);
                }
                for (r, a) in ui::tools(ui, &format!("m{i}"), x, ty + 6.0 * s, 28.0 * s, &tools).into_iter().zip(acts) {
                    self.hits.add_in(r, list, a);
                }
            }
            self.laid[i] = Some(laid);
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);

        // The field, and the button in it.
        let radius = (field.h * 0.5).min(26.0 * s);
        if self.typing {
            ui.scene.push_solid(field, radius, c.primary);
            let w = 2.0 * s;
            ui.scene.push_solid(Rect::new(field.x + w, field.y + w, field.w - 2.0 * w, field.h - 2.0 * w), radius - w, c.container_highest);
        } else {
            ui::pane(ui.scene, ui.theme, field, Corners::uniform(radius), ui.theme.control());
        }
        let inside = Rect::new(field.x + 20.0 * s, field.y + 13.0 * s, field.w - 84.0 * s, field.h - 26.0 * s);
        self.compose.paint(inside, ui::REGULAR, 15.0 * s, c.on_surface, t("Write a message"), self.typing, ui.theme, ui.text, ui.quads, ui.scene, s);
        self.compose_at = field;
        let d = 38.0 * s;
        let b = Rect::new(field.right() - d - 6.0 * s, field.bottom() - d - 6.0 * s, d, d);
        let busy = self.call.is_some();
        let can = busy || !self.compose.text.trim().is_empty();
        let k = ui.press_scale("send", b);
        let b2 = ui::scaled(b, k);
        ui::pane(ui.scene, ui.theme, b2, Corners::uniform(b2.h * if busy { 0.3 } else { 0.5 }), if can { c.primary } else { ui.theme.control() });
        if busy {
            let q = ui::scaled(b2, 0.32);
            ui.scene.push_solid(q, 3.0 * s, c.on_primary);
        } else {
            ui::icon(ui, b2, glyph::ARROW_UP, 18.0, if can { c.on_primary } else { c.on_surface.with_alpha(0.4) });
        }
        self.hits.add(b, if busy { Hit::Stop } else { Hit::Send });
    }

    fn paint_web(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let gap = 10.0 * s;
        let cols = ((area.w + gap) / (210.0 * s + gap)).floor().clamp(1.0, 4.0) as usize;
        let w = (area.w - gap * (cols as f32 - 1.0)) / cols as f32;
        let h = 76.0 * s;
        let note = 44.0 * s;
        self.scroll.fit(area, AI_SITES.len().div_ceil(cols) as f32 * (h + gap) + note);
        let start = ui.scene.cmds.len();
        ui::label(ui, t("Each opens in its own window, in the system's colours, with your account there."), ui::REGULAR, 13.0, area.x + 4.0 * s, area.y + 14.0 * s - self.scroll.at, c.on_surface_variant, area);
        for (i, (_, name, url)) in AI_SITES.iter().enumerate() {
            let r = Rect::new(area.x + (i % cols) as f32 * (w + gap), area.y + note + (i / cols) as f32 * (h + gap) - self.scroll.at, w, h);
            let hov = ui.hover_mix(&format!("w{i}"), r);
            let k = ui.press_scale(&format!("w{i}"), r);
            let k = 1.0 + (k - 1.0) * 0.4;
            let d = ui::scaled(r, k);
            ui::pane(ui.scene, ui.theme, d, Corners::uniform(22.0 * s), ui.theme.card().mix(c.container_highest, hov));
            let disc = Rect::new(d.x + 14.0 * s, d.y + (d.h - 44.0 * s) * 0.5, 44.0 * s, 44.0 * s);
            let tint = ui::tint(ui.theme, i);
            ui.scene.push_solid(disc, disc.w * 0.5, tint.with_alpha(0.22));
            ui::label_centered(ui, &name.chars().take(1).collect::<String>(), ui::BOLD, 20.0, disc, tint);
            let x = disc.right() + 12.0 * s;
            let label = ui::fit(ui, name, ui::BOLD, 15.0, d.right() - x - 10.0 * s);
            ui::label(ui, &label, ui::BOLD, 15.0, x, d.y + d.h * 0.5 - 10.0 * s, c.on_surface, area);
            let host = url.trim_start_matches("https://").split('/').next().unwrap_or("").trim_start_matches("www.");
            let host = ui::fit(ui, host, ui::REGULAR, 12.0, d.right() - x - 10.0 * s);
            ui::label(ui, &host, ui::REGULAR, 12.0, x, d.y + d.h * 0.5 + 11.0 * s, c.on_surface_variant, area);
            self.hits.add_in(r, area, Hit::Site(i));
        }
        ui.scene.clip_from(start, area);
        self.scroll.bar(ui);
    }

    fn paint_models(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let start = ui.scene.cmds.len();
        let mut hits = Hits::new();
        let mut y = area.y - self.scroll.at;
        let head = |ui: &mut Ui, y: &mut f32, text: &str| {
            ui::label(ui, text, ui::BOLD, 13.0, area.x + 4.0 * s, *y + 12.0 * s, c.primary, area);
            *y += 28.0 * s;
        };
        let chosen = PROVIDERS.iter().position(|p| p.id == self.setup.provider);
        for (title, local) in [("On this computer: private, works without the network", true), ("Over the network, with your own key", false)] {
            head(ui, &mut y, t(title));
            let mut x = area.x;
            for (i, p) in PROVIDERS.iter().enumerate().filter(|(_, p)| p.local == local) {
                let w = kit::text_width(ui, t(p.name), ui::BOLD, 14.0) + 34.0 * s;
                if x + w > area.right() && x > area.x {
                    x = area.x;
                    y += 44.0 * s;
                }
                let r = Rect::new(x, y, w, 38.0 * s);
                let on = chosen == Some(i);
                let hov = ui.hover_mix(&format!("p{i}"), r);
                let mix = ui.fx.mix(&format!("p{i}:on"), on as u8 as f32);
                ui::pane(ui.scene, ui.theme, r, Corners::uniform(r.h * (0.5 - 0.2 * mix)), ui.theme.control().mix(c.container_highest, hov).mix(c.primary, mix));
                ui::label_centered(ui, t(p.name), ui::BOLD, 14.0, r, c.on_surface.mix(c.on_primary, mix));
                hits.add(r, Hit::Provider(i));
                x += w + 6.0 * s;
            }
            y += 52.0 * s;
        }
        for f in [&mut self.key, &mut self.own, &mut self.find, &mut self.system] {
            f.place(Rect::default());
        }
        if let Some(p) = chosen.map(|i| &PROVIDERS[i]) {
            let field = |y: f32| Rect::new(area.x, y, area.w, 44.0 * s);
            if p.id == "own" {
                self.own.paint(ui, "own", field(y));
                y += 52.0 * s;
            }
            if !p.local {
                let has = !self.setup.key().is_empty();
                self.key.paint(ui, "key", field(y));
                y += 50.0 * s;
                let said = if has { t("A key is saved. Type another to replace it.") } else { t("The key stays on this computer, in a file only you can read.") };
                ui::label(ui, said, ui::REGULAR, 12.5, area.x + 6.0 * s, y + 6.0 * s, c.on_surface_variant, area);
                y += 26.0 * s;
            }
            head(ui, &mut y, t("Model"));
            let b = Rect::new(area.right() - 44.0 * s, y, 44.0 * s, 44.0 * s);
            ui::icon_button(ui, "refresh", b, glyph::ROTATE, false, true);
            hits.add(b, Hit::Refresh);
            self.find.paint(ui, "find", Rect::new(area.x, y, area.w - 52.0 * s, 44.0 * s));
            y += 54.0 * s;
            if !self.note.is_empty() {
                for line in leafy_shell::notify::wrap_lines(ui.text, &self.note, ui::REGULAR, 13.5 * s, area.w - 12.0 * s, 4) {
                    ui::label(ui, &line, ui::REGULAR, 13.5, area.x + 6.0 * s, y + 9.0 * s, c.on_surface_variant, area);
                    y += 20.0 * s;
                }
                y += 6.0 * s;
            }
            let want = self.find.text().to_lowercase();
            let now = self.setup.model();
            let mut shown: Vec<(usize, &String)> = self.models.iter().enumerate().filter(|(_, m)| want.is_empty() || m.to_lowercase().contains(&want)).collect();
            shown.sort_by_key(|(_, m)| **m != now);
            let row = 42.0 * s;
            let n = shown.len();
            for (k, (i, m)) in shown.into_iter().enumerate() {
                let r = Rect::new(area.x, y, area.w, row);
                y += row + 3.0 * s;
                if r.bottom() < area.y || r.y > area.bottom() {
                    continue;
                }
                let on = *m == now;
                let hov = ui.hover_mix(&format!("mo{i}"), r);
                let corners = if on { Corners::uniform(row * 0.3) } else { ui::row_corners(k, n, 20.0 * s, 6.0 * s) };
                ui::pane(ui.scene, ui.theme, r, corners, if on { c.primary } else { ui.theme.control().mix(c.container_highest, hov) });
                let name = ui::fit(ui, m, ui::REGULAR, 14.0, r.w - 60.0 * s);
                ui::label(ui, &name, ui::REGULAR, 14.0, r.x + 18.0 * s, r.y + r.h * 0.5, if on { c.on_primary } else { c.on_surface }, area);
                if on {
                    ui::icon(ui, Rect::new(r.right() - 40.0 * s, r.y, 24.0 * s, r.h), glyph::CHECK, 16.0, c.on_primary);
                }
                hits.add(r, Hit::Model(i));
            }
            y += 12.0 * s;
            head(ui, &mut y, t("Instructions"));
            self.system.paint(ui, "system", field(y));
            y += 60.0 * s;
        } else {
            ui::label(ui, t("Nothing is sent anywhere until you choose and write."), ui::REGULAR, 13.5, area.x + 4.0 * s, y + 10.0 * s, c.on_surface_variant, area);
            y += 40.0 * s;
        }
        let content = y + self.scroll.at - area.y;
        self.hits.extend_in(hits, area);
        ui.scene.clip_from(start, area);
        self.scroll.fit(area, content);
        self.scroll.bar(ui);
    }
}

fn part_h(p: &Part, step: f32, s: f32) -> f32 {
    match p {
        Part::Text { lines, .. } => lines.len() as f32 * step + 6.0 * s,
        Part::Code { lines, .. } => (lines.len() as f32 * 18.0 * s + 24.0 * s).max(42.0 * s) + 12.0 * s,
    }
}

fn now_id() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl App for Ai {
    fn app_id(&self) -> &'static str {
        if self.mini { "leafy-ai-mini" } else { "leafy-ai" }
    }
    fn title(&self) -> String {
        t("AI").into()
    }
    fn size(&self) -> (u32, u32) {
        if self.mini { (420, 600) } else { (980, 700) }
    }
    fn min_size(&self) -> (u32, u32) {
        (340, 380)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let top = self.paint_head(ui, area);
        let pad = 16.0 * s;
        let mut body = Rect::new(area.x + pad, top, area.w - pad * 2.0, area.bottom() - top - pad);
        match self.tab {
            Tab::Chat => {
                if !self.mini && area.w > 760.0 * s {
                    let side = Rect::new(body.x, body.y, 230.0 * s, body.h);
                    self.paint_side(ui, side);
                    body.x += side.w + 16.0 * s;
                    body.w -= side.w + 16.0 * s;
                }
                // A readable width, in the middle.
                let w = body.w.min(860.0 * s);
                body.x += (body.w - w) * 0.5;
                body.w = w;
                self.paint_chat(ui, body);
            }
            Tab::Web => self.paint_web(ui, body),
            Tab::Model => {
                let w = body.w.min(720.0 * s);
                body.x += (body.w - w) * 0.5;
                body.w = w;
                self.paint_models(ui, body);
            }
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        cx.redraw();
        if self.tab == Tab::Chat {
            if self.side.event(cx, ev) {
                return;
            }
            // Dragging in the field selects.
            if matches!(ev, Ev::Move(..)) && self.typing {
                if let Ev::Move(x, y) = ev {
                    if self.compose.drag(cx.text, *x, *y) {
                        return;
                    }
                }
            }
        }
        if self.scroll.event(cx, ev) {
            // Scrolled away from the end: the answer may grow without us.
            let end = self.scroll.at;
            let mut probe = Cx { theme: cx.theme, text: cx.text, scale: cx.scale, repaint: false, close: false, cursor: cx.cursor, ctrl: false, shift: false };
            let (x, y) = (self.scroll.area.x + 1.0, self.scroll.area.y + 1.0);
            self.scroll.event(&mut probe, &Ev::Scroll { x, y, dx: 0.0, dy: 1.0 });
            self.follow = self.scroll.at - end < 24.0 * cx.scale;
            self.scroll.at = end;
            return;
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if self.tab == Tab::Chat {
                    self.typing = self.compose_at.contains(*x, *y) && !matches!(self.hits.at(*x, *y), Some(Hit::Send | Hit::Stop));
                    if self.typing {
                        self.compose.press(cx.text, *x, *y, cx.shift, false);
                    }
                } else if self.tab == Tab::Model {
                    for f in [&mut self.key, &mut self.own, &mut self.find, &mut self.system] {
                        f.press(cx, *x, *y);
                    }
                }
            }
            Ev::Up { x, y, button } if *button == BTN_LEFT => {
                self.compose.release();
                if !self.scroll.dragged() && !(self.side.dragged() && self.tab == Tab::Chat) {
                    if let Some(h) = self.hits.at(*x, *y) {
                        self.act(cx, h);
                    }
                }
            }
            Ev::Key(k) if self.tab == Tab::Chat => match k.sym {
                sym::ESCAPE if self.call.is_some() => self.stop(),
                sym::ESCAPE if self.mini => cx.close = true,
                sym::RETURN | sym::KP_ENTER if !k.shift => {
                    if !k.repeat {
                        self.send();
                    }
                }
                _ if k.ctrl && k.sym == 'n' as u32 => self.new_chat(),
                _ => {
                    self.typing = true;
                    let k = if matches!(k.sym, sym::RETURN | sym::KP_ENTER) { crate::app::Key { sym: sym::RETURN, shift: false, ..k.clone() } } else { k.clone() };
                    self.compose.key(cx.text, &k);
                }
            },
            Ev::Key(k) if self.tab == Tab::Model => {
                let mut took = false;
                for f in [&mut self.key, &mut self.own, &mut self.find, &mut self.system] {
                    took |= f.key(cx, k);
                }
                if !took {
                    match k.sym {
                        sym::RETURN | sym::KP_ENTER if self.key.focused || self.own.focused => {
                            self.keep_fields();
                            self.list_models();
                        }
                        sym::ESCAPE => self.open_tab(Tab::Chat),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.tab == Tab::Chat && self.call.is_some() && self.chat().msgs.last().is_some_and(|m| m.text.is_empty())
    }

    fn wakeup(&self) -> Option<Duration> {
        if self.call.is_some() || self.listing.is_some() {
            return Some(Duration::from_millis(40));
        }
        self.copied.as_ref().map(|_| Duration::from_millis(300))
    }

    fn poll(&mut self) -> bool {
        let mut new = false;
        if self.copied.as_ref().is_some_and(|c| c.1.elapsed() > Duration::from_millis(1400)) {
            self.copied = None;
            new = true;
        }
        while let Some(h) = self.listing.as_mut().and_then(|l| l.0.next()) {
            new = true;
            match h {
                Heard::Line(l) => {
                    let text = &mut self.listing.as_mut().expect("listing").1;
                    text.push_str(&l);
                    text.push('\n');
                }
                Heard::End(code) => {
                    let (_, text) = self.listing.take().expect("listing");
                    self.got_models(text.trim(), code);
                }
            }
        }
        while let Some(h) = self.call.as_mut().and_then(|c| c.next()) {
            new = true;
            match h {
                Heard::Line(l) => match piece(self.speaks, &l) {
                    Some(Piece::Text(more)) => {
                        if let Some(m) = self.chats[self.at].msgs.last_mut() {
                            m.text.push_str(&more);
                        }
                    }
                    Some(Piece::Thinks) => self.thinks = true,
                    Some(Piece::Failed(e)) => {
                        self.fail(e);
                        self.keep_chat();
                    }
                    None if !l.is_empty() && !l.starts_with("data:") && !l.starts_with("event:") && !l.starts_with(':') => {
                        self.other.push_str(&l);
                        self.other.push('\n');
                    }
                    None => {}
                },
                Heard::End(code) => {
                    self.call = None;
                    if self.chat().msgs.last().is_some_and(|m| !m.mine && m.text.is_empty()) {
                        let told = json::parse(self.other.trim()).as_ref().and_then(error_in);
                        let local = provider(&self.setup.provider).is_some_and(|p| p.local);
                        self.fail(match (told, code) {
                            (Some(e), _) => e,
                            (_, Some(7)) if local => t("It is not running on this computer").into(),
                            _ => self.other.lines().last().unwrap_or(t("No answer")).chars().take(300).collect(),
                        });
                    }
                    self.keep_chat();
                }
            }
        }
        new
    }

    fn closing(&mut self) {
        self.keep_fields();
        self.keep_chat();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_come_in_pieces_from_both_kinds_of_api() {
        let o = |l| piece(Speaks::OpenAi, l);
        assert_eq!(o(r#"data: {"choices":[{"delta":{"content":"Cze\u015b\u0107"}}]}"#), Some(Piece::Text("Cześć".into())));
        assert_eq!(o(r#"data: {"choices":[{"delta":{"reasoning_content":"hm","content":null}}]}"#), Some(Piece::Thinks));
        assert_eq!(o("data: [DONE]"), None);
        assert_eq!(o(r#"data: {"error":{"message":"No credit"}}"#), Some(Piece::Failed("No credit".into())));
        let a = |l| piece(Speaks::Anthropic, l);
        assert_eq!(a("event: content_block_delta"), None);
        assert_eq!(a(r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#), Some(Piece::Text("Hi".into())));
        assert_eq!(a(r#"data: {"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#), Some(Piece::Failed("Overloaded".into())));
        assert_eq!(a(r#"data: {"type":"message_stop"}"#), None);
        assert_eq!(error_in(&json::parse(r#"[{"error":{"message":"Bad key"}}]"#).unwrap()), Some("Bad key".into()));
    }

    #[test]
    fn a_message_is_sent_whole_and_nothing_slips_into_curls_options() {
        let msgs = [Msg { mine: true, text: "a \"b\"\nurl = \"http://x\" \\".into(), failed: false }, Msg { failed: true, text: "broken".into(), mine: false }];
        for speaks in [Speaks::OpenAi, Speaks::Anthropic] {
            let b = body(speaks, "m", "be brief", &msgs);
            let j = json::parse(&b).unwrap();
            let list = j.get("messages").unwrap().arr().unwrap();
            assert_eq!(list.last().unwrap().get("content").unwrap().str(), Some(msgs[0].text.as_str()));
            assert!(!b.contains("broken"));
            assert_eq!(list.len(), if speaks == Speaks::OpenAi { 2 } else { 1 });
            let line = option("data-raw", &b);
            assert_eq!(line.matches('\n').count(), 1, "one line, one option");
        }
        assert!(headers(Speaks::Anthropic, "k").contains("x-api-key: k") && headers(Speaks::OpenAi, "").lines().count() == 1);
    }

    #[test]
    fn a_key_goes_only_where_it_is_safe() {
        for good in ["https://api.openai.com/v1", "http://127.0.0.1:11434/v1", "http://localhost:8080", "http://[::1]:80/v1"] {
            assert!(safe_base(good), "{good}");
        }
        for bad in ["", "http://example.com/v1", "http://127.0.0.1.evil.com/", "http://localhost@evil.com/", "ftp://x", "https://a b", "https://a\"\nurl=x"] {
            assert!(!safe_base(bad), "{bad}");
        }
        assert!(PROVIDERS.iter().filter(|p| p.id != "own").all(|p| safe_base(p.base)));
    }

    #[test]
    fn code_lists_and_headings_are_told_apart() {
        let wrap = |s: &str, _: bool, _: f32| vec![s.to_string()];
        let code = |s: &str| vec![s.to_string()];
        let p = parts("# Title\nSome **bold** text\n\n- one\n  - two\n```rust\nfn a() {\n    1\n}\n```\nend\n```\nopen", &wrap, &code);
        assert_eq!(p.len(), 7);
        assert_eq!(p[0], Part::Text { lines: vec!["Title".into()], bold: true, indent: 0.0 });
        assert_eq!(p[1], Part::Text { lines: vec!["Some bold text".into()], bold: false, indent: 0.0 });
        assert!(matches!(&p[3], Part::Text { indent, .. } if *indent == 2.0));
        assert!(matches!(&p[4], Part::Code { whole, .. } if whole == "fn a() {\n    1\n}"));
        assert!(matches!(&p[6], Part::Code { whole, .. } if whole == "open"), "an answer still being written");
    }

    #[test]
    fn a_chat_and_the_setup_survive_the_disk() {
        let c = Chat { id: 7, msgs: vec![Msg { mine: true, text: "Hej\n„tak”".into(), failed: false }, Msg { mine: false, text: "```\nx\n```".into(), failed: false }] };
        assert_eq!(Chat::parse(7, &c.write()).unwrap().msgs, c.msgs);
        let mut s = Setup { provider: "openai".into(), system: "short".into(), ..Default::default() };
        put(&mut s.keys, "openai", "sk-1");
        put(&mut s.models, "openai", "m");
        assert_eq!(Setup::from_json(&json::parse(&s.to_json().to_json()).unwrap()), s);
        assert!(s.ready());
        let path = std::env::temp_dir().join(format!("leafy-ai-{}/setup.json", std::process::id()));
        write_private(&path, "{}").unwrap();
        write_private(&path, "{ }").unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
