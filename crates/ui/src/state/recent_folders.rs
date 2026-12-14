//! The add-links dialog's recently used folders, a window preference kept in the
//! page's `localStorage` (the rule, newest first and at most eight, is
//! `ferrofetch_shared::view::recent_folders`, tested there).

use ferrofetch_shared::view::recent_folders::{remember, MAX_RECENT_FOLDERS};
use leptos::prelude::*;

const STORAGE_KEY: &str = "ferrofetch.recent_folders";

#[derive(Clone, Copy)]
pub struct RecentFolders {
    pub list: RwSignal<Vec<String>>,
}

fn storage() -> Option<web_sys::Storage> {
    // Storage can be switched off; the list is then forgotten between runs.
    web_sys::window()?.local_storage().ok().flatten()
}

impl RecentFolders {
    /// Reads the stored list; whatever cannot be read is left out.
    pub fn new() -> Self {
        let stored: Vec<String> = storage()
            .and_then(|s| s.get_item(STORAGE_KEY).ok().flatten())
            .and_then(|text| serde_json::from_str::<Vec<String>>(&text).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|f| !f.trim().is_empty())
            .take(MAX_RECENT_FOLDERS)
            .collect();
        Self {
            list: RwSignal::new(stored),
        }
    }

    /// `folder` was just used.
    pub fn used(&self, folder: &str) {
        let next = self.list.with_untracked(|l| remember(l, folder));
        if self.list.with_untracked(|l| *l == next) {
            return;
        }
        if let (Some(storage), Ok(text)) = (storage(), serde_json::to_string(&next)) {
            // A full or refused storage only means the list is not kept.
            let _ = storage.set_item(STORAGE_KEY, &text);
        }
        self.list.set(next);
    }
}
