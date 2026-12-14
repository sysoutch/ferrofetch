//! The column headers: a click sorts the list for real (`sort_list`; the engine
//! reorders it and reports the new order), dragging a header moves the column,
//! dragging its edge resizes it, and the column chooser shows and hides columns.
//! Which column was sorted last, and which way, is only a remembered preference.

use ferrofetch_shared::view::sort::Column;
use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use super::{column_label, TableState};
use crate::backend;
use crate::components::context_menu::MenuItem;
use crate::i18n::t;
use crate::state::perform;
use crate::state::ui_prefs::SortPref;

/// A press that moves less than this many pixels is a click, not a drag.
const DRAG_THRESHOLD_PX: f64 = 4.0;

#[component]
pub fn Header(table: TableState) -> impl IntoView {
    view! {
        <div node_ref=table.head class="tt-head" role="row" aria-rowindex="1">
            <For each=move || table.columns.get() key=|c| c.column let:col>
                <HeaderCell column=col.column table=table/>
            </For>
            <div class="tt-head-fill" class:is-drop=move || table.column_drop.get() == Some(None)></div>
        </div>
    }
}

/// A header being pressed: where the press started, and whether it became a drag.
#[derive(Clone, Copy)]
struct Press {
    pointer: i32,
    start_x: f64,
    dragging: bool,
}

/// An edge being dragged: where it started and how wide the column was.
#[derive(Clone, Copy)]
struct Resize {
    pointer: i32,
    start_x: f64,
    start_width: f64,
    min_width: f64,
}

#[component]
fn HeaderCell(column: Column, table: TableState) -> impl IntoView {
    let cell = NodeRef::<html::Div>::new();
    let press = StoredValue::new(None::<Press>);
    let resize = StoredValue::new(None::<Resize>);
    // The click that ends a column drag must not also sort.
    let swallow_click = StoredValue::new(false);

    let sort = move || table.prefs.with(|p| p.sort.filter(|s| s.column == column));
    let aria_sort = move || match sort() {
        Some(SortPref {
            ascending: true, ..
        }) => "ascending",
        Some(SortPref {
            ascending: false, ..
        }) => "descending",
        None => "none",
    };

    let on_click = move |_| {
        if swallow_click.get_value() {
            swallow_click.set_value(false);
            return;
        }
        // Again on the same column turns the direction round.
        let ascending = !matches!(
            sort(),
            Some(SortPref {
                ascending: true,
                ..
            })
        );
        table
            .prefs
            .update(|p| p.sort = Some(SortPref { column, ascending }));
        perform(backend::sort_list(
            table.list,
            column.name().to_string(),
            ascending,
        ));
    };

    let on_pointerdown = move |event: web_sys::PointerEvent| {
        if event.button() != 0 {
            return;
        }
        capture(&event);
        press.set_value(Some(Press {
            pointer: event.pointer_id(),
            start_x: event.client_x() as f64,
            dragging: false,
        }));
    };
    let on_pointermove = move |event: web_sys::PointerEvent| {
        let Some(mut p) = press
            .get_value()
            .filter(|p| p.pointer == event.pointer_id())
        else {
            return;
        };
        let x = event.client_x() as f64;
        if !p.dragging && (x - p.start_x).abs() < DRAG_THRESHOLD_PX {
            return;
        }
        p.dragging = true;
        press.set_value(Some(p));
        let target = drop_target(cell, column, x);
        if table.column_drop.get_untracked() != Some(target) {
            table.column_drop.set(Some(target));
        }
    };
    let on_pointerup = move |event: web_sys::PointerEvent| {
        let Some(p) = press
            .get_value()
            .filter(|p| p.pointer == event.pointer_id())
        else {
            return;
        };
        press.set_value(None);
        if !p.dragging {
            return;
        }
        swallow_next_click(swallow_click);
        if let Some(target) = table.column_drop.get_untracked() {
            if target != Some(column) {
                table
                    .prefs
                    .update(|prefs| prefs.move_column(column, target));
            }
        }
        table.column_drop.set(None);
    };
    let cancel_drag = move || {
        if press.get_value().is_some_and(|p| p.dragging) {
            swallow_next_click(swallow_click);
        }
        press.set_value(None);
        table.column_drop.set(None);
    };

    let on_resize_down = move |event: web_sys::PointerEvent| {
        if event.button() != 0 {
            return;
        }
        // The edge is not a header press: no sort, no column drag.
        event.stop_propagation();
        event.prevent_default();
        capture(&event);
        let start_width = cell
            .get_untracked()
            .map(|c| c.get_bounding_client_rect().width())
            .unwrap_or_default();
        resize.set_value(Some(Resize {
            pointer: event.pointer_id(),
            start_x: event.client_x() as f64,
            start_width,
            min_width: table.column_min_width(),
        }));
    };
    let on_resize_move = move |event: web_sys::PointerEvent| {
        let Some(r) = resize
            .get_value()
            .filter(|r| r.pointer == event.pointer_id())
        else {
            return;
        };
        let width = (r.start_width + event.client_x() as f64 - r.start_x)
            .max(r.min_width)
            .round();
        table.prefs.update(|p| p.set_width(column, width));
    };
    let on_resize_up = move |event: web_sys::PointerEvent| {
        if resize
            .get_value()
            .is_some_and(|r| r.pointer == event.pointer_id())
        {
            resize.set_value(None);
        }
    };
    // A double click on the edge gives the column its default width back.
    let on_resize_reset = move |event: web_sys::MouseEvent| {
        event.stop_propagation();
        table.prefs.update(|p| {
            if let Some(c) = p.columns.iter_mut().find(|c| c.column == column) {
                c.width = None;
            }
        });
    };

    let label = column_label(column);
    view! {
        <div
            node_ref=cell
            class="tt-hcell"
            class:is-drop=move || table.column_drop.get() == Some(Some(column))
            class:is-sorted=move || sort().is_some()
            role="columnheader"
            aria-sort=aria_sort
            data-column=column.name()
        >
            <button
                type="button"
                class="tt-hbutton"
                title=move || t(label)
                on:click=on_click
                on:pointerdown=on_pointerdown
                on:pointermove=on_pointermove
                on:pointerup=on_pointerup
                on:pointercancel=move |_| cancel_drag()
                // One tab stop for the whole header: the first column's button; Left
                // and Right move between headers, Down goes to the rows.
                tabindex=move || {
                    let first = table.columns.with(|c| c.first().map(|c| c.column));
                    if first == Some(column) { "0" } else { "-1" }
                }
                on:keydown=move |event: web_sys::KeyboardEvent| {
                    let key = event.key();
                    match key.as_str() {
                        "Escape" if press.get_value().is_some() => cancel_drag(),
                        "ArrowLeft" | "ArrowRight" => {
                            focus_sibling(cell, key == "ArrowRight");
                        }
                        "ArrowDown" => table.reveal_cursor(),
                        _ => return,
                    }
                    event.prevent_default();
                    // The rows' own keys must not see these.
                    event.stop_propagation();
                }
            >
                <span class="tt-hlabel">{move || t(label)}</span>
                <span class="tt-sort-mark" aria-hidden="true" data-dir=aria_sort></span>
            </button>
            <span
                class="tt-resize"
                aria-hidden="true"
                on:pointerdown=on_resize_down
                on:pointermove=on_resize_move
                on:pointerup=on_resize_up
                on:pointercancel=move |_| resize.set_value(None)
                on:dblclick=on_resize_reset
                on:click=|event: web_sys::MouseEvent| event.stop_propagation()
            ></span>
        </div>
    }
}

