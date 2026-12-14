//! The part of a video a link stands for. A video page gives several downloads (the
//! video, its audio, subtitles in a language, the thumbnail, the description); each is
//! the page's URL with a marker in the fragment, which is never sent to a server, so
//! the links stay different from each other (`normalize_for_dedupe` keeps the marker)
//! and the engine can tell which part to fetch.

use url::Url;

use crate::check_subtitle_language;

/// What the fragment of a part link starts with.
pub const PART_FRAGMENT_PREFIX: &str = "ferrofetch-part=";

const VIDEO: &str = "video";
const AUDIO: &str = "audio";
const SUBTITLES: &str = "subtitles";
const THUMBNAIL: &str = "thumbnail";
const DESCRIPTION: &str = "description";
/// Separates `subtitles` from its language.
const LANGUAGE_SEPARATOR: char = ':';

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MediaPart {
    Video,
    Audio,
    /// In the given language (a code `check_subtitle_language` accepts).
    Subtitles(String),
    Thumbnail,
    Description,
}

/// The part a link's fragment names, or `None` when it names none or one that is not
/// valid (an unknown part, a language that is not a plain code).
pub fn media_part(url: &Url) -> Option<MediaPart> {
    let name = url.fragment()?.strip_prefix(PART_FRAGMENT_PREFIX)?;
    match name {
        VIDEO => Some(MediaPart::Video),
        AUDIO => Some(MediaPart::Audio),
        THUMBNAIL => Some(MediaPart::Thumbnail),
        DESCRIPTION => Some(MediaPart::Description),
        _ => {
            let language = name
                .strip_prefix(SUBTITLES)?
                .strip_prefix(LANGUAGE_SEPARATOR)?;
            check_subtitle_language(language).ok()?;
            Some(MediaPart::Subtitles(language.to_string()))
        }
    }
}

/// `url` with the marker for `part`, replacing any fragment it had.
pub fn with_media_part(url: &Url, part: &MediaPart) -> Url {
    let name = match part {
        MediaPart::Video => VIDEO.to_string(),
        MediaPart::Audio => AUDIO.to_string(),
        MediaPart::Subtitles(language) => format!("{SUBTITLES}{LANGUAGE_SEPARATOR}{language}"),
        MediaPart::Thumbnail => THUMBNAIL.to_string(),
        MediaPart::Description => DESCRIPTION.to_string(),
    };
    let mut marked = url.clone();
    marked.set_fragment(Some(&format!("{PART_FRAGMENT_PREFIX}{name}")));
    marked
}

/// A cheap text test for "has a part marker", for code that has not parsed the URL.
pub fn has_media_part(url: &str) -> bool {
    url.contains(&format!("#{PART_FRAGMENT_PREFIX}"))
}

/// Whether `host` is one of `hosts` or a subdomain of one, ignoring ASCII case. An
/// empty host or entry matches nothing. Allocates nothing: it is asked for every link
/// while the engine schedules.
pub fn host_listed(host: &str, hosts: &[String]) -> bool {
    let host = host.as_bytes();
    if host.is_empty() {
        return false;
    }
    hosts.iter().any(|entry| {
        let entry = entry.as_bytes();
        let Some(front_len) = host.len().checked_sub(entry.len()) else {
            return false;
        };
        let (front, tail) = host.split_at(front_len);
        !entry.is_empty()
            && tail.eq_ignore_ascii_case(entry)
            && (front.is_empty() || front.ends_with(b"."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_marker_round_trips() {
        let u = Url::parse("https://video.example/watch?v=1#t=30").unwrap();
        for p in [
            MediaPart::Video,
            MediaPart::Audio,
            MediaPart::Subtitles("pt-BR".into()),
            MediaPart::Thumbnail,
            MediaPart::Description,
        ] {
            let marked = with_media_part(&u, &p);
            assert_eq!(media_part(&marked), Some(p));
            assert!(has_media_part(marked.as_str()));
        }
        assert_eq!(
            with_media_part(&u, &MediaPart::Subtitles("de".into())).as_str(),
            "https://video.example/watch?v=1#ferrofetch-part=subtitles:de"
        );
        for bad in [
            "#ferrofetch-part=",
            "#ferrofetch-part=movie",
            "#ferrofetch-part=subtitles:",
            "#ferrofetch-part=subtitles:--exec=x",
            "#t=30",
            "",
        ] {
            let url = Url::parse(&format!("https://video.example/w{bad}")).unwrap();
            assert_eq!(media_part(&url), None, "{bad}");
        }
    }

    #[test]
    fn hosts_match_with_subdomains() {
        let list = vec!["video.example".to_string()];
        for yes in ["video.example", "www.video.example", "M.Video.Example"] {
            assert!(host_listed(yes, &list), "{yes}");
        }
        for no in ["notvideo.example", "video.example.evil.test", "example", ""] {
            assert!(!host_listed(no, &list), "{no}");
        }
        assert!(!host_listed("a.example", &[String::new()]));
    }
}
