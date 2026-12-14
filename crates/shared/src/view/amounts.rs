//! Numbers typed into the settings pages: whole numbers, and amounts of bytes with a
//! unit (a speed limit in KB/s or MB/s, a rule's size bound in B to GB). Units step by
//! 1024, as the lists show sizes.

use crate::Language;

/// One step between units.
const STEP: u64 = 1024;
/// Decimals shown for an amount in a field; finer than that nobody types.
const SHOWN_DECIMALS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ByteUnit {
    Bytes,
    Kilo,
    Mega,
    Giga,
}

impl ByteUnit {
    /// Every unit, smallest first.
    pub const ALL: [ByteUnit; 4] = [
        ByteUnit::Bytes,
        ByteUnit::Kilo,
        ByteUnit::Mega,
        ByteUnit::Giga,
    ];
    /// The units a speed limit is typed in.
    pub const SPEEDS: [ByteUnit; 2] = [ByteUnit::Kilo, ByteUnit::Mega];

    /// Bytes in one of this unit.
    pub fn factor(self) -> u64 {
        match self {
            ByteUnit::Bytes => 1,
            ByteUnit::Kilo => STEP,
            ByteUnit::Mega => STEP * STEP,
            ByteUnit::Giga => STEP * STEP * STEP,
        }
    }

    /// The unit's symbol, the same in every language (`KB`, `MB`).
    pub fn symbol(self) -> &'static str {
        match self {
            ByteUnit::Bytes => "B",
            ByteUnit::Kilo => "KB",
            ByteUnit::Mega => "MB",
            ByteUnit::Giga => "GB",
        }
    }
}

/// A whole number as typed (blanks around it allowed); `None` for anything else.
pub fn parse_whole(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// An amount in `unit`, as bytes: a number with a decimal point or comma ("1.5",
/// "1,5"), rounded to whole bytes. `None` for anything else, a negative number, or one
/// too large to count.
pub fn parse_amount(text: &str, unit: ByteUnit) -> Option<u64> {
    let text = text.trim().replace(',', ".");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() && fraction.is_empty() || !digits(whole) || !digits(fraction) {
        return None;
    }
    // Whole part exactly, the fraction in floating point: it only adds less than one unit.
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let fraction: f64 = if fraction.is_empty() {
        0.0
    } else {
        format!("0.{fraction}").parse().ok()?
    };
    let bytes_of_whole = whole.checked_mul(unit.factor())?;
    let bytes_of_fraction = (fraction * unit.factor() as f64).round() as u64;
    bytes_of_whole.checked_add(bytes_of_fraction)
}

/// The largest of `units` that `bytes` makes at least one of (the smallest when none).
pub fn fitting_unit(bytes: u64, units: &[ByteUnit]) -> ByteUnit {
    let smallest = units.first().copied().unwrap_or(ByteUnit::Bytes);
    units
        .iter()
        .copied()
        .filter(|u| bytes >= u.factor())
        .max_by_key(|u| u.factor())
        .unwrap_or(smallest)
}

/// `bytes` in `unit` for a field: up to two decimals, without trailing zeros, with
/// the language's decimal mark.
pub fn amount_text(bytes: u64, unit: ByteUnit, language: Language) -> String {
    let value = bytes as f64 / unit.factor() as f64;
    let text = format!("{value:.SHOWN_DECIMALS$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    match language {
        Language::En => text.to_string(),
        Language::De => text.replace('.', ","),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_numbers_only() {
        assert_eq!(parse_whole(" 12 "), Some(12));
        assert_eq!(parse_whole("0"), Some(0));
        for bad in ["", "-1", "1.5", "1e3", "abc", "99999999999999999999999"] {
            assert_eq!(parse_whole(bad), None, "{bad}");
        }
    }

    #[test]
    fn amounts_take_a_decimal_point_or_comma() {
        assert_eq!(parse_amount("1.5", ByteUnit::Kilo), Some(1536));
        assert_eq!(parse_amount("1,5", ByteUnit::Mega), Some(1536 * 1024));
        assert_eq!(
            parse_amount(" 2 ", ByteUnit::Giga),
            Some(2 * 1024 * 1024 * 1024)
        );
        assert_eq!(parse_amount("100", ByteUnit::Bytes), Some(100));
        assert_eq!(parse_amount("0.0004", ByteUnit::Kilo), Some(0));
        for bad in ["", "-1", "1.2.3", "x", "1e3", "1 000", "inf", "NaN"] {
            assert_eq!(parse_amount(bad, ByteUnit::Kilo), None, "{bad}");
        }
        assert_eq!(parse_amount("99999999999999999999", ByteUnit::Giga), None);
    }

    #[test]
    fn amounts_are_shown_in_the_largest_fitting_unit() {
        assert_eq!(
            fitting_unit(512, &ByteUnit::SPEEDS),
            ByteUnit::Kilo,
            "none fits: the smallest"
        );
        assert_eq!(fitting_unit(1536, &ByteUnit::SPEEDS), ByteUnit::Kilo);
        assert_eq!(
            fitting_unit(3 * 1024 * 1024, &ByteUnit::SPEEDS),
            ByteUnit::Mega
        );
        assert_eq!(
            fitting_unit(5 * 1024 * 1024 * 1024, &ByteUnit::ALL),
            ByteUnit::Giga
        );
        assert_eq!(fitting_unit(10, &ByteUnit::ALL), ByteUnit::Bytes);

        assert_eq!(amount_text(1536, ByteUnit::Kilo, Language::En), "1.5");
        assert_eq!(amount_text(1536, ByteUnit::Kilo, Language::De), "1,5");
        assert_eq!(amount_text(2048, ByteUnit::Kilo, Language::En), "2");
        assert_eq!(amount_text(1500, ByteUnit::Kilo, Language::En), "1.46");
        assert_eq!(amount_text(0, ByteUnit::Mega, Language::En), "0");
    }

    #[test]
    fn a_shown_amount_reads_back_to_the_same_bytes_when_exact() {
        for bytes in [1024, 1536, 10 * 1024 * 1024, 3 * 1024 * 1024 * 1024] {
            let unit = fitting_unit(bytes, &ByteUnit::ALL);
            let text = amount_text(bytes, unit, Language::De);
            assert_eq!(parse_amount(&text, unit), Some(bytes), "{text} {unit:?}");
        }
    }
}
