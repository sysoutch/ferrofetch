//! The tree table both lists use: packages that open to their links, sortable and
//! rearrangeable columns, selection, keyboard, drag and drop. It is virtualised: only
//! the rows in view (plus `OVERSCAN_ROWS` above and below) exist in the page, placed
//! by their index, so ten thousand links scroll like ten. A progress tick reaches only
//! the cells of the links it names (each row reads its own link's signal).
//!
//! The list itself is the engine's: sorting, moving and editing are commands, and the
//! table shows whatever the events report. Nothing here waits on a command's answer.
//!
//! Files: `header.rs` (sorting, resizing, reordering, the column chooser), `row.rs`
//! (one row), `cells.rs` (what each column shows), `drag.rs` (moving rows),
//! `keys.rs` (the keyboard).

mod cells;
mod drag;
mod header;
mod keys;
mod row;

pub use cells::{availability_look, column_label, priority_label};

use std::collections::{HashMap, HashSet};

use ferrofetch_shared::view::filters::{passes, shown_links_filtered, FilterOff};
use ferrofetch_shared::view::rows::{flatten, link_matches, matches_search, RowRef};
use ferrofetch_shared::view::selection::{ListAction, SelectionModel};
use ferrofetch_shared::view::sort::Column;
use ferrofetch_shared::view::window::visible_window;
use ferrofetch_shared::{LinkId, LinkInfo, ListKind, PackageId, PackageInfo, Selection};
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::components::context_menu::{ContextMenu, MenuItem, MenuRequest};
use crate::components::icon::{Icon, IconName};
use crate::i18n::{t, Key};
use crate::state::ui_prefs::{ColumnPref, TablePrefs};
use crate::state::{debug_counters, stores};

use header::Header;
use row::Row;

/// Rows built above and below the visible ones, so a fast scroll does not show gaps.
pub const OVERSCAN_ROWS: usize = 8;
/// The density tokens' row height, read from the table's computed style: one source of
/// truth for the CSS layout and the window maths.
const ROW_HEIGHT_VAR: &str = "--row-height";
/// The smallest width a column can be dragged to (a token too).
const COLUMN_MIN_VAR: &str = "--col-min-width";
/// Used until the styles have been read; any positive value keeps the maths sane.
const FALLBACK_ROW_HEIGHT: f64 = 28.0;

/// Everything one table needs, as signals; `Copy`, so handlers can hold it. The view
/// that owns the table creates it, so its menu and properties panel can read the
/// selection too.
#[derive(Clone, Copy)]
pub struct TableState {
    pub list: ListKind,
    /// The rows as shown: each package, then its links when it is open; search applied.
    pub rows: Memo<Vec<RowRef>>,
    positions: Memo<HashMap<RowRef, usize>>,
    pub selection: RwSignal<SelectionModel>,
    /// The row whose name is being edited (F2).
    pub renaming: RwSignal<Option<RowRef>>,
    pub prefs: RwSignal<TablePrefs>,
    /// The columns shown, in order.
    pub columns: Memo<Vec<ColumnPref>>,
    expanded: Memo<HashSet<PackageId>>,
    /// A row that should take keyboard focus once it is in the page.
    focus_request: RwSignal<Option<RowRef>>,
    pub menu: RwSignal<Option<MenuRequest>>,
    row_h: RwSignal<f64>,
    scroll_top: RwSignal<f64>,
    viewport_h: RwSignal<f64>,
    drag: RwSignal<Option<drag::RowDrag>>,
    /// Where a dragged column header would land: before that column, or at the end.
    column_drop: RwSignal<Option<Option<Column>>>,
    /// The click that ends a drag is not a click on the row.
    swallow_click: StoredValue<bool>,
    /// Whether focus is in the table, so a row taken away can hand focus on.
    has_focus: StoredValue<bool>,
    scroller: NodeRef<html::Div>,
    body: NodeRef<html::Div>,
    head: NodeRef<html::Div>,
}

