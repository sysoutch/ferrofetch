//! Packagizer rules: what the user's rules set for a link (folder, package, priority ...).

use crate::{LinkInfo, PackagizerRule, RuleActions};

use super::matching::matches;

/// The actions of every enabled rule that matches, in rule order: an earlier rule's
/// value stands, later rules only fill what is still unset.
pub fn apply_packagizer(rules: &[PackagizerRule], link: &LinkInfo, source: &str) -> RuleActions {
    let mut out = RuleActions::default();
    for rule in rules
        .iter()
        .filter(|r| r.enabled && matches(&r.when, link, source))
    {
        let then = &rule.then;
        fill(&mut out.save_to, &then.save_to);
        fill(&mut out.package_name, &then.package_name);
        fill(&mut out.priority, &then.priority);
        fill(&mut out.auto_extract, &then.auto_extract);
        fill(&mut out.auto_start, &then.auto_start);
        fill(&mut out.enabled, &then.enabled);
    }
    out
}

fn fill<T: Clone>(slot: &mut Option<T>, value: &Option<T>) {
    if slot.is_none() {
        slot.clone_from(value);
    }
}
