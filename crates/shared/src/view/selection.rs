//! Which rows of the tree table are selected, where the keyboard cursor is, and what
//! that means for the engine. Everything works on the rows as shown (`rows::flatten`):
//! a row that is filtered out or inside a collapsed package cannot be selected.

use std::collections::{HashMap, HashSet};

use super::rows::RowRef;
use crate::{LinkId, PackageId, Selection};

/// What a list action is sent for. Under a search, only actions on each link's own
/// download are narrowed to the shown links of a partly shown package; actions on the
/// package as a thing keep the package. Every menu entry and key asks for its own
/// action's selection, and a row drag takes the `Move` selection, so they agree for
/// the same rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListAction {
    ForceStart,
    Stop,
    Enable,
    Disable,
    Retry,
    Reset,
    Remove,
    CopyUrl,
    Move,
    Priority,
    Rename,
    OpenFolder,
    ExtractNow,
    Merge,
    /// Move to new package: only link rows the user selected themselves.
    SplitToNewPackage,
    /// Open file: a link row the user selected.
    OpenFile,
    /// Link Grabber: add to downloads (and add and start). Each link moves or stays
    /// by its own check, so only the shown links are sent.
    Confirm,
    /// Link Grabber: check again, each link on its own.
    Recheck,
    /// Link Grabber: read a web page link for the files it links to.
    ScanPage,
    /// Link Grabber: take a web page link as the file to download.
    DownloadAnyway,
    /// Link Grabber: the folder of a package.
    SetSaveFolder,
    /// Link Grabber: the archive password of a package.
    SetPassword,
}

/// How an action treats a selected package whose links a search partly hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionScope {
    /// Narrowed to the package's shown links.
    ShownLinks,
    /// The package as a whole.
    Package,
    /// Only the link rows selected themselves; a package row never turns into links.
    SelectedLinkRows,
}

