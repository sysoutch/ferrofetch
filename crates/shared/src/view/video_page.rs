//! What the "Video sites" settings page makes of typed text: a host for the video host
//! list (a pasted address gives its host), a subtitle language, and whether streams
//! that need merging can be fetched.

use url::Url;

use crate::{check_subtitle_language, check_video_host, SettingProblem, VideoSettings};

/// What separates an address's scheme from the rest; text with it is read as an address.
const SCHEME_SEPARATOR: &str = "://";

/// The host to add for `raw`: a pasted address gives its host
/// (`https://www.Video.Example/watch?v=1` gives `www.video.example`), any other text is
/// taken trimmed and in lower case. Either way it must pass `check_video_host`.
pub fn host_from_input(raw: &str) -> Result<String, SettingProblem> {
    let text = raw.trim();
    let host = if text.contains(SCHEME_SEPARATOR) {
        // An address without a host (`ftp://`) is not a host name at all.
        Url::parse(text)
            .ok()
            .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
            .filter(|host| !host.is_empty())
            .ok_or(SettingProblem::NotHostName)?
    } else {
        text.to_ascii_lowercase()
    };
    check_video_host(&host)?;
    Ok(host)
}

/// The subtitle language to add for `raw`: trimmed, and as the tool takes it. Letter
/// case is kept: `pt-BR` and `zh-Hans` are written that way.
pub fn language_from_input(raw: &str) -> Result<String, SettingProblem> {
    let code = raw.trim();
    check_subtitle_language(code)?;
    Ok(code.to_string())
}

/// Whether qualities whose video and audio come apart (and must be merged) can be
/// fetched: only with ffmpeg set.
pub fn can_fetch_merged(v: &VideoSettings) -> bool {
    !v.ffmpeg_path.trim().is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_address_gives_its_host() {
        assert_eq!(
            host_from_input(" https://www.Video.Example/watch?v=1 "),
            Ok("www.video.example".into())
        );
        assert_eq!(host_from_input("Video.Example"), Ok("video.example".into()));
        assert_eq!(
            host_from_input("http://127.0.0.1:8765/x"),
            Ok("127.0.0.1".into())
        );
        for bad in ["", "   ", "a b", "ftp://", "-x.example", "https://"] {
            assert!(host_from_input(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn languages_are_trimmed_and_checked() {
        assert_eq!(language_from_input(" pt-BR "), Ok("pt-BR".into()));
        assert!(language_from_input("en,de").is_err());
        assert!(language_from_input("").is_err());
    }

    #[test]
    fn merging_needs_ffmpeg() {
        let mut v = VideoSettings::default();
        assert!(!can_fetch_merged(&v));
        v.ffmpeg_path = "C:\\t\\ffmpeg.exe".into();
        assert!(can_fetch_merged(&v));
    }
}
