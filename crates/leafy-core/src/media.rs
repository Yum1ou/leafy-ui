//! Now-playing state.
//!
//! LeafyUI does not decode audio and does not own the player; it reads MPRIS
//! through `playerctl`. Keeping the parsing here means the bar, the Now Playing
//! window and the tests all agree on the same five fields, and a player that
//! prints garbage simply shows nothing instead of panicking.

#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub title: String,
    pub artist: String,
    /// Optional lyrics supplied by the caller (e.g. an LRCLIB fetch done by
    /// the compositor). Empty means "no lyrics" — the panel hides the section
    /// instead of showing a placeholder. `parse` never fills this: playerctl
    /// does not provide lyrics.
    pub lyrics: String,
    /// Playback position, 0..1. Zero when the length is unknown.
    pub progress: f32,
    pub playing: bool,
    /// Seconds since playback started, for a live progress bar.
    pub position: f64,
    /// Track length in seconds; zero when unknown (radio streams).
    pub length: f64,
    /// The player's shuffle switch (false when it has none).
    pub shuffle: bool,
    pub repeat: Repeat,
    /// The cover as a local file, when the player gives one.
    pub art: String,
    /// The player's own name (`playerctl -p`).
    pub player: String,
    /// The song itself, when it is a local file.
    pub file: String,
}

/// MPRIS `LoopStatus`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    /// The whole queue (MPRIS "Playlist").
    All,
    /// The current track again and again.
    One,
}

impl Repeat {
    /// The next state a repeat button steps to, as `playerctl loop` wants it.
    pub fn next(self) -> (Repeat, &'static str) {
        match self {
            Repeat::Off => (Repeat::All, "Playlist"),
            Repeat::All => (Repeat::One, "Track"),
            Repeat::One => (Repeat::Off, "None"),
        }
    }
}

impl Default for Media {
    fn default() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            lyrics: String::new(),
            progress: 0.0,
            playing: false,
            position: 0.0,
            length: 0.0,
            shuffle: false,
            repeat: Repeat::Off,
            art: String::new(),
            player: String::new(),
            file: String::new(),
        }
    }
}

impl Media {
    pub fn is_empty(&self) -> bool {
        self.title.is_empty()
    }

    /// Title plus artist, in the order a bar wants to read it.
    pub fn summary(&self) -> String {
        match (self.title.is_empty(), self.artist.is_empty()) {
            (false, false) => format!("{} — {}", self.artist, self.title),
            (false, true) => self.title.clone(),
            (true, false) => self.artist.clone(),
            (true, true) => String::new(),
        }
    }

    /// Advance the local clock while a track plays, so the bar moves between
    /// the one-second polls. The poll corrects any drift.
    pub fn advance(&mut self, dt: f32) {
        if !self.playing || self.length <= 0.0 {
            return;
        }
        self.position = (self.position + dt as f64).min(self.length);
        self.progress = (self.position / self.length).clamp(0.0, 1.0) as f32;
    }

    /// Parse `playerctl metadata --format` output. The format is fixed by
    /// `MEDIA_FORMAT`; missing lines are tolerated because players disagree
    /// about which fields exist.
    /// One line of `MEDIA_LINE_FORMAT`.
    pub fn parse_line(line: &str) -> Self {
        Self::parse(&line.replace('\u{1f}', "\n"))
    }

