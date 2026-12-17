//! The Link Grabber tab: the same tree table as Downloads on the Grabber list, with the
//! quick filters beside it, the buttons that move links to Downloads above it, its own
//! context menu, the properties panel, and the remove, password and deep scan dialogs.
//! An empty list says how to fill it.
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
use crate::components::dialogs::scan_deeper::ScanDeeperDialog;
use crate::components::dialogs::set_password::SetPasswordDialog;
use crate::components::empty_state::EmptyState;
use crate::components::icon::IconName;
use crate::components::properties::Properties;
use crate::components::quick_filters::QuickFilterPanel;
use crate::components::tree_table::{TableActions, TableState, TreeTable};
use crate::i18n::{t, Key};
use crate::state::notices::ToastKind;
use crate::state::{debug_counters, notices, perform, stores};

const LIST: ListKind = ListKind::Grabber;
/// Under a search, changes within this time are counted together, once.
const SEARCH_RECOUNT_DELAY: std::time::Duration = std::time::Duration::from_millis(100);

/// The links the table shows (search and quick filters), when they are not the whole
/// Grabber; `None` when nothing is hidden. Read once, for a button press.
fn shown_if_hidden(table: TableState) -> Option<Vec<LinkId>> {
    let shown = links_where(table, |_| true);
    let total = stores().lists.grabber_counts.with_untracked(|c| c.total());
    (shown.len() < total).then_some(shown)
}

