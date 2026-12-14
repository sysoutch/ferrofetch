//! The Downloads tab: the tree table of the Downloads list with its context menu, the
//! properties panel, and the remove confirmation. An empty list says how to fill it.
//!
//! Every action is a command; the list changes when the engine reports it, so nothing
//! here waits for an answer or disables itself meanwhile. Entries that cannot apply to
//! the selection are disabled, not hidden.

use std::collections::HashSet;
use std::sync::Arc;

use ferrofetch_shared::view::rows::{matches_search, RowRef};
use ferrofetch_shared::view::selection::ListAction;
use ferrofetch_shared::{
    LinkId, LinkInfo, LinkState, ListKind, MoveTarget, PackageId, Priority, RemoveMode, Selection,
};
use leptos::prelude::*;

use crate::backend;
use crate::components::clipboard::copy_text;
use crate::components::context_menu::MenuItem;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmOption, ConfirmRequest};
use crate::components::empty_state::EmptyState;
use crate::components::icon::IconName;
use crate::components::properties::Properties;
use crate::components::tree_table::{priority_label, TableActions, TableState, TreeTable};
use crate::i18n::Key;
use crate::state::{perform, stores};

const LIST: ListKind = ListKind::Downloads;
/// The priority submenu, highest first.
const PRIORITIES: [Priority; 5] = [
    Priority::Highest,
    Priority::Higher,
    Priority::Default,
    Priority::Lower,
    Priority::Lowest,
];

#[component]
pub fn DownloadsView() -> impl IntoView {
    let s = stores();
    let order = s.lists.order(LIST);
    let open_add = Callback::new(move |_| s.prefs.add_links_open.set(true));
    let table = TableState::new(LIST);
    let confirm = RwSignal::new(None::<ConfirmRequest>);

    let actions = TableActions {
        menu: Callback::new(move |_| menu_items(table, confirm)),
        delete: Callback::new(move |_| {
            ask_remove(
                table,
                confirm,
                table.selection_for(ListAction::Remove),
                false,
            )
        }),
        activate: Callback::new(open_folder_of),
    };

    view! {
        <Show
            when=move || order.with(|o| !o.is_empty())
            fallback=move || {
                view! {
                    <EmptyState
                        icon=IconName::Downloads
                        title=Key::DownloadsEmptyTitle
                        hint=Key::DownloadsEmptyHint
                        action=(Key::AddLinks, open_add)
                    />
                }
            }
        >
            <div class="list-view">
                <TreeTable table=table label=Key::DownloadsTableLabel actions=actions/>
                <Properties table=table/>
            </div>
        </Show>
        <ConfirmDialog request=confirm/>
    }
}

