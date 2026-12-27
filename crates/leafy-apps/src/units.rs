//! "5 cm na m", "2.5 kg to g", "20 c in f", "100 pln to usd": what the search
//! answers (Glitter's `Units.js`; the tables are the calculator's).

use crate::calc::{self, CATEGORIES};
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Is(String),
    /// The exchange rates are on their way: ask again when [`rates_done`].
    Rates,
}

/// Other names, lower case; `funt` alone is the weight, as in Glitter.
const NAMES: &[(&str, &str, &str)] = &[
    ("length", "mm", "milimetr milimetry milimetrow milimetrów"),
    ("length", "cm", "centymetr centymetry centymetrow centymetrów"),
    ("length", "dm", "decymetr"),
    ("length", "m", "metr metry metrow metrów meter meters"),
    ("length", "km", "kilometr kilometry kilometrow kilometrów"),
    ("length", "in", "inch cal cale cali \""),
    ("length", "ft", "feet foot stopa stopy stop"),
    ("length", "yd", "yard jard jardy"),
    ("length", "mi", "mile miles mila mil"),
    ("length", "nmi", "nm"),
    ("mass", "mg", "miligram miligramy"),
    ("mass", "g", "gram gramy gramow gramów"),
    ("mass", "dag", "dekagram dekagramy"),
    ("mass", "kg", "kilogram kilogramy kilo kilogramow kilogramów"),
    ("mass", "t", "tona tony ton"),
    ("mass", "oz", "uncja uncje ounce"),
    ("mass", "lb", "lbs funt funty pound pounds"),
    ("mass", "st", "stone"),
    ("volume", "ml", "mililitr mililitry"),
    ("volume", "l", "litr litry litrow litrów liter"),
    ("volume", "m3", "m³"),
    ("volume", "tsp", "lyzeczka łyżeczka lyzeczki łyżeczki"),
    ("volume", "tbsp", "lyzka łyżka lyzki łyżki"),
    ("volume", "cup", "cups szklanka szklanki"),
    ("volume", "pt", "pint"),
    ("volume", "qt", "quart"),
    ("volume", "gal", "galon galony gallon"),
    ("area", "mm2", "mm²"),
    ("area", "cm2", "cm²"),
    ("area", "m2", "m²"),
    ("area", "ha", "hektar hektary"),
    ("area", "km2", "km²"),
    ("area", "in2", "in²"),
    ("area", "ft2", "ft²"),
    ("area", "ac", "akr akry acre acres"),
    ("speed", "km/h", "kmh kph"),
    ("speed", "kn", "wezel węzeł wezly węzły wezlow węzłów knot knots"),
    ("time", "s", "sek sekunda sekundy sekund sec second seconds"),
    ("time", "min", "minuta minuty minut minute minutes"),
    ("time", "h", "godz godzina godziny godzin hour hours"),
    ("time", "d", "dzien dzień dni day days"),
    ("time", "wk", "tydzien tydzień tygodnie tygodni week weeks"),
    ("angle", "deg", "° stopien stopień stopnie stopni"),
    ("angle", "rad", "radian radiany"),
    ("temp", "C", "°c celsjusz celsjusza celsius"),
    ("temp", "F", "°f fahrenheit fahrenheita"),
    ("temp", "K", "°k kelwin kelwiny kelvin"),
    ("currency", "PLN", "zł zl zloty złoty złotych zlotych zlote złote"),
    ("currency", "USD", "$ dolar dolary dolarow dolarów dollar dollars"),
    ("currency", "EUR", "€ euro"),
    ("currency", "GBP", "£ funtow funtów"),
    ("currency", "CHF", "frank franki frankow franków"),
    ("currency", "CZK", "korona korony koron"),
    ("currency", "JPY", "¥ jen jeny jenow jenów yen"),
    ("currency", "CNY", "juan juany yuan rmb"),
    ("currency", "UAH", "hrywna hrywny hrywien"),
];

