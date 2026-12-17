//! Links before they are downloads: finding them in pasted text, telling duplicates
//! apart, checking them online, and taking a typed login out of a link before it is
//! requested. Finding, de-duplicating and video part markers live in
//! `ferrofetch_shared::links` (the front end counts links with them too) and are
//! re-exported here unchanged.

mod checker;
mod typed_login;

pub use checker::Checker;
pub use typed_login::{request_login, split_login, Login};
pub use ferrofetch_shared::links::{
    find_urls, has_media_part, media_part, normalize_for_dedupe, strip_url_credentials,
    url_without_credentials, MediaPart,
};
