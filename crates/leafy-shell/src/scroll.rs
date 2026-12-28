//! Mouse-wheel / touchpad scrolling over the shell.
//!
//! The compositor turns every axis event into *notches* (positive = down, one
//! notch per wheel click, fractions for a touchpad). This module owns the pure
//! parts: accumulating notches into whole steps, deciding which widget reacts
//! and what a step means. `Shell::scroll` applies the result.

use std::time::{Duration, Instant};

/// Volume change per step, in percent (one wheel click).
pub const VOLUME_STEP: i32 = 5;
/// After a track skip further steps are ignored for this long, so one fast
/// wheel spin does not skip half the album.
pub const MEDIA_COOLDOWN: Duration = Duration::from_millis(450);
/// A pause longer than this forgets the partial step of a touchpad swipe.
const IDLE_RESET: Duration = Duration::from_millis(300);

/// What a top-bar widget does when scrolled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollTarget {
    /// Previous / next workspace.
    Workspaces,
    /// Previous / next track.
    Media,
    /// Quieter / louder.
    Volume,
}

/// Widget kind → scroll behaviour. Only widgets with an obvious meaning react;
/// scrolling anywhere else on the bar does nothing (but is not passed on to a
/// window underneath either).
pub fn target_for(kind: &str) -> Option<ScrollTarget> {
    match kind {
        "workspaces" => Some(ScrollTarget::Workspaces),
        "media" | "music" | "visualizer" | "lyrics" => Some(ScrollTarget::Media),
        "volume" => Some(ScrollTarget::Volume),
        _ => None,
    }
}

/// Turns raw notches into whole steps. A notched wheel gives ±1.0 and acts at
/// once; a touchpad swipe delivers many small fractions that add up.
#[derive(Debug, Default)]
pub struct Accum {
    acc: f32,
    last: Option<Instant>,
}

impl Accum {
    /// Feed `notches` (positive = down); returns the whole steps now due
    /// (sign = direction). The remainder is kept for the next event, and a
    /// pause or a change of direction starts over.
    pub fn feed(&mut self, notches: f32, now: Instant) -> i32 {
        let stale = self.last.map_or(true, |t| now.saturating_duration_since(t) > IDLE_RESET);
        if stale || self.acc * notches < 0.0 {
            self.acc = 0.0;
        }
        self.last = Some(now);
        self.acc += notches;
        let whole = self.acc.trunc();
        self.acc -= whole;
        whole as i32
    }
}

/// State kept between scroll events.
#[derive(Debug, Default)]
pub struct ScrollState {
    pub accum: Accum,
    pub media_ready: Option<Instant>,
}

/// Workspace reached by `steps` (positive = next), clamped — wrapping from
/// the last workspace to the first on a fast flick is more annoying than
/// helpful.
pub fn next_workspace(active: u8, count: u8, steps: i32) -> u8 {
    let count = count.max(1) as i32;
    (active as i32 + steps).clamp(1, count) as u8
}

/// New volume percent for `steps` (positive = louder).
pub fn next_volume(current_pct: i32, steps: i32) -> i32 {
    (current_pct + steps * VOLUME_STEP).clamp(0, 100)
}

/// `playerctl` command for a media step (positive = next).
pub fn media_command(steps: i32) -> Option<&'static str> {
    match steps.signum() {
        1 => Some("playerctl next"),
        -1 => Some("playerctl previous"),
        _ => None,
    }
}

/// `wpctl` command that sets the volume (and unmutes when raising it).
pub fn volume_command(pct: i32, muted: bool) -> String {
    if muted && pct > 0 {
        format!("wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 && wpctl set-volume @DEFAULT_AUDIO_SINK@ {pct}%")
    } else {
        format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {pct}%")
    }
}

/// True for the commands `volume_command` produces — used to replace a queued
/// volume change by a newer one instead of spawning one process per step.
pub fn is_volume_command(command: &str) -> bool {
    command.starts_with("wpctl set-volume") || command.starts_with("wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 && wpctl set-volume")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(ms: u64) -> Instant {
        // A fixed origin keeps the tests deterministic.
        static ORIGIN: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *ORIGIN.get_or_init(Instant::now) + Duration::from_millis(ms)
    }

    #[test]
    fn wheel_notches_act_immediately() {
        let mut a = Accum::default();
        assert_eq!(a.feed(1.0, t(0)), 1);
        assert_eq!(a.feed(1.0, t(40)), 1);
        assert_eq!(a.feed(-1.0, t(80)), -1);
    }

    #[test]
    fn touchpad_fractions_add_up() {
        let mut a = Accum::default();
        let mut total = 0;
        for i in 0..10 {
            total += a.feed(0.25, t(i * 8));
        }
        // 10 × 0.25 = 2.5 notches → 2 whole steps so far.
        assert_eq!(total, 2);
        // The remaining half carries over to the next event of the swipe…
        assert_eq!(a.feed(0.5, t(100)), 1);
    }

    #[test]
    fn pause_and_reversal_forget_the_remainder() {
        let mut a = Accum::default();
        assert_eq!(a.feed(0.6, t(0)), 0);
        // Long pause: the 0.6 is gone, so 0.6 again is still not a step.
        assert_eq!(a.feed(0.6, t(1000)), 0);
        // Reversing direction also starts over.
        assert_eq!(a.feed(-0.6, t(1010)), 0);
        assert_eq!(a.feed(-0.6, t(1020)), -1);
    }

    #[test]
    fn workspace_steps_clamp_instead_of_wrapping() {
        assert_eq!(next_workspace(1, 5, -1), 1);
        assert_eq!(next_workspace(5, 5, 1), 5);
        assert_eq!(next_workspace(2, 5, 1), 3);
        assert_eq!(next_workspace(2, 5, 9), 5);
        assert_eq!(next_workspace(3, 0, 1), 1, "zero workspaces must not panic");
    }

    #[test]
    fn volume_steps_clamp_to_the_valid_range() {
        assert_eq!(next_volume(50, 1), 55);
        assert_eq!(next_volume(50, -2), 40);
        assert_eq!(next_volume(98, 1), 100);
        assert_eq!(next_volume(3, -1), 0);
    }

    #[test]
    fn only_meaningful_widgets_react() {
        assert_eq!(target_for("workspaces"), Some(ScrollTarget::Workspaces));
        assert_eq!(target_for("media"), Some(ScrollTarget::Media));
        assert_eq!(target_for("music"), Some(ScrollTarget::Media));
        assert_eq!(target_for("volume"), Some(ScrollTarget::Volume));
        assert_eq!(target_for("clock"), None);
        assert_eq!(target_for("battery"), None);
    }

    #[test]
    fn commands_match_their_direction() {
        assert_eq!(media_command(2), Some("playerctl next"));
        assert_eq!(media_command(-1), Some("playerctl previous"));
        assert_eq!(media_command(0), None);
        assert_eq!(volume_command(40, false), "wpctl set-volume @DEFAULT_AUDIO_SINK@ 40%");
        assert!(volume_command(40, true).starts_with("wpctl set-mute @DEFAULT_AUDIO_SINK@ 0 && "));
        assert_eq!(volume_command(0, true), "wpctl set-volume @DEFAULT_AUDIO_SINK@ 0%");
        assert!(is_volume_command(&volume_command(10, false)));
        assert!(is_volume_command(&volume_command(10, true)));
        assert!(!is_volume_command("playerctl next"));
    }
}