impl TableState {
    /// Call under the owning view: the memos live as long as it does.
    pub fn new(list: ListKind) -> Self {
        let s = stores();
        let lists = s.lists;
        let search = s.prefs.search;
        let prefs = s.ui.table(list);
        let expanded = Memo::new(move |_| prefs.with(|p| p.expanded.clone()));
        let columns = Memo::new(move |_| prefs.with(TablePrefs::visible));

        // Only the Link Grabber has quick filters.
        let filters = (list == ListKind::Grabber).then_some(lists.filter_off);
        let rows = Memo::new(move |_| {
            debug_counters::rows_list_recomputed();
            let order = lists.order(list).get();
            // Package signals are read tracked: they change with their links, never
            // with progress.
            let pkgs: HashMap<PackageId, PackageInfo> = lists.packages.with(|map| {
                order
                    .iter()
                    .filter_map(|id| Some((*id, map.get(id)?.try_get()?)))
                    .collect()
            });
            let needle = search.get();
            let expanded = expanded.get();
            let off = filters.map(|f| f.get()).unwrap_or_default();
            let searching = !needle.trim().is_empty();
            let filtering = !off.is_empty();
            if !searching && !filtering {
                return flatten(&order, &pkgs, &expanded, &|_| true);
            }
            // While searching or filtering, the links are followed through the search
            // and filter revisions (and the map, for links added or removed), never
            // themselves: a progress tick, or a check result that changes nothing
            // here, does not re-run this.
            if searching {
                lists.search_revision.track();
            }
            if filtering {
                lists.filter_revision.track();
            }
            lists.links.with(|links| {
                let visible = |id: LinkId| {
                    links
                        .get(&id)
                        .and_then(|signal| {
                            signal.try_with_untracked(|link| {
                                let searched = !searching
                                    || pkgs
                                        .get(&link.package_id)
                                        .is_some_and(|p| matches_search(link, p, &needle));
                                searched && passes(link, &off)
                            })
                        })
                        .unwrap_or(false)
                };
                flatten(&order, &pkgs, &expanded, &visible)
            })
        });
        let positions = Memo::new(move |_| {
            rows.with(|rows| rows.iter().enumerate().map(|(i, r)| (*r, i)).collect())
        });

        Self {
            list,
            rows,
            positions,
            selection: RwSignal::new(SelectionModel::new()),
            renaming: RwSignal::new(None),
            prefs,
            columns,
            expanded,
            focus_request: RwSignal::new(None),
            menu: RwSignal::new(None),
            row_h: RwSignal::new(FALLBACK_ROW_HEIGHT),
            scroll_top: RwSignal::new(0.0),
            viewport_h: RwSignal::new(0.0),
            drag: RwSignal::new(None),
            column_drop: RwSignal::new(None),
            swallow_click: StoredValue::new(false),
            has_focus: StoredValue::new(false),
            scroller: NodeRef::new(),
            body: NodeRef::new(),
            head: NodeRef::new(),
        }
    }

    /// What `action` is sent for, read once. Under a search, actions on each link's
    /// own download take only the shown links of a partly shown package; actions on
    /// the package as a thing keep the package (`ListAction::scope`, in shared).
    pub fn selection_for(&self, action: ListAction) -> Selection {
        let table = *self;
        self.selection
            .with_untracked(|s| s.selection_for(action, &|p| table.visible_links_of(p)))
    }

    /// The links of package `id` the search and the quick filters show, or `None`
    /// when they show them all (`filters::shown_links_filtered`, tested in shared).
    fn visible_links_of(&self, id: PackageId) -> Option<Vec<LinkId>> {
        let s = stores();
        let needle = s.prefs.search.get_untracked();
        let off = self.filter_off_now();
        if needle.trim().is_empty() && off.is_empty() {
            return None;
        }
        let package = s.lists.packages.with_untracked(|m| m.get(&id).copied())?;
        s.lists.links.with_untracked(|links| {
            let read = |l: LinkId, f: &dyn Fn(&LinkInfo) -> bool| {
                links
                    .get(&l)
                    .and_then(|signal| signal.try_with_untracked(|link| f(link)))
                    .unwrap_or(false)
            };
            package.try_with_untracked(|p| {
                shown_links_filtered(
                    p,
                    &needle,
                    &|l| read(l, &|link| link_matches(link, &needle)),
                    &|l| read(l, &|link| passes(link, &off)),
                )
            })?
        })
    }

    /// The quick filters' unticked entries now (none outside the Link Grabber).
    fn filter_off_now(&self) -> FilterOff {
        if self.list == ListKind::Grabber {
            stores().lists.filter_off.get_untracked()
        } else {
            FilterOff::default()
        }
    }

