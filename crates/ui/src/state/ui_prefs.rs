//! What each list view remembers between runs and the engine does not keep: column
//! order, widths and visibility, the last sort, which packages are open, and whether
//! the properties panel is open. Kept in the page's `localStorage`, one entry per list
//! kind, read once at start and written a moment after the last change.
//!
//! Reading forgives everything: a missing, malformed or older entry gives the defaults
//! for whatever it lacks, a column this version does not know is dropped, and a column
//! the entry does not name is added in its default place. Nothing stored can break the
//! table.

use std::cell::Cell;
use std::collections::HashSet;
use std::time::Duration;

use ferrofetch_shared::view::sort::Column;
use ferrofetch_shared::{ListKind, PackageId};
use leptos::prelude::*;
use serde_json::{json, Value};

use super::lists::PerList;

/// The `localStorage` key of each list's entry.
const STORAGE_DOWNLOADS: &str = "ferrofetch.table.downloads";
const STORAGE_GRABBER: &str = "ferrofetch.table.grabber";
/// Changes come in bursts (a column being resized); one write after they settle.
const WRITE_DELAY: Duration = Duration::from_millis(400);
/// Stored widths outside this range are not believed (a corrupted entry); the column
/// gets its default width. The table's own minimum is a style token.
const MAX_STORED_WIDTH: f64 = 4000.0;
/// At most this many open packages are remembered, so the entry cannot grow forever.
const MAX_EXPANDED: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnPref {
    pub column: Column,
    /// Set by the user dragging the edge; `None` is the column's default width token.
    pub width: Option<f64>,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SortPref {
    pub column: Column,
    pub ascending: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TablePrefs {
    /// Every column once, in display order.
    pub columns: Vec<ColumnPref>,
    /// The last sort asked for, shown in its header; the list itself is the engine's.
    pub sort: Option<SortPref>,
    pub expanded: HashSet<PackageId>,
    pub properties_open: bool,
}

impl TablePrefs {
    pub fn defaults(list: ListKind) -> Self {
        Self {
            columns: Column::ALL
                .into_iter()
                .map(|column| ColumnPref {
                    column,
                    width: None,
                    hidden: !shown_by_default(list, column),
                })
                .collect(),
            sort: None,
            expanded: HashSet::new(),
            properties_open: true,
        }
    }

    /// The columns shown, in order.
    pub fn visible(&self) -> Vec<ColumnPref> {
        self.columns.iter().copied().filter(|c| !c.hidden).collect()
    }

    /// Shows or hides `column`; the name column always stays.
    pub fn set_hidden(&mut self, column: Column, hidden: bool) {
        if column == Column::Name {
            return;
        }
        if let Some(c) = self.columns.iter_mut().find(|c| c.column == column) {
            c.hidden = hidden;
        }
    }

    pub fn set_width(&mut self, column: Column, width: f64) {
        if let Some(c) = self.columns.iter_mut().find(|c| c.column == column) {
            c.width = Some(width);
        }
    }

    /// Moves `column` so it stands before `before` (at the end for `None`).
    pub fn move_column(&mut self, column: Column, before: Option<Column>) {
        let Some(from) = self.columns.iter().position(|c| c.column == column) else {
            return;
        };
        let moving = self.columns.remove(from);
        let at = before
            .and_then(|b| self.columns.iter().position(|c| c.column == b))
            .unwrap_or(self.columns.len());
        self.columns.insert(at, moving);
    }

    fn to_json(&self) -> Value {
        let mut expanded: Vec<u64> = self.expanded.iter().map(|p| p.0).collect();
        expanded.sort_unstable();
        expanded.truncate(MAX_EXPANDED);
        json!({
            "columns": self.columns.iter().map(|c| json!({
                "column": c.column.name(),
                "width": c.width,
                "hidden": c.hidden,
            })).collect::<Vec<_>>(),
            "sort": self.sort.map(|s| json!({ "column": s.column.name(), "ascending": s.ascending })),
            "expanded": expanded,
            "properties_open": self.properties_open,
        })
    }

    /// Whatever can be read from `value`, defaults for the rest.
    fn from_json(list: ListKind, value: &Value) -> Self {
        let mut prefs = Self::defaults(list);
        if let Some(stored) = value.get("columns").and_then(Value::as_array) {
            let mut columns: Vec<ColumnPref> = Vec::new();
            for entry in stored {
                let Some(column) = entry
                    .get("column")
                    .and_then(Value::as_str)
                    .and_then(Column::parse)
                else {
                    continue;
                };
                if columns.iter().any(|c| c.column == column) {
                    continue;
                }
                let width = entry
                    .get("width")
                    .and_then(Value::as_f64)
                    .filter(|w| w.is_finite() && *w > 0.0 && *w <= MAX_STORED_WIDTH);
                let hidden = column != Column::Name
                    && entry
                        .get("hidden")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                columns.push(ColumnPref {
                    column,
                    width,
                    hidden,
                });
            }
            // Columns this entry does not know (added in a later version) go right after
            // the column the defaults have before them, so the user's order stays.
            let mut after: Option<usize> = None;
            for default in &prefs.columns {
                match columns.iter().position(|c| c.column == default.column) {
                    Some(at) => after = Some(at),
                    None => {
                        let at = after.map_or(0, |a| a + 1);
                        columns.insert(at, *default);
                        after = Some(at);
                    }
                }
            }
            prefs.columns = columns;
        }
        prefs.sort = value.get("sort").and_then(|s| {
            Some(SortPref {
                column: Column::parse(s.get("column")?.as_str()?)?,
                ascending: s.get("ascending")?.as_bool()?,
            })
        });
        if let Some(ids) = value.get("expanded").and_then(Value::as_array) {
            prefs.expanded = ids
                .iter()
                .filter_map(Value::as_u64)
                .take(MAX_EXPANDED)
                .map(PackageId)
                .collect();
        }
        if let Some(open) = value.get("properties_open").and_then(Value::as_bool) {
            prefs.properties_open = open;
        }
        prefs
    }
}

/// The columns a new list shows; the rest wait in the column chooser.
fn shown_by_default(list: ListKind, column: Column) -> bool {
    match list {
        ListKind::Downloads => matches!(
            column,
            Column::Name
                | Column::Size
                | Column::Loaded
                | Column::Host
                | Column::Status
                | Column::Speed
                | Column::Eta
                | Column::Priority
        ),
        ListKind::Grabber => matches!(
            column,
            Column::Name
                | Column::Size
                | Column::Host
                | Column::Availability
                | Column::Priority
                | Column::SaveTo
                | Column::Comment
                | Column::Added
        ),
    }
}

fn storage_key(list: ListKind) -> &'static str {
    match list {
        ListKind::Downloads => STORAGE_DOWNLOADS,
        ListKind::Grabber => STORAGE_GRABBER,
    }
}

fn storage() -> Option<web_sys::Storage> {
    // Storage can be switched off; the table then simply forgets between runs.
    web_sys::window()?.local_storage().ok().flatten()
}

fn load(list: ListKind) -> TablePrefs {
    let stored = storage().and_then(|s| s.get_item(storage_key(list)).ok().flatten());
    match stored.and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
        Some(value) => TablePrefs::from_json(list, &value),
        None => TablePrefs::defaults(list),
    }
}

