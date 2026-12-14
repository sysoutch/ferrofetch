//! Where a checked link goes: its package, folder and settings, from what the user asked
//! for when adding it, the packagizer rules and the defaults, in that order.

use url::Url;

use crate::paths::resolve_save_folder;
use crate::{AddLinksRequest, IntakeChoices, LinkInfo, Priority, Settings};

use super::grouping::package_name_for;
use super::packagizer::apply_packagizer;
use super::placeholders::{expand_placeholders, LocalDate, Placeholders};

/// What the user chose when adding links. Each of these beats a packagizer rule.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Overrides {
    pub package_name: Option<String>,
    pub save_to: Option<String>,
    /// `Priority::Default` means "not chosen": the request has no way to say less.
    pub priority: Priority,
    pub auto_extract: Option<bool>,
    pub archive_password: Option<String>,
    pub auto_start: bool,
}

impl Overrides {
    /// Blank names and folders count as not given.
    pub fn from_request(req: &AddLinksRequest) -> Overrides {
        let given = |s: &Option<String>| {
            s.as_ref()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        Overrides {
            package_name: given(&req.package_name),
            save_to: given(&req.save_to),
            priority: req.priority,
            auto_extract: req.auto_extract,
            archive_password: req.archive_password.clone().filter(|p| !p.is_empty()),
            auto_start: req.auto_start,
        }
    }

    /// The choices kept with a link of paste `paste` until it is placed.
    pub fn choices(&self, paste: u64) -> IntakeChoices {
        IntakeChoices {
            paste,
            save_to: self.save_to.clone(),
            package_name: self.package_name.clone(),
            priority: self.priority,
            auto_extract: self.auto_extract,
            archive_password: self.archive_password.clone(),
            auto_start: self.auto_start,
        }
    }

    /// The choices kept with a link, back as overrides.
    pub fn from_choices(c: &IntakeChoices) -> Overrides {
        Overrides {
            package_name: c.package_name.clone(),
            save_to: c.save_to.clone(),
            priority: c.priority,
            auto_extract: c.auto_extract,
            archive_password: c.archive_password.clone(),
            auto_start: c.auto_start,
        }
    }
}

/// The decision for one link.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    pub package_name: String,
    pub save_to: String,
    /// For the link itself.
    pub link_priority: Priority,
    /// For a package created for it; a package that exists keeps its own.
    pub package_priority: Priority,
    pub auto_extract: bool,
    pub archive_password: Option<String>,
    pub enabled: bool,
    /// Confirm the link's package and start downloading once its links are checked.
    pub auto_start: bool,
}

/// Request beats rule beats default, field by field. `source` is where the link came
/// from (its own URL, or the page it was found on); `date` fills `<date:...>`.
pub fn place(
    link: &LinkInfo,
    source: &str,
    overrides: &Overrides,
    settings: &Settings,
    date: LocalDate,
) -> Placement {
    let actions = apply_packagizer(&settings.packagizer, link, source);
    let automatic = package_name_for(&link.name);
    let ext = extension(&link.name);

    let name_template = overrides
        .package_name
        .clone()
        .or_else(|| actions.package_name.clone());
    let package_name = name_template
        .map(|t| {
            let values = Placeholders {
                host: &link.host,
                package: &automatic,
                ext,
                date,
            };
            expand_placeholders(&t, &values).trim().to_string()
        })
        .filter(|n| !n.is_empty())
        .unwrap_or(automatic);

    let folder_template = overrides
        .save_to
        .clone()
        .or_else(|| actions.save_to.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| settings.general.download_dir.clone());
    let values = Placeholders {
        host: &link.host,
        package: &package_name,
        ext,
        date,
    };
    // Never relative: a typed or rule folder that is not a full path is a folder
    // inside the download folder (`resolve_save_folder`).
    let save_to = resolve_save_folder(
        &expand_placeholders(&folder_template, &values),
        &settings.general.download_dir,
    );

    let chosen = (overrides.priority != Priority::Default).then_some(overrides.priority);
    Placement {
        package_name,
        save_to,
        link_priority: chosen.or(actions.priority).unwrap_or_default(),
        package_priority: overrides.priority,
        auto_extract: overrides
            .auto_extract
            .or(actions.auto_extract)
            .unwrap_or(settings.extraction.enabled),
        archive_password: overrides.archive_password.clone(),
        enabled: actions.enabled.unwrap_or(true),
        auto_start: overrides.auto_start || actions.auto_start == Some(true),
    }
}

/// The host a link is listed under: the URL's host in lower case, empty when it has none.
pub fn link_host(url: &Url) -> String {
    url.host_str().unwrap_or_default().to_ascii_lowercase()
}

/// The last extension without the dot; empty when there is none.
fn extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext,
        _ => "",
    }
}
