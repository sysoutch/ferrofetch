//! The link grabber end to end: pasted links are checked, filtered, packaged and wait in
//! the Grabber list until confirmed; plus the pure packaging rules behind it. Every wait
//! is on events or observable state.

use ferrofetch_core::packaging::{
    apply_packagizer, expand_placeholders, is_filtered, matches, package_name_for, LocalDate,
    Placeholders,
};
use ferrofetch_shared::{
    Availability, FilterRule, LinkId, LinkInfo, LinkState, PackageId, PackagizerRule, Priority,
    RuleActions, RuleConditions, TextMatch,
};

// ---------------------------------------------------------------- pure rules

fn info(name: &str, host: &str, size: Option<u64>) -> LinkInfo {
    LinkInfo {
        id: LinkId(1),
        package_id: PackageId(1),
        url: format!("https://{host}/{name}"),
        name: name.into(),
        host: host.into(),
        size,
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
    }
}

fn when(f: impl FnOnce(&mut RuleConditions)) -> RuleConditions {
    let mut c = RuleConditions::default();
    f(&mut c);
    c
}

#[test]
fn groups_multipart_archives() {
    for n in ["movie.part1.rar", "movie.part02.rar", "movie.r00", "movie.7z.001", "movie.zip"] {
        assert_eq!(package_name_for(n), "movie", "{n}");
    }
    // The case is the file's own; grouping compares names without it, so the package
    // keeps the case of its first link.
    assert_eq!(package_name_for("Movie.rar"), "Movie");
}

#[test]
fn plain_files_keep_their_stem() {
    assert_eq!(package_name_for("debian-13.iso"), "debian-13");
    assert_eq!(package_name_for("my_holiday.photos.zip"), "my holiday photos");
}

#[test]
fn rule_sets_folder_by_extension() {
    let rules = vec![
        PackagizerRule {
            name: "disabled".into(),
            enabled: false,
            when: RuleConditions::default(),
            then: RuleActions { save_to: Some("D:/never".into()), ..RuleActions::default() },
        },
        PackagizerRule {
            name: "isos".into(),
            enabled: true,
            when: when(|c| c.extensions = vec!["iso".into()]),
            then: RuleActions { save_to: Some("D:/iso/<host>".into()), ..RuleActions::default() },
        },
        PackagizerRule {
            name: "everything".into(),
            enabled: true,
            when: RuleConditions::default(),
            then: RuleActions {
                save_to: Some("D:/other".into()),
                priority: Some(Priority::Higher),
                ..RuleActions::default()
            },
        },
    ];
    let iso = info("debian-13.ISO", "example.org", Some(1));
    let actions = apply_packagizer(&rules, &iso, &iso.url);
    // The first matching enabled rule's folder stands; the later rule fills the priority.
    assert_eq!(actions.save_to.as_deref(), Some("D:/iso/<host>"));
    assert_eq!(actions.priority, Some(Priority::Higher));
    let values = Placeholders {
        host: &iso.host,
        package: "debian-13",
        ext: "ISO",
        date: LocalDate { year: 2026, month: 12, day: 14 },
    };
    assert_eq!(expand_placeholders(actions.save_to.as_deref().unwrap(), &values), "D:/iso/example.org");
    let zip = info("a.zip", "example.org", Some(1));
    assert_eq!(apply_packagizer(&rules, &zip, &zip.url).save_to.as_deref(), Some("D:/other"));
}

#[test]
fn filter_drops_by_size_and_host() {
    let rules = vec![FilterRule {
        name: "small from ads".into(),
        enabled: true,
        when: when(|c| {
            c.host = Some(TextMatch::Contains("ADS.".into()));
            c.max_size = Some(1_000);
        }),
    }];
    assert!(is_filtered(&rules, &info("x.gif", "cdn.ads.example", Some(500)), ""));
    assert!(!is_filtered(&rules, &info("x.gif", "cdn.ads.example", Some(5_000)), ""), "too large");
    assert!(!is_filtered(&rules, &info("x.gif", "cdn.example", Some(500)), ""), "other host");
    assert!(!is_filtered(&rules, &info("x.gif", "cdn.ads.example", None), ""), "an unknown size proves nothing");
    let off = vec![FilterRule { enabled: false, ..rules[0].clone() }];
    assert!(!is_filtered(&off, &info("x.gif", "cdn.ads.example", Some(500)), ""), "disabled rule");
    let min = when(|c| c.min_size = Some(10));
    assert!(matches(&min, &info("a", "h", Some(10)), ""));
    assert!(!matches(&min, &info("a", "h", Some(9)), ""));
    assert!(!matches(&min, &info("a", "h", None), ""));
}

#[test]
fn bad_regex_never_matches() {
    let link = info("anything.zip", "example.org", Some(1));
    for pattern in ["(unclosed", "[z-a]", r"\w{1000}{1000}"] {
        let c = when(|c| c.file_name = Some(TextMatch::Regex(pattern.into())));
        assert!(!matches(&c, &link, ""), "{pattern}");
    }
    // A good one is used as written: case-sensitive unless the pattern says otherwise.
    let c = when(|c| c.file_name = Some(TextMatch::Regex(r"^any\w+\.zip$".into())));
    assert!(matches(&c, &link, ""));
    let c = when(|c| c.file_name = Some(TextMatch::Regex(r"^ANY".into())));
    assert!(!matches(&c, &link, ""));
    let c = when(|c| c.file_name = Some(TextMatch::Regex(r"(?i)^ANY".into())));
    assert!(matches(&c, &link, ""));
}

#[test]
fn wildcard_matches_star_and_question() {
    let link = info("Movie.Part1.RAR", "files.example.org", Some(1));
    let name = |p: &str| when(|c| c.file_name = Some(TextMatch::Wildcard(p.into())));
    assert!(matches(&name("movie.part?.rar"), &link, ""), "case-insensitive, ? is one character");
    assert!(matches(&name("*.rar"), &link, ""));
    assert!(!matches(&name("movie"), &link, ""), "the whole name must match");
    assert!(!matches(&name("movie.part??.rar"), &link, ""));
    let source = when(|c| c.source_url = Some(TextMatch::Wildcard("https://*.example.org/*".into())));
    assert!(matches(&source, &link, "https://forum.example.org/thread/1"));
    assert!(!matches(&source, &link, "https://example.com/x"));
}