fn save(list: ListKind, prefs: &TablePrefs) {
    if let Some(storage) = storage() {
        // A full or refused storage only means the preference is not kept.
        let _ = storage.set_item(storage_key(list), &prefs.to_json().to_string());
    }
}

#[derive(Clone, Copy)]
pub struct UiPrefs {
    pub tables: PerList<RwSignal<TablePrefs>>,
}

thread_local! {
    /// Which pending write is the newest, per list; older timers find out and do nothing.
    static WRITES: [Cell<u64>; 2] = const { [Cell::new(0), Cell::new(0)] };
}

fn write_slot(list: ListKind) -> usize {
    match list {
        ListKind::Downloads => 0,
        ListKind::Grabber => 1,
    }
}

impl UiPrefs {
    /// Reads both lists' entries and starts writing changes back. Call under the root
    /// owner: the watchers live as long as the page.
    pub fn new() -> Self {
        let prefs = Self {
            tables: PerList {
                grabber: RwSignal::new(load(ListKind::Grabber)),
                downloads: RwSignal::new(load(ListKind::Downloads)),
            },
        };
        for list in [ListKind::Downloads, ListKind::Grabber] {
            let signal = prefs.tables.get(list);
            Effect::new(move |previous: Option<()>| {
                signal.track();
                // The first run is the value just read; nothing to write.
                if previous.is_some() {
                    schedule_write(list, signal);
                }
            });
        }
        prefs
    }

    pub fn table(&self, list: ListKind) -> RwSignal<TablePrefs> {
        self.tables.get(list)
    }
}

fn schedule_write(list: ListKind, signal: RwSignal<TablePrefs>) {
    let slot = write_slot(list);
    let generation = WRITES.with(|w| {
        let next = w[slot].get() + 1;
        w[slot].set(next);
        next
    });
    set_timeout(
        move || {
            if WRITES.with(|w| w[slot].get()) != generation {
                return;
            }
            if let Some(prefs) = signal.try_with_untracked(Clone::clone) {
                save(list, &prefs);
            }
        },
        WRITE_DELAY,
    );
}