    pub fn parse(text: &str) -> Self {
        let mut media = Media::default();
        let mut lines = text.lines();
        media.title = lines.next().unwrap_or("").trim().to_string();
        media.artist = lines.next().unwrap_or("").trim().to_string();
        // playerctl prints both of these in microseconds (`{{position}}` and
        // MPRIS' `mpris:length`); everything else in LeafyUI wants seconds.
        let seconds = |line: Option<&str>| {
            line.and_then(|line| line.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map_or(0.0, |micros| micros / MICROS_PER_SECOND)
        };
        media.position = seconds(lines.next());
        media.length = seconds(lines.next());
        let status = lines.next().unwrap_or("").trim().to_ascii_lowercase();
        media.playing = status == "playing";
        let shuffle = lines.next().unwrap_or("").trim().to_ascii_lowercase();
        media.shuffle = matches!(shuffle.as_str(), "true" | "on" | "1");
        media.repeat = match lines.next().unwrap_or("").trim().to_ascii_lowercase().as_str() {
            "playlist" => Repeat::All,
            "track" => Repeat::One,
            _ => Repeat::Off,
        };
        media.art = lines.next().and_then(|l| l.trim().strip_prefix("file://")).map(unescape).unwrap_or_default();
        media.player = lines.next().unwrap_or("").trim().to_string();
        media.file = lines.next().and_then(|l| l.trim().strip_prefix("file://")).map(unescape).unwrap_or_default();
        media.progress = if media.length > 0.0 {
            (media.position / media.length).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        // `playerctl` prints "No players found" on stdout in some versions.
        if media.title.eq_ignore_ascii_case("no players found") {
            return Media::default();
        }
        media
    }
}

/// `%20` and the like in a file address.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(b[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `playerctl metadata` reports time in microseconds.
const MICROS_PER_SECOND: f64 = 1_000_000.0;

/// (`trunc`: mpv puts the whole picture in the address, and it would come with
/// every second's report.)
/// Format handed to `playerctl metadata`. One field per line keeps the parser
/// trivial and independent of locale.
pub const MEDIA_FORMAT: &str = "{{title}}\n{{artist}}\n{{position}}\n{{mpris:length}}\n{{status}}\n{{shuffle}}\n{{loop}}\n{{trunc(mpris:artUrl,1000)}}\n{{playerInstance}}\n{{xesam:url}}";

/// The same fields on one line for `playerctl --follow`, which prints one
/// update per line. U+001F (unit separator) never appears in a title.
pub const MEDIA_LINE_FORMAT: &str =
    "{{title}}\u{1f}{{artist}}\u{1f}{{position}}\u{1f}{{mpris:length}}\u{1f}{{status}}\u{1f}{{shuffle}}\u{1f}{{loop}}\u{1f}{{trunc(mpris:artUrl,1000)}}\u{1f}{{playerInstance}}\u{1f}{{xesam:url}}";

/// Follows the active MPRIS player — **off the caller's thread**.
///
/// `playerctl` is a separate process (fork + exec + a D-Bus round trip), tens
/// of milliseconds on a busy machine, so one `playerctl --follow` runs on a
/// worker for as long as the watcher lives and the caller only picks up the
/// latest line. A wedged D-Bus cannot freeze anything: only the worker waits.
/// Used by the compositor (bar, control centre) and the Music window.
pub struct Watcher {
    shared: std::sync::Arc<std::sync::Mutex<(u64, Vec<Media>)>>,
    seen: u64,
    /// Every player, the one heard of last first.
    players: Vec<Media>,
    /// Chosen by hand; else the first that plays.
    pick: Option<String>,
    /// The choice changed: `poll` hands it over.
    picked: bool,
    /// The report last handed over.
    shown: Media,
    /// Position the player last reported and when: between reports the
    /// progress moves on by itself while playing.
    base: (f64, std::time::Instant),
    /// Position this watcher last wrote; anything else means the caller
    /// seeked and the clock restarts from there.
    written: f64,
}

impl Default for Watcher {
    fn default() -> Self {
        use std::sync::{Arc, Mutex};
        #[cfg(not(test))]
        use std::time::Duration;
        let shared = Arc::new(Mutex::new((0u64, Vec::<Media>::new())));
        let worker = shared.clone();
        #[cfg(not(test))]
        let _ = std::thread::Builder::new().name("leafy-media".into()).spawn(move || {
            let publish = |change: &dyn Fn(&mut Vec<Media>)| {
                if let Ok(mut slot) = worker.lock() {
                    slot.0 += 1;
                    change(&mut slot.1);
                }
            };
            // Players that are still there (one that quits says nothing).
            let still = || {
                let out = std::process::Command::new("playerctl").arg("-l").stderr(std::process::Stdio::null()).output();
                let names = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
                publish(&|all| all.retain(|m| names.lines().any(|n| n.trim() == m.player)));
            };
            // The watcher holds the other strong reference; when it is
            // dropped the worker notices and exits.
            while Arc::strong_count(&worker) > 1 {
                let Some(lines) = crate::proc::follow_lines(
                    std::process::Command::new("playerctl").args(["--all-players", "--follow", "metadata", "--format", MEDIA_LINE_FORMAT]),
                    |_| true,
                ) else {
                    // Not installed: look again later, in case it gets installed.
                    std::thread::sleep(Duration::from_secs(30));
                    continue;
                };
                loop {
                    match lines.recv_timeout(Duration::from_secs(10)) {
                        Ok(line) => {
                            let mut m = Media::parse_line(&line);
                            // Our own mpv says where it is before it got
                            // there (a song that goes on from last time).
                            if m.playing && !m.file.is_empty() && m.player.starts_with("mpv") {
                                for _ in 0..4 {
                                    match crate::mpv::playing() {
                                        Some((path, at)) if path.as_os_str() == m.file.as_str() => {
                                            m.position = at;
                                            m.progress = if m.length > 0.0 { (at / m.length).clamp(0.0, 1.0) as f32 } else { 0.0 };
                                            break;
                                        }
                                        Some(_) => break,
                                        None if crate::mpv::connect().is_none() => break,
                                        None => std::thread::sleep(Duration::from_millis(120)),
                                    }
                                }
                            }
                            if m.is_empty() || m.player.is_empty() {
                                still();
                            } else {
                                publish(&|all| place(all, m.clone()));
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if worker.lock().is_ok_and(|s| !s.1.is_empty()) {
                                still();
                            }
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if Arc::strong_count(&worker) <= 1 {
                        return;
                    }
                }
                // It ended (no session bus yet, crashed): nothing plays.
                publish(&|all| all.clear());
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        #[cfg(test)]
        drop(worker);
        Self { shared, seen: 0, players: Vec::new(), pick: None, picked: false, shown: Media::default(), base: (0.0, std::time::Instant::now()), written: 0.0 }
    }
}

/// Put a report in its player's place; one that starts to play comes first.
fn place(all: &mut Vec<Media>, m: Media) {
    match all.iter().position(|o| o.player == m.player) {
        Some(i) if m.playing && !all[i].playing => {
            all.remove(i);
            all.insert(0, m);
        }
        Some(i) => all[i] = m,
        None if m.playing => all.insert(0, m),
        None => all.push(m),
    }
}

impl Watcher {
    /// Every player there is.
    pub fn players(&self) -> &[Media] {
        &self.players
    }

    /// Show and steer this one from now on, until it is gone.
    pub fn choose(&mut self, player: &str) {
        self.pick = Some(player.to_string());
        self.picked = true;
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// Apply the newest report to `media` (one mutex lock, no I/O) and move
    /// the position on while playing. `true` when a new report came in.
    pub fn poll(&mut self, media: &mut Media) -> bool {
        let fresh = match self.shared.lock() {
            Ok(slot) if slot.0 != self.seen => {
                self.seen = slot.0;
                self.players = slot.1.clone();
                true
            }
            _ => false,
        };
        let now = std::time::Instant::now();
        let fresh = (fresh | std::mem::take(&mut self.picked)).then(|| {
            if !self.pick.as_ref().is_some_and(|p| self.players.iter().any(|m| m.player == *p)) {
                self.pick = None;
            }
            let all = &self.players;
            let one = all.iter().find(|m| Some(&m.player) == self.pick.as_ref()).or_else(|| all.iter().find(|m| m.playing)).or(all.first());
            one.cloned().unwrap_or_default()
        });
        // Another player's news: this one's clock goes on.
        let fresh = fresh.filter(|f| f.player != self.shown.player || *f != self.shown);
        let got = fresh.is_some();
        if let Some(fresh) = fresh {
            self.shown = fresh.clone();
            self.base = (fresh.position, now);
            self.written = fresh.position;
            *media = fresh;
        }
        if media.playing && media.length > 0.0 {
            if (media.position - self.written).abs() > 0.5 {
                self.base = (media.position, now);
            }
            let position = (self.base.0 + now.duration_since(self.base.1).as_secs_f64()).min(media.length);
            // Whole quarter seconds: the bar moves smoothly enough and an
            // idle frame is not forced on every poll.
            if (position - media.position).abs() >= 0.25 {
                media.position = position;
                media.progress = (position / media.length).clamp(0.0, 1.0) as f32;
                self.written = position;
            }
        }
        got
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_and_repeat_are_read() {
        let media = Media::parse_line("A\u{1f}B\u{1f}0\u{1f}1000000\u{1f}Paused\u{1f}true\u{1f}Track");
        assert!(media.shuffle);
        assert_eq!(media.repeat, Repeat::One);
        let old = Media::parse("A\nB\n0\n1000000\nPaused\n");
        assert!(!old.shuffle);
        assert_eq!(old.repeat, Repeat::Off);
        assert_eq!(Repeat::Off.next(), (Repeat::All, "Playlist"));
        assert_eq!(Repeat::One.next().0, Repeat::Off);
    }

    #[test]
    fn the_player_that_starts_comes_first() {
        let m = |p: &str, playing| Media { title: p.into(), player: p.into(), playing, ..Default::default() };
        let mut all = Vec::new();
        place(&mut all, m("a", true));
        place(&mut all, m("b", false));
        place(&mut all, m("b", true));
        assert_eq!(all.iter().map(|m| m.player.as_str()).collect::<Vec<_>>(), ["b", "a"]);
        place(&mut all, m("a", false));
        assert_eq!(all[1], m("a", false));
        let mut w = Watcher::new();
        w.shared.lock().unwrap().0 = 1;
        w.shared.lock().unwrap().1 = all;
        let mut now = Media::default();
        assert!(w.poll(&mut now) && now.player == "b");
        w.choose("a");
        assert!(w.poll(&mut now) && now.player == "a");
        assert!(!w.poll(&mut now));
    }

    #[test]
    fn parses_a_follow_line() {
        let media = Media::parse_line("Nightcall\u{1f}Kavinsky\u{1f}42000000\u{1f}88000000\u{1f}Playing");
        assert_eq!(media.title, "Nightcall");
        assert!(media.playing);
        assert!((media.position - 42.0).abs() < 1e-9);
        assert_eq!(Media::parse_line(""), Media::default());
    }

    #[test]
    fn parses_a_playing_track() {
        let media = Media::parse("Nightcall\nKavinsky\n42000000\n88000000\nPlaying\n");
        assert_eq!(media.title, "Nightcall");
        assert_eq!(media.artist, "Kavinsky");
        assert!(media.playing);
        assert!((media.progress - 0.477).abs() < 0.01);
        assert_eq!(media.summary(), "Kavinsky — Nightcall");
    }

    #[test]
    fn playerctl_microseconds_become_seconds() {
        // 1 min 5.5 s into a 3 min 23 s track, as playerctl prints it.
        let media = Media::parse("Song
Band
65500000
203000000
Playing
");
        assert!((media.position - 65.5).abs() < 1e-9, "{}", media.position);
        assert!((media.length - 203.0).abs() < 1e-9, "{}", media.length);
        assert!((media.progress - 65.5 / 203.0).abs() < 1e-6);
        // Garbage or negative numbers are "unknown", not a crash or a huge time.
        let odd = Media::parse("Song
Band
abc
-5
Playing
");
        assert_eq!((odd.position, odd.length, odd.progress), (0.0, 0.0, 0.0));
        let nan = Media::parse("Song
Band
NaN
inf
Playing
");
        assert_eq!((nan.position, nan.length), (0.0, 0.0));
    }

    #[test]
    fn pauses_and_unknown_lengths_are_handled() {
        let media = Media::parse("Radio\n\n0\n0\nPaused\n");
        assert!(!media.playing);
        assert_eq!(media.progress, 0.0);
        assert_eq!(media.summary(), "Radio");
    }

    #[test]
    fn no_player_is_not_a_track() {
        assert!(Media::parse("No players found\n").is_empty());
    }

    #[test]
    fn local_clock_advances_only_while_playing() {
        let mut media = Media::parse("A\nB\n10000000\n100000000\nPlaying\n");
        media.advance(10.0);
        assert!((media.position - 20.0).abs() < 0.001);
        media.playing = false;
        media.advance(10.0);
        assert!((media.position - 20.0).abs() < 0.001);
    }
}
