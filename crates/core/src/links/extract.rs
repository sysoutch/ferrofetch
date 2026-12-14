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

/// Characters that separate links in a pasted list when the next link follows directly:
/// list punctuation and quotes (typographic ones too).
const SPLIT_BEFORE_SCHEME: &[char] = &[
    ',', ';', '|', '\'', '"', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{ab}', '\u{bb}',
    '\u{2039}', '\u{203a}',
];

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

/// End (exclusive) of the run of link characters starting at `start`. A run also ends
/// at a list separator directly followed by another scheme (`a.zip,https://b`), as
/// pasted lists often have no spaces. A scheme after anything else (`?u=https://`,
/// `/https://`) belongs to a redirect link and stays inside it.
fn token_end(text: &str, start: usize) -> usize {
    text[start..]
        .char_indices()
        .find(|&(n, c)| {
            c.is_whitespace()
                || c.is_control()
                || STOP_CHARS.contains(&c)
                || (SPLIT_BEFORE_SCHEME.contains(&c) && starts_scheme(&text[start + n + c.len_utf8()..]))
        })
        .map_or(text.len(), |(n, _)| start + n)
}

/// Whether `rest` begins with one of `SCHEMES`, in any letter case. Looks at a few
/// bytes only, so splitting keeps `find_urls` linear.
fn starts_scheme(rest: &str) -> bool {
    let rest = rest.as_bytes();
    SCHEMES.iter().any(|s| rest.len() >= s.len() && rest[..s.len()].eq_ignore_ascii_case(s.as_bytes()))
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
        // A scheme right after `/` is part of the link before it (a redirect path), so
        // this is one long link, read once.
        let glued = "https://a.example/".repeat(50_000);
        assert_eq!(find_urls(&glued).len(), 1);
    }

    fn found(text: &str) -> Vec<String> {
        find_urls(text).iter().map(|u| u.to_string()).collect()
    }

    #[test]
    fn lists_joined_by_separators_are_split() {
        let three = ["https://a.example/x.zip", "https://b.example/y.zip", "ftp://c.example/z.iso"];
        for sep in [",", ";", "|", "'", "\u{201d}", "\u{bb}"] {
            assert_eq!(found(&three.join(sep)), three, "joined by {sep:?}");
        }
        // Any letter case of the scheme.
        assert_eq!(
            found("https://a.example/1,HTTP://b.example/2"),
            ["https://a.example/1", "http://b.example/2"]
        );
    }

    #[test]
    fn redirect_links_stay_whole() {
        for text in [
            "https://r.example/go?u=https://b.example/y.zip",
            "https://r.example/https://b.example/y.zip",
        ] {
            assert_eq!(found(text), [text]);
        }
        // A comma inside a link is only a split point when a scheme follows it.
        assert_eq!(found("https://a.example/x,y.zip"), ["https://a.example/x,y.zip"]);
    }

    #[test]
    fn long_separated_runs_stay_linear() {
        let text = ",https://a/".repeat(200_000);
        let started = std::time::Instant::now();
        assert_eq!(find_urls(&text).len(), 1, "the same link, once");
        let distinct: String = (0..100_000).map(|i| format!(",https://h{i}.example/")).collect();
        assert_eq!(find_urls(&distinct).len(), 100_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn multibyte_text_around_links() {
        let found = find_urls("Schau: «https://a.example/ä.zip» – ok…https://b.example/");
        let got: Vec<&str> = found.iter().map(|u| u.as_str()).collect();
        assert_eq!(got, ["https://a.example/%C3%A4.zip", "https://b.example/"]);
    }
}
