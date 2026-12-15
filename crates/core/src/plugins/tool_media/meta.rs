//! Reading the tool's answer about a page, and what the engine makes of a video: its
//! part links and the file name of each part. Pure: no tool runs here.
//!
//! The answer is outside data (a site's titles go through it unchanged), so every name
//! taken from it is made safe and every link is checked to be a web link.

use ferrofetch_shared::links::{with_media_part, MediaPart};
use ferrofetch_shared::VideoParts;
use serde_json::Value;
use url::Url;

use crate::constants::{FALLBACK_FILE_NAME, MAX_FILE_NAME_LEN, MAX_PLAYLIST_ENTRIES};
use crate::plugins::PluginError;
use crate::transfer::sanitize_file_name;

/// What the plugin says about a live stream, alone or as the page.
pub const LIVE_NOT_SUPPORTED: &str = "Live streams are not supported.";
/// What the plugin says when the answer is JSON but describes no video or playlist.
const NOT_A_VIDEO: &str = "yt-dlp's answer describes no video.";
/// The tool's `_type` of a playlist; any other type is read as one video.
const PLAYLIST_TYPE: &str = "playlist";
/// The tool's `live_status` of a stream that is on air now.
const LIVE_NOW: &str = "is_live";

/// One video as far as the tool's answer tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaInfo {
    /// The site's title, unsafe as a file name until `part_file_name` made it one.
    pub title: String,
    /// The video's own page, without a fragment.
    pub url: Url,
    /// Only the video file's size, and only when the tool tells it.
    pub size: Option<u64>,
    /// The subtitle languages the video has; `None` when the answer does not say (the
    /// entries of a playlist).
    pub subtitle_langs: Option<Vec<String>>,
}

/// What is behind a page: one video, or the videos of a playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub playlist_title: Option<String>,
    pub videos: Vec<MediaInfo>,
}

/// Reads the tool's answer about `page`. A playlist gives its title and one entry per
/// video with a web link (live ones and the rest of a huge list left out); anything
/// else is one video. A lone live stream is refused.
pub fn parse_listing(json: &Value, page: &Url) -> Result<Listing, PluginError> {
    let Some(doc) = json.as_object() else {
        return Err(PluginError::Failed(NOT_A_VIDEO.into()));
    };
    if doc.get("_type").and_then(Value::as_str) == Some(PLAYLIST_TYPE) {
        let entries = doc
            .get("entries")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let videos = entries
            .iter()
            .filter(|entry| !is_live(entry))
            .filter_map(|entry| {
                let url = ["url", "webpage_url"]
                    .iter()
                    .find_map(|key| web_link(entry.get(*key)?))?;
                Some(MediaInfo {
                    title: title_of(entry),
                    url,
                    size: None,
                    subtitle_langs: None,
                })
            })
            .take(MAX_PLAYLIST_ENTRIES)
            .collect();
        let playlist_title = doc.get("title").and_then(Value::as_str).map(str::to_string);
        return Ok(Listing {
            playlist_title,
            videos,
        });
    }
    if is_live(json) {
        return Err(PluginError::Failed(LIVE_NOT_SUPPORTED.into()));
    }
    let url = json
        .get("webpage_url")
        .and_then(web_link)
        .unwrap_or_else(|| without_fragment(page));
    let size = ["filesize", "filesize_approx"]
        .iter()
        .find_map(|key| json.get(*key)?.as_u64());
    let subtitle_langs = json
        .get("subtitles")
        .and_then(Value::as_object)
        .map(|s| s.keys().cloned().collect());
    Ok(Listing {
        playlist_title: None,
        videos: vec![MediaInfo {
            title: title_of(json),
            url,
            size,
            subtitle_langs,
        }],
    })
}

fn is_live(doc: &Value) -> bool {
    doc.get("is_live").and_then(Value::as_bool) == Some(true)
        || doc.get("live_status").and_then(Value::as_str) == Some(LIVE_NOW)
}

/// The entry's title, else its id, else the fallback file name's stem.
fn title_of(doc: &Value) -> String {
    ["title", "id"]
        .iter()
        .filter_map(|key| doc.get(*key)?.as_str())
        .map(str::trim)
        .find(|t| !t.is_empty())
        .map_or_else(fallback_stem, str::to_string)
}