    /// Whether the table shows link `l` of package `p`, as the search and the quick
    /// filters stand now (read once, for an action about to be sent).
    pub fn shown_test(&self) -> impl Fn(&LinkInfo, &PackageInfo) -> bool {
        let needle = stores().prefs.search.get_untracked();
        let off = self.filter_off_now();
        move |l, p| matches_search(l, p, &needle) && passes(l, &off)
    }

    /// The row the keyboard is on, if any.
    pub fn cursor_now(&self) -> Option<RowRef> {
        self.selection.with_untracked(SelectionModel::cursor)
    }

    /// Tracked: where `row` is among the rows.
    fn position(&self, row: RowRef) -> Option<usize> {
        self.positions.with(|p| p.get(&row).copied())
    }

    pub fn is_expanded(&self, id: PackageId) -> bool {
        self.expanded.with(|e| e.contains(&id))
    }

    pub fn is_expanded_now(&self, id: PackageId) -> bool {
        self.expanded.with_untracked(|e| e.contains(&id))
    }

    /// Opens or closes package `id`; `None` toggles.
    pub fn set_expanded(&self, id: PackageId, open: Option<bool>) {
        let now = self.expanded.with_untracked(|e| e.contains(&id));
        let want = open.unwrap_or(!now);
        if want != now {
            self.prefs.update(|p| {
                if want {
                    p.expanded.insert(id);
                } else {
                    p.expanded.remove(&id);
                }
            });
        }
    }

    /// Opens every package of the list (the `*` key).
    pub fn expand_all(&self) {
        let all: Vec<PackageId> = stores().lists.order(self.list).get_untracked();
        self.prefs.update(|p| p.expanded.extend(all));
    }

    /// Starts editing the name of `row` in place.
    pub fn rename(&self, row: RowRef) {
        let rows = self.rows;
        let Some(index) = rows.with_untracked(|r| r.iter().position(|x| *x == row)) else {
            return;
        };
        // The renamed row becomes the cursor, and a focus already asked for elsewhere
        // (a menu closing over another row) is replaced: it would end the rename.
        if self.cursor_now() != Some(row) {
            self.selection
                .update(|s| rows.with_untracked(|r| s.select_only(r, row)));
        }
        self.focus_request.set(Some(row));
        self.reveal(index);
        self.renaming.set(Some(row));
    }

    /// Scrolls so row `index` is in view.
    fn reveal(&self, index: usize) {
        let Some(scroller) = self.scroller.get_untracked() else {
            return;
        };
        let row_h = self.row_h.get_untracked();
        let top = index as f64 * row_h;
        let view_h = self.viewport_h.get_untracked();
        let scroll = scroller.scroll_top() as f64;
        let target = if top < scroll {
            top
        } else if top + row_h > scroll + view_h {
            top + row_h - view_h
        } else {
            return;
        };
        scroller.set_scroll_top(target.round() as i32);
        self.scroll_top.set(target);
    }

    /// Scrolls the cursor's row into view and gives it focus.
    pub fn reveal_cursor(&self) {
        let rows = self.rows;
        let Some((cursor, index)) = self
            .selection
            .with_untracked(|s| rows.with_untracked(|r| Some((s.cursor()?, s.cursor_index(r)?))))
        else {
            return;
        };
        self.reveal(index);
        self.focus_request.set(Some(cursor));
    }

    /// Puts focus on the cursor's row again (after a menu, dialog or rename closed).
    pub fn focus_cursor(&self) {
        if let Some(cursor) = self.cursor_now() {
            self.focus_request.set(Some(cursor));
        }
    }

    /// Opens `items` as the context menu at viewport point (`x`, `y`).
    pub fn open_menu(&self, x: f64, y: f64, items: Vec<MenuItem>) {
        let table = *self;
        self.menu.set(Some(MenuRequest {
            x,
            y,
            label: Key::ActionsMenuLabel,
            items,
            on_close: std::sync::Arc::new(move || table.focus_cursor()),
        }));
    }

    /// The minimum column width from the tokens.
    fn column_min_width(&self) -> f64 {
        self.scroller
            .get_untracked()
            .and_then(|el| css_px(&el, COLUMN_MIN_VAR))
            .unwrap_or_default()
    }

