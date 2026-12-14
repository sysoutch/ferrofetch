//! Moving rows by dragging: packages among packages, links within their package or
//! into another one, through `move_items`. Several selected rows move together and
//! keep their order (the engine keeps it). A line shows where they will land; Escape
//! cancels. Pointer events, not HTML drag and drop: the desktop shell takes the
//! window's drag and drop for files dropped onto it.

use std::collections::HashSet;

use ferrofetch_shared::view::rows::RowRef;
use ferrofetch_shared::view::selection::ListAction;
use ferrofetch_shared::{LinkId, MoveTarget, PackageId, Selection};
use leptos::prelude::*;

use super::TableState;
use crate::backend;
use crate::state::{perform, stores};

/// A press that moves less than this many pixels is a click, not a drag.
const DRAG_THRESHOLD_PX: f64 = 5.0;
/// Within this distance of the list's top or bottom edge a drag scrolls the list.
const AUTO_SCROLL_EDGE_PX: f64 = 24.0;
/// How far one pointer move near an edge scrolls.
const AUTO_SCROLL_STEP_PX: i32 = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Packages,
    Links,
}

/// Where the dragged rows would land.
#[derive(Clone, Debug, PartialEq)]
pub struct Drop {
    /// The indicator line sits on top of this row index (the row count: below all).
    pub line: usize,
    /// 1 between packages, 2 between links (indented).
    pub level: u8,
    /// A closed package they would go into, shown highlighted instead of a line.
    pub into: Option<PackageId>,
    target: MoveTarget,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowDrag {
    origin: RowRef,
    kind: Kind,
    /// The rows that move, in display order.
    moving: Vec<RowRef>,
    pointer: i32,
    start: (f64, f64),
    active: bool,
    pub drop: Option<Drop>,
}

impl RowDrag {
    pub fn active(&self) -> bool {
        self.active
    }

    pub fn moving(&self) -> &[RowRef] {
        &self.moving
    }

