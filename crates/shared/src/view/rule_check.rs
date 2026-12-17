//! The rule pages' test box: what the engine's own rule code does with a link of a
//! given URL, file name and size. The link is built as the engine lists one (host from
//! the URL in lower case; the URL is also where it came from), then the packagizer's
//! placement or the filters run on it unchanged.

use url::Url;

use crate::packaging::{is_filtered, link_host, matches, place, LocalDate, Overrides, Placement};
use crate::{Availability, FilterRule, LinkId, LinkInfo, LinkState, PackageId, Priority, Settings};

/// What the user typed into the test box.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub url: String,
    pub file_name: String,
    pub size: Option<u64>,
}

/// Why the test box cannot run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleProblem {
    /// The URL is not a full URL (`https://host/path`).
    BadUrl,
    /// No file name was given.
    NoFileName,
}

/// The packagizer's answer for the sample.
#[derive(Clone, Debug, PartialEq)]
pub struct PackagizerOutcome {
    /// Indexes of the enabled rules that match, in rule order.
    pub matched: Vec<usize>,
    /// Where the link would go and with what, as the engine decides it.
    pub placement: Placement,
}

/// The filters' answer for the sample.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterOutcome {
    /// Indexes of the enabled rules that match, in rule order.
    pub matched: Vec<usize>,
    /// The first of them: the link would be dropped (`None`: it is kept).
    pub dropped_by: Option<usize>,
}

/// The sample as the engine would list it, and the URL it came from.
fn sample_link(sample: &Sample) -> Result<(LinkInfo, String), SampleProblem> {
    let url = Url::parse(sample.url.trim()).map_err(|_| SampleProblem::BadUrl)?;
    let name = sample.file_name.trim();
    if name.is_empty() {
        return Err(SampleProblem::NoFileName);
    }
    let link = LinkInfo {
        id: LinkId(0),
        package_id: PackageId(0),
        url: url.to_string(),
        name: name.to_string(),
        host: link_host(&url),
        size: sample.size,
        state: LinkState::Queued,
        availability: Availability::Online,
        enabled: true,
        priority: Priority::Default,
        resumable: None,
        checksum: None,
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: 0,
        finished_at: None,
        comment: String::new(),
        pending_intake: None,
        scan_progress: None,
    };
    let source = link.url.clone();
    Ok((link, source))
}

/// Runs `settings.packagizer` (with the rest of `settings` for the defaults) on the
/// sample, as a link added without choices of its own on `date`.
pub fn check_packagizer(
    settings: &Settings,
    sample: &Sample,
    date: LocalDate,
) -> Result<PackagizerOutcome, SampleProblem> {
    let (link, source) = sample_link(sample)?;
    let matched = matching(
        settings.packagizer.iter().map(|r| (r.enabled, &r.when)),
        &link,
        &source,
    );
    let placement = place(&link, &source, &Overrides::default(), settings, date);
    Ok(PackagizerOutcome { matched, placement })
}

/// Runs the filter rules on the sample.
pub fn check_filters(
    rules: &[FilterRule],
    sample: &Sample,
) -> Result<FilterOutcome, SampleProblem> {
    let (link, source) = sample_link(sample)?;
    let matched = matching(rules.iter().map(|r| (r.enabled, &r.when)), &link, &source);
    // The engine's own verdict; the first matching rule is the one to name.
    let dropped_by = is_filtered(rules, &link, &source)
        .then(|| matched.first().copied())
        .flatten();
    Ok(FilterOutcome {
        matched,
        dropped_by,
    })
}

