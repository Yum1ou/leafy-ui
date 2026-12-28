//! What reaches the sound card: the outputs music can be sent to past the
//! system's mixer, and whether the playing file gets there bit for bit.

use leafy_core::i18n::t;
use leafy_core::json::J;
use crate::music::SoundPath;
use leafy_core::mpv::{connect, property};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::process::Command;

/// A sound card's output, named as ALSA does (`hw:CARD=PCH,DEV=0`: by the
/// card's own name, which stays when another card is plugged in).
#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub hw: String,
    pub label: String,
}

/// Outputs that can be opened now.
pub fn devices() -> Vec<Device> {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let lit = |card: usize| {
        std::fs::read_dir(format!("/proc/asound/card{card}"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("eld#"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok())
            .any(|eld| eld.lines().any(|l| l.starts_with("monitor_present") && l.trim_end().ends_with('1')))
    };
    parse(&read("/proc/asound/cards"), &read("/proc/asound/pcm"), lit)
}

/// From `/proc/asound/cards` and `/proc/asound/pcm`; `screen(card)`: a screen
/// is plugged into one of its HDMI outputs.
fn parse(cards: &str, pcm: &str, screen: impl Fn(usize) -> bool) -> Vec<Device> {
    // " 0 [PCH            ]: HDA-Intel - HDA Intel PCH"
    let names: Vec<(usize, String, String)> = cards
        .lines()
        .filter_map(|l| {
            let (n, rest) = l.trim_start().split_once(" [")?;
            let (id, rest) = rest.split_once("]:")?;
            Some((n.trim().parse().ok()?, id.trim().to_string(), rest.rsplit(" - ").next()?.trim().to_string()))
        })
        .collect();
    // "00-00: ALC298 Analog : ALC298 Analog : playback 1 : capture 1"
    pcm.lines()
        .filter(|l| l.contains("playback"))
        .filter_map(|l| {
            let (at, rest) = l.split_once(": ")?;
            let (card, dev) = at.split_once('-')?;
            let (card, dev): (usize, usize) = (card.trim().parse().ok()?, dev.trim().parse().ok()?);
            let name = rest.split(" : ").next()?.trim();
            let (_, id, title) = names.iter().find(|c| c.0 == card)?;
            if name.contains("HDMI") && !screen(card) {
                return None;
            }
            Some(Device { hw: format!("hw:CARD={id},DEV={dev}"), label: name_of(title, name) })
        })
        .collect()
}

/// A USB DAC is known by its card ("FiiO K3"), a built-in one by its chip.
fn name_of(card: &str, output: &str) -> String {
    let plain = matches!(output, "" | "USB Audio") || output == card;
    if plain {
        card.to_string()
    } else if card.contains("HDA") || card.contains("PCH") {
        output.to_string()
    } else {
        format!("{card} · {output}")
    }
}

/// The card's part of a device's name, for its mixer: `hw:CARD=PCH`.
pub fn mixer_of(hw: &str) -> String {
    hw.split(',').next().unwrap_or(hw).to_string()
}

/// Whether a name from the settings is a device's (it goes to a command).
pub fn valid(hw: &str) -> bool {
    hw.starts_with("hw:") && hw.chars().all(|c| c.is_ascii_alphanumeric() || ":=,_-".contains(c))
}

fn pactl(args: &[&str]) -> Option<J> {
    let out = leafy_core::proc::run_capture(Command::new("pactl").args(["-f", "json"]).args(args).env("LC_ALL", "C"), Duration::from_secs(3))?;
    leafy_core::json::parse(out.trim())
}

/// Ask the sound server to let go of the card (it takes it back by itself
/// when something plays through it again).
pub fn release_card(hw: &str) {
    let id = mixer_of(hw).trim_start_matches("hw:CARD=").to_string();
    let number = std::fs::read_link(format!("/proc/asound/{id}")).ok().map(|p| p.to_string_lossy().trim_start_matches("card").to_string());
    let Some(sinks) = pactl(&["list", "sinks"]) else { return };
    for s in sinks.arr().into_iter().flatten() {
        let card = s.get("properties").and_then(|p| p.get("alsa.card")).and_then(|c| c.str().map(str::to_string));
        if card.is_some() && card == number {
            if let Some(name) = s.get("name").and_then(|n| n.str()) {
                let _ = Command::new("pactl").args(["suspend-sink", name, "1"]).status();
            }
        }
    }
}

/// The system's output as it runs now.
#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    pub rate: u32,
    pub depth: u8,
    /// Per cent.
    pub volume: u32,
    pub bluetooth: bool,
    /// Something else plays too: the two are mixed.
    pub mixed: bool,
}

pub fn system_sink() -> Option<Sink> {
    let name = leafy_core::proc::run_capture(Command::new("pactl").arg("get-default-sink"), Duration::from_secs(3))?;
    let sinks = pactl(&["list", "sinks"])?;
    let s = sinks.arr()?.iter().find(|s| s.get("name").and_then(|n| n.str()) == Some(name.trim()))?;
    // "s32le 2ch 48000Hz"
    let spec = s.get("sample_specification")?.str()?;
    let volume = match s.get("volume").and_then(|v| v.obj()) {
        Some(channels) => channels.iter().filter_map(|(_, c)| c.get("value_percent")?.str()?.trim_end_matches('%').trim().parse::<u32>().ok()).min().unwrap_or(100),
        None => 100,
    };
    let mixed = pactl(&["list", "sink-inputs"]).is_some_and(|l| {
        l.arr().into_iter().flatten().any(|i| {
            let running = i.get("corked").and_then(|c| c.bool()) == Some(false);
            let app = i.get("properties").and_then(|p| p.get("application.name")).and_then(|n| n.str()).unwrap_or("");
            running && !app.contains("mpv")
        })
    });
    Some(Sink {
        rate: spec.split_whitespace().last()?.trim_end_matches("Hz").parse().ok()?,
        depth: depth_of(spec.split_whitespace().next()?),
        volume,
        bluetooth: name.starts_with("bluez"),
        mixed,
    })
}

/// Bits a sample format keeps ("s16", "s32le", "floatp"): a 32-bit float
/// holds 24.
pub fn depth_of(format: &str) -> u8 {
    match format.trim_end_matches('p') {
        f if f.starts_with("float") || f.starts_with("s24") => 24,
        f if f.starts_with("double") || f.starts_with("s32") || f.starts_with("s64") => 32,
        f if f.starts_with("s16") => 16,
        _ => 8,
    }
}

/// The playing file and what mpv sends out.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub lossless: bool,
    pub rate: u32,
    pub depth: u8,
    pub out_rate: u32,
    pub out_depth: u8,
    /// mpv's own volume, per cent.
    pub volume: u32,
    /// Straight to the card.
    pub direct: bool,
}

