//! Sizes, speeds, remaining times and percentages as the UI shows them.
//!
//! Sizes use binary units (1 KB = 1024 B) with the short names people know.
//!
//! Rounding, decided once so every column agrees:
//! - Bytes are exact (`1023 B`); from 1024 on the value is shown in KB.
//! - KB always has one decimal (`1.0 KB`, `1023.9 KB`), so the jump from bytes is visible.
//! - Above KB three significant digits: `2.34 GB`, `12.5 MB`, `125 MB`. A zero in the
//!   second decimal is dropped (`1.50` becomes `1.5`), one decimal always stays.
//!   Values from 999.5 up to just under 1024 of a unit show as whole numbers
//!   (`1000 MB`, `1023 MB`): binary units only roll over at 1024.
//! - A value that would round to 1024 of a unit is shown as `1.0` of the next one.
//! - Rounding is half away from zero, the way people round.
//! - The largest unit is EB; `u64::MAX` is `16.0 EB`.
//!
//! Language: English as above. German writes a decimal comma (`1,5 MB`, `2,34 GB`,
//! `1,5 MB/s`) and spells times `45 s`, `4 min 05 s`, `2 h 03 min`, `3 T 04 h`.

use crate::Language;

/// Unit names from bytes upwards; a `u64` never needs more than EB.
const UNITS: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
/// Binary step between units.
const STEP: f64 = 1024.0;
/// Index of KB in `UNITS`: the one unit with a fixed single decimal.
const KB_INDEX: usize = 1;
/// Shown for an unknown remaining time and for one too long to mean anything.
const INFINITE: &str = "∞";
const SECS_PER_MINUTE: u64 = 60;
const SECS_PER_HOUR: u64 = 60 * SECS_PER_MINUTE;
const SECS_PER_DAY: u64 = 24 * SECS_PER_HOUR;
/// Beyond this many days the estimate is shown as unknown: it means nothing to anyone
/// and would widen the column.
const MAX_ETA_DAYS: u64 = 99;
const FULL_PERCENT: u8 = 100;

/// A size, for example `0 B`, `1023 B`, `1.0 KB`, `1.5 MB`, `2.34 GB` (German `1,5 MB`).
pub fn bytes(n: u64, language: Language) -> String {
    if n < STEP as u64 {
        return format!("{n} B");
    }
    let mut unit = KB_INDEX;
    let mut value = n as f64 / STEP;
    while value >= STEP && unit + 1 < UNITS.len() {
        value /= STEP;
        unit += 1;
    }
    loop {
        let mut decimals = decimals_for(unit, value);
        let mut rounded = round_to(value, decimals);
        // 9.996 rounds to 10.00: give it the decimals of the magnitude it reached, so it
        // keeps three significant digits (`10.0`, not `10.00`).
        let reached = decimals_for(unit, rounded);
        if reached != decimals {
            decimals = reached;
            rounded = round_to(value, decimals);
        }
        if rounded >= STEP && unit + 1 < UNITS.len() {
            // Rounding pushed it to a whole next unit: 1023.99 KB is 1.0 MB.
            value /= STEP;
            unit += 1;
            continue;
        }
        let number = render(rounded, decimals, unit);
        return format!("{} {}", localise_number(number, language), UNITS[unit]);
    }
}

/// A transfer speed, for example `1.5 MB/s`; nothing at all for zero, so idle rows
/// stay quiet.
pub fn speed(bps: u64, language: Language) -> String {
    if bps == 0 {
        return String::new();
    }
    format!("{}/s", bytes(bps, language))
}

/// A remaining time: `45s`, `4m 05s`, `2h 03m`, `3d 04h` (German `4 min 05 s`). Only the two largest parts are
/// shown and the rest is cut off, as a clock does. `None` (unknown) and anything past
/// `MAX_ETA_DAYS` days is `∞`; zero is `0s`.
pub fn eta(secs: Option<u64>, language: Language) -> String {
    let Some(secs) = secs else {
        return INFINITE.to_string();
    };
    let units = time_units(language);
    let (big, big_unit, small, small_unit) = if secs < SECS_PER_MINUTE {
        return format!("{secs}{}{}", units.gap, units.second);
    } else if secs < SECS_PER_HOUR {
        (
            secs / SECS_PER_MINUTE,
            units.minute,
            secs % SECS_PER_MINUTE,
            units.second,
        )
    } else if secs < SECS_PER_DAY {
        (
            secs / SECS_PER_HOUR,
            units.hour,
            secs % SECS_PER_HOUR / SECS_PER_MINUTE,
            units.minute,
        )
    } else if secs / SECS_PER_DAY <= MAX_ETA_DAYS {
        (
            secs / SECS_PER_DAY,
            units.day,
            secs % SECS_PER_DAY / SECS_PER_HOUR,
            units.hour,
        )
    } else {
        return INFINITE.to_string();
    };
    let gap = units.gap;
    format!("{big}{gap}{big_unit} {small:02}{gap}{small_unit}")
}

