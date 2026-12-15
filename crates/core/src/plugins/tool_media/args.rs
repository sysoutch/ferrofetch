//! The tool's command lines. Pure: the same settings, part and link give the same list.
//!
//! Every list starts with `--ignore-config` (a config file the user keeps for their own
//! use of the tool must not change what the engine gets) and ends with `--` and the
//! link, so nothing taken from a link can be read as an option. `proxy` is the proxy the
//! engine itself uses for the call (`scheme://host:port`, never a login), so the tool
//! goes out the same way as every other request.

use std::path::Path;

use ferrofetch_shared::links::MediaPart;
use ferrofetch_shared::{VideoQuality, VideoSettings};
use url::Url;

use crate::constants::TOOL_STEM;
use crate::plugins::ToolSlot;
use crate::transfer::tool::PROGRESS_TEMPLATE;

const IGNORE_CONFIG: &str = "--ignore-config";
const NO_WARNINGS: &str = "--no-warnings";
/// Everything after it is a link, never an option.
const END_OF_OPTIONS: &str = "--";
const FORMAT: &str = "-f";
const SKIP_DOWNLOAD: &str = "--skip-download";
const PROXY: &str = "--proxy";

/// Audio only: the best audio stream, or the best file with sound when there is none.
const AUDIO_FORMAT: &str = "ba/b";

/// `link` as the tool gets it: the fragment is the engine's part marker, not the site's.
fn tool_url(link: &Url) -> String {
    let mut url = link.clone();
    url.set_fragment(None);
    url.into()
}

/// `--ignore-config` first, then the proxy when there is one.
fn start(proxy: Option<&str>) -> Vec<String> {
    let mut args = vec![IGNORE_CONFIG.to_string()];
    if let Some(proxy) = proxy {
        args.extend([PROXY.to_string(), proxy.to_string()]);
    }
    args
}

/// Asks what is behind `url` as one JSON document: a video, or a playlist whose entries
/// are listed without asking for each one (`--flat-playlist`).
pub fn query_args(url: &Url, proxy: Option<&str>) -> Vec<String> {
    let mut args = start(proxy);
    args.extend(
        [
            "--dump-single-json",
            "--flat-playlist",
            NO_WARNINGS,
            END_OF_OPTIONS,
        ]
        .into_iter()
        .map(str::to_string),
    );
    args.push(tool_url(url));
    args
}

/// The tool's format choice for `quality`. Without ffmpeg separate video and audio
/// streams cannot be merged, so only formats that hold both (`b`) are asked for.
pub fn format_selection(quality: VideoQuality, ffmpeg: bool) -> &'static str {
    match (quality, ffmpeg) {
        (VideoQuality::Best, true) => "bv*+ba/b",
        (VideoQuality::UpTo1080, true) => "bv*[height<=1080]+ba/b[height<=1080]",
        (VideoQuality::UpTo720, true) => "bv*[height<=720]+ba/b[height<=720]",
        (VideoQuality::Best, false) => "b",
        (VideoQuality::UpTo1080, false) => "b[height<=1080]",
        (VideoQuality::UpTo720, false) => "b[height<=720]",
    }
}

