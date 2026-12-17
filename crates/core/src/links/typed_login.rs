//! A login typed inside a link (`http://user:password@host/`), taken out of it before
//! the link is requested. The HTTP library would turn it into an `Authorization` header
//! by itself, and a login given for the request as well would then be a second one:
//! strict servers refuse that (nginx answers 400; Apache merges both into a value that
//! never matches). So every request is made from the link without its login, and the
//! one login it is sent with is chosen in one place.

use percent_encoding::percent_decode_str;
use url::Url;

use super::url_without_credentials;

/// A user name and password, as sent.
pub type Login = (String, String);

/// `url` without a login, and the login that was typed into it (decoded), if any.
pub fn split_login(url: &Url) -> (Url, Option<Login>) {
    if url.username().is_empty() && url.password().is_none() {
        return (url.clone(), None);
    }
    let decode = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
    let typed = (decode(url.username()), decode(url.password().unwrap_or_default()));
    (url_without_credentials(url), Some(typed))
}

/// The request for `url` and the login to send with it: the one typed into the link
/// wins over `stored` (the user wrote it for exactly this link), and only one is sent.
pub fn request_login(url: &Url, stored: Option<Login>) -> (Url, Option<Login>) {
    let (clean, typed) = split_login(url);
    (clean, typed.or(stored))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_typed_login_comes_out_decoded_and_wins() {
        let url = Url::parse("http://alice:s3cret%21@h.test:8080/a?b").unwrap();
        let stored = Some(("bob".to_string(), "x".to_string()));
        let (clean, login) = request_login(&url, stored.clone());
        assert_eq!(clean.as_str(), "http://h.test:8080/a?b");
        assert_eq!(login, Some(("alice".to_string(), "s3cret!".to_string())));
        let plain = Url::parse("http://h.test/a").unwrap();
        assert_eq!(request_login(&plain, stored.clone()), (plain.clone(), stored));
        assert_eq!(split_login(&plain), (plain, None));
    }
}