/// How each language writes the parts of a time left.
struct TimeUnits {
    day: &'static str,
    hour: &'static str,
    minute: &'static str,
    second: &'static str,
    /// Between a number and its unit: English writes `4m`, German `4 min`.
    gap: &'static str,
}

fn time_units(language: Language) -> TimeUnits {
    match language {
        Language::En => TimeUnits {
            day: "d",
            hour: "h",
            minute: "m",
            second: "s",
            gap: "",
        },
        Language::De => TimeUnits {
            day: "T",
            hour: "h",
            minute: "min",
            second: "s",
            gap: " ",
        },
    }
}

/// German writes a decimal comma; the digits stay the same.
fn localise_number(number: String, language: Language) -> String {
    match language {
        Language::En => number,
        Language::De => number.replace('.', ","),
    }
}

/// How much of `total` is done, rounded down so 100 means every byte is there. `None`
/// while the size is unknown. More than the total counts as complete, and an empty
/// file is complete.
pub fn percent(done: u64, total: Option<u64>) -> Option<u8> {
    let total = total?;
    if total == 0 || done >= total {
        return Some(FULL_PERCENT);
    }
    // u128 keeps `done * 100` from overflowing for huge sizes.
    let pct = done as u128 * FULL_PERCENT as u128 / total as u128;
    Some(pct as u8)
}

/// A percentage as text: `42%`, German `42 %` (with a narrow no-break space, so the
/// sign never wraps away from its number).
pub fn percent_text(pct: u8, language: Language) -> String {
    match language {
        Language::En => format!("{pct}%"),
        Language::De => format!("{pct}\u{202f}%"),
    }
}

/// Decimals giving three significant digits above KB, one decimal for KB.
fn decimals_for(unit: usize, value: f64) -> u32 {
    if unit == KB_INDEX {
        1
    } else if value < 10.0 {
        2
    } else if value < 100.0 {
        1
    } else {
        0
    }
}

/// Rounds half away from zero, unlike `format!`'s ties-to-even.
fn round_to(value: f64, decimals: u32) -> f64 {
    let scale = 10f64.powi(decimals as i32);
    (value * scale).round() / scale
}

