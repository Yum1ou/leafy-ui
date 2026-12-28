//! System sounds: Glitter's events, played from an XDG sound theme
//! (`/usr/share/sounds/NAME`, the freedesktop naming spec — by default
//! KDE's Ocean, recorded by sound designers) or from the built-in set
//! synthesised here (a port of Glitter's `tools/make_sounds.py`: short
//! bells, ticks and noise bursts; written once as a WAV into the cache).
//! Played by `pw-play` (or `paplay`), detached, so the shell never waits.

use std::path::PathBuf;

/// Event id and its English label (translated where shown).
pub const CATALOG: &[(&str, &str)] = &[
    ("volume", "Volume change"),
    ("notify", "Notification"),
    ("alarm", "Alarm and timer"),
    ("screenshot", "Screenshot"),
    ("trash_empty", "Emptying the trash"),
    ("delete", "Deleting files"),
    ("folder_enter", "Opening a folder"),
    ("startup", "System start"),
    ("shutdown", "Shutting down"),
    ("sleep", "Sleep"),
    ("wake", "Wake up"),
    ("confirm", "Question (yes or no)"),
    ("auth", "PIN or password prompt"),
    ("error", "Error"),
    ("charger_plug", "Charger connected"),
    ("charger_unplug", "Charger disconnected"),
];

const SR: u32 = 44_100;