fn fallback_stem() -> String {
    FALLBACK_FILE_NAME
        .split('.')
        .next()
        .unwrap_or(FALLBACK_FILE_NAME)
        .to_string()
}

/// `value` as an `http(s)` link without a fragment; anything else (a `file:` link, a
/// bare id) is no page the tool should be pointed at.
fn web_link(value: &Value) -> Option<Url> {
    let url = Url::parse(value.as_str()?).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| without_fragment(&url))
}

fn without_fragment(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

/// The part links of `info` the user chose, in the order video, audio, subtitles per
/// language, thumbnail, description. Subtitles come in the user's languages; when the
/// video's own languages are known, only those it has (spelled as the video has them).
pub fn part_links(info: &MediaInfo, parts: &VideoParts, languages: &[String]) -> Vec<Url> {
    let mut chosen = Vec::new();
    if parts.video {
        chosen.push(MediaPart::Video);
    }
    if parts.audio {
        chosen.push(MediaPart::Audio);
    }
    if parts.subtitles {
        for language in languages {
            let own = match &info.subtitle_langs {
                None => Some(language.clone()),
                Some(known) => known
                    .iter()
                    .find(|k| k.eq_ignore_ascii_case(language))
                    .cloned(),
            };
            chosen.extend(own.map(MediaPart::Subtitles));
        }
    }
    if parts.thumbnail {
        chosen.push(MediaPart::Thumbnail);
    }
    if parts.description {
        chosen.push(MediaPart::Description);
    }
    // A language spelled oddly by the site cannot be a part marker; such a link would
    // not be read back as a part, so it is left out.
    chosen
        .iter()
        .map(|part| with_media_part(&info.url, part))
        .filter(|url| ferrofetch_shared::links::media_part(url).is_some())
        .collect()
}

/// What a file name never starts with here: a leading dot hides the file on Linux and
/// macOS, and Windows trims spaces.
const LEADING_JUNK: [char; 2] = ['.', ' '];

/// The link name of `part` of the video titled `title`: one safe file name, at most
/// `MAX_FILE_NAME_LEN` long with its extension, never hidden (no leading dot).
pub fn part_file_name(title: &str, part: &MediaPart) -> String {
    let ext = match part {
        MediaPart::Video => ".mp4".to_string(),
        MediaPart::Audio => ".m4a".to_string(),
        MediaPart::Subtitles(language) => format!(".{language}.vtt"),
        MediaPart::Thumbnail => ".jpg".to_string(),
        MediaPart::Description => ".description".to_string(),
    };
    // Leading dots and spaces go before the name is made safe, not after: ".CON" made
    // safe is still ".CON" (not a device name), and only then trimmed it would become
    // "CON", which Windows takes for the console.
    let mut safe = sanitize_file_name(title.trim_start_matches(LEADING_JUNK));
    // Making a name safe can uncover a leading dot ("./.CON" loses its "./"): trimmed
    // and made safe again until none is left. Each round is shorter, so this ends.
    while safe.starts_with(LEADING_JUNK) {
        safe = sanitize_file_name(safe.trim_start_matches(LEADING_JUNK));
    }
    let mut stem = safe.as_str();
    let room = MAX_FILE_NAME_LEN.saturating_sub(ext.len());
    if stem.len() > room {
        let mut cut = room;
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        stem = &stem[..cut];
    }
    // Windows drops trailing dots and spaces, which would join stem and extension oddly.
    let stem = stem.trim_end_matches(['.', ' ']);
    let stem = if stem.is_empty() {
        fallback_stem()
    } else {
        stem.to_string()
    };
    format!("{stem}{ext}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::links::media_part;
    use serde_json::json;

    fn page() -> Url {
        Url::parse("http://127.0.0.1:9/watch/a?log=x#ferrofetch-part=video").unwrap()
    }

    /// The fake tool's answer about `/watch/a`.
    fn one_video() -> Value {
        json!({
            "_type": "video", "id": "a", "title": "Clip a", "webpage_url": "http://127.0.0.1:9/watch/a",
            "ext": "mp4", "filesize_approx": 1048576, "subtitles": { "en": [{}], "de": [{}] }
        })
    }

    /// The fake tool's answer about `/list/3`.
    fn playlist() -> Value {
        let entries: Vec<Value> = (1..=3)
            .map(|i| json!({ "_type": "url", "id": format!("v{i}"), "title": format!("Clip v{i}"), "url": format!("http://127.0.0.1:9/watch/v{i}") }))
            .collect();
        json!({ "_type": "playlist", "title": "List 3", "entries": entries })
    }

    fn info(langs: Option<&[&str]>) -> MediaInfo {
        MediaInfo {
            title: "Clip a".into(),
            url: Url::parse("https://video.example/watch?v=1").unwrap(),
            size: None,
            subtitle_langs: langs.map(|l| l.iter().map(|s| s.to_string()).collect()),
        }
    }

    #[test]
    fn reads_a_single_video_and_a_playlist() {
        let one = parse_listing(&one_video(), &page()).unwrap();
        assert_eq!(one.playlist_title, None);
        assert_eq!(one.videos.len(), 1);
        let v = &one.videos[0];
        assert_eq!(v.title, "Clip a");
        assert_eq!(v.url.as_str(), "http://127.0.0.1:9/watch/a");
        assert_eq!(v.size, Some(1_048_576));
        let mut langs = v.subtitle_langs.clone().unwrap();
        langs.sort();
        assert_eq!(langs, ["de", "en"]);

        let list = parse_listing(&playlist(), &page()).unwrap();
        assert_eq!(list.playlist_title.as_deref(), Some("List 3"));
        assert_eq!(list.videos.len(), 3);
        for (i, v) in list.videos.iter().enumerate() {
            assert_eq!(v.title, format!("Clip v{}", i + 1));
            assert_eq!(
                v.url.as_str(),
                format!("http://127.0.0.1:9/watch/v{}", i + 1)
            );
            assert_eq!((v.size, v.subtitle_langs.clone()), (None, None));
        }
    }

    #[test]
    fn a_video_without_its_own_link_or_title_is_still_read() {
        let doc = json!({ "_type": "video", "title": "  ", "filesize": 7, "filesize_approx": 9 });
        let v = parse_listing(&doc, &page()).unwrap().videos.remove(0);
        // The page, without the engine's marker.
        assert_eq!(v.url.as_str(), "http://127.0.0.1:9/watch/a?log=x");
        assert_eq!(v.title, "download");
        assert_eq!(v.size, Some(7));
        assert_eq!(v.subtitle_langs, None);
        let id_only = json!({ "_type": "playlist", "entries": [{ "id": "x1", "webpage_url": "https://v.test/x1#t=3" }] });
        let list = parse_listing(&id_only, &page()).unwrap();
        assert_eq!(list.playlist_title, None);
        assert_eq!(list.videos[0].title, "x1");
        assert_eq!(list.videos[0].url.as_str(), "https://v.test/x1");
        assert_eq!(
            parse_listing(&json!("text"), &page()),
            Err(PluginError::Failed(NOT_A_VIDEO.into()))
        );
    }

    #[test]
    fn skips_what_is_not_a_web_link_or_is_live() {
        let doc = json!({ "_type": "playlist", "title": "L", "entries": [
            { "id": "f", "url": "file:///c:/x" },
            { "id": "bare", "url": "v1" },
            { "id": "live", "url": "https://v.test/live", "is_live": true },
            { "id": "now", "url": "https://v.test/now", "live_status": "is_live" },
            { "id": "ok", "url": "https://v.test/ok" },
        ]});
        let list = parse_listing(&doc, &page()).unwrap();
        let titles: Vec<_> = list.videos.iter().map(|v| v.title.as_str()).collect();
        assert_eq!(titles, ["ok"]);
        let mut live = one_video();
        live["is_live"] = json!(true);
        assert_eq!(
            parse_listing(&live, &page()),
            Err(PluginError::Failed(
                "Live streams are not supported.".into()
            ))
        );
        let mut now = one_video();
        now["live_status"] = json!("is_live");
        assert!(parse_listing(&now, &page()).is_err());
    }

    #[test]
    fn a_huge_playlist_is_cut() {
        let entries: Vec<Value> = (0..MAX_PLAYLIST_ENTRIES + 3)
            .map(|i| json!({ "id": i.to_string(), "url": format!("https://v.test/{i}") }))
            .collect();
        let list =
            parse_listing(&json!({ "_type": "playlist", "entries": entries }), &page()).unwrap();
        assert_eq!(list.videos.len(), MAX_PLAYLIST_ENTRIES);
    }

    #[test]
    fn part_links_follow_the_chosen_parts() {
        let all = VideoParts {
            video: true,
            audio: true,
            subtitles: true,
            thumbnail: true,
            description: true,
        };
        let languages = vec!["en".to_string(), "fr".to_string()];
        let fragments = |links: Vec<Url>| {
            links
                .iter()
                .map(|u| u.fragment().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fragments(part_links(&info(Some(&["en", "de"])), &all, &languages)),
            [
                "ferrofetch-part=video",
                "ferrofetch-part=audio",
                "ferrofetch-part=subtitles:en",
                "ferrofetch-part=thumbnail",
                "ferrofetch-part=description"
            ]
        );
        let subs = VideoParts {
            video: false,
            subtitles: true,
            ..VideoParts::default()
        };
        assert_eq!(
            fragments(part_links(&info(None), &subs, &languages)),
            [
                "ferrofetch-part=subtitles:en",
                "ferrofetch-part=subtitles:fr"
            ]
        );
        // The video's own spelling, so the tool finds the track.
        let links = part_links(&info(Some(&["pt-BR"])), &subs, &["pt-br".to_string()]);
        assert_eq!(
            media_part(&links[0]),
            Some(MediaPart::Subtitles("pt-BR".into()))
        );
        for link in part_links(&info(None), &all, &languages) {
            assert!(link
                .as_str()
                .starts_with("https://video.example/watch?v=1#"));
        }
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(
            part_file_name("Clip a", &MediaPart::Subtitles("en".into())),
            "Clip a.en.vtt"
        );
        assert_eq!(part_file_name("Clip a", &MediaPart::Video), "Clip a.mp4");
        assert_eq!(part_file_name("Clip a", &MediaPart::Audio), "Clip a.m4a");
        assert_eq!(
            part_file_name("Clip a", &MediaPart::Thumbnail),
            "Clip a.jpg"
        );
        assert_eq!(
            part_file_name("Clip a", &MediaPart::Description),
            "Clip a.description"
        );
        let n = part_file_name("..\\..\\evil", &MediaPart::Video);
        assert!(
            !n.contains(['\\', '/']) && n.ends_with(".mp4") && !n.starts_with('.'),
            "{n}"
        );
        assert!(part_file_name(&"a".repeat(400), &MediaPart::Video).len() <= MAX_FILE_NAME_LEN + 4);
        let wide = part_file_name(
            &"\u{00e4}".repeat(300),
            &MediaPart::Subtitles("pt-BR".into()),
        );
        assert!(
            wide.len() <= MAX_FILE_NAME_LEN && wide.ends_with(".pt-BR.vtt"),
            "{wide}"
        );
        assert_eq!(part_file_name(".hidden", &MediaPart::Video), "hidden.mp4");
        assert_eq!(part_file_name("...", &MediaPart::Video), "download.mp4");
        assert_eq!(part_file_name("CON", &MediaPart::Video), "_CON.mp4");
        // A device name behind leading dots is still one.
        assert_eq!(part_file_name(".CON", &MediaPart::Video), "_CON.mp4");
        assert_eq!(part_file_name("..NUL", &MediaPart::Video), "_NUL.mp4");
        assert_eq!(part_file_name(" . aux", &MediaPart::Video), "_aux.mp4");
        assert_eq!(part_file_name("./.CON", &MediaPart::Video), "_CON.mp4");
        assert_eq!(part_file_name("-rf", &MediaPart::Video), "-rf.mp4");
    }
}