    /// Reads the row height and the space for rows from the page. Runs from a frame
    /// callback or the resize observer, which can come after the view that owns the
    /// table has gone (a tab switched in the same frame): then there is nothing to do.
    fn measure(&self) {
        let Some(scroller) = self.scroller.try_get_untracked().flatten() else {
            return;
        };
        if let Some(row_h) = css_px(&scroller, ROW_HEIGHT_VAR).filter(|h| *h > 0.0) {
            if self.row_h.get_untracked() != row_h {
                self.row_h.set(row_h);
            }
        }
        let head_h = self
            .head
            .get_untracked()
            .map(|h| h.offset_height() as f64)
            .unwrap_or_default();
        let viewport = (scroller.client_height() as f64 - head_h).max(0.0);
        if self.viewport_h.get_untracked() != viewport {
            self.viewport_h.set(viewport);
        }
    }
}

/// A custom property of `element` in pixels (`28px` gives 28).
fn css_px(element: &web_sys::Element, name: &str) -> Option<f64> {
    let style = web_sys::window()?.get_computed_style(element).ok()??;
    let value = style.get_property_value(name).ok()?;
    value.trim().trim_end_matches("px").trim().parse().ok()
}

/// The DOM id of a row, so the keyboard menu can find where to open.
fn row_dom_id(list: ListKind, row: RowRef) -> String {
    let list = match list {
        ListKind::Downloads => "dl",
        ListKind::Grabber => "lg",
    };
    match row {
        RowRef::Package(id) => format!("tt-{list}-p{}", id.0),
        RowRef::Link(id) => format!("tt-{list}-l{}", id.0),
    }
}

/// Whether keys and pastes aimed at `target` belong to a text field, not the list.
pub fn is_text_field(target: Option<web_sys::EventTarget>) -> bool {
    let Some(element) = target.and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) else {
        return false;
    };
    let tag = element.tag_name().to_ascii_lowercase();
    matches!(tag.as_str(), "input" | "textarea" | "select") || element.is_content_editable()
}

/// What the owning view decides for its list.
#[derive(Clone, Copy)]
pub struct TableActions {
    /// The context menu's entries for the current selection.
    pub menu: Callback<(), Vec<MenuItem>>,
    /// Delete was pressed with something selected.
    pub delete: Callback<()>,
    /// Enter on a row.
    pub activate: Callback<RowRef>,
}

