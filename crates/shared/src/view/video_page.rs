//! What the "Video sites" settings page makes of typed text: a host for the video host
//! list (a pasted address gives its host), a subtitle language, and whether ffmpeg is
//! looked for on the computer.

use url::Url;

use crate::{check_subtitle_language, check_video_host, PathStyle, SettingProblem, VideoSettings};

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

/// Whether ffmpeg is looked for on the computer (its PATH): no path of its own is set,
/// as the engine reads the setting.
pub fn ffmpeg_looked_for(v: &VideoSettings) -> bool {
    v.ffmpeg_path.trim().is_empty()
}

/// Whether `tool_path` is the app's own downloaded copy at `installed`: only that copy
/// can be checked for an update (a program the user chose is never replaced). Windows
/// paths are the same file whatever their letter case.
pub fn is_installed_copy(tool_path: &str, installed: Option<&str>, style: PathStyle) -> bool {
    let tool_path = tool_path.trim();
    match installed {
        None => false,
        Some(_) if tool_path.is_empty() => false,
        Some(copy) => match style {
            PathStyle::Windows => tool_path.eq_ignore_ascii_case(copy),
            PathStyle::Unix => tool_path == copy,
        },
    }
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
    fn only_the_downloaded_copy_is_updated() {
        let copy = "C:\\Data\\tools\\yt-dlp.exe";
        assert!(is_installed_copy(copy, Some(copy), PathStyle::Windows));
        assert!(is_installed_copy(
            " c:\\data\\TOOLS\\yt-dlp.exe ",
            Some(copy),
            PathStyle::Windows
        ));
        assert!(!is_installed_copy(
            "C:\\Tools\\yt-dlp.exe",
            Some(copy),
            PathStyle::Windows
        ));
        assert!(!is_installed_copy(copy, None, PathStyle::Windows));
        assert!(!is_installed_copy("", Some(""), PathStyle::Windows));
        assert!(is_installed_copy(
            "/d/tools/yt-dlp",
            Some("/d/tools/yt-dlp"),
            PathStyle::Unix
        ));
        assert!(!is_installed_copy(
            "/d/Tools/yt-dlp",
            Some("/d/tools/yt-dlp"),
            PathStyle::Unix
        ));
    }

    #[test]
    fn an_empty_ffmpeg_path_is_looked_for() {
        let mut v = VideoSettings::default();
        assert!(ffmpeg_looked_for(&v));
        v.ffmpeg_path = "  ".into();
        assert!(ffmpeg_looked_for(&v));
        v.ffmpeg_path = "C:\\t\\ffmpeg.exe".into();
        assert!(!ffmpeg_looked_for(&v));
    }
}
