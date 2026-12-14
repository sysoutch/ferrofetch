//! The Downloads tab: the tree table of the Downloads list with its context menu, the
//! properties panel, and the remove confirmation. An empty list says how to fill it.
//!
//! Every action is a command; the list changes when the engine reports it, so nothing
//! here waits for an answer or disables itself meanwhile. Entries that cannot apply to
//! the selection are disabled, not hidden.

use std::collections::HashSet;
use std::sync::Arc;

use ferrofetch_shared::view::removal::{plan_removal, plan_reset};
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

/// The current links of package `id` (`None` when it is gone), read once.
fn current_links_of(id: PackageId) -> Option<Vec<LinkId>> {
    stores().lists.packages.with_untracked(|m| {
        m.get(&id)
            .and_then(|p| p.try_with_untracked(|p| p.links.clone()))
    })
}

fn package_of_link(id: LinkId) -> Option<PackageId> {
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

/// Every removal asks first, naming how many packages and links go. What it sends is
/// decided when it opens (`removal::plan_removal`): the links there are now, and any
/// selected package without links. The checkbox chooses whether the files go too; it
/// starts ticked only for "Remove with files…", and then the dialog and its button say
/// that files will be deleted.
fn ask_remove(
    table: TableState,
    confirm: RwSignal<Option<ConfirmRequest>>,
    sel: Selection,
    with_files: bool,
) {
    let plan = plan_removal(&sel, &current_links_of, &package_of_link);
    if plan.send.packages.is_empty() && plan.send.links.is_empty() {
        return;
    }
    let send = plan.send;
    confirm.set(Some(ConfirmRequest {
        title: Key::ConfirmRemoveTitle,
        text: Key::ConfirmRemoveText,
        confirm: Key::ConfirmRemoveListOnly,
        counts: vec![
            (Key::SummaryPackages, plan.packages),
            (Key::SummaryLinks, plan.links),
        ],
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
            perform(backend::remove(send.clone(), mode));
            table.focus_cursor();
        }),
    }));
}

