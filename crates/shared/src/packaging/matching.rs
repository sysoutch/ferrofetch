//! Whether a rule's conditions hold for a link. Shared by packagizer and filter rules.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::{LinkInfo, RuleConditions, TextMatch};
use regex::{Regex, RegexBuilder};

/// Most memory one compiled rule pattern may take. A pattern needing more is treated as
/// one that does not compile: it never matches, and a pasted monster cannot stall the
/// engine while it compiles.
const REGEX_SIZE_LIMIT: usize = 1024 * 1024;

/// Compiled patterns kept for reuse; rules are few, so this only fills when the user
/// keeps editing them. Emptied when full rather than tracked by age.
const REGEX_CACHE_LIMIT: usize = 256;

/// Every condition present holds; an empty set of conditions matches every link.
/// `source` is the URL the link came from (for a link found on a page, the page).
pub fn matches(c: &RuleConditions, link: &LinkInfo, source: &str) -> bool {
    let text =
        |m: &Option<TextMatch>, value: &str| m.as_ref().is_none_or(|m| text_matches(m, value));
    text(&c.file_name, &link.name)
        && text(&c.host, &link.host)
        && text(&c.source_url, source)
        && extension_matches(&c.extensions, &link.name)
        // An unknown size proves neither bound.
        && c.min_size.is_none_or(|min| link.size.is_some_and(|s| s >= min))
        && c.max_size.is_none_or(|max| link.size.is_some_and(|s| s <= max))
}

fn text_matches(m: &TextMatch, value: &str) -> bool {
    match m {
        TextMatch::Contains(needle) => value.to_lowercase().contains(&needle.to_lowercase()),
        TextMatch::Wildcard(pattern) => wildcard(&pattern.to_lowercase(), &value.to_lowercase()),
        TextMatch::Regex(pattern) => compiled(pattern).is_some_and(|r| r.is_match(value)),
    }
}

/// The last extension of `name`, without the dot, is one of `wanted` (letter case and a
/// leading dot in the rule do not matter). No list: any name.
fn extension_matches(wanted: &[String], name: &str) -> bool {
    if wanted.is_empty() {
        return true;
    }
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if stem.is_empty() {
        return false;
    }
    let ext = ext.to_lowercase();
    wanted
        .iter()
        .any(|w| w.trim().trim_start_matches('.').to_lowercase() == ext)
}

/// The whole of `text` matches `pattern`: `*` is any run of characters (also none), `?`
/// exactly one. Backtracks only to the last `*`, so it stays quadratic at worst.
fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let s: Vec<char> = text.chars().collect();
    let (mut pi, mut si) = (0, 0);
    // Position after the last `*` seen, and where in the text it started matching.
    let mut star: Option<(usize, usize)> = None;
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi + 1, si));
            pi += 1;
        } else if let Some((after, from)) = star {
            // Let the last `*` swallow one more character and try again.
            star = Some((after, from + 1));
            pi = after;
            si = from + 1;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether a rule's regular expression is usable: it compiles within the size limit.
/// A pattern that is not usable never matches, so the settings pages refuse it.
pub fn pattern_compiles(pattern: &str) -> bool {
    compiled(pattern).is_some()
}

/// The pattern compiled, or `None` when it does not compile (or is too large).
fn compiled(pattern: &str) -> Option<Regex> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<Regex>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    let mut cache = cache.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(found) = cache.get(pattern) {
        return found.clone();
    }
    if cache.len() >= REGEX_CACHE_LIMIT {
        cache.clear();
    }
    let built = RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .ok();
    cache.insert(pattern.to_string(), built.clone());
    built
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_rules() {
        assert!(wildcard("*.zip", "a.zip"));
        assert!(wildcard("a?c", "abc"));
        assert!(!wildcard("a?c", "ac"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b*c", "aXbYbZc"));
        assert!(!wildcard("a*b", "aXbY"), "the whole text must match");
        assert!(!wildcard("abc", "abcd"));
    }

    #[test]
    fn wildcard_stays_fast_on_hostile_patterns() {
        let pattern = "*a".repeat(200) + "b";
        let text = "a".repeat(5_000);
        let started = std::time::Instant::now();
        assert!(!wildcard(&pattern, &text));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn huge_or_broken_patterns_do_not_compile() {
        assert!(compiled("(unclosed").is_none());
        assert!(
            compiled(r"\w{1000}{1000}").is_none(),
            "beyond the size limit"
        );
        assert!(compiled("^a.*z$").is_some());
    }

    #[test]
    fn extensions_compare_the_last_one_without_case() {
        let wanted = vec!["ISO".to_string(), ".rar".to_string()];
        assert!(extension_matches(&wanted, "x.iso"));
        assert!(extension_matches(&wanted, "x.part1.RAR"));
        assert!(!extension_matches(&wanted, "x.iso.zip"));
        assert!(!extension_matches(&wanted, "iso"));
        assert!(!extension_matches(&wanted, ".iso"));
    }
}
