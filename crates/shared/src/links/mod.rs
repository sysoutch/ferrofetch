//! Finding links in pasted text and telling duplicates apart. Pure functions, here so
//! the engine and the front end (the add-links dialog's live count) read text the same
//! way; the engine re-exports them from `ferrofetch_core::links`.

mod credentials;
mod dedupe;
mod extract;

pub use credentials::{strip_url_credentials, url_without_credentials};
pub use dedupe::normalize_for_dedupe;
pub use extract::find_urls;

/// The most text, in bytes, read as a list of links from a source nobody looks at first:
/// a dropped file in the window, the clipboard the shell watches, a Copy URL. A real
/// list is far smaller; more is refused rather than searched (which would hold up the
/// engine for a long time on a large log or editor buffer).
pub const MAX_LINK_TEXT_BYTES: usize = 5 * 1024 * 1024;