/// Set by test harnesses: no file is written and nothing plays.
static SILENT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// No sound from this process from now on (tests of crates that use the
/// shell: they must neither make noise nor write the user's cache).
pub fn silence() {
    SILENT.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn silent() -> bool {
    cfg!(test) || SILENT.load(std::sync::atomic::Ordering::Relaxed)
}

/// Bump when a sound changes: old files in the cache are not reused.
const VERSION: u32 = 1;

#[derive(Clone, Copy)]
enum Wave {
    Sin,
    Square,
    Tri,
    Bell,
}

fn env(i: usize, n: usize, att: f32, decay: f32) -> f32 {
    let t = i as f32 / SR as f32;
    (t / att).min(1.0) * (-decay * i as f32 / n as f32).exp()
}

fn tone(freq: f32, dur: f32, vol: f32, decay: f32, to: Option<f32>, wave: Wave) -> Vec<f32> {
    let n = (SR as f32 * dur) as usize;
    let mut out = Vec::with_capacity(n);
    let mut ph = 0.0f32;
    for i in 0..n {
        let f = match to {
            Some(f2) => freq + (f2 - freq) * i as f32 / n as f32,
            None => freq,
        };
        ph += std::f32::consts::TAU * f / SR as f32;
        let s = match wave {
            Wave::Sin => ph.sin(),
            Wave::Square => {
                if ph.sin() > 0.0 { 0.5 } else { -0.5 }
            }
            Wave::Tri => std::f32::consts::FRAC_2_PI * ph.sin().asin(),
            Wave::Bell => 0.7 * ph.sin() + 0.3 * (ph * 2.76).sin() * (-8.0 * i as f32 / n as f32).exp(),
        };
        out.push(s * vol * env(i, n, 0.004, decay));
    }
    out
}

/// Low-passed noise; a small LCG keeps every build of a sound the same.
fn noise(dur: f32, vol: f32, decay: f32, lp: f32, seed: &mut u32) -> Vec<f32> {
    let n = (SR as f32 * dur) as usize;
    let mut out = Vec::with_capacity(n);
    let mut y = 0.0f32;
    for i in 0..n {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let r = (*seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
        y += lp * (r - y);
        out.push(y * vol * env(i, n, 0.002, decay));
    }
    out
}

fn mix(parts: Vec<(f32, Vec<f32>)>) -> Vec<f32> {
    let len = parts.iter().map(|(off, s)| s.len() + (off * SR as f32) as usize).max().unwrap_or(0);
    let mut out = vec![0.0f32; len];
    for (off, s) in parts {
        let o = (off * SR as f32) as usize;
        for (i, v) in s.into_iter().enumerate() {
            out[o + i] += v;
        }
    }
    out
}

/// The samples of event `id` (mono, 44.1 kHz), `None` for an unknown id.
pub fn synth(id: &str) -> Option<Vec<f32>> {
    const C5: f32 = 523.25;
    const E5: f32 = 659.25;
    const G5: f32 = 783.99;
    const A5: f32 = 880.0;
    const C6: f32 = 1046.5;
    const E6: f32 = 1318.5;
    let mut seed = 7u32;
    let bell = |f: f32, d: f32, v: f32, k: f32| tone(f, d, v, k, None, Wave::Bell);
    let tri = |f: f32, d: f32, v: f32, k: f32| tone(f, d, v, k, None, Wave::Tri);
    Some(match id {
        "volume" => tone(1500.0, 0.045, 0.4, 9.0, None, Wave::Sin),
        "notify" => mix(vec![(0.0, bell(E6, 0.35, 0.45, 7.0)), (0.11, bell(A5 * 1.5, 0.5, 0.45, 6.0))]),
        "trash_empty" => mix(vec![(0.0, noise(0.55, 0.55, 3.5, 0.18, &mut seed)), (0.0, tone(180.0, 0.3, 0.25, 8.0, Some(90.0), Wave::Sin))]),
        "delete" => mix(vec![(0.0, noise(0.22, 0.5, 8.0, 0.35, &mut seed)), (0.0, tone(260.0, 0.15, 0.35, 12.0, Some(110.0), Wave::Sin))]),
        "folder_enter" => tone(720.0, 0.06, 0.4, 10.0, Some(520.0), Wave::Tri),
        "alarm" => mix([A5, C6, A5, C6].iter().enumerate().map(|(k, &f)| (k as f32 * 0.16, bell(f, 0.5, 0.5, 6.0))).collect()),
        "startup" => mix([C5, E5, G5, C6].iter().enumerate().map(|(k, &f)| (k as f32 * 0.13, bell(f, 0.9 - k as f32 * 0.1, 0.32, 3.2))).collect()),
        "shutdown" => mix([C6, G5, E5, C5].iter().enumerate().map(|(k, &f)| (k as f32 * 0.14, bell(f, 0.8, 0.3, 3.8))).collect()),
        "sleep" => mix(vec![(0.0, bell(G5, 0.5, 0.3, 5.0)), (0.18, bell(C5, 0.7, 0.3, 4.0))]),
        "wake" => mix(vec![(0.0, bell(C5, 0.4, 0.3, 5.0)), (0.14, bell(G5, 0.6, 0.3, 4.0))]),
        "confirm" => mix(vec![(0.0, tri(660.0, 0.12, 0.4, 8.0)), (0.09, tri(880.0, 0.18, 0.4, 8.0))]),
        "auth" => mix(vec![(0.0, tri(520.0, 0.07, 0.4, 14.0)), (0.1, tri(520.0, 0.09, 0.4, 12.0)), (0.2, tri(780.0, 0.16, 0.35, 9.0))]),
        "error" => mix(vec![(0.0, tone(220.0, 0.13, 0.35, 5.0, Some(180.0), Wave::Square)), (0.16, tone(180.0, 0.2, 0.35, 5.0, Some(140.0), Wave::Square))]),
        "charger_plug" => tone(650.0, 0.16, 0.4, 7.0, Some(1050.0), Wave::Tri),
        "charger_unplug" => tone(1050.0, 0.16, 0.4, 7.0, Some(650.0), Wave::Tri),
        "screenshot" => mix(vec![(0.0, noise(0.04, 0.6, 20.0, 0.7, &mut seed)), (0.05, noise(0.09, 0.4, 15.0, 0.5, &mut seed))]),
        _ => return None,
    })
}

/// 16-bit mono WAV: peaks above 0.62 scaled down, a 6 ms fade at the end
/// (no click), as Glitter's `save`.
pub fn wav(mut s: Vec<f32>) -> Vec<u8> {
    let peak = s.iter().fold(1e-6f32, |m, x| m.max(x.abs()));
    let k = if peak > 0.62 { 0.62 / peak } else { 1.0 };
    let fade = (SR as f32 * 0.006) as usize;
    let n = s.len();
    for i in 0..fade.min(n) {
        s[n - 1 - i] *= i as f32 / fade as f32;
    }
    let data = (n * 2) as u32;
    let mut out = Vec::with_capacity(44 + n * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&SR.to_le_bytes());
    out.extend_from_slice(&(SR * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for x in s {
        out.extend_from_slice(&(((x * k).clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// The event's file in the cache, written the first time it is needed.
pub fn file(id: &str) -> Option<PathBuf> {
    if silent() {
        return None;
    }
    let dir = crate::paths::cache_dir().join(format!("sounds-{VERSION}"));
    let path = dir.join(format!("{id}.wav"));
    if path.is_file() {
        return Some(path);
    }
    let bytes = wav(synth(id)?);
    std::fs::create_dir_all(&dir).ok()?;
    // Written whole under another name first: a player started meanwhile
    // never reads half a file.
    let tmp = dir.join(format!(".{id}.{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes).ok()?;
    std::fs::rename(&tmp, &path).ok()?;
    Some(path)
}

/// The shell command that plays event `id` at `volume` (0..1) and returns
/// when it ends (so an action can follow it: `…; loginctl suspend`), `None`
/// for an unknown id or when the file cannot be written.
/// Freedesktop sound names for event `id`, most fitting first.
fn theme_names(id: &str) -> &'static [&'static str] {
    match id {
        "volume" => &["audio-volume-change"],
        "notify" => &["message-new-instant", "message"],
        "screenshot" => &["screen-capture", "camera-shutter"],
        "trash_empty" | "delete" => &["trash-empty"],
        "folder_enter" => &["button-pressed"],
        "startup" => &["desktop-login", "service-login"],
        "shutdown" => &["desktop-logout", "service-logout"],
        "sleep" => &["service-logout", "desktop-logout"],
        "wake" => &["service-login", "desktop-login"],
        "confirm" => &["dialog-question", "window-question", "dialog-information"],
        "auth" => &["dialog-warning-auth", "dialog-warning"],
        "alarm" => &["alarm-clock-elapsed", "complete"],
        "error" => &["dialog-error", "completion-fail", "dialog-warning"],
        "charger_plug" => &["power-plug", "device-added"],
        "charger_unplug" => &["power-unplug", "device-removed"],
        _ => &[],
    }
}

/// Where sound themes live, the user's own first (XDG base directories).
fn sound_dirs() -> Vec<PathBuf> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let mut out = vec![var("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| crate::paths::home().join(".local/share")).join("sounds")];
    let dirs = var("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    out.extend(dirs.split(':').filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("sounds")));
    out
}

/// A theme's `index.theme`: its sound folders, the themes it inherits and
/// its name (in the interface's language).
fn index(bases: &[PathBuf], theme: &str) -> Option<(Vec<String>, Vec<String>, String)> {
    let text = bases.iter().find_map(|d| std::fs::read_to_string(d.join(theme).join("index.theme")).ok())?;
    let own = format!("Name[{}]", crate::i18n::current().code());
    let (mut dirs, mut inherits, mut name, mut name_own) = (Vec::new(), Vec::new(), String::new(), String::new());
    let mut in_theme = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_theme = line == "[Sound Theme]";
            continue;
        }
        let Some((k, v)) = line.split_once('=').filter(|_| in_theme) else { continue };
        let list = || v.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty() && !p.contains('/')).collect::<Vec<_>>();
        match k.trim() {
            "Directories" => dirs = list(),
            "Inherits" => inherits = list(),
            "Name" => name = v.trim().to_string(),
            k if k == own => name_own = v.trim().to_string(),
            _ => {}
        }
    }
    if dirs.is_empty() {
        dirs.push("stereo".into());
    }
    let name = if !name_own.is_empty() { name_own } else if name.is_empty() { theme.to_string() } else { name };
    Some((dirs, inherits, name))
}

/// Installed sound themes, `(folder, name)`, A–Z; the built-in set first.
pub fn themes() -> Vec<(String, String)> {
    static FOUND: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
    let mut out = vec![("leafy".to_string(), crate::i18n::t("Leafy (simple)").to_string())];
    out.extend(
        FOUND
            .get_or_init(|| {
                let mut found: Vec<(String, String)> = Vec::new();
                let bases = sound_dirs();
                for dir in &bases {
                    let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                    for e in entries.flatten() {
                        let id = e.file_name().to_string_lossy().into_owned();
                        if found.iter().any(|(f, _)| *f == id) {
                            continue;
                        }
                        if let Some((_, _, name)) = index(&bases, &id) {
                            found.push((id, name));
                        }
                    }
                }
                found.sort_by_key(|(_, n)| n.to_lowercase());
                found
            })
            .iter()
            .cloned(),
    );
    out
}

/// The theme `setting` stands for: `auto` is Ocean when installed, else
/// freedesktop, else the built-in set.
pub fn resolve(setting: &str) -> String {
    if setting != "auto" {
        return setting.to_string();
    }
    let bases = sound_dirs();
    ["ocean", "freedesktop"].iter().find(|t| index(&bases, t).is_some()).map_or_else(|| "leafy".to_string(), |t| t.to_string())
}

/// The file theme `theme` has for event `id`: each name in turn, in the
/// theme, then what it inherits, then freedesktop (as the spec says).
fn theme_file(bases: &[PathBuf], theme: &str, id: &str) -> Option<PathBuf> {
    let mut chain: Vec<(String, Vec<String>)> = Vec::new();
    let mut next = vec![theme.to_string()];
    while let Some(t) = next.pop() {
        if chain.len() >= 6 || chain.iter().any(|(c, _)| *c == t) {
            continue;
        }
        if let Some((dirs, inherits, _)) = index(bases, &t) {
            next.extend(inherits.into_iter().rev());
            chain.push((t, dirs));
        }
        if next.is_empty() && !chain.iter().any(|(c, _)| c == "freedesktop") && chain.len() < 6 {
            next.push("freedesktop".into());
        }
    }
    theme_names(id).iter().find_map(|name| {
        chain.iter().find_map(|(t, dirs)| {
            bases.iter().find_map(|base| {
                dirs.iter().find_map(|sub| {
                    ["oga", "ogg", "wav"].iter().map(|ext| base.join(t).join(sub).join(format!("{name}.{ext}"))).find(|p| p.is_file())
                })
            })
        })
    })
}

/// The file event `id` plays with theme setting `theme`.
pub fn sound(theme: &str, id: &str) -> Option<PathBuf> {
    if silent() {
        return None;
    }
    match resolve(theme).as_str() {
        "leafy" => file(id),
        t => theme_file(&sound_dirs(), t, id),
    }
}

/// (`timeout`: while music has the card to itself nothing else sounds, and the
/// clicks would wait in line and come all at once.)
pub fn command(theme: &str, id: &str, volume: f32) -> Option<String> {
    let path = sound(theme, id)?;
    let f = format!("'{}'", path.display().to_string().replace('\'', "'\\''"));
    let v = volume.clamp(0.0, 1.0);
    let pa = (v * 65536.0).round() as u32;
    Some(format!(
        "if command -v pw-play >/dev/null; then timeout 8 pw-play --volume {v:.2} {f}; elif command -v paplay >/dev/null; then timeout 8 paplay --volume {pa} {f}; fi"
    ))
}

/// Play event `id` when the settings let it; detached.
pub fn play(cfg: &crate::config::SoundsConfig, id: &str) {
    if cfg.plays(id) {
        preview(&cfg.theme, id, cfg.volume);
    }
}

/// Play event `id` whatever the switches say (the settings' preview).
pub fn preview(theme: &str, id: &str, volume: f32) {
    if silent() {
        return;
    }
    if let Some(cmd) = command(theme, id, volume) {
        detach(&cmd);
    }
}

/// Run `cmd` in the background, orphaned: the `sh` that starts it exits at
/// once and is waited for, so no process is left to reap.
pub fn detach(cmd: &str) {
    let _ = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("({cmd}) >/dev/null 2>&1 &"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .and_then(|mut c| c.wait());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_files_follow_names_inheritance_and_freedesktop() {
        let base = std::env::temp_dir().join(format!("leafy-sounds-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let put = |p: &str, body: &str| {
            let p = base.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        };
        put("mine/index.theme", "[Sound Theme]\nName=Mine\nName[pl]=Mój\nInherits=parent\nDirectories=stereo\n");
        put("mine/stereo/audio-volume-change.ogg", "x");
        put("parent/index.theme", "[Sound Theme]\nName=Parent\n");
        put("parent/stereo/message.oga", "x");
        put("freedesktop/index.theme", "[Sound Theme]\nName=Default\n");
        put("freedesktop/stereo/camera-shutter.oga", "x");
        let bases = [base.clone()];
        let got = |id: &str| theme_file(&bases, "mine", id).map(|p| p.strip_prefix(&base).unwrap().display().to_string());
        assert_eq!(got("volume").as_deref(), Some("mine/stereo/audio-volume-change.ogg"));
        // A less exact name, found in the parent theme.
        assert_eq!(got("notify").as_deref(), Some("parent/stereo/message.oga"));
        // Neither has it: freedesktop, with the second name.
        assert_eq!(got("screenshot").as_deref(), Some("freedesktop/stereo/camera-shutter.oga"));
        assert_eq!(got("folder_enter"), None);
        assert_eq!(index(&bases, "mine").unwrap().2, "Mine");
        assert!(index(&bases, "nope").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn every_event_has_a_short_clean_sound() {
        for (id, _) in CATALOG {
            let s = synth(id).unwrap_or_else(|| panic!("{id} has no sound"));
            let secs = s.len() as f32 / SR as f32;
            assert!(secs > 0.03 && secs < 1.5, "{id}: {secs} s");
            let bytes = wav(s.clone());
            assert_eq!(&bytes[..4], b"RIFF");
            assert_eq!(bytes.len(), 44 + s.len() * 2);
            // Ends in silence (no click) and never clips.
            let last = i16::from_le_bytes([bytes[bytes.len() - 2], bytes[bytes.len() - 1]]);
            assert!(last.abs() < 64, "{id} ends at {last}");
            let peak = bytes[44..].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]]).unsigned_abs()).max().unwrap();
            assert!(peak <= (0.62 * 32767.0) as u16 + 2, "{id}: peak {peak}");
        }
        assert!(synth("nope").is_none());
        assert!(sound("auto", "notify").is_none(), "tests never pick a file");
        // The same every time (the noise is seeded).
        assert_eq!(synth("delete"), synth("delete"));
    }
}
