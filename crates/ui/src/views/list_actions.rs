//! What both list views do the same way: reading the links an action acts on, the
//! removal and reset confirmations, and the context-menu entries they share. Each view
//! keeps only its own entries and puts the menu together in its own order.
//!
//! Every entry asks for the selection of its own `ListAction`, so `ListAction::scope`
//! (in shared) decides what it acts on; an entry that acts on "the whole list" takes
//! only what the table shows of it (the search, and the Link Grabber's quick filters).

use std::collections::HashSet;
use std::sync::Arc;

use ferrofetch_shared::view::removal::{plan_removal, plan_reset};
use ferrofetch_shared::view::rows::RowRef;
use ferrofetch_shared::view::selection::ListAction;
use ferrofetch_shared::{
    LinkId, LinkInfo, LinkState, MoveTarget, PackageId, Priority, RemoveMode, Selection,
};
use leptos::prelude::*;

use crate::backend;
use crate::components::clipboard::copy_text;
use crate::components::context_menu::MenuItem;
use crate::components::dialogs::confirm::{ConfirmOption, ConfirmRequest};
use crate::components::tree_table::{priority_label, TableState};
use crate::i18n::Key;
use crate::state::{perform, stores};

/// The priority submenu, highest first.
const PRIORITIES: [Priority; 5] = [
    Priority::Highest,
    Priority::Higher,
    Priority::Default,
    Priority::Lower,
    Priority::Lowest,
];

/// The selected links, packages standing for all their links, read once.
pub fn links_in(sel: &Selection) -> Vec<LinkInfo> {
    let lists = stores().lists;
    let mut ids: Vec<LinkId> = sel.links.clone();
    lists.packages.with_untracked(|map| {
        for id in &sel.packages {
            if let Some(links) = map
                .get(id)
                .and_then(|p| p.try_with_untracked(|p| p.links.clone()))
            {
                ids.extend(links);
            }
        }
    });
    lists.links.with_untracked(|map| {
        ids.iter()
            .filter_map(|id| map.get(id).and_then(|s| s.try_get_untracked()))
            .collect()
    })
}

