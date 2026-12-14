//! Finding links in pasted text and telling duplicates apart. Pure functions, here so
//! the engine and the front end (the add-links dialog's live count) read text the same
//! way; the engine re-exports them from `ferrofetch_core::links`.

mod dedupe;
mod extract;

pub use dedupe::normalize_for_dedupe;
pub use extract::find_urls;
