//! Clipboard watching: which clipboard texts go to the Link Grabber. The polling itself
//! is in `clipboard/poll.rs`; this part decides, and is tested without a clipboard.
//!
//! The text is never logged or kept: only a hash of the last one seen (to notice a
//! change) and of the last one forwarded (so the same text goes once).

mod poll;

pub use poll::{mark_own_copy, start as start_polling, ClipboardState};

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use ferrofetch_core::links::find_urls;
use ferrofetch_shared::links::MAX_LINK_TEXT_BYTES;

/// How often the clipboard is read while watching is on.
pub const CLIPBOARD_POLL_MS: u64 = 800;

#[derive(Debug, Default)]
pub struct ClipboardWatch {
    /// `false` until the first read after watching was switched on: that read only
    /// records what was already there.
    primed: bool,
    last_seen: Option<u64>,
    last_forwarded: Option<u64>,
    /// The text the app put there itself last. Kept apart from `last_seen`, so a read
    /// that raced with the copy (and still saw the older text) does not count as new.
    own: Option<u64>,
}

impl ClipboardWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// One read of the clipboard (`None`: it holds no text, or could not be read). The
    /// first read after `stop` (or ever) is what was there before watching began, and
    /// is never forwarded.
    pub fn on_read(&mut self, text: Option<&str>, sink: impl FnOnce(&str)) {
        let text = within_cap(text);
        if !self.primed {
            self.primed = true;
            self.last_seen = text.map(fingerprint);
            return;
        }
        match text {
            Some(text) => self.on_text(text, sink),
            None => self.last_seen = None,
        }
    }

    /// A text read from the clipboard: handed to `sink` when it is new, holds at least
    /// one http(s) link, and is not the text forwarded last.
    pub fn on_text(&mut self, text: &str, sink: impl FnOnce(&str)) {
        let print = fingerprint(text);
        if self.last_seen == Some(print) {
            return;
        }
        self.last_seen = Some(print);
        // Another text than the app's own copy: the mark has done its job, and the user
        // copying that same text later is the user's own copy.
        if self.own.is_some() && self.own != Some(print) {
            self.own = None;
        }
        let repeated = self.last_forwarded == Some(print) || self.own == Some(print);
        if repeated || !has_web_link(text) {
            return;
        }
        self.last_forwarded = Some(print);
        sink(text);
    }

    /// The app put `text` on the clipboard itself (Copy URL): it is not a new text.
    pub fn own(&mut self, text: &str) {
        self.own = Some(fingerprint(text));
    }

    /// Watching was switched off: the next read starts afresh.
    pub fn stop(&mut self) {
        self.primed = false;
    }
}

/// At least one http or https link, as the engine's own link finder sees it.
fn has_web_link(text: &str) -> bool {
    find_urls(text)
        .iter()
        .any(|url| WEB_SCHEMES.contains(&url.scheme()))
}

/// Only these are forwarded: what a download manager is asked to fetch from a browser.
const WEB_SCHEMES: [&str; 2] = ["http", "https"];

/// `text`, unless it is larger than `MAX_LINK_TEXT_BYTES`: then it counts as no text
/// at all (not hashed, not searched, never forwarded).
fn within_cap(text: Option<&str>) -> Option<&str> {
    text.filter(|t| t.len() <= MAX_LINK_TEXT_BYTES)
}

/// Copy URL's text, unless it is larger than the watcher would ever look at.
pub fn check_copy_size(text: &str) -> Result<(), String> {
    if text.len() > MAX_LINK_TEXT_BYTES {
        return Err(format!(
            "The text is too large to copy ({} bytes; at most {MAX_LINK_TEXT_BYTES}).",
            text.len()
        ));
    }
    Ok(())
}

