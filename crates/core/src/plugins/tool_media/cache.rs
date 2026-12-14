//! What crawls and checks learned about videos, so the checks of a video's parts (which
//! follow its crawl at once) need no second question to the tool.

use std::collections::{HashMap, VecDeque};

use super::meta::MediaInfo;
use crate::constants::MEDIA_CACHE_ENTRIES;

/// Videos by their page URL without fragment, at most `MEDIA_CACHE_ENTRIES`.
///
/// The oldest entry goes first when it is full. An entry is needed right after the crawl
/// that put it there (the checks of its parts), so the oldest is the one least likely to
/// be asked for again, and forgetting one only costs one more question to the tool. A
/// least-recently-used order would need bookkeeping on every hit for no real gain.
#[derive(Default)]
pub(super) struct MediaCache {
    entries: HashMap<String, MediaInfo>,
    /// Keys in the order they were first put in.
    order: VecDeque<String>,
}

impl MediaCache {
    pub fn get(&self, key: &str) -> Option<MediaInfo> {
        self.entries.get(key).cloned()
    }

    pub fn put(&mut self, key: String, info: MediaInfo) {
        if let Some(old) = self.entries.get_mut(&key) {
            *old = info;
            return;
        }
        while self.entries.len() >= MEDIA_CACHE_ENTRIES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            self.entries.remove(&oldest);
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, info);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn info(i: usize) -> MediaInfo {
        MediaInfo {
            title: format!("t{i}"),
            url: Url::parse(&format!("https://v.test/{i}")).unwrap(),
            size: None,
            subtitle_langs: None,
        }
    }

    #[test]
    fn the_cache_stays_bounded_and_forgets_the_oldest() {
        let mut cache = MediaCache::default();
        for i in 0..MEDIA_CACHE_ENTRIES + 5 {
            cache.put(format!("k{i}"), info(i));
        }
        assert_eq!(cache.len(), MEDIA_CACHE_ENTRIES);
        assert!(cache.get("k0").is_none() && cache.get("k4").is_none());
        assert_eq!(cache.get("k5").unwrap().title, "t5");
        // Putting a known key again replaces it without growing.
        cache.put("k5".into(), info(99));
        assert_eq!(cache.len(), MEDIA_CACHE_ENTRIES);
        assert_eq!(cache.get("k5").unwrap().title, "t99");
        assert_eq!(cache.order.len(), MEDIA_CACHE_ENTRIES);
    }
}
