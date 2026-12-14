//! When two links are the same download.

use url::Url;

use super::media_part;

/// A key equal for links that fetch the same thing: the host's letter case, the
/// fragment (a client-side marker, never sent to the server) and a spelled-out default
/// port do not matter. The path and query do: servers treat them case-sensitively. The
/// one fragment that matters is a video part marker: the parts of one video page are
/// different downloads.
pub fn normalize_for_dedupe(u: &Url) -> String {
    let mut key = u.clone();
    if media_part(u).is_none() {
        key.set_fragment(None);
    }
    if key.port().is_some() && key.port() == default_port(key.scheme()) {
        // Cannot fail for a URL that has a port.
        let _ = key.set_port(None);
    }
    if let Some(host) = key.host_str() {
        let lower = host.to_ascii_lowercase();
        if lower != host {
            // `Url` lower-cases the hosts of web schemes itself; other schemes keep the
            // spelling, which is still the same host.
            let _ = key.set_host(Some(&lower));
        }
    }
    key.into()
}

/// The parser already drops these for its known schemes; spelled out so the rule does
/// not depend on that.
fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str) -> String {
        normalize_for_dedupe(&Url::parse(text).unwrap())
    }

    #[test]
    fn parts_of_one_video_are_different_links() {
        let base = "https://video.example/watch?v=1";
        assert_ne!(
            key(&format!("{base}#ferrofetch-part=video")),
            key(&format!("{base}#ferrofetch-part=audio"))
        );
        assert_ne!(key(&format!("{base}#ferrofetch-part=video")), key(base));
        assert_eq!(key(&format!("{base}#md5=abc")), key(base));
    }
}