fn fingerprint(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "Have a look: https://files.example.test/big.iso";

    /// Runs `on_text` and returns what reached the sink.
    fn feed(watch: &mut ClipboardWatch, text: &str) -> Option<String> {
        let mut got = None;
        watch.on_text(text, |t| got = Some(t.to_string()));
        got
    }

    fn read(watch: &mut ClipboardWatch, text: Option<&str>) -> Option<String> {
        let mut got = None;
        watch.on_read(text, |t| got = Some(t.to_string()));
        got
    }

    #[test]
    fn clipboard_text_is_forwarded_once() {
        let mut watch = ClipboardWatch::new();
        assert_eq!(feed(&mut watch, LINK).as_deref(), Some(LINK));
        assert_eq!(feed(&mut watch, LINK), None, "the same text again");
        // Text without a link never goes, however often it changes.
        assert_eq!(feed(&mut watch, "just some words"), None);
        assert_eq!(feed(&mut watch, "ftp://files.example.test/a.bin"), None);
        // Back to the text that went last: still not again.
        assert_eq!(feed(&mut watch, LINK), None);
        // Another link goes, and after it the first one may go again.
        let other = "https://files.example.test/other.zip";
        assert_eq!(feed(&mut watch, other).as_deref(), Some(other));
        assert_eq!(feed(&mut watch, LINK).as_deref(), Some(LINK));
    }

    #[test]
    fn what_is_there_when_watching_starts_is_not_forwarded() {
        let mut watch = ClipboardWatch::new();
        assert_eq!(read(&mut watch, Some(LINK)), None, "there before");
        assert_eq!(read(&mut watch, Some(LINK)), None, "unchanged");
        let new = "https://files.example.test/new.bin";
        assert_eq!(read(&mut watch, Some(new)).as_deref(), Some(new));

        // Switched off and on again: whatever is there then is old news too.
        watch.stop();
        let meanwhile = "https://files.example.test/meanwhile.bin";
        assert_eq!(read(&mut watch, Some(meanwhile)), None);
        // A clipboard without text in between is a change, not a forward.
        assert_eq!(read(&mut watch, None), None);
        let later = "https://files.example.test/later.bin";
        assert_eq!(read(&mut watch, Some(later)).as_deref(), Some(later));
    }

    #[test]
    fn the_apps_own_copy_is_not_picked_up() {
        let mut watch = ClipboardWatch::new();
        read(&mut watch, Some("old"));
        let copied = "https://files.example.test/copied.bin";
        watch.own(copied);
        // A read that still saw the text from before the copy is no change either.
        assert_eq!(read(&mut watch, Some("old")), None);
        assert_eq!(read(&mut watch, Some(copied)), None);
        // What the user copies afterwards still goes.
        let theirs = "https://files.example.test/theirs.bin";
        assert_eq!(read(&mut watch, Some(theirs)).as_deref(), Some(theirs));
    }

    #[test]
    fn the_own_mark_goes_once_another_text_was_seen() {
        let mut watch = ClipboardWatch::new();
        read(&mut watch, Some("old"));
        let copied = "https://files.example.test/copied.bin";
        watch.own(copied);
        assert_eq!(read(&mut watch, Some(copied)), None, "the app's own copy");
        let theirs = "https://files.example.test/theirs.bin";
        assert_eq!(read(&mut watch, Some(theirs)).as_deref(), Some(theirs));
        // Later the user copies that same address themselves: now it is theirs.
        assert_eq!(read(&mut watch, Some(copied)).as_deref(), Some(copied));
    }

    /// A text of exactly `len` bytes that holds a link.
    fn sized(len: usize, tag: &str) -> String {
        let mut text = format!("https://files.example.test/{tag}.bin ");
        text.push_str(&"x".repeat(len - text.len()));
        text
    }

    #[test]
    fn text_above_the_size_cap_is_no_text() {
        let mut watch = ClipboardWatch::new();
        read(&mut watch, Some("old"));
        let below = sized(MAX_LINK_TEXT_BYTES - 1, "below");
        assert_eq!(
            read(&mut watch, Some(&below)).map(|t| t.len()),
            Some(below.len())
        );
        let at = sized(MAX_LINK_TEXT_BYTES, "at");
        assert_eq!(read(&mut watch, Some(&at)).map(|t| t.len()), Some(at.len()));
        let above = sized(MAX_LINK_TEXT_BYTES + 1, "above");
        assert_eq!(
            read(&mut watch, Some(&above)),
            None,
            "too large: never forwarded"
        );
        // It counted as no text: a link copied after it is new again.
        let next = "https://files.example.test/next.bin";
        assert_eq!(read(&mut watch, Some(next)).as_deref(), Some(next));
    }

    #[test]
    fn copy_url_refuses_what_the_watcher_would_not_read() {
        assert!(check_copy_size(&sized(MAX_LINK_TEXT_BYTES - 1, "a")).is_ok());
        assert!(check_copy_size(&sized(MAX_LINK_TEXT_BYTES, "a")).is_ok());
        assert!(check_copy_size(&sized(MAX_LINK_TEXT_BYTES + 1, "a")).is_err());
    }
}
