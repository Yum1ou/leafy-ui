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
    pub fn parse(text: &str) -> Self {
        let mut media = Media::default();
        let mut lines = text.lines();
        media.title = lines.next().unwrap_or("").trim().to_string();
        media.artist = lines.next().unwrap_or("").trim().to_string();
        media.position = lines
            .next()
            .and_then(|line| line.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        media.length = lines
            .next()
            .and_then(|line| line.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        let status = lines.next().unwrap_or("").trim().to_ascii_lowercase();
        media.playing = status == "playing";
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

/// Format handed to `playerctl metadata`. One field per line keeps the parser
/// trivial and independent of locale.
pub const MEDIA_FORMAT: &str = "{{title}}\n{{artist}}\n{{position}}\n{{mpris:length}}\n{{status}}";

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut media = Media::parse("A\nB\n10\n100\nPlaying\n");
        media.advance(10.0);
        assert!((media.position - 20.0).abs() < 0.001);
        media.playing = false;
        media.advance(10.0);
        assert!((media.position - 20.0).abs() < 0.001);
    }
}
