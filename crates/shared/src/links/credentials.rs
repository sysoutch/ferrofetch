//! A login typed inside a link (`https://user:password@host/file`) stays in the link the
//! user typed; it must never travel on into an error text, a failure reason, a warning
//! or a notification. Whatever turns an error into text passes it through here.

use url::Url;

/// What separates a URL's scheme from the rest.
const SCHEME_SEPARATOR: &str = "://";
/// Ends the user-info part of an authority.
const USER_INFO_END: char = '@';

/// `url` without its user name and password.
pub fn url_without_credentials(url: &Url) -> Url {
    let mut clean = url.clone();
    // Both fail only for URLs that cannot carry a login at all (no host), which then
    // have none to remove.
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean
}

/// `text` with the user-info part (`user:password@`, percent-encoded or not) removed
/// from every URL in it, wherever in the sentence it stands. Everything else is kept
/// character for character.
pub fn strip_url_credentials(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(SCHEME_SEPARATOR) {
        let authority_start = at + SCHEME_SEPARATOR.len();
        out.push_str(&rest[..authority_start]);
        rest = &rest[authority_start..];
        // Only what follows a real scheme (`https`, `socks5h`) is an authority; "a://b"
        // inside other text is treated the same, which at worst removes a harmless "x@".
        let authority_len = rest.find(ends_authority).unwrap_or(rest.len());
        let authority = &rest[..authority_len];
        // The host follows the last `@`: a password may itself contain one.
        let host_start = authority.rfind(USER_INFO_END).map_or(0, |i| i + USER_INFO_END.len_utf8());
        out.push_str(&authority[host_start..]);
        rest = &rest[authority_len..];
    }
    out.push_str(rest);
    out
}

