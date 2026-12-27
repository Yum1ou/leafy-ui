//! What reaches the sound card: the outputs music can be sent to past the
//! system's mixer, and whether the playing file gets there bit for bit.

use leafy_core::i18n::t;
use leafy_core::json::J;
use leafy_shell::music::SoundPath;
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
    let out = leafy_core::proc::run_capture(Command::new("pactl").args(["-f", "json"]).args(args).env("LC_ALL", "C"), std::time::Duration::from_secs(3))?;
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
    let name = leafy_core::proc::run_capture(Command::new("pactl").arg("get-default-sink"), std::time::Duration::from_secs(3))?;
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
        // Not exact, but the slider beside says why: no tag for it.
        return SoundPath::Unknown;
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
        return SoundPath::Unknown;
    }
    SoundPath::Exact { direct: false }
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
}
