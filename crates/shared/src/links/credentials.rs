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

/// The authority of a URL ends at its path, query or fragment, or where the URL itself
/// ends inside a sentence (a blank, a quote, a closing bracket).
fn ends_authority(c: char) -> bool {
    matches!(c, '/' | '?' | '#' | '\\' | '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';')
        || c.is_whitespace()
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
}