#[component]
pub fn TreeTable(table: TableState, label: Key, actions: TableActions) -> impl IntoView {
    let rows = table.rows;

    // Rows that went away (removed, collapsed, filtered) leave the selection; the
    // cursor lands nearby and keeps focus if the table had it.
    Effect::new(move |_| {
        rows.with(|rows| {
            let before = table.cursor_now();
            let mut changed = false;
            table.selection.maybe_update(|s| {
                changed = s.retain(rows) | s.ensure_cursor(rows);
                changed
            });
            let after = table.cursor_now();
            if changed && before != after && table.has_focus.get_value() {
                table.reveal_cursor();
            }
            // A rename or drag of a row that is gone ends with it.
            if table
                .renaming
                .with_untracked(|r| r.is_some_and(|r| !rows.contains(&r)))
            {
                table.renaming.set(None);
            }
            if table.drag.with_untracked(|d| {
                d.as_ref()
                    .is_some_and(|d| d.moving().iter().any(|r| !rows.contains(r)))
            }) {
                drag::cancel(table);
            }
        });
    });

    // Packages no longer in the list are forgotten as open.
    let lists = stores().lists;
    Effect::new(move |_| {
        let known: HashSet<PackageId> = lists
            .order(table.list)
            .with(|o| o.iter().copied().collect());
        let stale = table
            .expanded
            .with_untracked(|e| e.iter().any(|id| !known.contains(id)));
        if stale {
            table
                .prefs
                .update(|p| p.expanded.retain(|id| known.contains(id)));
        }
    });

    // The window of rows that exist in the page, and the cursor's and the renamed
    // row's wherever they are (they hold focus).
    let window = Memo::new(move |_| {
        visible_window(
            table.scroll_top.get(),
            table.viewport_h.get(),
            table.row_h.get(),
            rows.with(Vec::len),
            OVERSCAN_ROWS,
        )
    });
    let rendered = Memo::new(move |_| {
        let w = window.get();
        rows.with(|rows| {
            let mut out: Vec<RowRef> = w.rows().filter_map(|i| rows.get(i).copied()).collect();
            let extra = [
                table.selection.with(SelectionModel::cursor),
                table.renaming.get(),
            ];
            for row in extra.into_iter().flatten() {
                if !out.contains(&row) && table.positions.with(|p| p.contains_key(&row)) {
                    out.push(row);
                }
            }
            out
        })
    });

    // Measure when the table is in the page, when it changes size, and when the
    // density changes (after the new attribute has been applied).
    let density = stores().settings.current;
    Effect::new(move |_| {
        density.with(|s| s.appearance.density);
        if table.scroller.get().is_some() {
            request_animation_frame(move || table.measure());
        }
    });
    let resized = Closure::<dyn Fn()>::new(move || table.measure());
    let observer = web_sys::ResizeObserver::new(resized.as_ref().unchecked_ref()).ok();
    if let Some(observer) = observer.clone() {
        Effect::new(move |_| {
            if let Some(element) = table.scroller.get() {
                observer.observe(&element);
            }
        });
    }

    // Dragging rows follows the pointer anywhere in the window; Escape cancels it.
    let move_handle =
        window_event_listener(ev::pointermove, move |e| drag::pointer_move(table, &e));
    let up_handle = window_event_listener(ev::pointerup, move |e| drag::pointer_up(table, &e));
    let cancel_handle = window_event_listener(ev::pointercancel, move |_| drag::cancel(table));
    let escape_handle = window_event_listener(ev::keydown, move |e| {
        if e.key() == "Escape" && table.drag.with_untracked(Option::is_some) {
            e.prevent_default();
            drag::cancel(table);
        }
    });
    // Focus anywhere else in the page means the table no longer has it.
    let focus_handle = window_event_listener(ev::focusin, move |e| {
        let inside = table
            .scroller
            .get_untracked()
            .zip(e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()))
            .is_some_and(|(scroller, node)| scroller.contains(Some(&node)));
        table.has_focus.set_value(inside);
    });
    let held = SendWrapper::new((observer, resized));
    on_cleanup(move || {
        move_handle.remove();
        up_handle.remove();
        cancel_handle.remove();
        escape_handle.remove();
        focus_handle.remove();
        let (observer, _resized) = held.take();
        if let Some(observer) = observer {
            observer.disconnect();
        }
    });

    let template = move || {
        let tracks: Vec<String> = table
            .columns
            .get()
            .iter()
            .map(|c| match c.width {
                Some(px) => format!("{px}px"),
                None => format!("var(--col-w-{})", c.column.name().replace('_', "-")),
            })
            .collect();
        // The last track takes what is left, and room for the column chooser.
        format!(
            "--tt-columns:{} minmax(var(--tt-filler-min),1fr)",
            tracks.join(" ")
        )
    };
    let row_count = move || format!("--row-count:{}", rows.with(Vec::len));

    let open_chooser = move |event: web_sys::MouseEvent| {
        let Some(button) = event
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let rect = button.get_bounding_client_rect();
        let items = header::chooser_items(table);
        table.menu.set(Some(MenuRequest {
            x: rect.left(),
            y: rect.bottom(),
            label: Key::Columns,
            items,
            on_close: {
                // The page is single-threaded; the wrapper only satisfies `Send`.
                let button = SendWrapper::new(button);
                std::sync::Arc::new(move || {
                    let _ = button.dyn_ref::<web_sys::HtmlElement>().map(|b| b.focus());
                })
            },
        }));
    };

    view! {
        <div class="tt" style=template>
            <div
                node_ref=table.scroller
                class="tt-scroll"
                class:tt-dragging=move || table.drag.with(|d| d.as_ref().is_some_and(drag::RowDrag::active))
                role="treegrid"
                aria-label=move || t(label)
                aria-multiselectable="true"
                aria-rowcount=move || rows.with(Vec::len) + 1
                on:scroll=move |event: web_sys::Event| {
                    if let Some(el) = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) {
                        table.scroll_top.set(el.scroll_top() as f64);
                    }
                }
                on:keydown=move |event| keys::on_keydown(table, actions, &event)
            >
                <div class="tt-grid">
                    <Header table=table/>
                    <div node_ref=table.body class="tt-body" role="rowgroup" style=row_count>
                        <For each=move || rendered.get() key=|row| *row let:row>
                            <Row row=row table=table actions=actions/>
                        </For>
                        <drag::DropIndicator table=table/>
                    </div>
                </div>
            </div>
            <button
                type="button"
                class="tt-chooser icon-button"
                aria-haspopup="menu"
                aria-label=move || t(Key::Columns)
                title=move || t(Key::Columns)
                on:click=open_chooser
            >
                <Icon name=IconName::Columns/>
            </button>
            <ContextMenu request=table.menu/>
        </div>
    }
}
