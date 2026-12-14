//! What happens to a link between being pasted and being downloaded: which package it
//! belongs to, what the user's packagizer rules set for it, whether a filter rule drops
//! it, and where it is saved. Pure functions only; the engine task applies them, and
//! the settings pages run the same code to test rules against a URL and a file name.

pub mod constants;
mod file_name;
mod filter;
mod grabber;
mod grouping;
mod matching;
mod packagizer;
mod placeholders;

pub use file_name::sanitize_file_name;
pub use filter::is_filtered;
pub use grabber::{link_host, place, Overrides, Placement};
pub use grouping::{numbered_name, package_name_for, same_package, unique_name};
pub use matching::{matches, pattern_compiles};
pub use packagizer::apply_packagizer;
pub use placeholders::{expand_placeholders, LocalDate, Placeholders};