/// Does every sample reach the card as it is in the file?
pub fn judge(s: &Stream, sink: Option<&Sink>) -> SoundPath {
    let khz = |r: u32| {
        let k = format!("{:.1}", r as f64 / 1000.0);
        k.strip_suffix(".0").unwrap_or(&k).to_string()
    };
    let changed = |why: String| SoundPath::Changed(why);
    // An `s32` file holds 24 bits (that is how they are decoded).
    let depth = s.depth.min(24);
    if !s.lossless {
        return changed(t("Lossy file").into());
    }
    if s.out_rate != s.rate {
        return changed(format!("{} {} kHz", t("Converted to"), khz(s.out_rate)));
    }
    if s.out_depth < depth {
        return changed(format!("{} {} bit", t("Converted to"), s.out_depth));
    }
    if s.volume != 100 {
        return changed(format!("{} {}%", t("Volume"), s.volume));
    }
    if s.direct {
        return SoundPath::Exact { direct: true };
    }
    let Some(sink) = sink else { return SoundPath::Unknown };
    if sink.bluetooth {
        return changed("Bluetooth".into());
    }
    if sink.rate != s.rate {
        return changed(format!("{} {} kHz", t("System converts to"), khz(sink.rate)));
    }
    if sink.depth < depth {
        return changed(format!("{} {} bit", t("System converts to"), sink.depth));
    }
    if sink.mixed {
        return changed(t("Mixed with other sounds").into());
    }
    if sink.volume != 100 {
        return changed(format!("{} {}%", t("Volume"), sink.volume));
    }
    SoundPath::Exact { direct: false }
}

/// The playing file and the way it takes.
#[derive(Clone)]
pub struct Probe {
    pub format: String,
    pub path: SoundPath,
    /// mpv could not open the card.
    pub silent: bool,
    pub mixer: Option<f32>,
}

