//! Placeholders in a folder or package name: `<host>`, `<package>`, `<ext>` and
//! `<date:PATTERN>`. Values that come from the link (host, package, extension) are made
//! safe as one name first, so a hostile link can never add a path separator or `..`.

use super::file_name::sanitize_file_name;

const HOST: &str = "host";
const PACKAGE: &str = "package";
const EXT: &str = "ext";
const DATE_PREFIX: &str = "date:";

/// Parts of a date pattern replaced by the date's numbers.
const YEAR: &str = "YYYY";
const MONTH: &str = "MM";
const DAY: &str = "DD";

/// A calendar day, the user's local one when links are added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

/// Reading the clock needs `chrono`, which only the engine enables (feature `clock`): the
/// front end, built for the browser, gives its own date.
#[cfg(feature = "clock")]
impl LocalDate {
    pub fn today() -> LocalDate {
        use chrono::Datelike;
        let now = chrono::Local::now();
        LocalDate {
            year: now.year(),
            month: now.month(),
            day: now.day(),
        }
    }

    /// The local day of a moment in Unix seconds (today if it cannot be shown).
    pub fn of_unix(secs: i64) -> LocalDate {
        use chrono::{Datelike, TimeZone};
        match chrono::Local.timestamp_opt(secs, 0).single() {
            Some(t) => LocalDate {
                year: t.year(),
                month: t.month(),
                day: t.day(),
            },
            None => LocalDate::today(),
        }
    }
}

/// What the placeholders stand for, for one link.
pub struct Placeholders<'a> {
    pub host: &'a str,
    pub package: &'a str,
    /// The file's last extension, without the dot; empty when it has none.
    pub ext: &'a str,
    pub date: LocalDate,
}

/// `template` with every known placeholder replaced; anything else in `<...>` is kept.
pub fn expand_placeholders(template: &str, values: &Placeholders<'_>) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let token = &after[..close];
        match value_of(token, values) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[open..open + close + 2]),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

fn value_of(token: &str, v: &Placeholders<'_>) -> Option<String> {
    match token {
        HOST => Some(safe(v.host)),
        PACKAGE => Some(safe(v.package)),
        EXT => Some(safe(v.ext)),
        _ => token
            .strip_prefix(DATE_PREFIX)
            .map(|pattern| date(pattern, v.date)),
    }
}

/// One name, never a path: separators and `..` cannot survive `sanitize_file_name`.
/// Empty stays empty (a file without extension has no `<ext>`).
fn safe(value: &str) -> String {
    if value.trim().is_empty() {
        String::new()
    } else {
        sanitize_file_name(value)
    }
}

/// The user's own pattern with the date's numbers put in.
fn date(pattern: &str, d: LocalDate) -> String {
    pattern
        .replace(YEAR, &format!("{:04}", d.year))
        .replace(MONTH, &format!("{:02}", d.month))
        .replace(DAY, &format!("{:02}", d.day))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values<'a>(host: &'a str, package: &'a str, ext: &'a str) -> Placeholders<'a> {
        Placeholders {
            host,
            package,
            ext,
            date: LocalDate {
                year: 2026,
                month: 3,
                day: 7,
            },
        }
    }

    #[test]
    fn known_placeholders_are_replaced() {
        let v = values("example.org", "Movie", "iso");
        assert_eq!(
            expand_placeholders("D:/<host>/<package>.<ext>", &v),
            "D:/example.org/Movie.iso"
        );
        assert_eq!(expand_placeholders("<date:YYYY-MM-DD>", &v), "2026-03-07");
        assert_eq!(
            expand_placeholders("x/<date:DD.MM.YYYY>/y", &v),
            "x/07.03.2026/y"
        );
        // Unknown or unclosed: left as written.
        assert_eq!(expand_placeholders("<other> <host", &v), "<other> <host");
    }

    #[test]
    fn link_values_cannot_climb_out_or_add_folders() {
        let v = values("..", "../../etc", "a/b");
        let out = expand_placeholders("D:/dl/<host>/<package>/<ext>", &v);
        assert_eq!(out.matches('/').count(), 4, "{out}");
        assert!(!out.contains(".."), "{out}");
        assert!(!out.contains('\\'), "{out}");
    }
}
