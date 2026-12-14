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

/// Why a typed amount was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmountProblem {
    /// Not a number at all (letters, a sign, a separator at the start or end).
    NotANumber,
    /// The language's thousands separator used where the decimal one belongs (in
    /// German "1.5"; in English "1,5"): the field says which mark to use.
    DecimalSeparator,
}

/// The decimal mark and the thousands separator of `language`.
fn separators(language: Language) -> (char, char) {
    match language {
        Language::En => ('.', ','),
        Language::De => (',', '.'),
    }
}

/// An amount in `unit`, as bytes, read as the language writes numbers: German "1,5" and
/// "1.000,5", English "1.5" and "1,000.5". The thousands separator is taken only between
/// groups of exactly three digits; anywhere else it is refused, so "1.5" in German is
/// never read as fifteen or as one. Rounded to whole bytes; too large to count is
/// refused as not a number.
pub fn parse_amount(text: &str, unit: ByteUnit, language: Language) -> Result<u64, AmountProblem> {
    let (decimal, group) = separators(language);
    let text = text.trim();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !text
        .chars()
        .all(|c| c.is_ascii_digit() || c == decimal || c == group)
    {
        return Err(AmountProblem::NotANumber);
    }
    let mut parts = text.split(decimal);
    let whole_text = parts.next().unwrap_or_default();
    let fraction = parts.next();
    if parts.next().is_some() {
        return Err(AmountProblem::NotANumber);
    }
    if let Some(fraction) = fraction {
        if fraction.contains(group) {
            // "1,000.5" in German: written the other language's way.
            return Err(AmountProblem::DecimalSeparator);
        }
        if !digits(fraction) {
            return Err(AmountProblem::NotANumber);
        }
    }
    // The whole part: one to three digits, then groups of exactly three.
    let groups: Vec<&str> = whole_text.split(group).collect();
    if !groups.iter().all(|g| digits(g)) {
        return Err(AmountProblem::NotANumber);
    }
    let lead_fits = groups[0].len() <= 3 || groups.len() == 1;
    if !lead_fits || groups[1..].iter().any(|g| g.len() != 3) {
        return Err(AmountProblem::DecimalSeparator);
    }
    let whole: u64 = groups
        .concat()
        .parse()
        .map_err(|_| AmountProblem::NotANumber)?;
    // The fraction in floating point: it only adds less than one unit.
    let fraction: f64 = match fraction {
        Some(f) => format!("0.{f}")
            .parse()
            .map_err(|_| AmountProblem::NotANumber)?,
        None => 0.0,
    };
    let bytes_of_whole = whole
        .checked_mul(unit.factor())
        .ok_or(AmountProblem::NotANumber)?;
    let bytes_of_fraction = (fraction * unit.factor() as f64).round() as u64;
    bytes_of_whole
        .checked_add(bytes_of_fraction)
        .ok_or(AmountProblem::NotANumber)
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
    fn german_amounts_use_the_comma_for_decimals() {
        let de = |t: &str| parse_amount(t, ByteUnit::Kilo, Language::De);
        assert_eq!(de("1,5"), Ok(1536));
        assert_eq!(de(" 2 "), Ok(2048));
        assert_eq!(
            de("1.000"),
            Ok(1000 * 1024),
            "a dot before three digits groups thousands"
        );
        assert_eq!(de("1.000.000"), Ok(1_000_000 * 1024));
        assert_eq!(de("1.000,5"), Ok(1000 * 1024 + 512));
        assert_eq!(de("1,000"), Ok(1024), "the comma is the decimal mark");
        for wrong in ["1.5", "1.00", "1.0000", "1,000.5", "12.34,5"] {
            assert_eq!(de(wrong), Err(AmountProblem::DecimalSeparator), "{wrong}");
        }
        for bad in [
            "", ",5", "5,", ".5", "5.", "1..000", "1,2,3", "-1", "x", "1e3", "1 000",
        ] {
            assert_eq!(de(bad), Err(AmountProblem::NotANumber), "{bad}");
        }
    }

    #[test]
    fn english_amounts_use_the_point_for_decimals() {
        let en = |t: &str| parse_amount(t, ByteUnit::Kilo, Language::En);
        assert_eq!(en("1.5"), Ok(1536));
        assert_eq!(en("1,000"), Ok(1000 * 1024));
        assert_eq!(en("1,000.5"), Ok(1000 * 1024 + 512));
        assert_eq!(en("1.000"), Ok(1024), "the point is the decimal mark");
        assert_eq!(en("0.0004"), Ok(0));
        for wrong in ["1,5", "1,00", "1.000,5"] {
            assert_eq!(en(wrong), Err(AmountProblem::DecimalSeparator), "{wrong}");
        }
        for bad in ["", ".5", "5.", ",5", "5,", "inf", "NaN"] {
            assert_eq!(en(bad), Err(AmountProblem::NotANumber), "{bad}");
        }
        assert_eq!(
            parse_amount("99999999999999999999", ByteUnit::Giga, Language::En),
            Err(AmountProblem::NotANumber)
        );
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
            assert_eq!(
                parse_amount(&text, unit, Language::De),
                Ok(bytes),
                "{text} {unit:?}"
            );
        }
    }
}
