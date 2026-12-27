//! `leafy-app fetch`: fastfetch with our leaf beside it, made of braille
//! dots in the theme's colour or the pride flag's stripes, still or swaying.
//! After Glitter's `glitter-fetch.py`.

use leafy_core::Color;
use std::io::{IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The picture's side in dots: 28 × 14 characters.
const DOTS: usize = 56;
const COLS: usize = DOTS / 2;
const ROWS: usize = DOTS / 4;
const SHOW: f32 = 3.6;
const FPS: f32 = 30.0;

/// The leaf's ink, larger than the dots so that it can turn smoothly.
struct Leaf {
    w: usize,
    h: usize,
    ink: Vec<u8>,
}

impl Leaf {
    fn load() -> Option<Leaf> {
        let mut text = leafy_render::TextEngine::new(512);
        leafy_shell::iconfont::load(&mut text);
        let mut quads = Vec::new();
        text.layout(&leafy_shell::iconfont::glyph::LEAF.to_string(), leafy_shell::iconfont::FILL, 224.0, 0.0, 224.0, Color::WHITE, &mut quads);
        let q = quads.first()?;
        let atlas = text.atlas();
        let (aw, ah) = (atlas.width() as usize, atlas.height() as f32);
        let (x, y) = ((q.uv[0] * aw as f32).round() as usize, (q.uv[1] * ah).round() as usize);
        let (w, h) = (q.w.round() as usize, q.h.round() as usize);
        let ink = (0..h).flat_map(|r| atlas.pixels()[(y + r) * aw + x..][..w].iter().copied()).collect();
        Some(Leaf { w, h, ink })
    }

    /// Which dots are inked with the leaf turned by `angle` about its stem's
    /// end (bottom left).
    fn dots(&self, angle: f32) -> Vec<bool> {
        let (sin, cos) = angle.sin_cos();
        let big = self.w.max(self.h) as f32;
        // Room at the edges for the sway.
        let step = big / (DOTS as f32 - 12.0);
        let stem = (0.12 * self.w as f32, 0.9 * self.h as f32);
        let (dx, dy) = ((big - self.w as f32) * 0.5, (big - self.h as f32) * 0.5);
        let at = |x: f32, y: f32| {
            let (x, y) = (x * step - 6.0 * step - dx - stem.0, y * step - 6.0 * step - dy - stem.1);
            let (x, y) = (x * cos + y * sin + stem.0, y * cos - x * sin + stem.1);
            if x < 0.0 || y < 0.0 || x >= self.w as f32 || y >= self.h as f32 { 0 } else { self.ink[y as usize * self.w + x as usize] as u32 }
        };
        (0..DOTS * DOTS)
            .map(|i| {
                let (x, y) = ((i % DOTS) as f32, (i / DOTS) as f32);
                at(x + 0.25, y + 0.25) + at(x + 0.75, y + 0.25) + at(x + 0.25, y + 0.75) + at(x + 0.75, y + 0.75) > 510
            })
            .collect()
    }
}

/// The dots as lines of text, each as wide as the picture.
fn lines(dots: &[bool], accent: Color, flag: &[Color]) -> Vec<String> {
    const BITS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];
    // The flag's stripes share out the leaf, not the empty rows round it.
    let inked = |r: &usize| (0..DOTS).any(|x| (0..4).any(|y| dots[(r * 4 + y) * DOTS + x]));
    let first = (0..ROWS).find(inked).unwrap_or(0);
    let last = (0..ROWS).rev().find(inked).unwrap_or(ROWS - 1);
    (0..ROWS)
        .map(|r| {
            let t = (r.saturating_sub(first) as f32 + 0.5) / (last - first + 1) as f32;
            let c = if flag.is_empty() { accent.mix(Color::WHITE, 0.3 * (1.0 - t).max(0.0)) } else { flag[((t * flag.len() as f32) as usize).min(flag.len() - 1)] };
            let mut out = format!("\x1b[38;2;{};{};{}m", c.r, c.g, c.b);
            for col in 0..COLS {
                let mut bits = 0;
                for (y, row) in BITS.iter().enumerate() {
                    for (x, bit) in row.iter().enumerate() {
                        if dots[(r * 4 + y) * DOTS + col * 2 + x] {
                            bits |= bit;
                        }
                    }
                }
                out.push(if bits == 0 { ' ' } else { char::from_u32(0x2800 + bits).unwrap_or(' ') });
            }
            out + "\x1b[0m"
        })
        .collect()
}

