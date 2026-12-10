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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicHit {
    Close,
    Previous,
    PlayPause,
    Next,
    Outside,
    Chrome,
}

pub struct MusicPanel {
    pub open: bool,
}

impl Default for MusicPanel {
    fn default() -> Self {
        Self { open: false }
    }
}

pub struct Layout {
    pub panel: Rect,
    pub close: Rect,
    pub previous: Rect,
    pub play: Rect,
    pub next: Rect,
    pub track: Rect,
    pub visualizer: Rect,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let width = (440.0 * scale).min(screen.w * 0.8);
    let height = (300.0 * scale).min(screen.h * 0.7);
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
) {
    if !panel.open {
        return;
    }
    let layout = layout_for(screen, scale);
    let rect = layout.panel;
    let corner = (26.0 * scale).max(12.0);

    scene.push_shadow(
        Rect::new(rect.x, rect.y + 10.0 * scale, rect.w, rect.h),
        corner,
        Color::BLACK.with_alpha(0.35),
        28.0 * scale,
    );
    scene.push_solid(rect, corner, theme.roles.container_high.with_alpha(0.97));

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

    // Progress.
    let progress = layout.track;
    let bar = Rect::new(
        progress.x,
        progress.bottom() + 6.0 * scale,
        progress.w,
        5.0 * scale,
    );
    scene.push_solid(bar, 2.5, theme.roles.container_low);
    let filled = media.progress.clamp(0.0, 1.0);
    if filled > 0.001 {
        scene.push_solid(
            Rect::new(bar.x, bar.y, bar.w * filled, bar.h),
            2.5,
            theme.roles.primary,
        );
    }
    quads.clear();
    let position = clock(media.position);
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