/// The authority of a URL ends at its path, query or fragment, at a blank, or at a
/// character that can never stand unencoded in a user name or password (the `url` crate
/// always percent-encodes these there). Nothing else ends it: brackets, quotes, commas
/// and the like are legal in a password as typed, so a closing bracket after the host
/// is simply kept with the host. When in doubt this takes too much for the login: a
/// word too many gone from an error text costs nothing, a password left in does.
fn ends_authority(c: char) -> bool {
    matches!(c, '/' | '?' | '#' | '\\' | '"' | '<' | '>' | '`' | '{' | '}' | '[' | ']' | '^' | '|' | ';' | '=')
        || c.is_whitespace()
        || c.is_control()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_value_loses_its_login_and_nothing_else() {
        let url = Url::parse("https://alice:s3cret@files.example.org:8443/a/b.zip?x=1#crc32=00000000").unwrap();
        assert_eq!(
            url_without_credentials(&url).as_str(),
            "https://files.example.org:8443/a/b.zip?x=1#crc32=00000000"
        );
        let plain = Url::parse("https://files.example.org/a.zip").unwrap();
        assert_eq!(url_without_credentials(&plain), plain);
        let user_only = Url::parse("ftp://bob@files.example.org/a.zip").unwrap();
        assert_eq!(url_without_credentials(&user_only).as_str(), "ftp://files.example.org/a.zip");
    }

    #[test]
    fn a_url_in_the_middle_of_a_sentence_loses_its_login() {
        let text = "error sending request for url (https://alice:s3cret@files.example.org/a.zip): connection refused";
        assert_eq!(
            strip_url_credentials(text),
            "error sending request for url (https://files.example.org/a.zip): connection refused"
        );
    }

    #[test]
    fn percent_encoded_logins_and_odd_passwords_go_too() {
        assert_eq!(
            strip_url_credentials("GET http://al%40ice:p%3Ass%2Fword@host.test:8080/x failed"),
            "GET http://host.test:8080/x failed"
        );
        // A password with a raw `@` in it: the host follows the last one.
        assert_eq!(strip_url_credentials("http://u:p@ss@host.test/x"), "http://host.test/x");
        assert_eq!(strip_url_credentials("socks5h://user:pw@10.0.0.1:1080"), "socks5h://10.0.0.1:1080");
        assert_eq!(strip_url_credentials("ftp://bob@host.test/a"), "ftp://host.test/a");
    }

    #[test]
    fn every_url_of_a_text_is_cleaned() {
        let text = "tried http://a:1@one.test/x then \"https://b:2@two.test\", both failed";
        assert_eq!(
            strip_url_credentials(text),
            "tried http://one.test/x then \"https://two.test\", both failed"
        );
    }

    #[test]
    fn text_without_a_login_is_left_exactly_as_it_is() {
        for text in [
            "",
            "Network error: connection reset",
            "https://files.example.org/a.zip",
            "see https://files.example.org/users/me@example.org/a.zip for details",
            "mail me@example.org about http://host.test:8080/?q=a@b#c@d",
            "C:\\Users\\me\\file.bin could not be moved",
            "ends with a scheme://",
            "Zeitüberschreitung bei https://bücher.example/ä.zip",
        ] {
            assert_eq!(strip_url_credentials(text), text);
        }
    }

    /// Characters the `url` crate leaves as they are in a user name or password.
    const UNENCODED_IN_USERINFO: &str = "!$&'()*+,-._~";

    #[test]
    fn a_password_with_punctuation_the_parser_leaves_alone_goes_too() {
        for mark in ['(', ')', '\'', ',', '!', '*', '$', '&', '+'] {
            let password = format!("pa{mark}ss{mark}");
            let typed = Url::parse(&format!("http://bob:{password}@host.test/page.html")).unwrap();
            assert!(typed.as_str().contains(&password), "the parser keeps {mark} as typed");
            let text = format!("No file links were found on {typed}.");
            assert_eq!(
                strip_url_credentials(&text),
                "No file links were found on http://host.test/page.html.",
                "{mark}"
            );
        }
    }

    #[test]
    fn a_password_with_an_at_sign_goes_whole() {
        // Typed raw, the parser encodes all but the last `@`; either form is removed.
        let typed = Url::parse("http://bob:p@ss@w0rd@host.test/x").unwrap();
        assert_eq!(typed.as_str(), "http://bob:p%40ss%40w0rd@host.test/x");
        assert_eq!(strip_url_credentials(&format!("failed: {typed}")), "failed: http://host.test/x");
        assert_eq!(strip_url_credentials("failed: http://bob:p@ss@w0rd@host.test/x"), "failed: http://host.test/x");
    }

    #[test]
    fn what_wraps_a_url_in_a_sentence_survives() {
        for (text, clean) in [
            ("error for url (http://bob:pa(ss@host.test): refused", "error for url (http://host.test): refused"),
            ("error for url (http://bob:pw@host.test/a b): refused", "error for url (http://host.test/a b): refused"),
            ("tried \"https://bob:p',w@host.test\", gave up", "tried \"https://host.test\", gave up"),
            ("tried 'https://bob:pw@host.test', gave up", "tried 'https://host.test', gave up"),
            ("see <http://bob:p)w@host.test:8080> and [http://a:b@[::1]:80/x]", "see <http://host.test:8080> and [http://[::1]:80/x]"),
            ("one http://a:(1)@one.test/x, two http://b:2,2@two.test.", "one http://one.test/x, two http://two.test."),
        ] {
            assert_eq!(strip_url_credentials(text), clean);
        }
    }

    #[test]
    fn no_generated_password_survives_in_a_sentence() {
        // A small fixed generator: every password is built from the characters the
        // parser leaves unencoded, in changing order and length.
        let marks: Vec<char> = UNENCODED_IN_USERINFO.chars().collect();
        let mut state: u32 = 0x9E37_79B9;
        let mut next = move || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as usize
        };
        for round in 0..500 {
            let len = 4 + next() % 9;
            // A marker no host or sentence here contains, then the punctuation.
            let mut password = String::from("Zq9");
            for _ in 0..len {
                password.push(marks[next() % marks.len()]);
                if next() % 3 == 0 {
                    password.push('x');
                }
            }
            let user = if round % 2 == 0 { "bob" } else { "b(o,b" };
            let url = Url::parse(&format!("https://{user}:{password}@files.example.org:8443/a/b.zip?q=1")).unwrap();
            assert!(url.as_str().contains(&password), "the parser changed {password}");
            for sentence in [
                format!("error sending request for url ({url}): connection refused"),
                format!("{url} could not be read"),
                format!("tried \"{url}\", then '{url}'."),
            ] {
                let clean = strip_url_credentials(&sentence);
                assert!(!clean.contains(&password), "{password} survived in: {clean}");
                assert!(!clean.contains("Zq9") && !clean.contains(user), "{clean}");
                assert!(clean.contains("https://files.example.org:8443/a/b.zip?q=1"), "{clean}");
            }
        }
    }
}