/// Every link of the table's list for which `pick` is true, among those the table
/// shows (like every action: what a search or a quick filter hides is left alone).
pub fn links_where(table: TableState, pick: impl Fn(&LinkInfo) -> bool) -> Vec<LinkId> {
    let lists = stores().lists;
    let order = lists.order(table.list).get_untracked();
    let shows = table.shown_test();
    lists.links.with_untracked(|links| {
        lists.packages.with_untracked(|map| {
            order
                .iter()
                .filter_map(|id| map.get(id))
                .filter_map(|p| {
                    p.try_with_untracked(|p| {
                        p.links
                            .iter()
                            .copied()
                            .filter(|id| {
                                links
                                    .get(id)
                                    .and_then(|l| l.try_with_untracked(|l| pick(l) && shows(l, p)))
                                    .unwrap_or(false)
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .flatten()
                .collect()
        })
    })
}

/// Whether a link is on its way somewhere (what Stop can stop).
pub fn is_active(state: &LinkState) -> bool {
    matches!(
        state,
        LinkState::Queued
            | LinkState::Checking
            | LinkState::Downloading
            | LinkState::Waiting { .. }
            | LinkState::NeedsInput { .. }
    )
}

/// The current links of package `id` (`None` when it is gone), read once.
pub fn current_links_of(id: PackageId) -> Option<Vec<LinkId>> {
    stores().lists.packages.with_untracked(|m| {
        m.get(&id)
            .and_then(|p| p.try_with_untracked(|p| p.links.clone()))
    })
}

pub fn package_of_link(id: LinkId) -> Option<PackageId> {
    stores().lists.links.with_untracked(|m| {
        m.get(&id)
            .and_then(|l| l.try_with_untracked(|l| l.package_id))
    })
}

fn has_downloaded_data(id: LinkId) -> bool {
    stores().lists.links.with_untracked(|m| {
        m.get(&id)
            .and_then(|l| {
                l.try_with_untracked(|l| l.state == LinkState::Finished || l.bytes_loaded > 0)
            })
            .unwrap_or(false)
    })
}

/// The packages `sel` names: its packages, and the package of each of its links, each
/// once, in the order met. For the actions that change a package as a whole.
pub fn packages_of(sel: &Selection) -> Vec<PackageId> {
    let mut out: Vec<PackageId> = Vec::new();
    for id in sel
        .packages
        .iter()
        .copied()
        .chain(sel.links.iter().filter_map(|l| package_of_link(*l)))
    {
        if !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// Whether a removal may also delete the files, and whether that starts ticked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FilesChoice {
    /// The list has no files to delete (the Link Grabber): no checkbox.
    None,
    Offer {
        ticked: bool,
    },
}

/// Every removal asks first, naming how many packages and links go. What it sends is
/// decided when it opens (`removal::plan_removal`): the links there are now, and any
/// selected package without links. The checkbox (where offered) chooses whether the
/// files go too; it starts ticked only for "Remove with files…", and then the dialog
/// and its button say that files will be deleted.
pub fn ask_remove(
    table: TableState,
    confirm: RwSignal<Option<ConfirmRequest>>,
    sel: Selection,
    files: FilesChoice,
) {
    let plan = plan_removal(&sel, &current_links_of, &package_of_link);
    if plan.send.packages.is_empty() && plan.send.links.is_empty() {
        return;
    }
    let send = plan.send;
    confirm.set(Some(ConfirmRequest {
        title: Key::ConfirmRemoveTitle,
        text: match files {
            FilesChoice::None => Key::ConfirmRemoveGrabberText,
            FilesChoice::Offer { .. } => Key::ConfirmRemoveText,
        },
        confirm: Key::ConfirmRemoveListOnly,
        counts: vec![
            (Key::SummaryPackages, plan.packages),
            (Key::SummaryLinks, plan.links),
        ],
        option: match files {
            FilesChoice::None => None,
            FilesChoice::Offer { ticked } => Some(ConfirmOption {
                label: Key::ConfirmDeleteFiles,
                ticked,
                text_when_ticked: Key::ConfirmRemoveFilesText,
                confirm_when_ticked: Key::ConfirmRemoveAndDelete,
            }),
        },
        deletes: false,
        on_confirm: Arc::new(move |files: bool| {
            let mode = if files {
                RemoveMode::WithFiles
            } else {
                RemoveMode::ListOnly
            };
            perform(backend::remove(send.clone(), mode));
            table.focus_cursor();
        }),
    }));
}

/// Reset deletes what was downloaded (the engine removes `.part` files and finished
/// files), so it asks first when any link has data; links with nothing downloaded
/// are reset at once. The links counted now are the links reset
/// (`removal::plan_reset`); an empty package has nothing to reset.
pub fn reset_or_ask(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>, sel: Selection) {
    let plan = plan_reset(&sel, &current_links_of, &has_downloaded_data);
    if plan.send.links.is_empty() {
        return;
    }
    let send = plan.send;
    if plan.with_data == 0 {
        perform(backend::reset(send));
        return;
    }
    let total = send.links.len();
    confirm.set(Some(ConfirmRequest {
        title: Key::ConfirmResetTitle,
        text: Key::ConfirmResetText,
        confirm: Key::ConfirmReset,
        counts: vec![
            (Key::ConfirmResetLinks, plan.with_data),
            (Key::SummaryLinks, total),
        ],
        option: None,
        deletes: true,
        on_confirm: Arc::new(move |_| {
            perform(backend::reset(send.clone()));
            table.focus_cursor();
        }),
    }));
}

/// The first of `ids` in the list's order (the engine merges into that one).
fn first_in_order(table: TableState, ids: &[PackageId]) -> Option<PackageId> {
    stores()
        .lists
        .order(table.list)
        .with_untracked(|order| order.iter().find(|id| ids.contains(id)).copied())
}

pub fn not_empty(sel: &Selection) -> bool {
    !sel.packages.is_empty() || !sel.links.is_empty()
}

/// The menu entries both lists have, for the selection of the moment.
#[derive(Clone, Copy)]
pub struct CommonEntries {
    pub table: TableState,
    pub confirm: RwSignal<Option<ConfirmRequest>>,
}

impl CommonEntries {
    /// What `action` acts on now.
    pub fn of(&self, action: ListAction) -> Selection {
        self.table.selection_for(action)
    }

    /// Whether any link `action` would act on passes `test`.
    pub fn any_link(&self, action: ListAction, test: impl Fn(&LinkInfo) -> bool) -> bool {
        links_in(&self.of(action)).iter().any(test)
    }

    /// One row, as the entries that need exactly one see it.
    pub fn single(&self, action: ListAction) -> Option<RowRef> {
        let sel = self.of(action);
        match (sel.packages.as_slice(), sel.links.as_slice()) {
            ([p], []) => Some(RowRef::Package(*p)),
            ([], [l]) => Some(RowRef::Link(*l)),
            _ => None,
        }
    }

    pub fn enable(&self) -> MenuItem {
        let sel = self.of(ListAction::Enable);
        MenuItem::action(
            Key::MenuEnable,
            self.any_link(ListAction::Enable, |l| !l.enabled),
            move || perform(backend::set_enabled(sel.clone(), true)),
        )
    }

    pub fn disable(&self) -> MenuItem {
        let sel = self.of(ListAction::Disable);
        MenuItem::action(
            Key::MenuDisable,
            self.any_link(ListAction::Disable, |l| l.enabled),
            move || perform(backend::set_enabled(sel.clone(), false)),
        )
    }

    /// The priority submenu. A priority shows checked when every item it would set
    /// has it.
    pub fn priority(&self) -> MenuItem {
        let priority_sel = self.of(ListAction::Priority);
        let mut priorities: HashSet<Priority> = HashSet::new();
        let lists = stores().lists;
        lists.packages.with_untracked(|m| {
            for id in &priority_sel.packages {
                if let Some(p) = m.get(id).and_then(|p| p.try_with_untracked(|p| p.priority)) {
                    priorities.insert(p);
                }
            }
        });
        lists.links.with_untracked(|m| {
            for id in &priority_sel.links {
                if let Some(p) = m.get(id).and_then(|l| l.try_with_untracked(|l| l.priority)) {
                    priorities.insert(p);
                }
            }
        });
        let items: Vec<MenuItem> = PRIORITIES
            .into_iter()
            .map(|p| {
                let sel = priority_sel.clone();
                MenuItem::Radio {
                    label: priority_label(p),
                    checked: priorities.len() == 1 && priorities.contains(&p),
                    run: Arc::new(move || perform(backend::set_priority(sel.clone(), p))),
                }
            })
            .collect();
        MenuItem::Submenu {
            label: Key::MenuPriority,
            enabled: not_empty(&priority_sel),
            items,
        }
    }

    /// Move to top, up, down, bottom.
    pub fn moves(&self) -> [MenuItem; 4] {
        let sel = self.of(ListAction::Move);
        let can_move = not_empty(&sel);
        let mover = |label: Key, to: MoveTarget| {
            let sel = sel.clone();
            MenuItem::action(label, can_move, move || {
                perform(backend::move_items(sel.clone(), to.clone()))
            })
        };
        [
            mover(Key::MenuMoveTop, MoveTarget::Top),
            mover(Key::MenuMoveUp, MoveTarget::Up),
            mover(Key::MenuMoveDown, MoveTarget::Down),
            mover(Key::MenuMoveBottom, MoveTarget::Bottom),
        ]
    }

    pub fn rename(&self) -> MenuItem {
        let rename = self.single(ListAction::Rename);
        let table = self.table;
        MenuItem::action(Key::MenuRename, rename.is_some(), move || {
            if let Some(row) = rename {
                table.rename(row);
            }
        })
    }

    pub fn copy_url(&self) -> MenuItem {
        let urls: Vec<String> = links_in(&self.of(ListAction::CopyUrl))
            .iter()
            .map(|l| l.url.clone())
            .collect();
        MenuItem::action(Key::MenuCopyUrl, !urls.is_empty(), move || {
            copy_text(urls.join("\n"))
        })
    }

    /// Merge into new package: the packages merge into the first of them, keeping its
    /// name; the name field opens right away so it can be changed.
    pub fn merge(&self) -> MenuItem {
        let merge = self.of(ListAction::Merge);
        let merge_ok = merge.packages.len() >= 2 && merge.links.is_empty();
        let target = first_in_order(self.table, &merge.packages);
        let table = self.table;
        MenuItem::action(Key::MenuMerge, merge_ok, move || {
            let Some(target) = target else { return };
            let name = stores()
                .lists
                .packages
                .with_untracked(|m| {
                    m.get(&target)
                        .and_then(|p| p.try_with_untracked(|p| p.name.clone()))
                })
                .unwrap_or_default();
            perform(backend::merge_packages(merge.clone(), name));
            table.rename(RowRef::Package(target));
        })
    }

    /// Move to new package.
    pub fn split(&self) -> MenuItem {
        let split = self.of(ListAction::SplitToNewPackage);
        MenuItem::action(Key::MenuSplit, !split.links.is_empty(), move || {
            // An empty name makes the engine use the old package's name.
            perform(backend::split_to_new_package(
                split.links.clone(),
                String::new(),
            ));
        })
    }

    /// Removes the selection (the `Remove` action's), through the confirmation.
    pub fn remove_selected(&self, label: Key, files: FilesChoice) -> MenuItem {
        let remove = self.of(ListAction::Remove);
        let (table, confirm) = (self.table, self.confirm);
        MenuItem::action(label, not_empty(&remove), move || {
            ask_remove(table, confirm, remove.clone(), files);
        })
    }

    /// Removes every link of the list `pick` chooses (as the table shows the list, not
    /// the selection), through the confirmation.
    pub fn remove_where(
        &self,
        label: Key,
        files: FilesChoice,
        pick: impl Fn(&LinkInfo) -> bool,
    ) -> MenuItem {
        let ids = links_where(self.table, pick);
        let enabled = !ids.is_empty();
        let sel = Selection {
            packages: Vec::new(),
            links: ids,
        };
        let (table, confirm) = (self.table, self.confirm);
        MenuItem::action(label, enabled, move || {
            ask_remove(table, confirm, sel.clone(), files)
        })
    }
}