/// "FLAC · 44.1 kHz · 16 bit" from mpv's words for them. The sample format
/// says the depth only where nothing was lost (24 bits come in `s32`).
fn format_text(codec: &str, rate: f64, sample: &str, kbps: f64) -> String {
    let codec = codec.split('_').next().unwrap_or(codec);
    let khz = format!("{:.1}", rate / 1000.0);
    let mut out = format!("{} · {} kHz", codec.to_uppercase(), khz.strip_suffix(".0").unwrap_or(&khz));
    if matches!(codec, "flac" | "alac" | "pcm" | "wavpack" | "ape") {
        match sample.trim_end_matches('p') {
            "s16" => out.push_str(" · 16 bit"),
            "s32" => out.push_str(" · 24 bit"),
            _ => {}
        }
    }
    if kbps >= 1.0 {
        out.push_str(&format!(" · {kbps:.0} kb/s"));
    }
    out
}

/// Codecs that keep every sample.
fn lossless(codec: &str) -> bool {
    ["flac", "alac", "pcm", "wavpack", "ape", "tta", "mlp", "truehd"].contains(&codec.split('_').next().unwrap_or(codec))
}

/// Send command lines and wait for every reply: mpv drops what is still
/// running (a `loadlist` reading its file) when the client hangs up.
/// `false` when no mpv of ours answered them all.
pub fn send_all(commands: &str) -> bool {
    let Some(mut stream) = connect() else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    if stream.write_all(commands.as_bytes()).is_err() {
        return false;
    }
    let mut left = commands.lines().count();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while left > 0 {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            // Replies carry "error"; events (no "error") come in between.
            Ok(_) if line.contains("\"error\"") => left -= 1,
            Ok(_) => {}
        }
    }
    left == 0
}

/// `mixer`: turn the card's own volume and leave the samples alone.
/// `false` when no mpv of ours runs.
pub fn set_volume(volume: f32, mixer: bool) -> bool {
    let v = volume * 100.0;
    send_all(&if mixer {
        format!("{{\"command\":[\"set_property\",\"ao-volume\",{v:.0}]}}\n")
    } else {
        format!("{{\"command\":[\"set_property\",\"volume\",{v:.0}]}}\n")
    })
}

pub fn set(name: &str, value: &str) -> bool {
    send_all(&format!("{{\"command\":[\"set_property\",\"{name}\",\"{value}\"]}}\n"))
}

/// The card's volume as ALSA calls it, and its range in dB when that is
/// known. A USB DAC names it as it likes ("PCM", "Headphone"), where mpv
/// looks for "Master".
pub fn mixer(hw: &str) -> (String, Option<(f32, f32)>) {
    let id = mixer_of(hw).trim_start_matches("hw:CARD=").to_string();
    let usb = std::fs::read_to_string(format!("/proc/asound/{id}/usbmixer")).unwrap_or_default();
    parse_mixer(&usb).unwrap_or(("Master".into(), None))
}

fn parse_mixer(usb: &str) -> Option<(String, Option<(f32, f32)>)> {
    let mut name = None;
    for l in usb.lines().map(str::trim) {
        if let Some(c) = l.strip_prefix("Control: name=\"") {
            name = c.split_once(" Playback Volume\"").map(|(n, _)| n.to_string());
        } else if let (Some(n), Some(v)) = (&name, l.strip_prefix("Volume: ")) {
            if !n.chars().all(|c| c.is_ascii_alphanumeric() || " -_".contains(c)) {
                continue;
            }
            let of = |key: &str| v.split(", ").find_map(|p| p.strip_prefix(key)?.strip_prefix('=')?.parse::<f32>().ok()).map(|d| d / 100.0);
            let range = of("dBmin").zip(of("dBmax")).filter(|(a, b)| b - a > 1.0);
            return Some((n.clone(), range));
        }
    }
    None
}

/// Where the card's volume has to stand to be as loud as now, with the player
/// at full scale. `card`: per cent now; `soft`: the player's, 0..1 (mpv
/// turns the sound down by its cube).
fn as_loud(card: f32, soft: f32, range: Option<(f32, f32)>) -> f32 {
    let to = match range {
        Some((low, high)) => card + 60.0 * soft.max(0.001).log10() / (high - low) * 100.0,
        // Not known: rather quieter than louder.
        None => card * soft * soft,
    };
    to.clamp(0.0, card)
}

