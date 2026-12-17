//! Finding links in pasted text and telling duplicates apart. Pure functions, here so
//! the engine and the front end (the add-links dialog's live count) read text the same
//! way; the engine re-exports them from `ferrofetch_core::links`. Also the deep scan's
//! walk rules (`walk`), shared so the dialog offers the depths the engine takes.

mod credentials;
mod dedupe;
mod extract;
mod local_address;
mod login_scope;
mod media_part;
mod walk;

pub use credentials::{strip_url_credentials, url_without_credentials};
pub use dedupe::normalize_for_dedupe;
pub use extract::find_urls;
pub use local_address::is_local_host;
pub use login_scope::login_may_follow;
pub use walk::{
    page_key, same_host, walk_redirect, walk_start_redirect, walk_step, RedirectStep, WalkRules, WalkSeen, WalkStep,
    DEEP_SCAN_DEFAULT_DEPTH, DEEP_SCAN_MAX_DEPTH, DEEP_SCAN_MAX_FILES, DEEP_SCAN_MAX_PAGES,
    DEEP_SCAN_MAX_PAGE_LINKS, DEEP_SCAN_MAX_REDIRECTS,
};
pub use media_part::{
    has_media_part, host_listed, media_part, with_media_part, MediaPart, PART_FRAGMENT_PREFIX,
};

/// The most text, in bytes, read as a list of links from a source nobody looks at first:
/// a dropped file in the window, the clipboard the shell watches, a Copy URL. A real
/// list is far smaller; more is refused rather than searched (which would hold up the
/// engine for a long time on a large log or editor buffer).
pub const MAX_LINK_TEXT_BYTES: usize = 5 * 1024 * 1024;