fn render(rounded: f64, decimals: u32, unit: usize) -> String {
    let text = format!("{rounded:.*}", decimals as usize);
    // Two decimals only carry information above KB when the second is not zero.
    if unit != KB_INDEX && decimals == 2 && text.ends_with('0') {
        text[..text.len() - 1].to_string()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Language::{De, En};

    const KIB: u64 = 1024;
    const MIB: u64 = KIB * KIB;
    const GIB: u64 = MIB * KIB;

    #[test]
    fn bytes_examples() {
        assert_eq!(bytes(0, En), "0 B");
        assert_eq!(bytes(1023, En), "1023 B");
        assert_eq!(bytes(KIB, En), "1.0 KB");
        assert_eq!(bytes(MIB + MIB / 2, En), "1.5 MB");
        assert_eq!(bytes(GIB * 234 / 100 + GIB / 1000, En), "2.34 GB");
    }

    #[test]
    fn bytes_unit_boundaries() {
        // One byte short of a KB is still shown in bytes, exactly.
        assert_eq!(bytes(KIB - 1, En), "1023 B");
        // A value that would round up to 1024 of a unit is shown in the next unit.
        assert_eq!(bytes(MIB - 1, En), "1.0 MB");
        assert_eq!(bytes(GIB - 1, En), "1.0 GB");
        // KB always has one decimal.
        assert_eq!(bytes(512 * KIB, En), "512.0 KB");
        assert_eq!(bytes(KIB * 1023 + 900, En), "1023.9 KB");
        // Above KB: three significant digits, so 999.5 MB rounds to a whole 1000 MB
        // (still below 1024, so it stays in MB).
        assert_eq!(bytes(MIB * 9995 / 10, En), "1000 MB");
        assert_eq!(bytes(MIB * 1000, En), "1000 MB");
        assert_eq!(bytes(MIB * 1023, En), "1023 MB");
        assert_eq!(bytes(MIB * 125, En), "125 MB");
        assert_eq!(bytes(MIB * 125 / 10, En), "12.5 MB");
        // A zero in the second decimal is dropped, one decimal always stays.
        assert_eq!(bytes(MIB, En), "1.0 MB");
        assert_eq!(bytes(MIB * 3 / 2, En), "1.5 MB");
        assert_eq!(bytes(MIB * 1206 / 1000, En), "1.21 MB");
        // Rounding into the next magnitude keeps three significant digits.
        assert_eq!(bytes(MIB * 9996 / 1000, En), "10.0 MB");
        assert_eq!(bytes(MIB * 99_96 / 100, En), "100 MB");
    }

    #[test]
    fn bytes_very_large_values() {
        assert_eq!(bytes(GIB * KIB, En), "1.0 TB");
        assert_eq!(bytes(GIB * MIB, En), "1.0 PB");
        assert_eq!(bytes(GIB * GIB, En), "1.0 EB");
        assert_eq!(bytes(u64::MAX, En), "16.0 EB");
    }

    #[test]
    fn speed_examples() {
        assert_eq!(speed(MIB + MIB / 2, En), "1.5 MB/s");
        assert_eq!(speed(0, En), "");
        assert_eq!(speed(1, En), "1 B/s");
        assert_eq!(speed(KIB, En), "1.0 KB/s");
    }

    #[test]
    fn eta_examples() {
        assert_eq!(eta(Some(45), En), "45s");
        assert_eq!(eta(Some(4 * 60 + 5), En), "4m 05s");
        assert_eq!(eta(Some(2 * 3600 + 3 * 60), En), "2h 03m");
        assert_eq!(eta(Some(3 * 86400 + 4 * 3600), En), "3d 04h");
        assert_eq!(eta(None, En), "∞");
    }

    #[test]
    fn eta_edges() {
        assert_eq!(eta(Some(0), En), "0s");
        assert_eq!(eta(Some(59), En), "59s");
        assert_eq!(eta(Some(60), En), "1m 00s");
        // Smaller parts are cut off, not rounded, as a clock shows them.
        assert_eq!(eta(Some(3599), En), "59m 59s");
        assert_eq!(eta(Some(3600 + 59), En), "1h 00m");
        assert_eq!(eta(Some(86399), En), "23h 59m");
        assert_eq!(eta(Some(86400), En), "1d 00h");
        // Past 99 days a number means nothing to anyone, and it would widen the column.
        assert_eq!(eta(Some(99 * 86400 + 23 * 3600), En), "99d 23h");
        assert_eq!(eta(Some(100 * 86400), En), "∞");
        assert_eq!(eta(Some(u64::MAX), En), "∞");
    }

    #[test]
    fn percent_examples() {
        assert_eq!(percent(0, Some(100)), Some(0));
        assert_eq!(percent(50, Some(100)), Some(50));
        assert_eq!(percent(100, Some(100)), Some(100));
        assert_eq!(percent(10, None), None);
    }

    #[test]
    fn percent_edges() {
        // Rounded down: 100 only once every byte is there.
        assert_eq!(percent(999, Some(1000)), Some(99));
        assert_eq!(percent(1, Some(1000)), Some(0));
        // More than the expected size (the server lied) still reads as complete.
        assert_eq!(percent(150, Some(100)), Some(100));
        // An empty file has nothing left to load.
        assert_eq!(percent(0, Some(0)), Some(100));
        // No overflow on huge sizes.
        assert_eq!(percent(u64::MAX / 2, Some(u64::MAX)), Some(49));
    }

    #[test]
    fn rounding_ties_go_away_from_zero() {
        // Exact binary ties at the shown precision: ties-to-even would give 1.2, 2.12, 100.
        assert_eq!(bytes(KIB + KIB / 4, En), "1.3 KB");
        assert_eq!(bytes(MIB * 2 + MIB / 8, En), "2.13 MB");
        assert_eq!(bytes(MIB * 100 + MIB / 2, En), "101 MB");
        assert_eq!(bytes(KIB + KIB / 4, De), "1,3 KB");
        assert_eq!(bytes(MIB * 2 + MIB / 8, De), "2,13 MB");
    }

    #[test]
    fn german_sizes_use_a_decimal_comma() {
        assert_eq!(bytes(0, De), "0 B");
        assert_eq!(bytes(1023, De), "1023 B");
        assert_eq!(bytes(KIB, De), "1,0 KB");
        assert_eq!(bytes(MIB + MIB / 2, De), "1,5 MB");
        assert_eq!(bytes(GIB * 234 / 100 + GIB / 1000, De), "2,34 GB");
        assert_eq!(bytes(KIB * 1023 + 900, De), "1023,9 KB");
        assert_eq!(bytes(MIB * 9995 / 10, De), "1000 MB");
        assert_eq!(bytes(u64::MAX, De), "16,0 EB");
        assert_eq!(speed(MIB + MIB / 2, De), "1,5 MB/s");
        assert_eq!(speed(0, De), "");
    }

    #[test]
    fn percent_text_per_language() {
        assert_eq!(percent_text(42, En), "42%");
        assert_eq!(percent_text(100, De), "100\u{202f}%");
    }

    #[test]
    fn german_times_use_german_unit_names() {
        assert_eq!(eta(Some(45), De), "45 s");
        assert_eq!(eta(Some(4 * 60 + 5), De), "4 min 05 s");
        assert_eq!(eta(Some(2 * 3600 + 3 * 60), De), "2 h 03 min");
        assert_eq!(eta(Some(3 * 86400 + 4 * 3600), De), "3 T 04 h");
        assert_eq!(eta(Some(0), De), "0 s");
        assert_eq!(eta(None, De), "∞");
        assert_eq!(eta(Some(100 * 86400), De), "∞");
    }
}
