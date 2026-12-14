//! Links before they are downloads: finding them in pasted text, telling duplicates
//! apart, and checking them online. Finding and de-duplicating live in
//! `ferrofetch_shared::links` (the front end counts links with them too) and are
//! re-exported here unchanged.

mod checker;

pub use checker::Checker;
pub use ferrofetch_shared::links::{
    find_urls, normalize_for_dedupe, strip_url_credentials, url_without_credentials,
};