/// Reset deletes what was downloaded (the engine removes `.part` files and finished
/// files), so it asks first when any link has data; links with nothing downloaded
/// are reset at once. The links counted now are the links reset
/// (`removal::plan_reset`); an empty package has nothing to reset.
fn reset_or_ask(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>, sel: Selection) {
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

/// The context menu for what is selected now. Every entry asks for the selection of
/// its own `ListAction`, so `ListAction::scope` (in shared) decides what it acts on.
fn menu_items(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>) -> Vec<MenuItem> {
    use ListAction as A;
    let of = |action: ListAction| table.selection_for(action);
    let not_empty = |sel: &Selection| !sel.packages.is_empty() || !sel.links.is_empty();
    // Whether any link `action` would act on passes `test`.
    let any_link =
        |action: ListAction, test: fn(&LinkInfo) -> bool| links_in(&of(action)).iter().any(test);

    let can_start = any_link(A::ForceStart, |l| {
        l.state != LinkState::Finished && l.state != LinkState::Downloading
    });
    let can_stop = any_link(A::Stop, |l| is_active(&l.state));
    let can_enable = any_link(A::Enable, |l| !l.enabled);
    let can_disable = any_link(A::Disable, |l| l.enabled);
    let can_retry = any_link(A::Retry, |l| {
        matches!(
            l.state,
            LinkState::Failed { .. } | LinkState::Skipped { .. }
        )
    });

    // One row, as the entries that need exactly one see it.
    let single = |action: ListAction| -> Option<RowRef> {
        let sel = of(action);
        match (sel.packages.as_slice(), sel.links.as_slice()) {
            ([p], []) => Some(RowRef::Package(*p)),
            ([], [l]) => Some(RowRef::Link(*l)),
            _ => None,
        }
    };
    let open_file = match single(A::OpenFile) {
        Some(RowRef::Link(id)) => links_in(&Selection {
            packages: Vec::new(),
            links: vec![id],
        })
        .first()
        .filter(|l| l.state == LinkState::Finished)
        .map(|l| l.id),
        _ => None,
    };
    let open_folder = single(A::OpenFolder);
    let rename = single(A::Rename);

    // An entry that sends `command` with its action's selection.
    macro_rules! send {
        ($action:expr, $command:path) => {{
            let sel = of($action);
            move || perform($command(sel.clone()))
        }};
    }
    let mover = |to: MoveTarget| {
        let sel = of(A::Move);
        move || perform(backend::move_items(sel.clone(), to.clone()))
    };
    let can_move = not_empty(&of(A::Move));

    // A priority shows checked when every item it would set has it.
    let priority_sel = of(A::Priority);
    let mut priorities: HashSet<Priority> = HashSet::new();
    {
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
    }
    let priority_items: Vec<MenuItem> = PRIORITIES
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

    // Remove finished, failed and disabled act on the whole list (what the search
    // shows of it), not on the selection.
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
    let (any_finished, remove_finished) =
        remove_links(links_where(|l| l.state == LinkState::Finished));
    let (any_failed, remove_failed) =
        remove_links(links_where(|l| matches!(l.state, LinkState::Failed { .. })));
    let (any_disabled, remove_disabled) = remove_links(links_where(|l| !l.enabled));

    let urls: Vec<String> = links_in(&of(A::CopyUrl))
        .iter()
        .map(|l| l.url.clone())
        .collect();
    let split = of(A::SplitToNewPackage);
    let merge = of(A::Merge);
    let merge_ok = merge.packages.len() >= 2 && merge.links.is_empty();
    let merge_target = first_in_order(&merge.packages);
    let extract = of(A::ExtractNow);
    let reset = of(A::Reset);
    let remove = of(A::Remove);
    let can_remove = not_empty(&remove);
    let remove_with_files = remove.clone();

    vec![
        MenuItem::action(
            Key::MenuForceStart,
            can_start,
            send!(A::ForceStart, backend::force_start),
        ),
        MenuItem::action(Key::MenuStop, can_stop, send!(A::Stop, backend::stop_items)),
        MenuItem::action(Key::MenuEnable, can_enable, {
            let sel = of(A::Enable);
            move || perform(backend::set_enabled(sel.clone(), true))
        }),
        MenuItem::action(Key::MenuDisable, can_disable, {
            let sel = of(A::Disable);
            move || perform(backend::set_enabled(sel.clone(), false))
        }),
        MenuItem::Submenu {
            label: Key::MenuPriority,
            enabled: not_empty(&priority_sel),
            items: priority_items,
        },
        MenuItem::Separator,
        MenuItem::action(Key::MenuMoveTop, can_move, mover(MoveTarget::Top)),
        MenuItem::action(Key::MenuMoveUp, can_move, mover(MoveTarget::Up)),
        MenuItem::action(Key::MenuMoveDown, can_move, mover(MoveTarget::Down)),
        MenuItem::action(Key::MenuMoveBottom, can_move, mover(MoveTarget::Bottom)),
        MenuItem::Separator,
        MenuItem::action(Key::MenuOpenFile, open_file.is_some(), move || {
            if let Some(id) = open_file {
                perform(backend::open_file(id));
            }
        }),
        MenuItem::action(Key::MenuOpenFolder, open_folder.is_some(), move || {
            if let Some(row) = open_folder {
                open_folder_of(row);
            }
        }),
        MenuItem::action(Key::MenuRename, rename.is_some(), move || {
            if let Some(row) = rename {
                table.rename(row);
            }
        }),
        MenuItem::action(Key::MenuCopyUrl, !urls.is_empty(), move || {
            copy_text(urls.join("\n"))
        }),
        MenuItem::Separator,
        // Only links can be reset; an empty package has nothing to reset.
        MenuItem::action(Key::MenuReset, !links_in(&reset).is_empty(), move || {
            reset_or_ask(table, confirm, reset.clone())
        }),
        MenuItem::action(Key::MenuRetry, can_retry, send!(A::Retry, backend::retry)),
        MenuItem::action(
            Key::MenuExtractNow,
            !extract.packages.is_empty(),
            move || perform(backend::extract_now(extract.clone())),
        ),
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
            perform(backend::merge_packages(merge.clone(), name));
            table.rename(RowRef::Package(target));
        }),
        MenuItem::action(Key::MenuSplit, !split.links.is_empty(), move || {
            // An empty name makes the engine use the old package's name.
            perform(backend::split_to_new_package(
                split.links.clone(),
                String::new(),
            ));
        }),
        MenuItem::Separator,
        MenuItem::action(Key::MenuRemoveListOnly, can_remove, move || {
            ask_remove(table, confirm, remove.clone(), false);
        }),
        MenuItem::action(Key::MenuRemoveWithFiles, can_remove, move || {
            ask_remove(table, confirm, remove_with_files.clone(), true);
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
