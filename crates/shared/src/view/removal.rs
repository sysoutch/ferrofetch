//! What a removal or a reset sends, and what its dialog counts, decided once when the
//! dialog opens. A removal sends the links there are at that moment, as links (so a
//! link that arrives while the dialog is open stays, and so does its package), plus
//! every selected package that has no links, as a package (there is nothing else to
//! send for it). The engine drops a package left without links by itself.

use std::collections::HashSet;

use crate::{LinkId, PackageId, Selection};

/// A removal, as the dialog shows it and as it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemovalPlan {
    pub send: Selection,
    /// Packages that go: the empty ones selected, and every package all of whose
    /// links go.
    pub packages: usize,
    pub links: usize,
}

/// A reset, as its question shows it and as it is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetPlan {
    /// Links only; an empty package has nothing to reset.
    pub send: Selection,
    /// Links with something downloaded, which a reset deletes: the question is asked
    /// only when this is not zero.
    pub with_data: usize,
}

/// The links of `sel`: its links, and every link of its packages (from `links_of`,
/// the package's current links in order; `None` for a package that is gone).
fn captured_links(
    sel: &Selection,
    links_of: &dyn Fn(PackageId) -> Option<Vec<LinkId>>,
) -> Vec<LinkId> {
    let mut seen = HashSet::new();
    sel.packages
        .iter()
        .filter_map(|p| links_of(*p))
        .flatten()
        .chain(sel.links.iter().copied())
        .filter(|l| seen.insert(*l))
        .collect()
}

/// The selected packages that exist and have no links now.
fn empty_packages(
    sel: &Selection,
    links_of: &dyn Fn(PackageId) -> Option<Vec<LinkId>>,
) -> Vec<PackageId> {
    sel.packages
        .iter()
        .copied()
        .filter(|p| links_of(*p).is_some_and(|links| links.is_empty()))
        .collect()
}

/// `sel` is the selection already taken for the remove action (narrowed by a search).
/// `links_of(p)` gives a package's current links; `package_of(l)` a link's package.
pub fn plan_removal(
    sel: &Selection,
    links_of: &dyn Fn(PackageId) -> Option<Vec<LinkId>>,
    package_of: &dyn Fn(LinkId) -> Option<PackageId>,
) -> RemovalPlan {
    let links = captured_links(sel, links_of);
    let empty = empty_packages(sel, links_of);
    let going: HashSet<LinkId> = links.iter().copied().collect();
    let mut owners: Vec<PackageId> = Vec::new();
    for link in &links {
        if let Some(p) = package_of(*link) {
            if !owners.contains(&p) {
                owners.push(p);
            }
        }
    }
    let emptied = owners
        .iter()
        .filter(|p| links_of(**p).is_some_and(|ls| ls.iter().all(|l| going.contains(l))))
        .count();
    RemovalPlan {
        packages: empty.len() + emptied,
        links: links.len(),
        send: Selection {
            packages: empty,
            links,
        },
    }
}

/// `has_data(l)`: the link is finished or has bytes loaded.
pub fn plan_reset(
    sel: &Selection,
    links_of: &dyn Fn(PackageId) -> Option<Vec<LinkId>>,
    has_data: &dyn Fn(LinkId) -> bool,
) -> ResetPlan {
    let links = captured_links(sel, links_of);
    ResetPlan {
        with_data: links.iter().filter(|l| has_data(**l)).count(),
        send: Selection {
            packages: Vec::new(),
            links,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::view::rows::RowRef;
    use crate::view::selection::{ListAction, SelectionModel};

    /// Package 1: links 11, 12, 13. Package 2: link 21. Package 3: no links.
    fn model() -> HashMap<PackageId, Vec<LinkId>> {
        [
            (PackageId(1), vec![LinkId(11), LinkId(12), LinkId(13)]),
            (PackageId(2), vec![LinkId(21)]),
            (PackageId(3), vec![]),
        ]
        .into_iter()
        .collect()
    }

    fn plan(sel: Selection) -> RemovalPlan {
        let m = model();
        plan_removal(&sel, &|p| m.get(&p).cloned(), &|l| {
            m.iter().find(|(_, ls)| ls.contains(&l)).map(|(p, _)| *p)
        })
    }

    fn sel(packages: &[u64], links: &[u64]) -> Selection {
        Selection {
            packages: packages.iter().map(|p| PackageId(*p)).collect(),
            links: links.iter().map(|l| LinkId(*l)).collect(),
        }
    }

    #[test]
    fn an_empty_package_is_sent_as_a_package_and_counted() {
        assert_eq!(
            plan(sel(&[3], &[])),
            RemovalPlan {
                send: sel(&[3], &[]),
                packages: 1,
                links: 0,
            }
        );
        // With a package that has links: that one goes as its links.
        assert_eq!(
            plan(sel(&[2, 3], &[])),
            RemovalPlan {
                send: sel(&[3], &[21]),
                packages: 2,
                links: 1,
            }
        );
    }

    #[test]
    fn a_package_whose_links_all_go_is_counted() {
        // Every link of package 1 chosen one by one: the package goes too.
        assert_eq!(
            plan(sel(&[], &[11, 12, 13])),
            RemovalPlan {
                send: sel(&[], &[11, 12, 13]),
                packages: 1,
                links: 3,
            }
        );
        // Some of them: it stays.
        assert_eq!(
            plan(sel(&[], &[11, 13])),
            RemovalPlan {
                send: sel(&[], &[11, 13]),
                packages: 0,
                links: 2,
            }
        );
        // A package and a link of another: both counted, links in order.
        assert_eq!(
            plan(sel(&[1], &[21])),
            RemovalPlan {
                send: sel(&[], &[11, 12, 13, 21]),
                packages: 2,
                links: 4,
            }
        );
        // A package that is gone meanwhile sends and counts nothing.
        assert_eq!(
            plan(sel(&[9], &[])),
            RemovalPlan {
                send: sel(&[], &[]),
                packages: 0,
                links: 0,
            }
        );
    }

    #[test]
    fn under_a_search_a_partly_shown_package_stays_and_an_empty_one_goes() {
        // Rows: package 1 open with 11, 12, 13; package 3 (empty).
        let rows = vec![
            RowRef::Package(PackageId(1)),
            RowRef::Link(LinkId(11)),
            RowRef::Link(LinkId(12)),
            RowRef::Link(LinkId(13)),
            RowRef::Package(PackageId(3)),
        ];
        let mut s = SelectionModel::new();
        s.click(&rows, 0, false, false);
        s.click(&rows, 4, true, false);
        // The search shows 11 only; an empty package has nothing hidden.
        let visible = |p: PackageId| (p == PackageId(1)).then(|| vec![LinkId(11)]);
        let narrowed = s.selection_for(ListAction::Remove, &visible);
        assert_eq!(
            plan(narrowed),
            RemovalPlan {
                send: sel(&[3], &[11]),
                packages: 1,
                links: 1,
            }
        );
    }

    #[test]
    fn reset_takes_links_only_and_asks_for_data() {
        let m = model();
        let links_of = |p: PackageId| m.get(&p).cloned();
        // An empty package alone: nothing to reset, nothing to ask.
        assert_eq!(
            plan_reset(&sel(&[3], &[]), &links_of, &|_| true),
            ResetPlan {
                send: sel(&[], &[]),
                with_data: 0,
            }
        );
        // With a package that has links: its links, and how many have data.
        assert_eq!(
            plan_reset(&sel(&[1, 3], &[21]), &links_of, &|l| l == LinkId(12)),
            ResetPlan {
                send: sel(&[], &[11, 12, 13, 21]),
                with_data: 1,
            }
        );
    }
}