/// The sway at `t` seconds: two slow waves, soft at both ends.
fn sway(t: f32) -> f32 {
    let env = (t / 0.7).min((SHOW - t) / 0.9).clamp(0.0, 1.0);
    let env = env * env * (3.0 - 2.0 * env);
    env * (0.1 * (t * 2.6).sin() + 0.04 * (t * 5.3).sin())
}

fn info(style: &str, accent: Color) -> String {
    let c = format!("38;2;{};{};{}", accent.r, accent.g, accent.b);
    let icons = style == "icons";
    // The value stands in one column; with icons the names step back.
    let row = |kind: &str, icon: char, name: &str, format: &str| {
        let key = if icons { format!("{icon}  {{#0;37}}{name}") } else { name.to_string() };
        format!(r#"{{"type":"{kind}","key":"{key}","format":"{format}"}}"#)
    };
    let ours = format!(r##"{{#1}}LeafyUI{{#0}} {}"##, leafy_core::VERSION);
    let rows = [
        row("custom", '\u{f06c}', "ui", &ours),
        row("os", '\u{f303}', "os", "{name}"),
        row("kernel", '\u{f17c}', "kernel", "{release}"),
        row("uptime", '\u{f017}', "up", "{days}d {hours}h {minutes}m"),
        row("packages", '\u{f487}', "pkgs", "{all}"),
        r#""break""#.to_string(),
        row("shell", '\u{f489}', "shell", "{pretty-name}"),
        row("terminal", '\u{f120}', "term", "{pretty-name}"),
        r#""break""#.to_string(),
        row("cpu", '\u{f4bc}', "cpu", "{name}"),
        row("gpu", '\u{f26c}', "gpu", "{name}"),
        row("memory", '\u{efc5}', "mem", "{used} / {total}"),
        row("disk", '\u{f0a0}', "disk", "{size-used} / {size-total}").replace(r#""type":"disk""#, r#""type":"disk","folders":"/""#),
    ];
    let rows: Vec<String> = if icons { rows.into() } else { rows.into_iter().filter(|r| r != r#""break""#).collect() };
    let width = if icons { 13 } else { 9 };
    format!(
        r#"{{"display":{{"separator":"","key":{{"width":{width}}},"color":{{"keys":"{c}","title":"{c}"}}}},"modules":[{{"type":"title","format":"{{#1;{c}}}{{user-name}}{{#0;37}}@{{#1;{c}}}{{host-name}}{{#0}}"}},"break",{},"break",{{"type":"colors","symbol":"circle"}}]}}"#,
        rows.join(",")
    )
}

extern "C" {
    fn signal(sig: i32, f: extern "C" fn(i32)) -> usize;
    fn ioctl(fd: i32, req: std::ffi::c_ulong, ...) -> i32;
}

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed);
}

/// Rows of the terminal on stdout.
fn term_rows() -> usize {
    let mut size = [0u16; 4];
    const TIOCGWINSZ: std::ffi::c_ulong = 0x5413;
    // SAFETY: the call fills a `winsize`, four u16s.
    if unsafe { ioctl(1, TIOCGWINSZ, size.as_mut_ptr()) } == 0 { size[0] as usize } else { 0 }
}

pub fn run(args: Vec<String>) {
    let config = leafy_core::config::Config::load(&leafy_core::paths::config_file()).unwrap_or_default();
    leafy_core::i18n::set(leafy_core::i18n::resolve(&config.theme.language));
    let accent = leafy_shell::shell::theme_for(&config, leafy_shell::shell::auto_light_now()).roles.primary;
    let flag = leafy_core::pride::stripes(&config.theme.pride);
    let mut cmd = Command::new("fastfetch");
    if config.fetch.style != "classic" {
        let file = leafy_core::paths::cache_dir().join("fetch.jsonc");
        if leafy_core::fsio::save(&file, info(&config.fetch.style, accent).as_bytes()).is_ok() {
            cmd.arg("--config").arg(file);
        }
    }
    let tty = std::io::stdout().is_terminal();
    let leaf = if config.fetch.logo == "off" { None } else { Leaf::load() };
    let missing = |e: std::io::Error| eprintln!("fastfetch: {e}");
    let Some(leaf) = leaf else {
        // The system's logo, in the flag's colours when there is one.
        for (i, c) in flag.iter().take(6).enumerate() {
            cmd.arg(format!("--logo-color-{}", i + 1)).arg(format!("38;2;{};{};{}", c.r, c.g, c.b));
        }
        return missing(cmd.args(args).exec());
    };
    let still = lines(&leaf.dots(0.0), accent, &flag);
    cmd.args(["--logo-type", "data-raw", "--logo-padding-right", "3", "--logo"]).arg(still.join("\n")).args(args);
    if config.fetch.logo != "anim" || !tty {
        return missing(cmd.exec());
    }
    // One process more between fastfetch and the shell it looks for.
    let out = match cmd.args(["--pipe", "false"]).env("FFTS_IGNORE_PARENT", "1").stdin(Stdio::null()).stderr(Stdio::inherit()).output() {
        Ok(o) => o.stdout,
        Err(e) => return missing(e),
    };
    let mut tty = std::io::stdout().lock();
    let n = out.iter().filter(|b| **b == b'\n').count();
    // Long lines are cut, not wrapped (as fastfetch does itself): a wrapped
    // one takes a row more than counted, and the leaf was painted too low.
    let _ = tty.write_all(b"\x1b[?7l").and_then(|_| tty.write_all(&out)).and_then(|_| tty.write_all(b"\x1b[?7h")).and_then(|_| tty.flush());
    // Higher than the window: its top has scrolled away.
    if n < ROWS || n >= term_rows() {
        return;
    }
    // SAFETY: the handler only sets a flag.
    unsafe {
        signal(2, stop);
        signal(15, stop);
    }
    let mut paint = |rows: &[String], before: &str, after: &str| {
        let down = if n > ROWS { format!("\x1b[{}B", n - ROWS) } else { String::new() };
        let _ = write!(tty, "{before}\x1b[{n}A\r{}\r\n{down}{after}", rows.join("\r\n")).and_then(|_| tty.flush());
    };
    let start = Instant::now();
    let mut was = Vec::new();
    for i in 1.. {
        let t = start.elapsed().as_secs_f32();
        if t >= SHOW || STOP.load(Ordering::Relaxed) {
            break;
        }
        let dots = leaf.dots(sway(t));
        if dots != was {
            paint(&lines(&dots, accent, &flag), "\x1b[?25l", "");
            was = dots;
        }
        std::thread::sleep(Duration::from_secs_f32((i as f32 / FPS - start.elapsed().as_secs_f32()).max(0.0)));
    }
    paint(&still, "", "\x1b[?25h");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_leaf_is_whole_and_every_line_is_as_wide() {
        let leaf = Leaf::load().unwrap();
        for angle in [0.0, 0.14, -0.14] {
            let dots = leaf.dots(angle);
            let n = dots.iter().filter(|d| **d).count();
            assert!(n > DOTS * DOTS / 5 && n < DOTS * DOTS * 3 / 4, "{n}");
            // Nothing is cut off at the sides or the top.
            assert!((0..DOTS).all(|i| !dots[i] && !dots[i * DOTS] && !dots[i * DOTS + DOTS - 1]), "{angle}");
            let l = lines(&dots, Color::rgb(1, 2, 3), &leafy_core::pride::stripes("trans"));
            assert_eq!(l.len(), ROWS);
            assert!(l.iter().all(|l| l.split('m').nth(1).unwrap().chars().take_while(|c| *c != '\x1b').count() == COLS));
        }
        assert!(sway(0.0) == 0.0 && sway(SHOW).abs() < 1e-3);
        assert!(leafy_core::json::parse(&info("icons", Color::WHITE)).is_some());
    }
}