/// What "all" means for the buttons above the list: the whole Grabber (an empty
/// selection, as the engine takes it) when nothing is hidden, else the links shown,
/// as the buttons then say ("Add shown (N)").
fn all_shown(table: TableState) -> Selection {
    match shown_if_hidden(table) {
        Some(links) => Selection {
            packages: Vec::new(),
            links,
        },
        None => Selection::default(),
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

/// Every package of the Grabber, or the shown links when something is hidden, for
/// "Clear list…" / "Clear shown…".
fn clear_selection(table: TableState) -> Selection {
    match shown_if_hidden(table) {
        Some(links) => Selection {
            packages: Vec::new(),
            links,
        },
        None => Selection {
            packages: stores().lists.order(LIST).get_untracked(),
            links: Vec::new(),
        },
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
    let scan_deeper = RwSignal::new(None::<Vec<LinkId>>);
    let dialogs = MenuDialogs {
        confirm,
        set_password,
        scan_deeper,
    };

    let actions = TableActions {
        menu: Callback::new(move |_| menu_items(table, dialogs)),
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
        <ScanDeeperDialog request=scan_deeper on_closed=Callback::new(move |_| table.focus_cursor())/>
    }
}

/// The dialogs the context menu opens.
#[derive(Clone, Copy)]
struct MenuDialogs {
    confirm: RwSignal<Option<ConfirmRequest>>,
    set_password: RwSignal<Option<Vec<PackageId>>>,
    scan_deeper: RwSignal<Option<Vec<LinkId>>>,
}

/// How much of the Grabber the table shows, for the buttons above it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Shown {
    total: usize,
    shown: usize,
    /// Shown links a confirm would move.
    movable: usize,
}

impl Shown {
    fn hides_some(self) -> bool {
        self.shown < self.total
    }
}

/// Counts what the search and the filters show, link by link (debug: a recount).
fn count_shown(table: TableState) -> Shown {
    debug_counters::full_recount();
    let lists = stores().lists;
    let shows = table.shown_test();
    let total = lists.grabber_counts.with_untracked(|c| c.total());
    let mut shown = Shown {
        total,
        ..Shown::default()
    };
    let order = lists.order(LIST).get_untracked();
    lists.links.with_untracked(|links| {
        lists.packages.with_untracked(|packages| {
            for p in order.iter().filter_map(|id| packages.get(id)) {
                p.try_with_untracked(|p| {
                    for id in &p.links {
                        links.get(id).and_then(|l| {
                            l.try_with_untracked(|l| {
                                if shows(l, p) {
                                    shown.shown += 1;
                                    shown.movable += usize::from(movable(l));
                                }
                            })
                        });
                    }
                });
            }
        })
    });
    shown
}

/// "Start all", "Add all", "Add selected" and "Clear list…" above the list. While the
/// search or the quick filters hide a Grabber link they act on what is shown and say
/// so ("Start shown (N)", "Add shown (N)", "Clear shown…"). A button that cannot apply
/// now is disabled.
#[component]
fn GrabberBar(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>) -> impl IntoView {
    let s = stores();
    let lists = s.lists;
    let search = s.prefs.search;
    // Without a search, everything comes from the counts kept link by link. With one,
    // the shown links are counted again, at most once per `SEARCH_RECOUNT_DELAY`
    // however many check results arrive meanwhile.
    let searched = RwSignal::new(None::<Shown>);
    let scan_pending = StoredValue::new(false);
    Effect::new(move |_| {
        let searching = search.with(|n| !n.trim().is_empty());
        lists.filter_off.track();
        lists.grabber_counts.track();
        lists.search_revision.track();
        table.rows.track();
        if !searching || scan_pending.get_value() {
            return;
        }
        scan_pending.set_value(true);
        set_timeout(
            move || {
                // The view may have gone meanwhile (`try_set_value` hands the value
                // back when it has).
                if scan_pending.try_set_value(false).is_some() {
                    return;
                }
                let shown = count_shown(table);
                searched.try_set(Some(shown));
            },
            SEARCH_RECOUNT_DELAY,
        );
    });
    let shown = Memo::new(move |_| {
        if search.with(|n| !n.trim().is_empty()) {
            return searched.get().unwrap_or_default();
        }
        let off = lists.filter_off.get();
        lists.grabber_counts.with(|c| {
            let total = c.total();
            Shown {
                total,
                shown: total - c.hidden(&off),
                movable: c.movable_shown(&off),
            }
        })
    });
    let any_shown_movable = Memo::new(move |_| shown.get().movable > 0);
    let selected_movable = Memo::new(move |_| {
        table.selection.track();
        table.rows.track();
        any_link_tracked(&table.selection_for(ListAction::Confirm), movable)
    });
    let any_shown = Memo::new(move |_| table.rows.with(|r| !r.is_empty()));

    // "Add all", or "Add shown (N)" while something is hidden.
    let label = move |all: Key, part: Key, with_count: bool| {
        let s = shown.get();
        if !s.hides_some() {
            t(all).to_string()
        } else if with_count {
            format!("{} ({})", t(part), s.shown)
        } else {
            t(part).to_string()
        }
    };
    let bar_button = move |text: Signal<String>,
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
                {move || text.get()}
            </button>
        }
    };
    view! {
        <div class="grabber-bar" role="toolbar" aria-label=move || t(Key::GrabberActionsLabel)>
            {bar_button(
                Signal::derive(move || label(Key::GrabberStartAll, Key::GrabberStartShown, true)),
                Some(Key::GrabberStartAllHint),
                "button-primary",
                any_shown_movable,
                Arc::new(move || confirm_links(all_shown(table), true)),
            )}
            {bar_button(
                Signal::derive(move || label(Key::GrabberAddAll, Key::GrabberAddShown, true)),
                Some(Key::GrabberAddAllHint),
                "",
                any_shown_movable,
                Arc::new(move || confirm_links(all_shown(table), false)),
            )}
            {bar_button(
                Signal::derive(move || t(Key::GrabberAddSelected).to_string()),
                None,
                "",
                selected_movable,
                Arc::new(move || confirm_links(table.selection_for(ListAction::Confirm), false)),
            )}
            <span class="grabber-bar-gap"></span>
            {bar_button(
                Signal::derive(move || label(Key::GrabberClearList, Key::GrabberClearShown, false)),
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
fn menu_items(table: TableState, dialogs: MenuDialogs) -> Vec<MenuItem> {
    use ListAction as A;
    let MenuDialogs {
        confirm,
        set_password,
        scan_deeper,
    } = dialogs;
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
    let deep = scan.clone();
    // Deep scans under way among the selected links: only then can one be stopped.
    let scanning: Vec<LinkId> = links_in(&of(A::ScanPage))
        .into_iter()
        .filter(|l| l.scan_progress.is_some())
        .map(|l| l.id)
        .collect();
    let anyway = pages(A::DownloadAnyway);
    let folder_packages = packages_of(&of(A::SetSaveFolder));
    let password_packages = packages_of(&of(A::SetPassword));
    let [top, up, down, bottom] = common.moves();

    let mut items = vec![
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
        MenuItem::action(Key::MenuScanDeeper, !deep.is_empty(), move || {
            scan_deeper.set(Some(deep.clone()))
        }),
    ];
    if !scanning.is_empty() {
        items.push(MenuItem::action(Key::MenuStopScanning, true, move || {
            for id in &scanning {
                perform(backend::cancel_scan(*id));
            }
        }));
    }
    items.extend([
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
    ]);
    items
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
