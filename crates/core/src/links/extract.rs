//! Pulling links out of whatever the user pasted: chat messages, forum posts, HTML
//! source, lists. Precision matters more than cleverness: punctuation around a link is
//! not part of it, but a link's own parentheses (`/wiki/Foo_(bar)`) are.

use std::collections::HashSet;

use url::Url;

use super::dedupe::normalize_for_dedupe;

/// Schemes recognised in text, with their separator. `ftp` is found too: it cannot be
/// downloaded, but the user is shown that instead of the link silently vanishing.
const SCHEMES: &[&str] = &["https://", "http://", "ftp://"];

/// A bare host starting like this is taken as a web link.
const BARE_WWW: &str = "www.";

/// Scheme given to bare `www.` hosts; every site worth linking to speaks it now.
const BARE_SCHEME: &str = "https://";

/// Characters that end a link: they cannot appear unencoded in one, and they are what
/// usually surrounds a link in text and markup.
const STOP_CHARS: &[char] = &['"', '<', '>', '`', '\\', '^', '{', '}', '|'];

/// Characters that are taken as sentence punctuation or closing quotes, not part of the
/// link, when they end it (typographic quotes too: pasted text is often typeset).
const TRAILING_PUNCTUATION: &[char] =
    &['.', ',', ';', ':', '!', '?', '\'', '"', '\u{bb}', '\u{203a}', '\u{201d}', '\u{2019}', '\u{2026}'];

/// Closing brackets dropped from the end of a link unless they close one opened inside it.
const BRACKETS: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}')];

/// Every `http://`, `https://` and `ftp://` link (any letter case) and every bare
/// `www.` host (given `https://`) in `text`, in order of appearance, each once: a later
/// spelling that `normalize_for_dedupe` considers the same is dropped.
pub fn find_urls(text: &str) -> Vec<Url> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0;
    while i < bytes.len() {
        // Every pattern starts with an ASCII letter, which is always a char boundary.
        let Some(prefix) = link_start(text, i) else {
            i += 1;
            continue;
        };
        let end = token_end(text, i);
        let candidate = trim_trailing(&text[i..end]);
        // Resume after the token either way, so text inside a link is never read as
        // the start of another one.
        i = end.max(i + 1);
        let Some(url) = parse_candidate(candidate, prefix) else { continue };
        if seen.insert(normalize_for_dedupe(&url)) {
            found.push(url);
        }
    }
    found
}

/// Which kind of link starts at byte `i`, if any.
#[derive(Clone, Copy)]
enum Prefix {
    Scheme,
    Www,
}

fn link_start(text: &str, i: usize) -> Option<Prefix> {
    let rest = &text.as_bytes()[i..];
    let starts = |p: &str| rest.len() >= p.len() && rest[..p.len()].eq_ignore_ascii_case(p.as_bytes());
    // Only read once a pattern matched: `i` then starts an ASCII letter, a char
    // boundary, which an arbitrary byte position is not.
    let before = || text[..i].chars().next_back();
    if SCHEMES.iter().any(|s| starts(s)) {
        // "xhttp://" is a word, not a link.
        return (!before().is_some_and(|c| c.is_alphanumeric())).then_some(Prefix::Scheme);
    }
    if starts(BARE_WWW) {
        // Inside a host or path ("a.www.b", "/www.x") it is part of something else.
        let glued = before().is_some_and(|c| c.is_alphanumeric() || "./-_@:%~".contains(c));
        return (!glued).then_some(Prefix::Www);
    }
    None
}

/// End (exclusive) of the run of link characters starting at `start`.
fn token_end(text: &str, start: usize) -> usize {
    text[start..]
        .char_indices()
        .find(|(_, c)| c.is_whitespace() || c.is_control() || STOP_CHARS.contains(c))
        .map_or(text.len(), |(n, _)| start + n)
}

/// Drops sentence punctuation and unbalanced closing brackets from the end.
fn trim_trailing(mut s: &str) -> &str {
    // Counted once and updated while trimming, so a hostile run of thousands of `)`
    // costs one pass, not one pass per character.
    let mut open_minus_close: Vec<isize> = BRACKETS
        .iter()
        .map(|&(open, close)| {
            s.chars().fold(0, |n, c| n + isize::from(c == open) - isize::from(c == close))
        })
        .collect();
    loop {
        let Some(last) = s.chars().next_back() else { return s };
        let unbalanced = BRACKETS
            .iter()
            .position(|&(_, close)| close == last)
            .filter(|&b| open_minus_close[b] < 0);
        if let Some(b) = unbalanced {
            open_minus_close[b] += 1;
        } else if !TRAILING_PUNCTUATION.contains(&last) {
            return s;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
}

fn parse_candidate(candidate: &str, prefix: Prefix) -> Option<Url> {
    let url = match prefix {
        Prefix::Scheme => Url::parse(candidate).ok()?,
        Prefix::Www => {
            // "www." alone, or "www" left after trimming, names nothing.
            if candidate.len() <= BARE_WWW.len() {
                return None;
            }
            Url::parse(&format!("{BARE_SCHEME}{candidate}")).ok()?
        }
    };
    let host = url.host_str()?;
    (!host.is_empty()).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming_rules() {
        assert_eq!(trim_trailing("https://a/b)."), "https://a/b");
        assert_eq!(trim_trailing("https://a/(b)"), "https://a/(b)");
        assert_eq!(trim_trailing("https://a/(b))"), "https://a/(b)");
        assert_eq!(trim_trailing("http://[::1]"), "http://[::1]");
        assert_eq!(trim_trailing("http://a/x]"), "http://a/x");
        assert_eq!(trim_trailing("x'\";,"), "x");
    }

    #[test]
    fn hostile_runs_of_brackets_cost_one_pass() {
        let closes = format!("https://a.example/x{}", ")".repeat(500_000));
        let started = std::time::Instant::now();
        let found = find_urls(&closes);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].as_str(), "https://a.example/x");
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "{:?}", started.elapsed());
        // Back-to-back links without separators: each scheme starts a new one only
        // after the previous token, so this is one (odd) link, read once.
        let glued = "https://a.example/".repeat(50_000);
        assert_eq!(find_urls(&glued).len(), 1);
    }

    #[test]
    fn multibyte_text_around_links() {
        let found = find_urls("Schau: «https://a.example/ä.zip» – ok…https://b.example/");
        let got: Vec<&str> = found.iter().map(|u| u.as_str()).collect();
        assert_eq!(got, ["https://a.example/%C3%A4.zip", "https://b.example/"]);
    }
}
