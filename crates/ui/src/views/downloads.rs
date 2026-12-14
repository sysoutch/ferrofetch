//! The Downloads tab: the tree table of the Downloads list with its context menu, the
//! properties panel, and the remove confirmation. An empty list says how to fill it.
//!
//! Every action is a command; the list changes when the engine reports it, so nothing
//! here waits for an answer or disables itself meanwhile. Entries that cannot apply to
//! the selection are disabled, not hidden. What both lists share is in `list_actions`.

use ferrofetch_shared::view::rows::RowRef;
use ferrofetch_shared::view::selection::ListAction;
use ferrofetch_shared::{LinkState, ListKind, PackageId, Selection};
use leptos::prelude::*;

use super::list_actions::{
    ask_remove, is_active, links_in, reset_or_ask, CommonEntries, FilesChoice,
};
use crate::backend;
use crate::components::context_menu::MenuItem;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::empty_state::EmptyState;
use crate::components::icon::IconName;
use crate::components::properties::Properties;
use crate::components::tree_table::{TableActions, TableState, TreeTable};
use crate::i18n::Key;
use crate::state::{perform, stores};

const LIST: ListKind = ListKind::Downloads;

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
                FilesChoice::Offer { ticked: false },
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

/// The context menu for what is selected now. Every entry asks for the selection of
/// its own `ListAction`, so `ListAction::scope` (in shared) decides what it acts on.
fn menu_items(table: TableState, confirm: RwSignal<Option<ConfirmRequest>>) -> Vec<MenuItem> {
    use ListAction as A;
    let common = CommonEntries { table, confirm };
    let of = |action: ListAction| table.selection_for(action);

    let can_start = common.any_link(A::ForceStart, |l| {
        l.state != LinkState::Finished && l.state != LinkState::Downloading
    });
    let can_stop = common.any_link(A::Stop, |l| is_active(&l.state));
    let can_retry = common.any_link(A::Retry, |l| {
        matches!(
            l.state,
            LinkState::Failed { .. } | LinkState::Skipped { .. }
        )
    });

    let open_file = match common.single(A::OpenFile) {
        Some(RowRef::Link(id)) => links_in(&Selection {
            packages: Vec::new(),
            links: vec![id],
        })
        .first()
        .filter(|l| l.state == LinkState::Finished)
        .map(|l| l.id),
        _ => None,
    };
    let open_folder = common.single(A::OpenFolder);

    // An entry that sends `command` with its action's selection.
    macro_rules! send {
        ($action:expr, $command:path) => {{
            let sel = of($action);
            move || perform($command(sel.clone()))
        }};
    }
    let extract = of(A::ExtractNow);
    let reset = of(A::Reset);
    let [top, up, down, bottom] = common.moves();
    // Remove finished, failed and disabled act on the whole list (what the search
    // shows of it), not on the selection.
    let files = FilesChoice::Offer { ticked: false };

    vec![
        MenuItem::action(
            Key::MenuForceStart,
            can_start,
            send!(A::ForceStart, backend::force_start),
        ),
        MenuItem::action(Key::MenuStop, can_stop, send!(A::Stop, backend::stop_items)),
        common.enable(),
        common.disable(),
        common.priority(),
        MenuItem::Separator,
        top,
        up,
        down,
        bottom,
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
        common.rename(),
        common.copy_url(),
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
        common.merge(),
        common.split(),
        MenuItem::Separator,
        common.remove_selected(Key::MenuRemoveListOnly, files),
        common.remove_selected(
            Key::MenuRemoveWithFiles,
            FilesChoice::Offer { ticked: true },
        ),
        common.remove_where(Key::MenuRemoveFinished, files, |l| {
            l.state == LinkState::Finished
        }),
        common.remove_where(Key::MenuRemoveFailed, files, |l| {
            matches!(l.state, LinkState::Failed { .. })
        }),
        common.remove_where(Key::MenuRemoveDisabled, files, |l| !l.enabled),
    ]
}
