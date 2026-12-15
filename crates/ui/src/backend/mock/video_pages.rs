//! The mock's video pages, following the engine (`queue/scan.rs`, `crawl_named`): a link
//! on a listed video host, while the switch is on and a tool path is set, is not
//! checked but expanded: after the usual check delay its paste gets the package of the
//! video (unless the paste named one) with one link per part the video settings choose,
//! and the page link goes. With no part chosen the page stays as a web page and a
//! warning says no video was found. The mock has no tool: every page holds the same
//! video, "Sample video", and its parts arrive checked.

use ferrofetch_shared::links::{
    find_urls, has_media_part, host_listed, with_media_part, MediaPart,
};
use ferrofetch_shared::{
    Availability, EngineEvent, LinkId, LinkState, ListKind, Notice, PackageId, PackageInfo,
};

use super::fixtures;
use super::grabber::{package_name_for, unique_name};
use super::model::{now_secs, Model};

/// The title of the video every mock video page holds.
const VIDEO_TITLE: &str = "Sample video";
/// Schemes the tool takes pages from.
const VIDEO_SCHEMES: &[&str] = &["http", "https"];
const KIB: u64 = 1024;
const MIB: u64 = KIB * KIB;
/// Sizes the parts check with.
const VIDEO_SIZE: u64 = 180 * MIB;
const AUDIO_SIZE: u64 = 12 * MIB;
const SUBTITLES_SIZE: u64 = 40 * KIB;
const THUMBNAIL_SIZE: u64 = 120 * KIB;
const DESCRIPTION_SIZE: u64 = 2 * KIB;

/// The file name ending and size of `part` (the engine's `part_file_name`).
fn part_file(part: &MediaPart) -> (String, u64) {
    match part {
        MediaPart::Video => (".mp4".into(), VIDEO_SIZE),
        MediaPart::Audio => (".m4a".into(), AUDIO_SIZE),
        MediaPart::Subtitles(language) => (format!(".{language}.vtt"), SUBTITLES_SIZE),
        MediaPart::Thumbnail => (".jpg".into(), THUMBNAIL_SIZE),
        MediaPart::Description => (".description".into(), DESCRIPTION_SIZE),
    }
}

impl Model {
    /// Whether `url` is a video page the tool would expand: on, a tool set, a listed
    /// host, and not already one of a video's parts.
    pub(super) fn is_video_page(&self, url: &str) -> bool {
        let video = &self.settings.video;
        if !video.enabled || video.tool_path.trim().is_empty() || has_media_part(url) {
            return false;
        }
        find_urls(url).into_iter().next().is_some_and(|u| {
            VIDEO_SCHEMES.contains(&u.scheme())
                && u.host_str()
                    .is_some_and(|host| host_listed(host, &video.hosts))
        })
    }

    /// The parts the settings choose, in the engine's order (`part_links`).
    fn chosen_parts(&self) -> Vec<MediaPart> {
        let video = &self.settings.video;
        let mut parts = Vec::new();
        if video.parts.video {
            parts.push(MediaPart::Video);
        }
        if video.parts.audio {
            parts.push(MediaPart::Audio);
        }
        if video.parts.subtitles {
            parts.extend(
                video
                    .subtitle_languages
                    .iter()
                    .map(|language| MediaPart::Subtitles(language.clone())),
            );
        }
        if video.parts.thumbnail {
            parts.push(MediaPart::Thumbnail);
        }
        if video.parts.description {
            parts.push(MediaPart::Description);
        }
        parts
    }

    /// The video page `page` is due: its parts replace it, as described at the top.
    /// Answers the events and the new part links.
    pub(super) fn expand_video_page(&mut self, page: LinkId) -> (Vec<EngineEvent>, Vec<LinkId>) {
        let Some(link) = self.links.get(&page).cloned() else {
            return (Vec::new(), Vec::new());
        };
        let home = self
            .package_index(link.package_id)
            .map(|i| self.packages[i].clone());
        let parts = self.chosen_parts();
        let page_url = find_urls(&link.url).into_iter().next();
        let (Some(home), Some(page_url)) = (home, page_url) else {
            return (Vec::new(), Vec::new());
        };
        if home.list != ListKind::Grabber || parts.is_empty() {
            // Moved out of the Grabber meanwhile, or nothing to fetch: the page stays.
            let in_grabber = home.list == ListKind::Grabber;
            if let Some(l) = self.links.get_mut(&page) {
                l.availability = Availability::WebPage;
                if l.state == LinkState::Checking {
                    l.state = LinkState::Queued;
                }
            }
            let mut events = vec![self.links_event(&[page])];
            if in_grabber {
                events.push(EngineEvent::Notice(Notice::Warning {
                    text: format!("No videos were found on {}.", link.url),
                }));
            }
            return (events, Vec::new());
        }
        // A name the paste gave stays; one taken from the page's address gives way to
        // the video's title.
        let named_by_paste = home.name != package_name_for(&link.name);
        let name = if named_by_paste {
            home.name.clone()
        } else {
            VIDEO_TITLE.to_string()
        };
        let now = now_secs();
        let (target, new_package) = match self.grabber_package(&name, &home.save_to) {
            Some(existing) => (existing, false),
            None => {
                let id = PackageId(self.new_id());
                self.packages.push(PackageInfo {
                    id,
                    name: name.clone(),
                    links: Vec::new(),
                    added_at: now,
                    ..home.clone()
                });
                (id, true)
            }
        };
        let mut found = Vec::new();
        for part in parts {
            let (ending, size) = part_file(&part);
            let taken = |n: &str| {
                self.links
                    .values()
                    .any(|l| l.package_id == target && l.name.eq_ignore_ascii_case(n))
            };
            let file = unique_name(&format!("{VIDEO_TITLE}{ending}"), taken);
            let id = LinkId(self.new_id());
            let mut new = fixtures::link(
                id,
                target,
                &link.host,
                &file,
                Some(size),
                LinkState::Queued,
                Availability::Online,
                now,
            );
            new.url = with_media_part(&page_url, &part).to_string();
            new.priority = link.priority;
            self.links.insert(id, new);
            if let Some(i) = self.package_index(target) {
                self.packages[i].links.push(id);
            }
            found.push(id);
        }
        // The page goes; its package too when nothing else is in it.
        self.links.remove(&page);
        let mut dropped = Vec::new();
        if let Some(i) = self.package_index(home.id) {
            self.packages[i].links.retain(|l| *l != page);
            if self.packages[i].links.is_empty() && home.id != target {
                self.packages.remove(i);
                dropped.push(home.id);
            }
        }
        // A paste started at once waits for the parts now, not the page.
        for paste in &mut self.auto_start {
            if paste.contains(&page) {
                paste.retain(|l| *l != page);
                paste.extend(found.iter().copied());
            }
        }
        let mut touched = vec![target];
        if dropped.is_empty() && home.id != target {
            touched.push(home.id);
        }
        let mut events = vec![
            self.packages_event(&touched),
            self.links_event(&found),
            EngineEvent::Removed {
                packages: dropped.clone(),
                links: vec![page],
            },
        ];
        if new_package || !dropped.is_empty() {
            events.push(self.order_event(ListKind::Grabber));
        }
        (events, found)
    }
}