/// Downloads `part` of the video at `url` into the slot's work folder as
/// `media.<ext>`, with progress lines the engine reads and the slot's speed limit.
/// `ffmpeg` is the one the tool may use (the path set, or the one found on the PATH);
/// the setting itself is not read, as an empty one does not mean there is none.
pub fn download_args(
    v: &VideoSettings,
    ffmpeg: Option<&Path>,
    part: &MediaPart,
    url: &Url,
    slot: &ToolSlot,
    proxy: Option<&str>,
) -> Vec<String> {
    let mut args = start(proxy);
    args.extend(
        [
            // A link to a video inside a playlist fetches the video, not the whole list.
            "--no-playlist",
            // One progress line each, never redrawn in place.
            "--newline",
            NO_WARNINGS,
            "--progress-template",
            PROGRESS_TEMPLATE,
            "-P",
        ]
        .into_iter()
        .map(str::to_string),
    );
    args.push(slot.dir.to_string_lossy().into_owned());
    args.push("-o".into());
    args.push(format!("{TOOL_STEM}.%(ext)s"));
    if let Some(rate) = slot.rate_limit_bps {
        args.extend(["--limit-rate".to_string(), rate.to_string()]);
    }
    if let Some(path) = ffmpeg {
        args.extend([
            "--ffmpeg-location".to_string(),
            path.to_string_lossy().into_owned(),
        ]);
    }
    let ffmpeg = ffmpeg.is_some();
    let push =
        |args: &mut Vec<String>, items: &[&str]| args.extend(items.iter().map(|s| s.to_string()));
    match part {
        MediaPart::Video => push(&mut args, &[FORMAT, format_selection(v.quality, ffmpeg)]),
        MediaPart::Audio => {
            push(&mut args, &[FORMAT, AUDIO_FORMAT]);
            // Taking the sound out of a file that also holds the picture needs ffmpeg.
            if ffmpeg {
                push(&mut args, &["-x"]);
            }
        }
        MediaPart::Subtitles(language) => {
            push(
                &mut args,
                &[
                    SKIP_DOWNLOAD,
                    "--write-subs",
                    "--write-auto-subs",
                    "--sub-langs",
                ],
            );
            // A plain language code (`media_part` accepts no other), never an option.
            args.push(language.clone());
        }
        MediaPart::Thumbnail => push(&mut args, &[SKIP_DOWNLOAD, "--write-thumbnail"]),
        MediaPart::Description => push(&mut args, &[SKIP_DOWNLOAD, "--write-description"]),
    }
    args.push(END_OF_OPTIONS.into());
    args.push(tool_url(url));
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "C:\\dl\\p\\.ferrofetch-tool-7";
    const FFMPEG: &str = "C:\\tools\\ffmpeg.exe";
    const PROXY_URL: &str = "socks5h://127.0.0.1:1080";

    fn url(raw: &str) -> Url {
        Url::parse(raw).unwrap()
    }

    fn slot() -> ToolSlot {
        ToolSlot {
            dir: DIR.into(),
            rate_limit_bps: None,
        }
    }

    fn u() -> Url {
        url("https://video.example/watch?v=1")
    }

    /// What comes between the output template and `--`.
    fn part_options(args: &[String]) -> Vec<String> {
        let start = args.iter().position(|a| a == "media.%(ext)s").unwrap() + 1;
        let end = args.iter().position(|a| a == "--").unwrap();
        args[start..end].to_vec()
    }

    #[test]
    fn download_args_for_a_video() {
        let v = VideoSettings::default();
        assert_eq!(
            download_args(&v, None, &MediaPart::Video, &u(), &slot(), None),
            [
                "--ignore-config",
                "--no-playlist",
                "--newline",
                "--no-warnings",
                "--progress-template",
                PROGRESS_TEMPLATE,
                "-P",
                DIR,
                "-o",
                "media.%(ext)s",
                "-f",
                "b",
                "--",
                "https://video.example/watch?v=1"
            ]
        );
    }

    #[test]
    fn ffmpeg_and_the_limit_add_their_options() {
        // The ffmpeg given decides, not the setting: an empty setting may have been
        // resolved to one found on the PATH.
        let v = VideoSettings {
            quality: VideoQuality::UpTo720,
            ..VideoSettings::default()
        };
        let slot = ToolSlot {
            rate_limit_bps: Some(100_000),
            ..slot()
        };
        assert_eq!(
            download_args(
                &v,
                Some(Path::new(FFMPEG)),
                &MediaPart::Video,
                &u(),
                &slot,
                None
            ),
            [
                "--ignore-config",
                "--no-playlist",
                "--newline",
                "--no-warnings",
                "--progress-template",
                PROGRESS_TEMPLATE,
                "-P",
                DIR,
                "-o",
                "media.%(ext)s",
                "--limit-rate",
                "100000",
                "--ffmpeg-location",
                FFMPEG,
                "-f",
                "bv*[height<=720]+ba/b[height<=720]",
                "--",
                "https://video.example/watch?v=1"
            ]
        );
    }

    #[test]
    fn each_part_has_its_options() {
        let v = VideoSettings::default();
        let (plain, with_ffmpeg) = (None, Some(Path::new(FFMPEG)));
        let options = |ffmpeg: Option<&Path>, part: MediaPart| {
            part_options(&download_args(&v, ffmpeg, &part, &u(), &slot(), None))
        };
        assert_eq!(options(plain, MediaPart::Audio), ["-f", "ba/b"]);
        assert_eq!(
            options(with_ffmpeg, MediaPart::Audio),
            ["--ffmpeg-location", FFMPEG, "-f", "ba/b", "-x"]
        );
        assert_eq!(
            options(with_ffmpeg, MediaPart::Video),
            ["--ffmpeg-location", FFMPEG, "-f", "bv*+ba/b"]
        );
        assert_eq!(options(plain, MediaPart::Video), ["-f", "b"]);
        assert_eq!(
            options(plain, MediaPart::Subtitles("de".into())),
            [
                "--skip-download",
                "--write-subs",
                "--write-auto-subs",
                "--sub-langs",
                "de"
            ]
        );
        assert_eq!(
            options(plain, MediaPart::Thumbnail),
            ["--skip-download", "--write-thumbnail"]
        );
        assert_eq!(
            options(plain, MediaPart::Description),
            ["--skip-download", "--write-description"]
        );
    }

    #[test]
    fn the_url_is_always_last_after_two_dashes() {
        for raw in [
            "https://video.example/-rf",
            "https://video.example/watch?v=--exec",
            "https://video.example/a b",
        ] {
            let marked = url(&format!("{raw}#ferrofetch-part=video"));
            for link in [url(raw), marked] {
                let v = VideoSettings::default();
                let proxy = Some(PROXY_URL);
                for args in [
                    query_args(&link, None),
                    query_args(&link, proxy),
                    download_args(&v, None, &MediaPart::Video, &link, &slot(), None),
                    download_args(&v, None, &MediaPart::Video, &link, &slot(), proxy),
                ] {
                    let n = args.len();
                    assert_eq!(args[n - 2], "--");
                    assert!(args[n - 1].starts_with("https://"), "{args:?}");
                    // The part marker is the engine's, never sent to the site.
                    assert!(!args[n - 1].contains('#'), "{args:?}");
                    assert_eq!(args.iter().filter(|a| *a == "--").count(), 1);
                    assert_eq!(args[0], "--ignore-config");
                }
            }
        }
        assert_eq!(
            query_args(&u(), None),
            [
                "--ignore-config",
                "--dump-single-json",
                "--flat-playlist",
                "--no-warnings",
                "--",
                "https://video.example/watch?v=1"
            ]
        );
    }

    #[test]
    fn the_proxy_comes_right_after_ignore_config() {
        let proxied = query_args(&u(), Some(PROXY_URL));
        assert_eq!(proxied[..3], ["--ignore-config", "--proxy", PROXY_URL]);
        assert_eq!(proxied[3..], query_args(&u(), None)[1..]);
        let v = VideoSettings::default();
        let proxied = download_args(&v, None, &MediaPart::Video, &u(), &slot(), Some(PROXY_URL));
        assert_eq!(proxied[..3], ["--ignore-config", "--proxy", PROXY_URL]);
        assert_eq!(
            proxied[3..],
            download_args(&v, None, &MediaPart::Video, &u(), &slot(), None)[1..]
        );
        // Without a proxy the option is not there at all.
        assert!(!query_args(&u(), None).iter().any(|a| a == "--proxy"));
    }

    #[test]
    fn format_selection_by_quality() {
        assert_eq!(format_selection(VideoQuality::Best, true), "bv*+ba/b");
        assert_eq!(
            format_selection(VideoQuality::UpTo1080, true),
            "bv*[height<=1080]+ba/b[height<=1080]"
        );
        assert_eq!(
            format_selection(VideoQuality::UpTo720, true),
            "bv*[height<=720]+ba/b[height<=720]"
        );
        assert_eq!(format_selection(VideoQuality::Best, false), "b");
        assert_eq!(
            format_selection(VideoQuality::UpTo1080, false),
            "b[height<=1080]"
        );
        assert_eq!(
            format_selection(VideoQuality::UpTo720, false),
            "b[height<=720]"
        );
    }
}