impl ListAction {
    pub fn scope(self) -> ActionScope {
        use ListAction::*;
        match self {
            ForceStart | Stop | Enable | Disable | Retry | Reset | Remove | CopyUrl | Confirm
            | Recheck | ScanPage | DownloadAnyway => ActionScope::ShownLinks,
            Move | Priority | Rename | OpenFolder | ExtractNow | Merge | SetSaveFolder
            | SetPassword => ActionScope::Package,
            SplitToNewPackage | OpenFile => ActionScope::SelectedLinkRows,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SelectionModel {
    selected: HashSet<RowRef>,
    /// The package of each selected link, learned from the rows when it was selected,
    /// so the selection can leave out links whose package is selected too.
    parents: HashMap<LinkId, PackageId>,
    /// Where a Shift range starts.
    anchor: Option<RowRef>,
    /// The row the keyboard is on.
    cursor: Option<RowRef>,
    /// Where the cursor was last seen, so it lands nearby if its row goes away.
    cursor_index: usize,
}

impl SelectionModel {
    pub fn new() -> Self {
        Self::default()
    }

    /// A click on row `idx`: alone it selects just that row, with Ctrl it toggles the
    /// row, with Shift it selects the range from the anchor (added to the selection
    /// when Ctrl is held too).
    pub fn click(&mut self, rows: &[RowRef], idx: usize, ctrl: bool, shift: bool) {
        let Some(&row) = rows.get(idx) else { return };
        if shift {
            self.extend_to(rows, idx, ctrl);
        } else if ctrl {
            if self.selected.remove(&row) {
                if let RowRef::Link(id) = row {
                    self.parents.remove(&id);
                }
            } else {
                self.add(rows, idx);
            }
            self.anchor = Some(row);
        } else {
            self.clear_selected();
            self.add(rows, idx);
            self.anchor = Some(row);
        }
        self.set_cursor(row, idx);
    }

    pub fn select_all(&mut self, rows: &[RowRef]) {
        self.clear_selected();
        for idx in 0..rows.len() {
            self.add(rows, idx);
        }
        if self.cursor.is_none() {
            if let Some(&first) = rows.first() {
                self.set_cursor(first, 0);
            }
        }
    }

    /// The arrow keys: the cursor moves by `delta` rows (stopping at the ends) and
    /// selects that row alone, or with Shift extends the range from the anchor.
    pub fn move_cursor(&mut self, rows: &[RowRef], delta: isize, shift: bool) {
        if rows.is_empty() {
            return;
        }
        let target = match self.cursor_position(rows) {
            Some(at) => at.saturating_add_signed(delta).min(rows.len() - 1),
            // Nowhere yet: the first step lands on the first row (or the last, upwards).
            None if delta < 0 => rows.len() - 1,
            None => 0,
        };
        self.move_cursor_to(rows, target, shift);
    }

    /// Home, End, Page Up and Page Down: the cursor goes to row `idx` (clamped).
    pub fn move_cursor_to(&mut self, rows: &[RowRef], idx: usize, shift: bool) {
        if rows.is_empty() {
            return;
        }
        let idx = idx.min(rows.len() - 1);
        if shift {
            self.extend_to(rows, idx, false);
        } else {
            self.clear_selected();
            self.add(rows, idx);
            self.anchor = Some(rows[idx]);
        }
        self.set_cursor(rows[idx], idx);
    }

    /// Ctrl+Space: the cursor's row joins or leaves the selection.
    pub fn toggle_cursor(&mut self, rows: &[RowRef]) {
        if let Some(at) = self.cursor_position(rows) {
            self.click(rows, at, true, false);
        }
    }

    /// Selects `row` alone (a right click or a drag on a row that was not selected).
    pub fn select_only(&mut self, rows: &[RowRef], row: RowRef) {
        if let Some(idx) = rows.iter().position(|r| *r == row) {
            self.click(rows, idx, false, false);
        }
    }

    pub fn clear(&mut self) {
        self.clear_selected();
        self.anchor = None;
    }

    /// The rows changed (removed, reordered, collapsed or filtered): rows no longer shown
    /// leave the selection, and a cursor whose row went lands on the row now at its old
    /// place. If that emptied the selection, that row is selected. Returns whether
    /// anything changed.
    pub fn retain(&mut self, rows: &[RowRef]) -> bool {
        let before = self.clone();
        let shown: HashSet<RowRef> = rows.iter().copied().collect();
        let had_selection = !self.selected.is_empty();
        self.selected.retain(|r| shown.contains(r));
        let selected = &self.selected;
        self.parents
            .retain(|id, _| selected.contains(&RowRef::Link(*id)));
        if self.anchor.is_some_and(|a| !shown.contains(&a)) {
            self.anchor = None;
        }
        match self.cursor_position(rows) {
            Some(at) => self.cursor_index = at,
            None if self.cursor.is_some() && !rows.is_empty() => {
                let at = self.cursor_index.min(rows.len() - 1);
                self.cursor = Some(rows[at]);
                self.cursor_index = at;
                if had_selection && self.selected.is_empty() {
                    self.add(rows, at);
                    self.anchor = Some(rows[at]);
                }
            }
            None => {
                self.cursor = None;
                self.cursor_index = 0;
            }
        }
        *self != before
    }

    /// Puts the cursor on the first row when it has none, without selecting it, so the
    /// table always has a row to Tab into. Returns whether anything changed.
    pub fn ensure_cursor(&mut self, rows: &[RowRef]) -> bool {
        match rows.first() {
            Some(&first) if self.cursor.is_none() => {
                self.set_cursor(first, 0);
                true
            }
            _ => false,
        }
    }

    /// The cursor's row index in `rows`, if it is there.
    pub fn cursor_index(&self, rows: &[RowRef]) -> Option<usize> {
        self.cursor_position(rows)
    }

    /// What the engine is asked to act on: selected packages, and selected links whose
    /// package is not selected (a selected package stands for all its links).
    pub fn to_selection(&self) -> Selection {
        let mut packages = Vec::new();
        let mut links = Vec::new();
        for row in &self.selected {
            match *row {
                RowRef::Package(id) => packages.push(id),
                RowRef::Link(id) => {
                    let parent = self.parents.get(&id);
                    if !parent.is_some_and(|p| self.selected.contains(&RowRef::Package(*p))) {
                        links.push(id);
                    }
                }
            }
        }
        // Sorted so the same selection always reads the same; the engine applies its
        // own display order.
        packages.sort();
        links.sort();
        Selection { packages, links }
    }

    /// What the engine is asked to act on when only some links are shown (a search).
    /// `visible_links(p)` gives the links of package `p` the search shows, or `None`
    /// when it shows them all. A selected package whose links are all shown is sent as
    /// the package; one with hidden links is sent as its shown links, so nothing the
    /// user cannot see is acted on.
    pub fn to_visible_selection(
        &self,
        visible_links: &dyn Fn(PackageId) -> Option<Vec<LinkId>>,
    ) -> Selection {
        let whole = self.to_selection();
        let mut packages = Vec::new();
        let mut links = whole.links;
        for id in whole.packages {
            match visible_links(id) {
                None => packages.push(id),
                Some(shown) => links.extend(shown),
            }
        }
        // A package's shown links are never among the links selected on their own
        // (those leave out links of selected packages), so there is nothing to merge.
        links.sort();
        Selection { packages, links }
    }

    /// What `action` is sent for. `visible_links(p)` is as for `to_visible_selection`.
    pub fn selection_for(
        &self,
        action: ListAction,
        visible_links: &dyn Fn(PackageId) -> Option<Vec<LinkId>>,
    ) -> Selection {
        match action.scope() {
            ActionScope::ShownLinks => self.to_visible_selection(visible_links),
            ActionScope::Package => self.to_selection(),
            ActionScope::SelectedLinkRows => {
                let whole = self.to_selection();
                Selection {
                    packages: Vec::new(),
                    links: if whole.packages.is_empty() {
                        whole.links
                    } else {
                        // With a package row in the selection it is not a set of links.
                        Vec::new()
                    },
                }
            }
        }
    }

    /// Where the cursor's row is now; the last known place is tried first, as it
    /// rarely moves.
    fn cursor_position(&self, rows: &[RowRef]) -> Option<usize> {
        let cursor = self.cursor?;
        if rows.get(self.cursor_index) == Some(&cursor) {
            return Some(self.cursor_index);
        }
        rows.iter().position(|r| *r == cursor)
    }

    fn set_cursor(&mut self, row: RowRef, idx: usize) {
        self.cursor = Some(row);
        self.cursor_index = idx;
    }

    /// Selects the range from the anchor to `idx`, replacing the selection unless `keep`.
    fn extend_to(&mut self, rows: &[RowRef], idx: usize, keep: bool) {
        let anchor_at = self
            .anchor
            .and_then(|a| rows.iter().position(|r| *r == a))
            .unwrap_or(idx);
        if !keep {
            self.clear_selected();
        }
        let (from, to) = (anchor_at.min(idx), anchor_at.max(idx));
        for at in from..=to {
            self.add(rows, at);
        }
        self.anchor = Some(rows[anchor_at]);
    }

    /// Adds `rows[idx]`, remembering a link's package (the nearest package above it).
    fn add(&mut self, rows: &[RowRef], idx: usize) {
        let row = rows[idx];
        self.selected.insert(row);
        if let RowRef::Link(id) = row {
            let parent = rows[..idx].iter().rev().find_map(|r| match r {
                RowRef::Package(p) => Some(*p),
                RowRef::Link(_) => None,
            });
            if let Some(parent) = parent {
                self.parents.insert(id, parent);
            }
        }
    }

    fn clear_selected(&mut self) {
        self.selected.clear();
        self.parents.clear();
    }

    pub fn is_selected(&self, row: RowRef) -> bool {
        self.selected.contains(&row)
    }

    pub fn cursor(&self) -> Option<RowRef> {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    /// The selected rows, in no particular order.
    pub fn rows(&self) -> impl Iterator<Item = RowRef> + '_ {
        self.selected.iter().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: u64) -> RowRef {
        RowRef::Package(PackageId(id))
    }

    fn l(id: u64) -> RowRef {
        RowRef::Link(LinkId(id))
    }

    /// Package 1 with links 11, 12; package 2 with 21, 22; package 3 collapsed.
    fn rows() -> Vec<RowRef> {
        vec![p(1), l(11), l(12), p(2), l(21), l(22), p(3)]
    }

    fn selected(s: &SelectionModel) -> Vec<RowRef> {
        let mut v: Vec<RowRef> = s.rows().collect();
        v.sort();
        v
    }

    fn sorted(mut v: Vec<RowRef>) -> Vec<RowRef> {
        v.sort();
        v
    }

    #[test]
    fn shift_click_selects_range() {
        let rows = rows();
        let mut s = SelectionModel::new();
        s.click(&rows, 1, false, false);
        s.click(&rows, 4, false, true);
        assert_eq!(selected(&s), sorted(vec![l(11), l(12), p(2), l(21)]));
        // Another Shift click replaces the range, from the same anchor, upwards too.
        s.click(&rows, 0, false, true);
        assert_eq!(selected(&s), sorted(vec![p(1), l(11)]));
        // Ctrl+Shift adds a range to what is selected.
        s.click(&rows, 6, true, false);
        s.click(&rows, 5, true, true);
        assert_eq!(selected(&s), sorted(vec![p(1), l(11), l(22), p(3)]));
        // The cursor follows the click.
        assert_eq!(s.cursor(), Some(l(22)));
    }

    #[test]
    fn ctrl_click_toggles() {
        let rows = rows();
        let mut s = SelectionModel::new();
        s.click(&rows, 0, false, false);
        s.click(&rows, 3, true, false);
        assert_eq!(selected(&s), sorted(vec![p(1), p(2)]));
        s.click(&rows, 0, true, false);
        assert_eq!(selected(&s), vec![p(2)]);
        // A plain click selects one row alone again.
        s.click(&rows, 6, false, false);
        assert_eq!(selected(&s), vec![p(3)]);
        // Out of range does nothing.
        s.click(&rows, 99, false, false);
        assert_eq!(selected(&s), vec![p(3)]);
    }

    #[test]
    fn selecting_package_omits_its_links() {
        let rows = rows();
        let mut s = SelectionModel::new();
        s.select_all(&rows);
        assert_eq!(s.len(), rows.len());
        assert_eq!(
            s.to_selection(),
            Selection {
                packages: vec![PackageId(1), PackageId(2), PackageId(3)],
                links: vec![],
            }
        );
        // A link of an unselected package is listed; its package is not.
        s.click(&rows, 0, false, false);
        s.click(&rows, 4, true, false);
        s.click(&rows, 2, true, false);
        assert_eq!(
            s.to_selection(),
            Selection {
                packages: vec![PackageId(1)],
                links: vec![LinkId(21)],
            }
        );
    }

    #[test]
    fn arrows_move_and_extend() {
        let rows = rows();
        let mut s = SelectionModel::new();
        // From nothing, Down lands on the first row.
        s.move_cursor(&rows, 1, false);
        assert_eq!((s.cursor(), selected(&s)), (Some(p(1)), vec![p(1)]));
        s.move_cursor(&rows, 2, false);
        assert_eq!(selected(&s), vec![l(12)]);
        s.move_cursor(&rows, 2, true);
        assert_eq!(selected(&s), sorted(vec![l(12), p(2), l(21)]));
        s.move_cursor(&rows, -3, true);
        assert_eq!(selected(&s), sorted(vec![l(11), l(12)]));
        // The ends stop the cursor.
        s.move_cursor(&rows, -10, false);
        assert_eq!(s.cursor(), Some(p(1)));
        s.move_cursor(&rows, 10, false);
        assert_eq!(s.cursor(), Some(p(3)));
        // Nothing to move over.
        s.move_cursor(&[], 1, false);
        assert_eq!(s.cursor(), Some(p(3)));
    }

    #[test]
    fn rows_that_go_away_leave_the_selection() {
        let mut rows = rows();
        let mut s = SelectionModel::new();
        s.click(&rows, 4, false, false);
        s.click(&rows, 5, true, false);
        // Link 22 is removed: it leaves, the cursor lands where it was.
        rows.retain(|r| *r != l(22));
        assert!(s.retain(&rows));
        assert_eq!(selected(&s), vec![l(21)]);
        assert_eq!(s.cursor(), Some(p(3)));
        // Nothing changed: reported as such.
        assert!(!s.retain(&rows));
        // Every selected row went: the row now under the cursor is selected, so the
        // keyboard can go on from there.
        rows.retain(|r| *r != l(21));
        s.click(&rows, 4, false, false);
        let gone = rows[4];
        rows.remove(4);
        assert!(s.retain(&rows));
        assert_ne!(s.cursor(), Some(gone));
        assert_eq!(selected(&s), vec![s.cursor().unwrap()]);
        // Everything went.
        assert!(s.retain(&[]));
        assert!(s.is_empty());
        assert_eq!(s.cursor(), None);
    }

    #[test]
    fn a_search_sends_only_what_it_shows() {
        let rows = rows();
        let mut s = SelectionModel::new();
        s.select_all(&rows);
        // Package 1 shows only link 11; package 2 and 3 show everything.
        let visible = |p: PackageId| (p == PackageId(1)).then(|| vec![LinkId(11)]);
        assert_eq!(
            s.to_visible_selection(&visible),
            Selection {
                packages: vec![PackageId(2), PackageId(3)],
                links: vec![LinkId(11)],
            }
        );
        // Nothing hidden: the same as `to_selection`.
        assert_eq!(s.to_visible_selection(&|_| None), s.to_selection());
        // A package selected with one of its own shown links lists that link once.
        s.click(&rows, 0, false, false);
        s.click(&rows, 1, true, false);
        assert_eq!(
            s.to_visible_selection(&visible),
            Selection {
                packages: vec![],
                links: vec![LinkId(11)],
            }
        );
        // A partly shown package selected with links of another package: its shown
        // links, and the other links as they are.
        s.click(&rows, 0, false, false);
        s.click(&rows, 4, true, false);
        s.click(&rows, 5, true, false);
        assert_eq!(
            s.to_visible_selection(&visible),
            Selection {
                packages: vec![],
                links: vec![LinkId(11), LinkId(21), LinkId(22)],
            }
        );
        // A link selected on its own whose package is not selected is sent as it is.
        s.click(&rows, 4, false, false);
        assert_eq!(
            s.to_visible_selection(&visible),
            Selection {
                packages: vec![],
                links: vec![LinkId(21)],
            }
        );
        // A selected package with nothing shown (should not happen) sends nothing.
        s.click(&rows, 0, false, false);
        assert_eq!(
            s.to_visible_selection(&|_| Some(vec![])),
            Selection::default()
        );
    }

    #[test]
    fn link_actions_narrow_package_actions_do_not() {
        use ListAction::*;
        let rows = rows();
        let mut s = SelectionModel::new();
        // The package row of package 1, which the search shows only link 11 of.
        s.click(&rows, 0, false, false);
        let visible = |p: PackageId| (p == PackageId(1)).then(|| vec![LinkId(11)]);
        let shown = Selection {
            packages: vec![],
            links: vec![LinkId(11)],
        };
        let whole = Selection {
            packages: vec![PackageId(1)],
            links: vec![],
        };
        for action in [
            ForceStart,
            Stop,
            Enable,
            Disable,
            Retry,
            Reset,
            Remove,
            CopyUrl,
            Confirm,
            Recheck,
            ScanPage,
            DownloadAnyway,
        ] {
            assert_eq!(action.scope(), ActionScope::ShownLinks, "{action:?}");
            assert_eq!(s.selection_for(action, &visible), shown, "{action:?}");
        }
        for action in [
            Move,
            Priority,
            Rename,
            OpenFolder,
            ExtractNow,
            Merge,
            SetSaveFolder,
            SetPassword,
        ] {
            assert_eq!(action.scope(), ActionScope::Package, "{action:?}");
            assert_eq!(s.selection_for(action, &visible), whole, "{action:?}");
        }
        // A package row never turns into its links for a new package or a file.
        assert_eq!(SplitToNewPackage.scope(), ActionScope::SelectedLinkRows);
        assert_eq!(OpenFile.scope(), ActionScope::SelectedLinkRows);
        assert_eq!(s.selection_for(OpenFile, &visible), Selection::default());
        assert_eq!(
            s.selection_for(SplitToNewPackage, &visible),
            Selection::default()
        );
        // With a package row among them, the selection is not a set of links either.
        s.click(&rows, 4, true, false);
        assert_eq!(
            s.selection_for(SplitToNewPackage, &visible),
            Selection::default()
        );
        // Link rows selected themselves are sent as they are.
        s.click(&rows, 4, false, false);
        s.click(&rows, 2, true, false);
        assert_eq!(
            s.selection_for(SplitToNewPackage, &visible),
            Selection {
                packages: vec![],
                links: vec![LinkId(12), LinkId(21)],
            }
        );
        s.click(&rows, 0, false, false);
        // Without a search every action sends the same.
        for action in [Stop, Move, Remove, Priority] {
            assert_eq!(s.selection_for(action, &|_| None), s.to_selection());
        }
    }

    #[test]
    fn a_cursor_is_always_there_to_tab_into() {
        let rows = rows();
        let mut s = SelectionModel::new();
        assert!(s.ensure_cursor(&rows));
        assert_eq!((s.cursor(), s.is_empty()), (Some(p(1)), true));
        assert_eq!(s.cursor_index(&rows), Some(0));
        assert!(!s.ensure_cursor(&rows));
        assert!(!SelectionModel::new().ensure_cursor(&[]));
    }

    #[test]
    fn select_only_and_extend_to() {
        let rows = rows();
        let mut s = SelectionModel::new();
        s.select_only(&rows, p(2));
        assert_eq!(selected(&s), vec![p(2)]);
        s.move_cursor_to(&rows, 6, true);
        assert_eq!(selected(&s), sorted(vec![p(2), l(21), l(22), p(3)]));
        s.toggle_cursor(&rows);
        assert_eq!(selected(&s), sorted(vec![p(2), l(21), l(22)]));
        // An unknown row selects nothing.
        s.select_only(&rows, p(42));
        assert_eq!(selected(&s), sorted(vec![p(2), l(21), l(22)]));
        s.clear();
        assert!(s.is_empty());
    }
}
