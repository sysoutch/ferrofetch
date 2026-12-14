//! One row of the tree table: a package or a link, placed by its index, with a cell
//! per shown column. A row reads only its own item's signal (and a package row its
//! links'), so a progress tick updates just the rows of the links it names.

use ferrofetch_shared::view::rows::{package_rollup, Rollup, RollupBuilder, RowRef};
use ferrofetch_shared::{LinkInfo, PackageInfo};
use leptos::html;
use leptos::prelude::*;

use super::cells::Cell;
use super::{drag, row_dom_id, TableActions, TableState};
use crate::state::{debug_counters, stores};

/// Where a row's values come from.
#[derive(Clone, Copy)]
pub enum RowData {
    Package {
        info: RwSignal<PackageInfo>,
        rollup: Memo<Rollup>,
    },
    Link {
        info: RwSignal<LinkInfo>,
    },
}

impl RowData {
    /// The signals of `row`, if it still exists.
    fn lookup(row: RowRef) -> Option<Self> {
        let lists = stores().lists;
        match row {
            RowRef::Package(id) => {
                let info = lists.packages.with_untracked(|m| m.get(&id).copied())?;
                let rollup = Memo::new(move |_| {
                    debug_counters::rollup_ran();
                    // Each link's signal is read tracked, in place (no copies): the
                    // package row follows its links' progress, and only theirs.
                    let mut builder = RollupBuilder::new();
                    lists.links.with(|map| {
                        info.try_with(|p| {
                            for id in &p.links {
                                if let Some(signal) = map.get(id) {
                                    signal.try_with(|link| builder.add(link));
                                }
                            }
                        })
                    });
                    info.try_with_untracked(move |p| builder.finish(p))
                        .unwrap_or_else(|| package_rollup(&placeholder_package(), &[]))
                });
                Some(RowData::Package { info, rollup })
            }
            RowRef::Link(id) => {
                let info = lists.links.with_untracked(|m| m.get(&id).copied())?;
                Some(RowData::Link { info })
            }
        }
    }
}

/// Stands in for a package whose signal is already gone, for the moment before its
/// row is taken down.
fn placeholder_package() -> PackageInfo {
    PackageInfo {
        id: ferrofetch_shared::PackageId(0),
        list: ferrofetch_shared::ListKind::Downloads,
        name: String::new(),
        save_to: String::new(),
        comment: String::new(),
        priority: Default::default(),
        archive_password: None,
        auto_extract: false,
        extract_state: Default::default(),
        links: Vec::new(),
        added_at: 0,
        finish_announced: false,
        extracted: Vec::new(),
    }
}

#[component]
pub fn Row(row: RowRef, table: TableState, actions: TableActions) -> impl IntoView {
    let Some(data) = RowData::lookup(row) else {
        return ().into_any();
    };
    let node = NodeRef::<html::Div>::new();
    let index = Memo::new(move |_| table.position(row));
    let selected = Memo::new(move |_| table.selection.with(|s| s.is_selected(row)));
    let is_cursor = Memo::new(move |_| table.selection.with(|s| s.cursor() == Some(row)));
    let package = match row {
        RowRef::Package(id) => Some(id),
        RowRef::Link(_) => None,
    };
    let expanded = move || package.map(|id| table.is_expanded(id));
    let level = match row {
        RowRef::Package(_) => "1",
        RowRef::Link(_) => "2",
    };
    let disabled = move || match data {
        RowData::Link { info } => info.try_with(|l| !l.enabled).unwrap_or(false),
        RowData::Package { .. } => false,
    };

    // Keyboard focus follows the cursor, once this row is in the page. A row being
    // renamed leaves focus to its name field.
    Effect::new(move |_| {
        if table.focus_request.get() != Some(row) || table.renaming.get() == Some(row) {
            return;
        }
        if let Some(element) = node.get() {
            focus_without_scrolling(&element);
            table.focus_request.set(None);
        }
    });

    // `aria-level` and `aria-rowindex` have no typed attribute in the view macro, so
    // they are set on the element directly.
    Effect::new(move |_| {
        let Some(element) = node.get() else { return };
        let _ = element.set_attribute("aria-level", level);
        // Row 1 is the header.
        match index.get() {
            Some(i) => {
                let _ = element.set_attribute("aria-rowindex", &(i + 2).to_string());
            }
            None => {
                let _ = element.remove_attribute("aria-rowindex");
            }
        }
    });

    let on_click = move |event: web_sys::MouseEvent| {
        if table.swallow_click.get_value() {
            table.swallow_click.set_value(false);
            return;
        }
        // A row on its way out may still get the event; its values may be gone.
        let Some(at) = index.try_get_untracked().flatten() else {
            return;
        };
        let ctrl = event.ctrl_key() || event.meta_key();
        table.selection.update(|s| {
            table
                .rows
                .with_untracked(|rows| s.click(rows, at, ctrl, event.shift_key()))
        });
    };
    let on_dblclick = move |_: web_sys::MouseEvent| {
        if let Some(id) = package {
            table.set_expanded(id, None);
        }
    };
    let on_contextmenu = move |event: web_sys::MouseEvent| {
        event.prevent_default();
        // A right click on a row outside the selection acts on that row alone.
        if !selected.try_get_untracked().unwrap_or(false) {
            table
                .selection
                .update(|s| table.rows.with_untracked(|rows| s.select_only(rows, row)));
        }
        let items = actions.menu.run(());
        table.open_menu(event.client_x() as f64, event.client_y() as f64, items);
    };
    let on_pointerdown = move |event: web_sys::PointerEvent| drag::pointer_down(table, row, &event);

    let class = move || {
        let mut class = String::from(match row {
            RowRef::Package(_) => "tt-row tt-package",
            RowRef::Link(_) => "tt-row tt-link",
        });
        if selected.get() {
            class.push_str(" is-selected");
        }
        if is_cursor.get() {
            class.push_str(" is-cursor");
        }
        if disabled() {
            class.push_str(" is-disabled");
        }
        if table.drag.with(|d| {
            d.as_ref()
                .is_some_and(|d| d.active() && d.moving().contains(&row))
        }) {
            class.push_str(" is-moving");
        }
        if let Some(id) = package {
            if table
                .drag
                .with(|d| d.as_ref().is_some_and(|d| d.drops_into(id)))
            {
                class.push_str(" is-drop-into");
            }
        }
        class
    };
    view! {
        <div
            node_ref=node
            id=row_dom_id(table.list, row)
            class=class
            role="row"
            aria-expanded=move || expanded().map(|e| if e { "true" } else { "false" })
            aria-selected=move || if selected.get() { "true" } else { "false" }
            tabindex=move || if is_cursor.get() { "0" } else { "-1" }
            style=move || format!("--row-index:{}", index.get().unwrap_or_default())
            on:click=on_click
            on:dblclick=on_dblclick
            on:contextmenu=on_contextmenu
            on:pointerdown=on_pointerdown
        >
            <For each=move || table.columns.get() key=|c| c.column let:col>
                <Cell row=row data=data column=col.column table=table/>
            </For>
        </div>
    }
    .into_any()
}

/// Focuses without the browser's own scrolling: the table scrolls itself.
fn focus_without_scrolling(element: &web_sys::HtmlElement) {
    let options = web_sys::FocusOptions::new();
    options.set_prevent_scroll(true);
    let _ = element.focus_with_options(&options);
}