fn full_scale() -> PathBuf {
    leafy_core::paths::cache_dir().join("music-mixer")
}

/// What mpv is started with to play on `device`: past the system's mixer,
/// and at full scale once the card has been given the volume.
pub fn start_options(device: &str, volume: f32) -> String {
    let full = std::fs::read_to_string(full_scale()).is_ok_and(|d| d == device);
    format!(
        " --audio-device=alsa/{device} --alsa-mixer-device={} --alsa-mixer-name='{}' --volume={:.0}",
        mixer_of(device),
        mixer(device).0,
        if full { 100.0 } else { volume * 100.0 }
    )
}

/// Give the loudness to the card, when it has a volume, and send the samples
/// at full scale. Never louder than it was. The card's volume, per cent.
pub fn use_mixer(device: &str) -> Option<f32> {
    let was = property("ao-volume")?.num()? as f32;
    let soft = (property("volume")?.num()? / 100.0).clamp(0.0, 1.0) as f32;
    let to = as_loud(was, soft, mixer(device).1);
    if !set_volume(to / 100.0, true) {
        return None;
    }
    // Only once the card has really taken it.
    let now = property("ao-volume")?.num()? as f32;
    if (now - to).abs() > 4.0 || !set_volume(1.0, false) {
        return None;
    }
    let _ = std::fs::create_dir_all(leafy_core::paths::cache_dir());
    let _ = std::fs::write(full_scale(), device);
    Some(now)
}

