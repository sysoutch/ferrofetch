//! The Link Grabber tab: the same tree table as Downloads on the Grabber list, with the
//! quick filters beside it, the buttons that move links to Downloads above it, its own
//! context menu, the properties panel, and the remove and password dialogs. An empty
//! list says how to fill it.
//!
//! The engine decides what moves (`confirm`: only links whose check found them or
//! could not tell, never offline, web page, unsupported or still checking ones); the
//! view shows that rule and, after sending a confirm, says in one notice how many of
//! the links it sent stay behind and why. Like every action, the buttons and entries
//! act only on what the search and the quick filters show; nothing waits on a call.

use std::sync::Arc;

use ferrofetch_shared::view::confirm_outcome::{movable, stayed_behind};
use ferrofetch_shared::view::rows::RowRef;
use ferrofetch_shared::view::selection::ListAction;
use ferrofetch_shared::{
    Availability, LinkId, LinkInfo, LinkState, ListKind, PackageId, PackagePatch, Selection,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

use super::list_actions::{
    ask_remove, links_in, links_where, not_empty, packages_of, CommonEntries, FilesChoice,
};
use crate::backend;
use crate::components::context_menu::MenuItem;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::dialogs::set_password::SetPasswordDialog;
use crate::components::empty_state::EmptyState;
use crate::components::icon::IconName;
use crate::components::properties::Properties;
use crate::components::quick_filters::QuickFilterPanel;
use crate::components::tree_table::{TableActions, TableState, TreeTable};
use crate::i18n::{t, Key};
use crate::state::notices::ToastKind;
use crate::state::{notices, perform, stores};

const LIST: ListKind = ListKind::Grabber;

/// Whether the search or the quick filters hide anything now.
fn something_hidden() -> bool {
    let s = stores();
    !s.prefs.search.with_untracked(|n| n.trim().is_empty())
        || !s.lists.filter_off.with_untracked(|o| o.is_empty())
}

/// What "all" means for the buttons above the list: the whole Grabber (an empty
/// selection, as the engine takes it) when nothing is hidden, else the links shown.
fn all_shown(table: TableState) -> Selection {
    if something_hidden() {
        Selection {
            packages: Vec::new(),
            links: links_where(table, |_| true),
        }
    } else {
        Selection::default()
    }
}

/// The links `sel` stands for, read once: an empty selection is the whole Grabber.
fn links_sent(sel: &Selection) -> Vec<LinkInfo> {
    if not_empty(sel) {
        return links_in(sel);
    }
    let packages = stores().lists.order(LIST).get_untracked();
    links_in(&Selection {
        packages,
        links: Vec::new(),
    })
}

/// Tells the user in one notice how many of the links sent will stay, and why. Said
/// from the links' state at the moment they are sent; nothing when all can move.
fn announce_stayed(sent: &[LinkInfo]) {
    let stayed = stayed_behind(sent);
    if stayed.total() == 0 {
        return;
    }
    let details: Vec<String> = [
        (Key::StayedOffline, stayed.offline),
        (Key::StayedWebPage, stayed.web_page),
        (Key::StayedUnsupported, stayed.unsupported),
        (Key::StayedChecking, stayed.checking),
    ]
    .into_iter()
    .filter(|(_, n)| *n > 0)
    .map(|(key, n)| format!("{}: {n}", t(key)))
    .collect();
    stores()
        .notices
        .push(ToastKind::Warning, Key::NoticeStayedBehind, details, false);
}

/// Sends `confirm` for `sel` (then `start`, for the "and start" actions), after
/// counting what will stay behind.
fn confirm_links(sel: Selection, and_start: bool) {
    announce_stayed(&links_sent(&sel));
    spawn_local(async move {
        let result = match backend::confirm(sel).await {
            Ok(()) if and_start => backend::start().await,
            other => other,
        };
        if let Err(error) = result {
            notices::action_failed(error);
        }
    });
}

/// Every package of the Grabber the table shows, or its shown links, for "Clear list".
fn clear_selection(table: TableState) -> Selection {
    if something_hidden() {
        Selection {
            packages: Vec::new(),
            links: links_where(table, |_| true),
        }
    } else {
        Selection {
            packages: stores().lists.order(LIST).get_untracked(),
            links: Vec::new(),
        }
    }
}

/// Whether any link of `sel` passes `test`, read tracked (a check result changes it).
fn any_link_tracked(sel: &Selection, test: impl Fn(&LinkInfo) -> bool) -> bool {
    let lists = stores().lists;
    let mut ids: Vec<LinkId> = sel.links.clone();
    lists.packages.with(|map| {
        for id in &sel.packages {
            if let Some(links) = map.get(id).and_then(|p| p.try_with(|p| p.links.clone())) {
                ids.extend(links);
            }
        }
    });
    lists.links.with(|map| {
        ids.iter()
            .filter_map(|id| map.get(id))
            .any(|l| l.try_with(&test).unwrap_or(false))
    })
}

#[component]
pub fn GrabberView() -> impl IntoView {
    let s = stores();
    let order = s.lists.order(LIST);
    let open_add = Callback::new(move |_| s.prefs.add_links_open.set(true));
    let table = TableState::new(LIST);
    let confirm = RwSignal::new(None::<ConfirmRequest>);
    let set_password = RwSignal::new(None::<Vec<PackageId>>);

    let actions = TableActions {
        menu: Callback::new(move |_| menu_items(table, confirm, set_password)),
        delete: Callback::new(move |_| {
            ask_remove(
                table,
                confirm,
                table.selection_for(ListAction::Remove),
                FilesChoice::None,
            )
        }),
        // Enter opens or closes a package; a link has nothing to open here.
        activate: Callback::new(move |row| {
            if let RowRef::Package(id) = row {
                table.set_expanded(id, None);
            }
        }),
    };

    view! {
        <Show
            when=move || order.with(|o| !o.is_empty())
            fallback=move || {
                view! {
                    <EmptyState
                        icon=IconName::Grabber
                        title=Key::GrabberEmptyTitle
                        hint=Key::GrabberEmptyHint
                        action=(Key::AddLinks, open_add)
                    />
                }
            }
        >
            <div class="grabber">
                <GrabberBar table=table confirm=confirm/>
                <div class="grabber-body">
                    <QuickFilterPanel/>
                    <div class="list-view">
                        <Show when=move || table.rows.with(Vec::is_empty)>
                            <p class="list-hint" role="status">{move || t(Key::FilterNothingShown)}</p>
                        </Show>
                        <TreeTable table=table label=Key::GrabberTableLabel actions=actions/>
                        <Properties table=table/>
                    </div>
                </div>
            </div>
        </Show>
        <ConfirmDialog request=confirm/>
        <SetPasswordDialog request=set_password on_closed=Callback::new(move |_| table.focus_cursor())/>
    }
}

/// "Add all", "Add selected", "Start all" and "Clear list…" above the list. A button
/// that cannot apply now is disabled.
#[component]
fn GrabberBar(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>) -> impl IntoView {
    let s = stores();
    let lists = s.lists;
    let search = s.prefs.search;
    // What the list shows can move: follows the shown rows and the links' checks.
    let any_shown_movable = Memo::new(move |_| {
        table.rows.track();
        search.track();
        let shows = table.shown_test();
        let order = lists.order(LIST).get();
        lists.links.with(|links| {
            lists.packages.with(|packages| {
                order.iter().filter_map(|id| packages.get(id)).any(|p| {
                    p.try_with(|p| {
                        p.links.iter().any(|id| {
                            links
                                .get(id)
                                .and_then(|l| l.try_with(|l| movable(l) && shows(l, p)))
                                .unwrap_or(false)
                        })
                    })
                    .unwrap_or(false)
                })
            })
        })
    });
    let selected_movable = Memo::new(move |_| {
        table.selection.track();
        table.rows.track();
        any_link_tracked(&table.selection_for(ListAction::Confirm), movable)
    });
    let any_shown = Memo::new(move |_| table.rows.with(|r| !r.is_empty()));

    let bar_button = move |label: Key,
                           hint: Option<Key>,
                           class: &'static str,
                           enabled: Memo<bool>,
                           run: Arc<dyn Fn() + Send + Sync>| {
        view! {
            <button
                type="button"
                class=format!("button {class}")
                disabled=move || !enabled.get()
                title=move || hint.map(t).unwrap_or_default()
                on:click=move |_| run()
            >
                {move || t(label)}
            </button>
        }
    };
    view! {
        <div class="grabber-bar" role="toolbar" aria-label=move || t(Key::GrabberActionsLabel)>
            {bar_button(
                Key::GrabberStartAll,
                Some(Key::GrabberStartAllHint),
                "button-primary",
                any_shown_movable,
                Arc::new(move || confirm_links(all_shown(table), true)),
            )}
            {bar_button(
                Key::GrabberAddAll,
                Some(Key::GrabberAddAllHint),
                "",
                any_shown_movable,
                Arc::new(move || confirm_links(all_shown(table), false)),
            )}
            {bar_button(
                Key::GrabberAddSelected,
                None,
                "",
                selected_movable,
                Arc::new(move || confirm_links(table.selection_for(ListAction::Confirm), false)),
            )}
            <span class="grabber-bar-gap"></span>
            {bar_button(
                Key::GrabberClearList,
                None,
                "button-quiet",
                any_shown,
                Arc::new(move || ask_remove(table, confirm, clear_selection(table), FilesChoice::None)),
            )}
        </div>
    }
}

/// The context menu for what is selected now. Every entry asks for the selection of
/// its own `ListAction`, so `ListAction::scope` (in shared) decides what it acts on.
fn menu_items(
    table: TableState,
    confirm: RwSignal<Option<ConfirmRequest>>,
    set_password: RwSignal<Option<Vec<PackageId>>>,
) -> Vec<MenuItem> {
    use ListAction as A;
    let common = CommonEntries { table, confirm };
    let of = |action: ListAction| table.selection_for(action);

    let to_confirm = of(A::Confirm);
    let can_confirm = common.any_link(A::Confirm, movable);
    let to_start = to_confirm.clone();
    let recheck = of(A::Recheck);
    let can_recheck = !links_in(&recheck).is_empty();
    // A page being scanned is checking; it can be scanned again once that ends.
    let pages = |action: ListAction| -> Vec<LinkId> {
        links_in(&of(action))
            .into_iter()
            .filter(|l| l.availability == Availability::WebPage && l.state != LinkState::Checking)
            .map(|l| l.id)
            .collect()
    };
    let scan = pages(A::ScanPage);
    let anyway = pages(A::DownloadAnyway);
    let folder_packages = packages_of(&of(A::SetSaveFolder));
    let password_packages = packages_of(&of(A::SetPassword));
    let [top, up, down, bottom] = common.moves();

    vec![
        MenuItem::action(Key::MenuAddToDownloads, can_confirm, move || {
            confirm_links(to_confirm.clone(), false)
        }),
        MenuItem::action(Key::MenuAddAndStart, can_confirm, move || {
            confirm_links(to_start.clone(), true)
        }),
        MenuItem::action(Key::MenuCheckAgain, can_recheck, move || {
            perform(backend::recheck(recheck.clone()))
        }),
        MenuItem::action(Key::MenuScanPage, !scan.is_empty(), move || {
            for id in &scan {
                perform(backend::scan_page(*id));
            }
        }),
        MenuItem::action(Key::MenuDownloadAnyway, !anyway.is_empty(), move || {
            for id in &anyway {
                perform(backend::download_anyway(*id));
            }
        }),
        MenuItem::Separator,
        MenuItem::action(
            Key::MenuSetSaveFolder,
            !folder_packages.is_empty(),
            move || choose_folder(folder_packages.clone()),
        ),
        MenuItem::action(
            Key::MenuSetPassword,
            !password_packages.is_empty(),
            move || set_password.set(Some(password_packages.clone())),
        ),
        common.rename(),
        MenuItem::Separator,
        common.enable(),
        common.disable(),
        common.priority(),
        MenuItem::Separator,
        top,
        up,
        down,
        bottom,
        MenuItem::Separator,
        common.merge(),
        common.split(),
        common.copy_url(),
        MenuItem::Separator,
        common.remove_selected(Key::MenuRemoveListOnly, FilesChoice::None),
        common.remove_where(Key::MenuRemoveOffline, FilesChoice::None, |l| {
            l.availability == Availability::Offline
        }),
    ]
}

/// "Set save folder…": the folder picker, then the folder for each package. The picker
/// answers when the user has chosen; nothing waits on it.
fn choose_folder(packages: Vec<PackageId>) {
    spawn_local(async move {
        match backend::pick_folder().await {
            Ok(Some(folder)) => {
                stores().recent_folders.used(&folder);
                for id in packages {
                    perform(backend::update_package(PackagePatch {
                        id,
                        name: None,
                        save_to: Some(folder.clone()),
                        comment: None,
                        archive_password: None,
                        auto_extract: None,
                    }));
                }
            }
            Ok(None) => {}
            Err(error) => notices::action_failed(error),
        }
    });
}