/// The selected links, packages standing for all their links, read once.
fn links_in(sel: &Selection) -> Vec<LinkInfo> {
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

/// Every link of the Downloads list for which `pick` is true.
fn links_where(pick: impl Fn(&LinkInfo) -> bool) -> Vec<LinkId> {
    let s = stores();
    let lists = s.lists;
    // Like every action, only what the search shows.
    let needle = s.prefs.search.get_untracked();
    let order = lists.order(LIST).get_untracked();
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
                                    .and_then(|l| {
                                        l.try_with_untracked(|l| {
                                            pick(l) && matches_search(l, p, &needle)
                                        })
                                    })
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

fn is_active(state: &LinkState) -> bool {
    matches!(
        state,
        LinkState::Queued
            | LinkState::Checking
            | LinkState::Downloading
            | LinkState::Waiting { .. }
            | LinkState::NeedsInput { .. }
    )
}

fn package_folder(id: PackageId) -> Option<String> {
    stores().lists.packages.with_untracked(|m| {
        m.get(&id)
            .and_then(|p| p.try_with_untracked(|p| p.save_to.clone()))
    })
}

/// The folder a row's files go to: its package's.
fn folder_of(row: RowRef) -> Option<String> {
    match row {
        RowRef::Package(id) => package_folder(id),
        RowRef::Link(id) => {
            let package = stores().lists.links.with_untracked(|m| {
                m.get(&id)
                    .and_then(|l| l.try_with_untracked(|l| l.package_id))
            })?;
            package_folder(package)
        }
    }
}

fn open_folder_of(row: RowRef) {
    if let Some(path) = folder_of(row) {
        perform(backend::open_folder(path));
    }
}

/// How many packages and links removing `sel` takes away: the selected packages,
/// those left without links, and every link involved.
fn removal_counts(sel: &Selection) -> (usize, usize) {
    let links: HashSet<LinkId> = links_in(sel).iter().map(|l| l.id).collect();
    let lists = stores().lists;
    let emptied = lists.order(LIST).with_untracked(|order| {
        lists.packages.with_untracked(|map| {
            order
                .iter()
                .filter(|id| !sel.packages.contains(id))
                .filter_map(|id| map.get(id))
                .filter(|p| {
                    p.try_with_untracked(|p| {
                        !p.links.is_empty() && p.links.iter().all(|l| links.contains(l))
                    })
                    .unwrap_or(false)
                })
                .count()
        })
    });
    (sel.packages.len() + emptied, links.len())
}

/// Every removal asks first, naming how many packages and links go. The checkbox
/// chooses whether the files go too; it starts ticked only for "Remove with files…",
/// and then the dialog and its button say that files will be deleted.
fn ask_remove(
    table: TableState,
    confirm: RwSignal<Option<ConfirmRequest>>,
    sel: Selection,
    with_files: bool,
) {
    // Exactly what the dialog counts is sent: the links as they are now. A link added
    // to a package while the dialog is open stays, and so does its package (the
    // engine drops a package only when it is left without links).
    let sel = Selection {
        packages: Vec::new(),
        links: links_in(&sel).iter().map(|l| l.id).collect(),
    };
    if sel.links.is_empty() {
        return;
    }
    let (packages, links) = removal_counts(&sel);
    confirm.set(Some(ConfirmRequest {
        title: Key::ConfirmRemoveTitle,
        text: Key::ConfirmRemoveText,
        confirm: Key::ConfirmRemoveListOnly,
        counts: vec![(Key::SummaryPackages, packages), (Key::SummaryLinks, links)],
        option: Some(ConfirmOption {
            label: Key::ConfirmDeleteFiles,
            ticked: with_files,
            text_when_ticked: Key::ConfirmRemoveFilesText,
            confirm_when_ticked: Key::ConfirmRemoveAndDelete,
        }),
        deletes: false,
        on_confirm: Arc::new(move |files: bool| {
            let mode = if files {
                RemoveMode::WithFiles
            } else {
                RemoveMode::ListOnly
            };
            perform(backend::remove(sel.clone(), mode));
            table.focus_cursor();
        }),
    }));
}

/// Reset deletes what was downloaded (the engine removes `.part` files and finished
/// files), so it asks first when any link has data; links with nothing downloaded
/// are reset at once.
fn reset_or_ask(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>, sel: Selection) {
    let links = links_in(&sel);
    // The links counted now are the links reset, whatever arrives meanwhile.
    let sel = Selection {
        packages: Vec::new(),
        links: links.iter().map(|l| l.id).collect(),
    };
    let with_data = links
        .iter()
        .filter(|l| l.state == LinkState::Finished || l.bytes_loaded > 0)
        .count();
    if with_data == 0 {
        perform(backend::reset(sel));
        return;
    }
    confirm.set(Some(ConfirmRequest {
        title: Key::ConfirmResetTitle,
        text: Key::ConfirmResetText,
        confirm: Key::ConfirmReset,
        counts: vec![
            (Key::ConfirmResetLinks, with_data),
            (Key::SummaryLinks, links.len()),
        ],
        option: None,
        deletes: true,
        on_confirm: Arc::new(move |_| {
            perform(backend::reset(sel.clone()));
            table.focus_cursor();
        }),
    }));
}

/// The context menu for what is selected now.
fn menu_items(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>) -> Vec<MenuItem> {
    // What each entry acts on (`ListAction::scope`): under a search, actions on each
    // link's download take only the shown links of a partly shown package; actions on
    // the package as a thing keep it; a new package takes only link rows.
    let sel = table.selection_for(ListAction::Stop);
    let whole = table.selection_for(ListAction::Move);
    let split = table.selection_for(ListAction::SplitToNewPackage);
    let has_packages_or_links = !whole.packages.is_empty() || !whole.links.is_empty();
    let links = links_in(&sel);
    let has_items = !sel.packages.is_empty() || !sel.links.is_empty();
    let single: Option<RowRef> = match (whole.packages.as_slice(), whole.links.as_slice()) {
        ([p], []) => Some(RowRef::Package(*p)),
        ([], [l]) => Some(RowRef::Link(*l)),
        _ => None,
    };
    let single_link = links
        .first()
        .filter(|_| matches!(single, Some(RowRef::Link(_))))
        .cloned();

    let any = |f: fn(&LinkInfo) -> bool| links.iter().any(f);
    let can_start = any(|l| l.state != LinkState::Finished && l.state != LinkState::Downloading);
    let can_stop = any(|l| is_active(&l.state));
    let can_enable = any(|l| !l.enabled);
    let can_disable = any(|l| l.enabled);
    let can_retry = any(|l| {
        matches!(
            l.state,
            LinkState::Failed { .. } | LinkState::Skipped { .. }
        )
    });
    let can_open_file = single_link
        .as_ref()
        .is_some_and(|l| l.state == LinkState::Finished);

    // An entry that sends `command` with the selection.
    macro_rules! with_sel {
        ($command:path) => {{
            let sel = sel.clone();
            move || perform($command(sel.clone()))
        }};
    }
    let mover = |to: MoveTarget| {
        let sel = whole.clone();
        move || perform(backend::move_items(sel.clone(), to.clone()))
    };

    // A priority shows checked when every selected item has it.
    let mut priorities: HashSet<Priority> = HashSet::new();
    {
        let lists = stores().lists;
        lists.packages.with_untracked(|m| {
            for id in &whole.packages {
                if let Some(p) = m.get(id).and_then(|p| p.try_with_untracked(|p| p.priority)) {
                    priorities.insert(p);
                }
            }
        });
        lists.links.with_untracked(|m| {
            for id in &whole.links {
                if let Some(p) = m.get(id).and_then(|l| l.try_with_untracked(|l| l.priority)) {
                    priorities.insert(p);
                }
            }
        });
    }
    let priority_items: Vec<MenuItem> = PRIORITIES
        .into_iter()
        .map(|p| {
            let sel = whole.clone();
            MenuItem::Radio {
                label: priority_label(p),
                checked: priorities.len() == 1 && priorities.contains(&p),
                run: Arc::new(move || perform(backend::set_priority(sel.clone(), p))),
            }
        })
        .collect();

    let finished = links_where(|l| l.state == LinkState::Finished);
    let failed = links_where(|l| matches!(l.state, LinkState::Failed { .. }));
    let disabled = links_where(|l| !l.enabled);
    let remove_links = |ids: Vec<LinkId>| {
        let enabled = !ids.is_empty();
        let sel = Selection {
            packages: Vec::new(),
            links: ids,
        };
        (enabled, move || {
            ask_remove(table, confirm, sel.clone(), false)
        })
    };
    let (any_finished, remove_finished) = remove_links(finished);
    let (any_failed, remove_failed) = remove_links(failed);
    let (any_disabled, remove_disabled) = remove_links(disabled);

    let urls: Vec<String> = links.iter().map(|l| l.url.clone()).collect();
    let loose_links: Vec<LinkId> = split.links.clone();
    let split_ok = !split.links.is_empty();
    let merge_ok = whole.packages.len() >= 2 && whole.links.is_empty();
    let merge_sel = whole.clone();
    let merge_target = first_in_order(&whole.packages);
    let extract_sel = whole.clone();
    let remove_sel = sel.clone();
    let confirm_sel = sel.clone();
    let reset_sel = sel.clone();

    vec![
        MenuItem::action(
            Key::MenuForceStart,
            can_start,
            with_sel!(backend::force_start),
        ),
        MenuItem::action(Key::MenuStop, can_stop, with_sel!(backend::stop_items)),
        MenuItem::action(Key::MenuEnable, can_enable, {
            let sel = sel.clone();
            move || perform(backend::set_enabled(sel.clone(), true))
        }),
        MenuItem::action(Key::MenuDisable, can_disable, {
            let sel = sel.clone();
            move || perform(backend::set_enabled(sel.clone(), false))
        }),
        MenuItem::Submenu {
            label: Key::MenuPriority,
            enabled: has_packages_or_links,
            items: priority_items,
        },
        MenuItem::Separator,
        MenuItem::action(
            Key::MenuMoveTop,
            has_packages_or_links,
            mover(MoveTarget::Top),
        ),
        MenuItem::action(
            Key::MenuMoveUp,
            has_packages_or_links,
            mover(MoveTarget::Up),
        ),
        MenuItem::action(
            Key::MenuMoveDown,
            has_packages_or_links,
            mover(MoveTarget::Down),
        ),
        MenuItem::action(
            Key::MenuMoveBottom,
            has_packages_or_links,
            mover(MoveTarget::Bottom),
        ),
        MenuItem::Separator,
        MenuItem::action(Key::MenuOpenFile, can_open_file, move || {
            if let Some(link) = &single_link {
                perform(backend::open_file(link.id));
            }
        }),
        MenuItem::action(Key::MenuOpenFolder, single.is_some(), move || {
            if let Some(row) = single {
                open_folder_of(row);
            }
        }),
        MenuItem::action(Key::MenuRename, single.is_some(), move || {
            if let Some(row) = single {
                table.rename(row);
            }
        }),
        MenuItem::action(Key::MenuCopyUrl, !urls.is_empty(), move || {
            copy_text(urls.join("\n"))
        }),
        MenuItem::Separator,
        MenuItem::action(Key::MenuReset, !links.is_empty(), move || {
            reset_or_ask(table, confirm, reset_sel.clone())
        }),
        MenuItem::action(Key::MenuRetry, can_retry, with_sel!(backend::retry)),
        MenuItem::action(Key::MenuExtractNow, !whole.packages.is_empty(), move || {
            perform(backend::extract_now(extract_sel.clone()))
        }),
        MenuItem::action(Key::MenuMerge, merge_ok, move || {
            // The packages merge into the first of them, keeping its name; the name
            // field opens right away so it can be changed.
            let Some(target) = merge_target else { return };
            let name = stores()
                .lists
                .packages
                .with_untracked(|m| {
                    m.get(&target)
                        .and_then(|p| p.try_with_untracked(|p| p.name.clone()))
                })
                .unwrap_or_default();
            perform(backend::merge_packages(merge_sel.clone(), name));
            table.rename(RowRef::Package(target));
        }),
        MenuItem::action(Key::MenuSplit, split_ok, move || {
            // An empty name makes the engine use the old package's name.
            perform(backend::split_to_new_package(
                loose_links.clone(),
                String::new(),
            ));
        }),
        MenuItem::Separator,
        MenuItem::action(Key::MenuRemoveListOnly, has_items, move || {
            ask_remove(table, confirm, remove_sel.clone(), false);
        }),
        MenuItem::action(Key::MenuRemoveWithFiles, has_items, move || {
            ask_remove(table, confirm, confirm_sel.clone(), true);
        }),
        MenuItem::action(Key::MenuRemoveFinished, any_finished, remove_finished),
        MenuItem::action(Key::MenuRemoveFailed, any_failed, remove_failed),
        MenuItem::action(Key::MenuRemoveDisabled, any_disabled, remove_disabled),
    ]
}

/// The first of `ids` in the list's order (the engine merges into that one).
fn first_in_order(ids: &[PackageId]) -> Option<PackageId> {
    stores()
        .lists
        .order(LIST)
        .with_untracked(|order| order.iter().find(|id| ids.contains(id)).copied())
}
