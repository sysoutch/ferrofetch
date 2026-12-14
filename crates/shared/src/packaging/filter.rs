//! Filter rules: links the user never wants to see are dropped from the grabber.

use crate::{FilterRule, LinkInfo};

use super::matching::matches;

/// Whether any enabled rule matches the link.
pub fn is_filtered(rules: &[FilterRule], link: &LinkInfo, source: &str) -> bool {
    rules
        .iter()
        .any(|r| r.enabled && matches(&r.when, link, source))
}
