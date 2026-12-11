//! Now Playing: the music app of LeafyUI.
//!
//! It shows what MPRIS reports (through `playerctl`) and sends commands back to
//! the player. LeafyUI never decodes audio itself, so a stream, a local file and
//! a browser tab all show up the same way.

use leafy_core::layout::Rect;
use leafy_core::media::Media;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MusicHit {
    Close,
    Previous,
    PlayPause,
    Next,
    /// Click on progress track: fraction 0..1 (scrub position).
    Seek(f32),
    Outside,
    Chrome,
}

/// Glitter WaveSlide geometry (QML103): implicitHeight 30, handle width 6,
/// gap 7, track thickness 6. `pick` maps an x inside `rect` to a fraction.
pub fn wave_pick(rect: Rect, x: f32) -> f32 {
    if rect.w <= 6.0 { return 0.0; }
    ((x - rect.x - 3.0) / (rect.w - 6.0)).clamp(0.0, 1.0)
}

pub fn compact_pick(rect: Rect, x: f32) -> f32 {
    if rect.w <= 0.0 { return 0.0; }
    ((x - rect.x) / rect.w).clamp(0.0, 1.0)
}

/// WaveSlide paint: background track (surface2 @ .9), accent sine wave
/// A=3.4*amp, k=2π/24, fade-in 14px from start, phase advances only while
/// playing (period 1500 ms), 24px handle (28px while pressed/scrubbing).
#[allow(clippy::too_many_arguments)]
pub fn paint_wave(scene: &mut Scene, rect: Rect, value: f32, playing: bool, time: f32, theme: &Theme, scale: f32, amp: f32, pressed: bool) {
    let v = value.clamp(0.0, 1.0);
    let cy = rect.y + rect.h * 0.5;
    let th = 6.0 * scale;
    let hw = 6.0 * scale;
    // background track
    scene.push_solid(Rect::new(rect.x, cy - th * 0.5, rect.w, th), th * 0.5, theme.roles.surface_variant.with_alpha(0.9));
    // filled base under wave
    let hx = rect.x + 3.0 * scale + v * (rect.w - 6.0 * scale);
    if hx > rect.x {
        scene.push_solid(Rect::new(rect.x, cy - th * 0.5, hx - rect.x, th), th * 0.5, theme.roles.primary.with_alpha(0.35));
    }
    // sine wave segments as tiny rounded rects (renderer has no polyline)
    let amp = amp.clamp(0.0, 1.0);
    let a = 3.4 * amp * scale;
    let k = 2.0 * std::f32::consts::PI / (24.0 * scale).max(1.0);
    let phase = if playing { time * 2.0 * std::f32::consts::PI / 1.5 } else { 0.0 };
    let seg_w = 3.0 * scale;
    let mut x = rect.x + 3.0 * scale;
    let end = rect.x + rect.w - 3.0 * scale;
    while x < end {
        let local = x - rect.x;
        let fade = (local / (14.0 * scale).max(1.0)).min(1.0);
        let y = cy + (k * local + phase).sin() * a * fade;
        let dot = (2.2 * scale).max(1.0);
        let col = if x <= hx { theme.roles.primary } else { theme.roles.on_surface_variant.with_alpha(0.55) };
        scene.push_solid(Rect::new(x, y - dot * 0.5, seg_w.max(dot), dot), dot * 0.5, col);
        x += seg_w;
    }
    // handle 24px pill centred on hx (28px while pressed, QML behavior).
    let hh = if pressed { 28.0 * scale } else { 24.0 * scale };
    let hw2 = hw;
    scene.push_solid(Rect::new(hx - hw2 * 0.5, cy - hh * 0.5, hw2, hh), hw2 * 0.5, theme.roles.primary);
}

pub struct MusicPanel {
    pub open: bool,
    /// 0..1 visual wave amplitude (Glitter WaveSlide: Behavior 450ms easeDecel).
    pub wave_amp: f32,
    /// Active pointer drag on the progress track.
    pub scrubbing: bool,
    pub scrub_value: f32,
}

impl Default for MusicPanel {
    fn default() -> Self {
        Self { open: false, wave_amp: 0.25, scrubbing: false, scrub_value: 0.0 }
    }
}

impl MusicPanel {
    pub fn tick(&mut self, playing: bool, dt: f32) {
        // Approximate Qt Behavior 450ms easeDecel with a short lerp.
        let target = if playing { 1.0 } else { 0.25 };
        let k = (dt / 0.45).clamp(0.0, 1.0);
        self.wave_amp += (target - self.wave_amp) * k;
        if (self.wave_amp - target).abs() < 0.002 { self.wave_amp = target; }
    }
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub previous: Rect,
    pub play: Rect,
    pub next: Rect,
    pub track: Rect,
    /// Full progress slider rect (WaveSlide 30px or compact 20px zone), for hit/scrub.
    pub progress: Rect,
    pub visualizer: Rect,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    layout_for_lyrics(screen, scale, false)
}