/// The click right after a drag's release belongs to the drag. It comes before any
/// timer, so a timer clears the flag in case that click never arrives.
fn swallow_next_click(flag: StoredValue<bool>) {
    flag.set_value(true);
    set_timeout(move || flag.set_value(false), std::time::Duration::ZERO);
}

/// Moves keyboard focus to the header button left or right of `cell`'s.
fn focus_sibling(cell: NodeRef<html::Div>, forward: bool) {
    let Some(element) = cell.get_untracked() else {
        return;
    };
    let mut next = if forward {
        element.next_element_sibling()
    } else {
        element.previous_element_sibling()
    };
    while let Some(candidate) = next {
        if let Ok(Some(button)) = candidate.query_selector(".tt-hbutton") {
            if let Ok(button) = button.dyn_into::<web_sys::HtmlElement>() {
                let _ = button.focus();
            }
            return;
        }
        next = if forward {
            candidate.next_element_sibling()
        } else {
            candidate.previous_element_sibling()
        };
    }
}

/// Keeps the pointer's moves coming to the pressed element even outside it.
fn capture(event: &web_sys::PointerEvent) {
    if let Some(element) = event
        .current_target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    {
        let _ = element.set_pointer_capture(event.pointer_id());
    }
}

/// Where a header dragged to `x` lands: before the first column whose middle is right
/// of `x`, or at the end (`None`).
fn drop_target(cell: NodeRef<html::Div>, moving: Column, x: f64) -> Option<Column> {
    let row = cell.get_untracked()?.parent_element()?;
    let cells = row.query_selector_all(".tt-hcell").ok()?;
    for i in 0..cells.length() {
        let Some(element) = cells
            .item(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
        else {
            continue;
        };
        let rect = element.get_bounding_client_rect();
        if x < rect.left() + rect.width() / 2.0 {
            let column = element
                .get_attribute("data-column")
                .and_then(|name| Column::parse(&name));
            // Before itself means where it is; the caller leaves it there.
            return column.or(Some(moving));
        }
    }
    None
}

/// The column chooser's entries: every column, checked when shown. The name column
/// always stays.
pub fn chooser_items(table: TableState) -> Vec<MenuItem> {
    table.prefs.with_untracked(|p| {
        p.columns
            .iter()
            .map(|c| {
                let column = c.column;
                let hidden = c.hidden;
                MenuItem::Check {
                    label: column_label(column),
                    checked: !hidden,
                    enabled: column != Column::Name,
                    run: std::sync::Arc::new(move || {
                        table.prefs.update(|p| p.set_hidden(column, !hidden));
                    }),
                }
            })
            .collect()
    })
}
