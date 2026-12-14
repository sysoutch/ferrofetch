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

/// A size, for example `0 B`, `1023 B`, `1.0 KB`, `1.5 MB`, `2.34 GB`.
pub fn bytes(n: u64) -> String {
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
        return format!("{} {}", render(rounded, decimals, unit), UNITS[unit]);
    }
}

/// A transfer speed, for example `1.5 MB/s`; nothing at all for zero, so idle rows
/// stay quiet.
pub fn speed(bps: u64) -> String {
    if bps == 0 {
        return String::new();
    }
    format!("{}/s", bytes(bps))
}

/// A remaining time: `45s`, `4m 05s`, `2h 03m`, `3d 04h`. Only the two largest parts are
/// shown and the rest is cut off, as a clock does. `None` (unknown) and anything past
/// `MAX_ETA_DAYS` days is `∞`; zero is `0s`.
pub fn eta(secs: Option<u64>) -> String {
    let Some(secs) = secs else {
        return INFINITE.to_string();
    };
    if secs < SECS_PER_MINUTE {
        format!("{secs}s")
    } else if secs < SECS_PER_HOUR {
        format!("{}m {:02}s", secs / SECS_PER_MINUTE, secs % SECS_PER_MINUTE)
    } else if secs < SECS_PER_DAY {
        format!(
            "{}h {:02}m",
            secs / SECS_PER_HOUR,
            secs % SECS_PER_HOUR / SECS_PER_MINUTE
        )
    } else if secs / SECS_PER_DAY <= MAX_ETA_DAYS {
        format!(
            "{}d {:02}h",
            secs / SECS_PER_DAY,
            secs % SECS_PER_DAY / SECS_PER_HOUR
        )
    } else {
        INFINITE.to_string()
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

    const KIB: u64 = 1024;
    const MIB: u64 = KIB * KIB;
    const GIB: u64 = MIB * KIB;

    #[test]
    fn bytes_examples() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(1023), "1023 B");
        assert_eq!(bytes(KIB), "1.0 KB");
        assert_eq!(bytes(MIB + MIB / 2), "1.5 MB");
        assert_eq!(bytes(GIB * 234 / 100 + GIB / 1000), "2.34 GB");
    }

    #[test]
    fn bytes_unit_boundaries() {
        // One byte short of a KB is still shown in bytes, exactly.
        assert_eq!(bytes(KIB - 1), "1023 B");
        // A value that would round up to 1024 of a unit is shown in the next unit.
        assert_eq!(bytes(MIB - 1), "1.0 MB");
        assert_eq!(bytes(GIB - 1), "1.0 GB");
        // KB always has one decimal.
        assert_eq!(bytes(512 * KIB), "512.0 KB");
        assert_eq!(bytes(KIB * 1023 + 900), "1023.9 KB");
        // Above KB: three significant digits, so 999.5 MB rounds to a whole 1000 MB
        // (still below 1024, so it stays in MB).
        assert_eq!(bytes(MIB * 9995 / 10), "1000 MB");
        assert_eq!(bytes(MIB * 1000), "1000 MB");
        assert_eq!(bytes(MIB * 1023), "1023 MB");
        assert_eq!(bytes(MIB * 125), "125 MB");
        assert_eq!(bytes(MIB * 125 / 10), "12.5 MB");
        // A zero in the second decimal is dropped, one decimal always stays.
        assert_eq!(bytes(MIB), "1.0 MB");
        assert_eq!(bytes(MIB * 3 / 2), "1.5 MB");
        assert_eq!(bytes(MIB * 1206 / 1000), "1.21 MB");
        // Rounding into the next magnitude keeps three significant digits.
        assert_eq!(bytes(MIB * 9996 / 1000), "10.0 MB");
        assert_eq!(bytes(MIB * 99_96 / 100), "100 MB");
    }

    #[test]
    fn bytes_very_large_values() {
        assert_eq!(bytes(GIB * KIB), "1.0 TB");
        assert_eq!(bytes(GIB * MIB), "1.0 PB");
        assert_eq!(bytes(GIB * GIB), "1.0 EB");
        assert_eq!(bytes(u64::MAX), "16.0 EB");
    }

    #[test]
    fn speed_examples() {
        assert_eq!(speed(MIB + MIB / 2), "1.5 MB/s");
        assert_eq!(speed(0), "");
        assert_eq!(speed(1), "1 B/s");
        assert_eq!(speed(KIB), "1.0 KB/s");
    }

    #[test]
    fn eta_examples() {
        assert_eq!(eta(Some(45)), "45s");
        assert_eq!(eta(Some(4 * 60 + 5)), "4m 05s");
        assert_eq!(eta(Some(2 * 3600 + 3 * 60)), "2h 03m");
        assert_eq!(eta(Some(3 * 86400 + 4 * 3600)), "3d 04h");
        assert_eq!(eta(None), "∞");
    }

    #[test]
    fn eta_edges() {
        assert_eq!(eta(Some(0)), "0s");
        assert_eq!(eta(Some(59)), "59s");
        assert_eq!(eta(Some(60)), "1m 00s");
        // Smaller parts are cut off, not rounded, as a clock shows them.
        assert_eq!(eta(Some(3599)), "59m 59s");
        assert_eq!(eta(Some(3600 + 59)), "1h 00m");
        assert_eq!(eta(Some(86399)), "23h 59m");
        assert_eq!(eta(Some(86400)), "1d 00h");
        // Past 99 days a number means nothing to anyone, and it would widen the column.
        assert_eq!(eta(Some(99 * 86400 + 23 * 3600)), "99d 23h");
        assert_eq!(eta(Some(100 * 86400)), "∞");
        assert_eq!(eta(Some(u64::MAX)), "∞");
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
}