/// Every (category, unit) a word can mean.
fn meanings(word: &str) -> Vec<(usize, usize)> {
    let word = word.trim().trim_end_matches('.');
    let low = word.to_lowercase();
    let mut out: Vec<(usize, usize)> = Vec::new();
    // As it is written first: B and b, MB and Mb differ.
    for same_case in [true, false] {
        for (c, cat) in CATEGORIES.iter().enumerate() {
            for (u, (symbol, _)) in cat.units.iter().enumerate() {
                if (if same_case { *symbol == word } else { symbol.to_lowercase() == low }) && !out.contains(&(c, u)) {
                    out.push((c, u));
                }
            }
        }
    }
    for (id, symbol, names) in NAMES {
        if names.split(' ').any(|n| n == low) {
            if let Some(c) = CATEGORIES.iter().position(|c| c.id == *id) {
                if let Some(u) = CATEGORIES[c].units.iter().position(|u| u.0 == *symbol) {
                    out.push((c, u));
                }
            }
        }
    }
    out
}

/// `(amount, category, from, to)`.
fn parse(input: &str) -> Option<(f64, usize, usize, usize)> {
    let input = input.trim();
    let end = input.char_indices().find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || *c == ',' || (*i == 0 && *c == '-'))).map(|(i, _)| i)?;
    let amount: f64 = input[..end].replace(',', ".").parse().ok()?;
    let rest = input[end..].replace("->", " → ").replace("=>", " → ").replace('=', " → ").replace('→', " → ");
    let words: Vec<&str> = rest.split_whitespace().collect();
    // "5 in in cm": every joining word may be the one.
    (1..words.len().saturating_sub(1)).find_map(|i| {
        if !matches!(words[i].to_lowercase().as_str(), "to" | "in" | "na" | "do" | "as" | "→") {
            return None;
        }
        let (from, to) = (meanings(&words[..i].join(" ")), meanings(&words[i + 1..].join(" ")));
        from.iter().find_map(|a| to.iter().find(|b| a.0 == b.0).map(|b| (amount, a.0, a.1, b.1)))
    })
}

pub fn answer(input: &str) -> Option<Answer> {
    let (amount, cat, from, to) = parse(input)?;
    let (cat, unit) = (&CATEGORIES[cat], CATEGORIES[cat].units[to].0);
    if cat.id == "currency" {
        let rates = calc::load_rates_cache();
        ask_rates();
        return Some(match calc::convert_currency(cat, from, to, amount, &rates) {
            Some(v) => Answer::Is(format!("{v:.2} {unit}")),
            None if rates_done() => return None,
            None => Answer::Rates,
        });
    }
    let v = calc::convert(cat, from, to, amount)?;
    // Ten digits that count: 0.1 + 0.2 stays 0.3.
    let v: f64 = format!("{v:.9e}").parse().ok()?;
    Some(Answer::Is(format!("{} {}{unit}", calc::fmt(v), if cat.id == "temp" { "°" } else { "" })))
}

/// 0 = never asked, 1 = under way, 2 = over.
static RATES: AtomicU8 = AtomicU8::new(0);

pub fn rates_done() -> bool {
    RATES.load(Ordering::Acquire) == 2
}

/// Today's rates, once in a session and not when the file is from today.
fn ask_rates() {
    if RATES.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() {
        return;
    }
    let fresh = std::fs::metadata(calc::rates_cache_path())
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().is_ok_and(|e| e.as_secs() < 86400));
    if fresh {
        return RATES.store(2, Ordering::Release);
    }
    std::thread::spawn(|| {
        calc::fetch_and_save_rates();
        RATES.store(2, Ordering::Release);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_answered_like_in_glitter() {
        let is = |q: &str| match answer(q) {
            Some(Answer::Is(s)) => s,
            other => panic!("{q}: {other:?}"),
        };
        for (q, a) in [
            ("5 cm na m", "0.05 m"),
            ("2,5 kg to g", "2500 g"),
            ("20 c in f", "68 °F"),
            ("5 in in cm", "12.7 cm"),
            ("3 cale -> cm", "7.62 cm"),
            ("8 Mb do MB", "1 MB"),
            ("90 minut na h", "1.5 h"),
            ("-10 celsjusza na fahrenheita", "14 °F"),
        ] {
            assert_eq!(is(q), a, "{q}");
        }
        for q in ["5", "5 cm", "firefox na pulpicie", "5 cm na kg", "2 + 2", "7 dni do świąt", "="] {
            assert_eq!(answer(q), None, "{q}");
        }
        // Money is only understood here: asking would reach for the network.
        assert_eq!(parse("100 zł na €").map(|p| CATEGORIES[p.1].id), Some("currency"));
    }
}