    pub fn drops_into(&self, package: PackageId) -> bool {
        self.active && self.drop.as_ref().is_some_and(|d| d.into == Some(package))
    }
}

/// A press on a row may become a drag once the pointer moves far enough.
pub fn pointer_down(table: TableState, row: RowRef, event: &web_sys::PointerEvent) {
    if event.button() != 0 || event.shift_key() || event.ctrl_key() || event.meta_key() {
        return;
    }
    let kind = match row {
        RowRef::Package(_) => Kind::Packages,
        RowRef::Link(_) => Kind::Links,
    };
    // A selected row brings the selection the move action takes (`ListAction::Move`,
    // the same as the menu's move entries), limited to rows of its own kind, in display
    // order. A row outside it (not selected, or a link whose package row is selected
    // too) moves alone.
    let chosen = table.selection_for(ListAction::Move);
    let in_move = |r: &RowRef| match r {
        RowRef::Package(id) => chosen.packages.contains(id),
        RowRef::Link(id) => chosen.links.contains(id),
    };
    let moving: Vec<RowRef> = if in_move(&row) {
        table.rows.with_untracked(|rows| {
            rows.iter()
                .copied()
                .filter(|r| same_kind(*r, kind) && in_move(r))
                .collect()
        })
    } else {
        vec![row]
    };
    table.drag.set(Some(RowDrag {
        origin: row,
        kind,
        moving,
        pointer: event.pointer_id(),
        start: (event.client_x() as f64, event.client_y() as f64),
        active: false,
        drop: None,
    }));
}

pub fn pointer_move(table: TableState, event: &web_sys::PointerEvent) {
    let Some(mut drag) = table.drag.get_untracked() else {
        return;
    };
    if drag.pointer != event.pointer_id() {
        return;
    }
    let (x, y) = (event.client_x() as f64, event.client_y() as f64);
    if !drag.active {
        if (x - drag.start.0).hypot(y - drag.start.1) < DRAG_THRESHOLD_PX {
            return;
        }
        drag.active = true;
        // Dragging a row that was not selected selects it, so what moves is visible.
        if drag.moving == [drag.origin] {
            let origin = drag.origin;
            table.selection.update(|s| {
                if !s.is_selected(origin) {
                    table
                        .rows
                        .with_untracked(|rows| s.select_only(rows, origin));
                }
            });
        }
        // The pointer is on its way: text must not get selected underneath.
        clear_text_selection();
    }
    auto_scroll(table, y);
    drag.drop = drop_at(table, &drag, y);
    if table.drag.with_untracked(|d| d.as_ref() != Some(&drag)) {
        table.drag.set(Some(drag));
    }
}

pub fn pointer_up(table: TableState, event: &web_sys::PointerEvent) {
    let Some(drag) = table.drag.get_untracked() else {
        return;
    };
    if drag.pointer != event.pointer_id() {
        return;
    }
    table.drag.set(None);
    if !drag.active {
        return;
    }
    swallow_next_click(table);
    let Some(drop) = drag.drop else { return };
    let sel = match drag.kind {
        Kind::Packages => Selection {
            packages: drag.moving.iter().filter_map(package_of).collect(),
            links: Vec::new(),
        },
        Kind::Links => Selection {
            packages: Vec::new(),
            links: drag.moving.iter().filter_map(link_of).collect(),
        },
    };
    perform(backend::move_items(sel, drop.target));
}

/// Escape, a cancelled pointer, or a dragged row that went away.
pub fn cancel(table: TableState) {
    let was_active = table
        .drag
        .with_untracked(|d| d.as_ref().is_some_and(|d| d.active));
    table.drag.set(None);
    if was_active {
        swallow_next_click(table);
    }
}

/// The click the browser sends right after a drag's release is part of the drag, not a
/// click on a row. It comes before any timer, so the flag is cleared by one: a release
/// over another row sends no click to the row at all, and the next real click counts.
fn swallow_next_click(table: TableState) {
    table.swallow_click.set_value(true);
    set_timeout(
        move || table.swallow_click.set_value(false),
        std::time::Duration::ZERO,
    );
}

fn same_kind(row: RowRef, kind: Kind) -> bool {
    matches!(
        (row, kind),
        (RowRef::Package(_), Kind::Packages) | (RowRef::Link(_), Kind::Links)
    )
}

fn package_of(row: &RowRef) -> Option<PackageId> {
    match row {
        RowRef::Package(id) => Some(*id),
        RowRef::Link(_) => None,
    }
}

fn link_of(row: &RowRef) -> Option<LinkId> {
    match row {
        RowRef::Link(id) => Some(*id),
        RowRef::Package(_) => None,
    }
}

/// Where the rows land with the pointer at viewport height `y`.
fn drop_at(table: TableState, drag: &RowDrag, y: f64) -> Option<Drop> {
    let body = table.body.get_untracked()?;
    let row_h = table.row_h.get_untracked();
    let offset = y - body.get_bounding_client_rect().top();
    table.rows.with_untracked(|rows| {
        if rows.is_empty() || row_h <= 0.0 {
            return None;
        }
        let at = ((offset / row_h).floor().max(0.0) as usize).min(rows.len() - 1);
        let lower = offset - at as f64 * row_h >= row_h / 2.0;
        match drag.kind {
            Kind::Packages => package_drop(rows, &drag.moving, at, lower),
            Kind::Links => link_drop(table, rows, &drag.moving, at, lower),
        }
    })
}

/// Packages land before or after the package under the pointer (after it means after
/// its open links too).
fn package_drop(rows: &[RowRef], moving: &[RowRef], at: usize, lower: bool) -> Option<Drop> {
    let moving: HashSet<RowRef> = moving.iter().copied().collect();
    let home = (0..=at)
        .rev()
        .find(|i| matches!(rows[*i], RowRef::Package(_)))?;
    let line = if at == home && !lower {
        home
    } else {
        (home + 1..rows.len())
            .find(|i| matches!(rows[*i], RowRef::Package(_)))
            .unwrap_or(rows.len())
    };
    // The first package from the line on that stays where it is is the anchor.
    let target = rows[line..]
        .iter()
        .find_map(|r| match r {
            RowRef::Package(id) if !moving.contains(r) => Some(*id),
            _ => None,
        })
        .map_or(MoveTarget::Bottom, MoveTarget::Before);
    Some(Drop {
        line,
        level: 1,
        into: None,
        target,
    })
}

/// Links land between the links of the package under the pointer; on a package row
/// they go into that package (first when it is open, last when it is closed).
fn link_drop(
    table: TableState,
    rows: &[RowRef],
    moving: &[RowRef],
    at: usize,
    lower: bool,
) -> Option<Drop> {
    let moving: HashSet<LinkId> = moving.iter().filter_map(link_of).collect();
    let lists = stores().lists;
    let links_of = |id: PackageId| -> Vec<LinkId> {
        lists
            .packages
            .with_untracked(|m| {
                m.get(&id)
                    .and_then(|p| p.try_with_untracked(|p| p.links.clone()))
            })
            .unwrap_or_default()
    };
    // Counts the links that stay, so the index means what the engine expects.
    let staying_before = |all: &[LinkId], end: usize| {
        all[..end.min(all.len())]
            .iter()
            .filter(|l| !moving.contains(l))
            .count()
    };
    match rows[at] {
        RowRef::Package(package) => {
            let all = links_of(package);
            let open = table.expanded.with_untracked(|e| e.contains(&package));
            if open {
                Some(Drop {
                    line: at + 1,
                    level: 2,
                    into: None,
                    target: MoveTarget::IntoPackage { package, index: 0 },
                })
            } else {
                Some(Drop {
                    line: at + 1,
                    level: 1,
                    into: Some(package),
                    target: MoveTarget::IntoPackage {
                        package,
                        index: staying_before(&all, all.len()),
                    },
                })
            }
        }
        RowRef::Link(link) => {
            let home = (0..at).rev().find_map(|i| package_of(&rows[i]))?;
            let all = links_of(home);
            let place = all.iter().position(|l| *l == link)?;
            let end = if lower { place + 1 } else { place };
            Some(Drop {
                line: if lower { at + 1 } else { at },
                level: 2,
                into: None,
                target: MoveTarget::IntoPackage {
                    package: home,
                    index: staying_before(&all, end),
                },
            })
        }
    }
}

/// Scrolls the list when a drag nears its top or bottom edge.
fn auto_scroll(table: TableState, y: f64) {
    let Some(scroller) = table.scroller.get_untracked() else {
        return;
    };
    let rect = scroller.get_bounding_client_rect();
    let head = table
        .head
        .get_untracked()
        .map(|h| h.offset_height() as f64)
        .unwrap_or_default();
    if y < rect.top() + head + AUTO_SCROLL_EDGE_PX {
        scroller.set_scroll_top(scroller.scroll_top() - AUTO_SCROLL_STEP_PX);
    } else if y > rect.bottom() - AUTO_SCROLL_EDGE_PX {
        scroller.set_scroll_top(scroller.scroll_top() + AUTO_SCROLL_STEP_PX);
    }
}

fn clear_text_selection() {
    if let Some(selection) = web_sys::window().and_then(|w| w.get_selection().ok().flatten()) {
        let _ = selection.remove_all_ranges();
    }
}

/// The line (or nothing, when the rows go into a closed package) where a drag lands.
#[component]
pub fn DropIndicator(table: TableState) -> impl IntoView {
    let drop = Memo::new(move |_| {
        table.drag.with(|d| {
            d.as_ref()
                .filter(|d| d.active)
                .and_then(|d| d.drop.clone())
                .filter(|d| d.into.is_none())
        })
    });
    move || {
        drop.get().map(|d| {
            view! {
                <div
                    class="tt-drop-line"
                    data-level=d.level
                    style=format!("--row-index:{}", d.line)
                    aria-hidden="true"
                ></div>
            }
        })
    }
}
