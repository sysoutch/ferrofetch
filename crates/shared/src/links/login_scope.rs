//! Where a login typed inside a link may be sent besides that link itself.
//!
//! Only where the link itself goes: the same scheme, host and port. A login is never
//! sent to another port of the same host (another service), and never from `https` down
//! to `http` (in cleartext). The one exception is a plain `http` link on its default port
//! moving up to `https` on its default port: the same site, now encrypted.

use url::Url;

use super::same_host;

const HTTP: &str = "http";
const HTTPS: &str = "https";
const HTTP_PORT: u16 = 80;
const HTTPS_PORT: u16 = 443;

/// Whether a login typed into `from` may be sent with a request for `to`.
pub fn login_may_follow(from: &Url, to: &Url) -> bool {
    let hosts_match = matches!((from.host_str(), to.host_str()), (Some(a), Some(b)) if same_host(a, b));
    if !hosts_match {
        return false;
    }
    let (from_port, to_port) = (from.port_or_known_default(), to.port_or_known_default());
    match (from.scheme(), to.scheme()) {
        (a, b) if a == b => from_port.is_some() && from_port == to_port,
        (HTTP, HTTPS) => from_port == Some(HTTP_PORT) && to_port == Some(HTTPS_PORT),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn may(from: &str, to: &str) -> bool {
        login_may_follow(&Url::parse(from).unwrap(), &Url::parse(to).unwrap())
    }

    #[test]
    fn the_same_origin_only() {
        assert!(may("http://h.test/a", "http://h.test/b?x#y"));
        assert!(may("https://h.test:8443/a", "https://h.test:8443/b"));
        assert!(!may("http://h.test:8080/", "http://h.test:9090/"), "another port");
        assert!(!may("http://h.test/", "http://other.test/"), "another host");
        assert!(!may("http://h.test/", "http://sub.h.test/"), "a subdomain is another host");
    }

    #[test]
    fn never_down_from_https_and_up_only_between_default_ports() {
        assert!(!may("https://h.test/", "http://h.test/"), "never in cleartext");
        assert!(may("http://h.test/", "https://h.test/"), "an upgrade on the default ports");
        assert!(!may("http://h.test:8080/", "https://h.test/"));
        assert!(!may("http://h.test/", "https://h.test:8443/"));
        assert!(!may("http://h.test/", "ftp://h.test/"));
    }

    #[test]
    fn host_case_and_default_port_spellings_are_the_same_origin() {
        assert!(may("https://H.Test/", "https://h.test:443/x"));
        assert!(may("http://h.test:80/", "http://H.TEST/x"));
        assert!(may("http://h.test./", "http://h.test/"));
        assert!(may("http://[::1]:8080/", "http://[::1]:8080/x"));
    }
}