pub fn layout_for_lyrics(screen: Rect, scale: f32, has_lyrics: bool) -> Layout {
    let width = (440.0 * scale).min(screen.w * 0.8);
    let base_h = 300.0 * scale;
    let extra = if has_lyrics { 110.0 * scale } else { 0.0 };
    let height = (base_h + extra).min(screen.h * 0.82);
    let panel = Rect::new(
        screen.x + (screen.w - width) * 0.5,
        screen.y + (screen.h - height) * 0.5,
        width,
        height,
    );
    let pad = 24.0 * scale;
    let button = 46.0 * scale;
    let center = panel.x + panel.w * 0.5;
    let controls_y = panel.bottom() - pad - button;
    Layout {
        close: Rect::new(panel.right() - 40.0 * scale, panel.y + 12.0 * scale, 28.0 * scale, 28.0 * scale),
        previous: Rect::new(center - button * 1.7, controls_y, button, button),
        play: Rect::new(center - button * 0.5, controls_y - 6.0 * scale, button, button + 12.0 * scale),
        next: Rect::new(center + button * 0.7, controls_y, button, button),
        track: Rect::new(panel.x + pad, panel.y + 64.0 * scale, panel.w - pad * 2.0, 64.0 * scale),
        progress: Rect::new(panel.x + pad, panel.y + 64.0 * scale + 52.0 * scale, panel.w - pad * 2.0, 30.0 * scale),
        visualizer: Rect::new(
            panel.x + pad,
            panel.y + 140.0 * scale,
            panel.w - pad * 2.0,
            34.0 * scale,
        ),
        panel,
    }
}

pub fn hit(layout: &Layout, x: f32, y: f32) -> MusicHit {
    if !layout.panel.contains(x, y) {
        return MusicHit::Outside;
    }
    if layout.close.contains(x, y) {
        return MusicHit::Close;
    }
    if layout.previous.contains(x, y) {
        return MusicHit::Previous;
    }
    if layout.play.contains(x, y) {
        return MusicHit::PlayPause;
    }
    if layout.next.contains(x, y) {
        return MusicHit::Next;
    }
    if layout.progress.contains(x, y) {
        return MusicHit::Seek(wave_pick(layout.progress, x));
    }
    MusicHit::Chrome
}

