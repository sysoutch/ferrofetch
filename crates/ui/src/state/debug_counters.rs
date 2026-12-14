//! Two counters that guard the list's cost, kept in debug builds only (in a release
//! build every function here is empty and `read` answers `None`). The mock's console
//! object shows them: `__ferrofetchMock.counters()`.
//!
//! Healthy numbers, read over a few progress ticks (four per second) with nothing else
//! happening, with or without a search:
//! - `rowsList`: no change at all. The row list follows the order, the open packages,
//!   the packages and, during a search, the links' text; never their progress.
//! - `rollups`: one more per tick for each package row in view that has a link
//!   receiving progress, and none for any other package.
//! - `recounts`: the Link Grabber's filter counts rebuilt from all its links. Only
//!   when a snapshot is loaded, and, while a search is active, at most once per
//!   100 ms for the buttons above the list; never per check result otherwise.

#[cfg(debug_assertions)]
use std::cell::Cell;

#[cfg(debug_assertions)]
thread_local! {
    static ROWS_LIST: Cell<u64> = const { Cell::new(0) };
    static ROLLUPS: Cell<u64> = const { Cell::new(0) };
    static RECOUNTS: Cell<u64> = const { Cell::new(0) };
}

/// The tree table recomputed its row list.
#[inline]
pub fn rows_list_recomputed() {
    #[cfg(debug_assertions)]
    ROWS_LIST.with(|c| c.set(c.get() + 1));
}

/// A package row recomputed its roll-up.
#[inline]
pub fn rollup_ran() {
    #[cfg(debug_assertions)]
    ROLLUPS.with(|c| c.set(c.get() + 1));
}

/// The Grabber's filter counts were rebuilt from every link.
#[inline]
pub fn full_recount() {
    #[cfg(debug_assertions)]
    RECOUNTS.with(|c| c.set(c.get() + 1));
}

/// `(rows_list, rollups, recounts)` so far; `None` in a release build. Only the mock's
/// console object reads them, so it exists only where the mock does.
#[cfg(any(debug_assertions, feature = "demo"))]
pub fn read() -> Option<(u64, u64, u64)> {
    #[cfg(debug_assertions)]
    return Some((
        ROWS_LIST.with(Cell::get),
        ROLLUPS.with(Cell::get),
        RECOUNTS.with(Cell::get),
    ));
    #[cfg(not(debug_assertions))]
    None
}