/// Indexes of the enabled rules whose conditions hold.
fn matching<'a>(
    rules: impl Iterator<Item = (bool, &'a crate::RuleConditions)>,
    link: &LinkInfo,
    source: &str,
) -> Vec<usize> {
    rules
        .enumerate()
        .filter(|(_, (enabled, when))| *enabled && matches(when, link, source))
        .map(|(index, _)| index)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PackagizerRule, RuleActions, RuleConditions, TextMatch};

    const DAY: LocalDate = LocalDate {
        year: 2026,
        month: 12,
        day: 14,
    };

    fn sample(url: &str, name: &str, size: Option<u64>) -> Sample {
        Sample {
            url: url.into(),
            file_name: name.into(),
            size,
        }
    }

    fn rule(name: &str, when: RuleConditions, then: RuleActions) -> PackagizerRule {
        PackagizerRule {
            name: name.into(),
            enabled: true,
            when,
            then,
        }
    }

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.general.download_dir = "D:\\dl".into();
        s.packagizer = vec![
            rule(
                "ISOs by host",
                RuleConditions {
                    extensions: vec!["iso".into()],
                    ..RuleConditions::default()
                },
                RuleActions {
                    save_to: Some("D:\\iso\\<host>\\<date:YYYY-MM-DD>".into()),
                    priority: Some(Priority::Highest),
                    ..RuleActions::default()
                },
            ),
            rule(
                "Example files",
                RuleConditions {
                    host: Some(TextMatch::Contains("example".into())),
                    ..RuleConditions::default()
                },
                RuleActions {
                    save_to: Some("D:\\never used".into()),
                    package_name: Some("From <host>".into()),
                    auto_start: Some(true),
                    ..RuleActions::default()
                },
            ),
            PackagizerRule {
                enabled: false,
                ..rule("Off", RuleConditions::default(), RuleActions::default())
            },
        ];
        s
    }

    #[test]
    fn the_packagizer_answer_is_the_engines_placement() {
        let outcome = check_packagizer(
            &settings(),
            &sample(
                "https://Files.Example.org/x/debian.iso",
                "debian-13.iso",
                None,
            ),
            DAY,
        )
        .unwrap();
        assert_eq!(outcome.matched, [0, 1], "the disabled rule never matches");
        let p = &outcome.placement;
        assert_eq!(
            p.save_to, "D:\\iso\\files.example.org\\2026-12-14",
            "the earlier rule wins"
        );
        assert_eq!(p.package_name, "From files.example.org");
        assert_eq!(p.link_priority, Priority::Highest);
        assert!(p.auto_start);
        assert!(p.enabled);
    }

    #[test]
    fn without_a_matching_rule_the_defaults_apply() {
        let outcome = check_packagizer(
            &settings(),
            &sample("https://other.net/a.zip", "My.File.zip", None),
            DAY,
        )
        .unwrap();
        assert!(outcome.matched.is_empty());
        assert_eq!(outcome.placement.save_to, "D:\\dl");
        assert_eq!(outcome.placement.package_name, "My File");
        assert_eq!(outcome.placement.link_priority, Priority::Default);
    }

    #[test]
    fn filters_name_the_first_rule_that_drops_the_link() {
        let rules = vec![
            FilterRule {
                name: "Small images".into(),
                enabled: true,
                when: RuleConditions {
                    extensions: vec!["gif".into()],
                    max_size: Some(1024),
                    ..RuleConditions::default()
                },
            },
            FilterRule {
                name: "Ads".into(),
                enabled: true,
                when: RuleConditions {
                    host: Some(TextMatch::Wildcard("ads.*".into())),
                    ..RuleConditions::default()
                },
            },
        ];
        let dropped = check_filters(
            &rules,
            &sample("http://ads.example/p.gif", "p.gif", Some(500)),
        )
        .unwrap();
        assert_eq!(dropped.matched, [0, 1]);
        assert_eq!(dropped.dropped_by, Some(0));
        // An unknown size proves no size bound: only the host rule matches.
        let unknown =
            check_filters(&rules, &sample("http://ads.example/p.gif", "p.gif", None)).unwrap();
        assert_eq!(unknown.dropped_by, Some(1));
        let kept = check_filters(
            &rules,
            &sample("http://cdn.example/p.gif", "p.gif", Some(5000)),
        )
        .unwrap();
        assert_eq!(
            kept,
            FilterOutcome {
                matched: vec![],
                dropped_by: None
            }
        );
    }

    #[test]
    fn a_sample_needs_a_full_url_and_a_file_name() {
        let s = settings();
        assert_eq!(
            check_packagizer(&s, &sample("not a url", "a.zip", None), DAY),
            Err(SampleProblem::BadUrl)
        );
        assert_eq!(
            check_filters(&[], &sample("https://x.org/a", "  ", None)),
            Err(SampleProblem::NoFileName)
        );
    }
}