fn clock(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

#[allow(clippy::too_many_arguments)]
pub fn paint(
    panel: &MusicPanel,
    media: &Media,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    time: f32,
    wave: bool,
) {
    if !panel.open {
        return;
    }
    let layout = layout_for_lyrics(screen, scale, !media.lyrics.is_empty());
    let shown_progress = if panel.scrubbing { panel.scrub_value } else { media.progress };
    let rect = layout.panel;
    let corner = (26.0 * scale).max(12.0);

    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        28.0 * scale,
    );
    scene.push_glass(rect, corner, crate::panel_glass(theme, theme.roles.container_high, 0.88));

    // Header.
    quads.clear();
    text.layout(
        "Now Playing",
        0,
        11.5 * scale,
        rect.x + 24.0 * scale,
        rect.y + 30.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    scene.push_solid(
        layout.close,
        layout.close.h * 0.5,
        theme.roles.container_low.with_alpha(0.7),
    );
    quads.clear();
    text.layout(
        "x",
        1,
        12.0 * scale,
        layout.close.x + layout.close.w * 0.5 - 3.5 * scale,
        layout.close.y + layout.close.h * 0.5 + 4.5 * scale,
        theme.roles.on_surface,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Track.
    let (title, artist) = if media.is_empty() {
        ("Nothing playing".to_string(), "Start a player and it will appear here".to_string())
    } else {
        (media.title.clone(), media.artist.clone())
    };
    quads.clear();
    text.layout(
        &title,
        1,
        22.0 * scale,
        rect.x + 24.0 * scale,
        layout.track.y + 18.0 * scale,
        theme.roles.on_surface,
        quads,
    );
    text.layout(
        &artist,
        0,
        13.0 * scale,
        rect.x + 24.0 * scale,
        layout.track.y + 40.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Progress: Glitter MusicProgress — WaveSlide (30px) when music_wave,
    // else the compact Slide drawn by the shared widgets::slider.
    let bar = if wave { layout.progress } else { Rect::new(layout.progress.x, layout.progress.y + layout.progress.h * 0.5 - 8.0 * scale, layout.progress.w, 16.0 * scale) };
    if wave {
        paint_wave(scene, bar, shown_progress, media.playing, time, theme, scale, panel.wave_amp, panel.scrubbing);
    } else {
        crate::widgets::slider(scene, bar, shown_progress, theme, scale);
    }
    quads.clear();
    let position_s = if panel.scrubbing && media.length > 0.0 { panel.scrub_value as f64 * media.length } else { media.position };
    let position = clock(position_s);
    let length = clock(media.length);
    text.layout(
        &position,
        0,
        10.5 * scale,
        bar.x,
        bar.bottom() + 16.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    let width = text.measure(&length, 0, 10.5 * scale);
    text.layout(
        &length,
        0,
        10.5 * scale,
        bar.right() - width,
        bar.bottom() + 16.0 * scale,
        theme.roles.on_surface_variant,
        quads,
    );
    scene.push_text(quads, Some(rect));

    // Visualizer: deterministic bars driven by the clock, so it moves even when
    // the player exposes no spectrum data.
    let vis = layout.visualizer;
    let count = 28;
    let gap = 3.0 * scale;
    let bar_w = ((vis.w - gap * (count - 1) as f32) / count as f32).max(2.0);
    for index in 0..count {
        let phase = time * 2.4 + index as f32 * 0.7;
        let energy = (phase.sin() * 0.5 + 0.5) * (phase * 0.37).cos().abs();
        let height = (vis.h * (0.18 + energy * if media.playing { 0.82 } else { 0.10 }))
            .clamp(2.0, vis.h);
        let x = vis.x + index as f32 * (bar_w + gap);
        scene.push_solid(
            Rect::new(x, vis.bottom() - height, bar_w, height),
            bar_w * 0.5,
            if media.playing {
                theme.roles.primary.with_alpha(0.9)
            } else {
                theme.roles.on_surface_variant.with_alpha(0.35)
            },
        );
    }

    // Lyrics section (only when provided by caller; never faked).
    if !media.lyrics.is_empty() {
        let ly_y = layout.visualizer.bottom() + 10.0 * scale;
        let ly_h = (rect.bottom() - 70.0 * scale - ly_y).max(24.0 * scale);
        let ly = Rect::new(rect.x + 24.0 * scale, ly_y, rect.w - 48.0 * scale, ly_h);
        quads.clear();
        text.layout("Lyrics", 0, 11.0 * scale, ly.x, ly.y + 12.0 * scale, theme.roles.on_surface_variant, quads);
        // Show up to 4 lines (clipped).
        let mut y = ly.y + 30.0 * scale;
        for line in media.lyrics.lines().take(4) {
            if y > ly.bottom() - 2.0 * scale { break; }
            let line = line.trim();
            if line.is_empty() { continue; }
            text.layout(line, 0, 12.0 * scale, ly.x, y, theme.roles.on_surface, quads);
            y += 18.0 * scale;
        }
        scene.push_text(quads, Some(ly));
    }

    // Controls.
    for (button, label, primary) in [
        (layout.previous, "Prev", false),
        (layout.play, if media.playing { "Pause" } else { "Play" }, true),
        (layout.next, "Next", false),
    ] {
        scene.push_solid(
            button,
            button.h * 0.5,
            if primary {
                theme.roles.primary
            } else {
                theme.roles.container_low.with_alpha(0.85)
            },
        );
        quads.clear();
        let px = 12.5 * scale;
        let width = text.measure(label, 1, px);
        text.layout(
            label,
            1,
            px,
            button.x + (button.w - width) * 0.5,
            button.y + button.h * 0.5 + 4.5 * scale,
            if primary {
                theme.roles.on_primary
            } else {
                theme.roles.on_surface
            },
            quads,
        );
        scene.push_text(quads, Some(rect));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_are_inside_the_panel_and_do_not_overlap() {
        let layout = layout_for(Rect::new(0.0, 0.0, 1600.0, 900.0), 1.0);
        for rect in [layout.close, layout.previous, layout.play, layout.next] {
            assert!(rect.x >= layout.panel.x && rect.right() <= layout.panel.right());
            assert!(rect.y >= layout.panel.y && rect.bottom() <= layout.panel.bottom());
        }
        assert!(!layout.previous.contains(layout.play.x, layout.play.y));
        assert_eq!(
            hit(&layout, layout.play.x + 4.0, layout.play.y + 4.0),
            MusicHit::PlayPause
        );
        assert_eq!(hit(&layout, 1.0, 1.0), MusicHit::Outside);
    }

    #[test]
    fn clock_never_prints_negative_time() {
        assert_eq!(clock(-5.0), "0:00");
        assert_eq!(clock(125.0), "2:05");
    }
}