/// What plays and what becomes of it on the way out. `device`: the card it
/// should go straight to, or empty. `hand`: give that card the volume.
pub fn probe(song: &Path, device: &str, hand: bool) -> Option<Probe> {
    if property("path").and_then(|p| p.str().map(PathBuf::from)).as_deref() != Some(song) {
        return None;
    }
    let codec = property("audio-codec-name")?;
    let codec = codec.str()?;
    let rate = property("audio-params/samplerate")?.num()?;
    let sample = property("audio-params/format")?;
    let sample = sample.str().unwrap_or("");
    let whole = lossless(codec);
    // A lossless file's rate changes all the time: its average.
    let average = || Some(std::fs::metadata(song).ok()?.len() as f64 * 8.0 / property("duration")?.num().filter(|d| *d > 0.0)? / 1000.0);
    let kbps = if whole { average() } else { property("audio-bitrate").and_then(|b| b.num()).map(|b| b / 1000.0).or_else(average) };
    let format = format_text(codec, rate, sample, kbps.unwrap_or(0.0));
    let ao = property("current-ao").and_then(|a| a.str().map(str::to_string));
    let direct = !device.is_empty() && ao.as_deref() == Some("alsa");
    let volume = property("volume").and_then(|v| v.num()).unwrap_or(100.0);
    // Started straight on a card: hand it the volume, once.
    let mut mixer_at = None;
    let mut soft = volume;
    if direct {
        let card = || property("ao-volume").and_then(|v| v.num()).map(|v| v as f32);
        if (volume - 100.0).abs() > 0.5 && hand {
            // It may look for a volume this card does not have.
            let name = mixer(device).0;
            if card().is_none() && property("alsa-mixer-name").is_some_and(|n| n.str() != Some(name.as_str())) {
                set("alsa-mixer-device", &mixer_of(device));
                set("alsa-mixer-name", &name);
                send_all("{\"command\":[\"ao-reload\"]}\n");
                std::thread::sleep(Duration::from_millis(400));
            }
            mixer_at = use_mixer(device);
            if mixer_at.is_some() {
                soft = 100.0;
            }
        } else {
            mixer_at = card();
        }
    }
    let out = |name: &str| property(&format!("audio-out-params/{name}"));
    let path = match (out("samplerate").and_then(|r| r.num()), out("format").and_then(|f| f.str().map(depth_of))) {
        (Some(out_rate), Some(out_depth)) => {
            let stream = Stream { lossless: whole, rate: rate as u32, depth: depth_of(sample), out_rate: out_rate as u32, out_depth, volume: soft.round() as u32, direct };
            let sink = (!direct && whole).then(system_sink).flatten();
            judge(&stream, sink.as_ref())
        }
        _ => SoundPath::Unknown,
    };
    Some(Probe { format, path, silent: ao.is_none(), mixer: mixer_at })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outputs_come_with_the_cards_own_names() {
        let cards = " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0x6001130000 irq 164\n 1 [K3             ]: USB-Audio - FiiO K3\n                      FiiO at usb\n";
        let pcm = "00-00: ALC298 Analog : ALC298 Analog : playback 1 : capture 1\n00-03: HDMI 0 : HDMI 0 : playback 1\n01-00: USB Audio : USB Audio : playback 1\n00-06: Mic : Mic : capture 1\n";
        let d = parse(cards, pcm, |_| false);
        assert_eq!(d.iter().map(|d| d.hw.as_str()).collect::<Vec<_>>(), ["hw:CARD=PCH,DEV=0", "hw:CARD=K3,DEV=0"]);
        assert_eq!(d[1].label, "FiiO K3");
        assert_eq!(parse(cards, pcm, |_| true).len(), 3);
        assert!(d.iter().all(|d| valid(&d.hw)) && !valid("hw:0'; rm") && !valid("default"));
        assert_eq!(mixer_of(&d[0].hw), "hw:CARD=PCH");
    }

    #[test]
    fn bit_perfect_only_when_nothing_touches_the_samples() {
        let s = Stream { lossless: true, rate: 44100, depth: 16, out_rate: 44100, out_depth: 16, volume: 100, direct: false };
        let sink = Sink { rate: 44100, depth: 32, volume: 100, bluetooth: false, mixed: false };
        let exact = |s: &Stream, k: &Sink| matches!(judge(s, Some(k)), SoundPath::Exact { .. });
        assert!(exact(&s, &sink));
        assert!(!exact(&s, &Sink { rate: 48000, ..sink.clone() }));
        assert!(!exact(&s, &Sink { volume: 80, ..sink.clone() }));
        assert!(!exact(&s, &Sink { mixed: true, ..sink.clone() }));
        assert!(!exact(&s, &Sink { bluetooth: true, ..sink.clone() }));
        assert!(!exact(&Stream { volume: 70, ..s.clone() }, &sink));
        assert!(!exact(&Stream { lossless: false, ..s.clone() }, &sink));
        assert!(!exact(&Stream { depth: 32, ..s.clone() }, &sink), "24 bits do not fit in 16");
        assert_eq!(judge(&s, None), SoundPath::Unknown);
        // Past the system its state does not matter.
        assert_eq!(judge(&Stream { direct: true, ..s.clone() }, None), SoundPath::Exact { direct: true });
        assert!(matches!(judge(&Stream { direct: true, out_rate: 48000, ..s }, None), SoundPath::Changed(_)));
    }

    #[test]
    fn the_format_names_the_depth_only_where_it_is_known() {
        assert_eq!(format_text("flac", 44100.0, "s16", 912.4), "FLAC · 44.1 kHz · 16 bit · 912 kb/s");
        assert_eq!(format_text("flac", 96000.0, "s32", 0.0), "FLAC · 96 kHz · 24 bit");
        assert_eq!(format_text("pcm_s16le", 48000.0, "s16", 0.0), "PCM · 48 kHz · 16 bit");
        assert_eq!(format_text("mp3", 44100.0, "floatp", 320.0), "MP3 · 44.1 kHz · 320 kb/s");
    }

    #[test]
    fn the_card_takes_the_volume_over_and_never_gets_louder() {
        let usb = "USB Mixer: usb_id=0x1\n  Unit: 1\n    Control: name=\"Clock Source 1 Validity\", index=0\n    Volume: min=0, max=1, dBmin=0, dBmax=0\n  Unit: 10\n    Control: name=\"PCM Playback Volume\", index=0\n    Info: id=10\n    Volume: min=-15360, max=0, dBmin=-6000, dBmax=0\n";
        assert_eq!(parse_mixer(usb), Some(("PCM".into(), Some((-60.0, 0.0)))));
        assert_eq!(parse_mixer("no"), None);
        // 76% in mpv is 7 dB down: 12% of a 60 dB range.
        let at = as_loud(62.5, 0.76, Some((-60.0, 0.0)));
        assert!((at - 50.6).abs() < 0.3, "{at}");
        assert_eq!(as_loud(40.0, 1.0, Some((-60.0, 0.0))), 40.0);
        assert!(as_loud(80.0, 0.5, None) <= 20.1 && as_loud(10.0, 0.05, Some((-60.0, 0.0))) == 0.0);
    }
}
