//! Links before they are downloads: finding them in pasted text, telling duplicates
//! apart, and checking them online.

mod checker;
mod dedupe;
mod extract;

pub use checker::Checker;
pub use dedupe::normalize_for_dedupe;
pub use extract::find_urls;
