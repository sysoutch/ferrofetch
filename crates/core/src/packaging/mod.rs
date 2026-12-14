//! What happens to a link between being pasted and being downloaded: which package it
//! belongs to, what the user's packagizer rules set for it, whether a filter rule drops
//! it, and where it is saved. The pure functions live in the shared crate, so the
//! settings pages can test rules with exactly this code; the engine task applies them.

pub use ferrofetch_shared::packaging::{
    apply_packagizer, expand_placeholders, is_filtered, link_host, matches, numbered_name, package_name_for, place,
    same_package, unique_name, LocalDate, Overrides, Placeholders, Placement,
};
