//! The table's keyboard, following the treegrid pattern: Up and Down move (with Shift
//! they extend the selection), Home, End, Page Up and Page Down jump, Right opens a
//! package or steps into it, Left closes it or steps out to the package, `*` opens
//! every package, Ctrl+A selects all, Ctrl+Space toggles the row, Delete removes,
//! Enter opens the folder, F2 renames, and the context-menu key or Shift+F10 opens
//! the menu. Keys typed into a text field are the field's.

use ferrofetch_shared::view::rows::RowRef;
use leptos::prelude::*;

use super::{is_text_field, row_dom_id, TableActions, TableState};

pub fn on_keydown(table: TableState, actions: TableActions, event: &web_sys::KeyboardEvent) {
    // Only keys pressed on a row: the header's buttons and a rename field have their own.
    if is_text_field(event.target()) || event.alt_key() || !on_a_row(event) {
        return;
    }
    let ctrl = event.ctrl_key() || event.meta_key();
    let shift = event.shift_key();
    let rows = table.rows;
    let len = rows.with_untracked(Vec::len);
    let cursor = table.cursor_now();
    let at = table
        .selection
        .with_untracked(|s| rows.with_untracked(|r| s.cursor_index(r)));
    let page = page_rows(table);

    let mut moved = true;
    match event.key().as_str() {
        "ArrowDown" => step(table, 1, shift),
        "ArrowUp" => step(table, -1, shift),
        "PageDown" => step(table, page as isize, shift),
        "PageUp" => step(table, -(page as isize), shift),
        "Home" => jump(table, 0, shift),
        "End" => jump(table, len.saturating_sub(1), shift),
        "ArrowRight" => match cursor {
            Some(RowRef::Package(id)) if !table.is_expanded_now(id) => {
                table.set_expanded(id, Some(true));
                moved = false;
            }
            // Open already: step onto its first link.
            Some(RowRef::Package(_)) => {
                let child = at.and_then(|i| rows.with_untracked(|r| r.get(i + 1).copied()));
                if matches!(child, Some(RowRef::Link(_))) {
                    step(table, 1, false);
                } else {
                    moved = false;
                }
            }
            _ => moved = false,
        },
        "ArrowLeft" => match cursor {
            Some(RowRef::Package(id)) => {
                table.set_expanded(id, Some(false));
                moved = false;
            }
            // On a link: out to its package.
            Some(RowRef::Link(_)) => {
                let parent = at.and_then(|i| {
                    rows.with_untracked(|r| {
                        (0..i).rev().find(|j| matches!(r[*j], RowRef::Package(_)))
                    })
                });
                match parent {
                    Some(parent) => jump(table, parent, false),
                    None => moved = false,
                }
            }
            None => moved = false,
        },
        "*" => {
            table.expand_all();
            moved = false;
        }
        "a" | "A" if ctrl => {
            table
                .selection
                .update(|s| rows.with_untracked(|r| s.select_all(r)));
            moved = false;
        }
        " " if ctrl => {
            table
                .selection
                .update(|s| rows.with_untracked(|r| s.toggle_cursor(r)));
            moved = false;
        }
        // Space alone selects the cursor's row when nothing else is.
        " " => {
            if let (Some(i), true) = (at, table.selection.with_untracked(|s| s.is_empty())) {
                jump(table, i, false);
            } else {
                moved = false;
            }
        }
        "Delete" => {
            if !table.selection.with_untracked(|s| s.is_empty()) {
                actions.delete.run(());
            }
            moved = false;
        }
        "Enter" => {
            if let Some(row) = cursor {
                actions.activate.run(row);
            }
            moved = false;
        }
        "F2" => {
            if let Some(row) = cursor {
                table.rename(row);
            }
            moved = false;
        }
        "ContextMenu" => {
            open_menu_at_cursor(table, actions);
            moved = false;
        }
        "F10" if shift => {
            open_menu_at_cursor(table, actions);
            moved = false;
        }
        _ => return,
    }
    event.prevent_default();
    if moved {
        table.reveal_cursor();
    }
}

fn on_a_row(event: &web_sys::KeyboardEvent) -> bool {
    use wasm_bindgen::JsCast;
    event
        .target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|e| e.closest(".tt-row").ok().flatten())
        .is_some()
}

fn step(table: TableState, delta: isize, shift: bool) {
    let rows = table.rows;
    table
        .selection
        .update(|s| rows.with_untracked(|r| s.move_cursor(r, delta, shift)));
}

fn jump(table: TableState, index: usize, shift: bool) {
    let rows = table.rows;
    table
        .selection
        .update(|s| rows.with_untracked(|r| s.move_cursor_to(r, index, shift)));
}

/// How many rows Page Up and Page Down move: one screen less one row of overlap.
fn page_rows(table: TableState) -> usize {
    let row_h = table.row_h.get_untracked().max(1.0);
    ((table.viewport_h.get_untracked() / row_h).floor() as usize)
        .saturating_sub(1)
        .max(1)
}

/// The menu from the keyboard opens under the cursor's row.
fn open_menu_at_cursor(table: TableState, actions: TableActions) {
    let rows = table.rows;
    // The menu acts on the selection; with none, on the cursor's row.
    if table.selection.with_untracked(|s| s.is_empty()) {
        if let Some(i) = table
            .selection
            .with_untracked(|s| rows.with_untracked(|r| s.cursor_index(r)))
        {
            jump(table, i, false);
        }
    }
    let anchor = table.cursor_now().and_then(|row| {
        web_sys::window()?
            .document()?
            .get_element_by_id(&row_dom_id(table.list, row))
    });
    let rect = anchor
        .or_else(|| table.scroller.get_untracked().map(Into::into))
        .map(|e| e.get_bounding_client_rect());
    let (x, y) = rect.map_or((0.0, 0.0), |r| (r.left() + r.height(), r.bottom()));
    let items = actions.menu.run(());
    table.open_menu(x, y, items);
}
