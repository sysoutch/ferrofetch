//! Changing the order and content of a settings list. Settings edits may be applied
//! again on newer settings from the engine (`settings_sync`), so an edit of a list the
//! engine changes too (archive passwords: it adds the ones it learns) names its item by
//! value, and applying it twice gives what applying it once gave.

/// Moves the item at `from` so that it ends up at index `to` (clamped to the list).
/// Nothing happens for a `from` outside the list.
pub fn move_item<T>(list: &mut Vec<T>, from: usize, to: usize) {
    if from >= list.len() {
        return;
    }
    let item = list.remove(from);
    let to = to.min(list.len());
    list.insert(to, item);
}

/// The index an item dragged from `from` lands at when dropped on the row `over`, in
/// the row's upper half (`after == false`) or lower half.
pub fn drop_target(from: usize, over: usize, after: bool) -> usize {
    let slot = if after { over + 1 } else { over };
    // Taking the item out first shifts every later slot up by one.
    if slot > from {
        slot - 1
    } else {
        slot
    }
}

/// Puts `value` at `index` (clamped); nothing when the list does not hold it.
pub fn place_value(list: &mut Vec<String>, value: &str, index: usize) {
    if let Some(from) = list.iter().position(|v| v == value) {
        move_item(list, from, index);
    }
}

/// Removes `value` wherever it is.
pub fn remove_value(list: &mut Vec<String>, value: &str) {
    list.retain(|v| v != value);
}

/// Adds `value` at the end unless the list holds it already.
pub fn add_value(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|v| v == value) {
        list.push(value.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn move_item_puts_the_item_at_its_new_index() {
        let mut v = vec![0, 1, 2, 3];
        move_item(&mut v, 0, 2);
        assert_eq!(v, [1, 2, 0, 3]);
        move_item(&mut v, 3, 0);
        assert_eq!(v, [3, 1, 2, 0]);
        move_item(&mut v, 1, 99);
        assert_eq!(v, [3, 2, 0, 1], "clamped to the end");
        move_item(&mut v, 9, 0);
        assert_eq!(v, [3, 2, 0, 1], "nothing to move");
    }

    #[test]
    fn dropping_on_a_row_lands_before_or_after_it() {
        // Rows 0..4; dragging row 1.
        assert_eq!(
            drop_target(1, 3, false),
            2,
            "before row 3: row 1 leaves a gap"
        );
        assert_eq!(drop_target(1, 3, true), 3);
        assert_eq!(drop_target(1, 0, false), 0);
        assert_eq!(drop_target(1, 0, true), 1, "after row 0 is where it is");
        assert_eq!(drop_target(3, 1, true), 2);
        assert_eq!(drop_target(3, 1, false), 1);
    }

    #[test]
    fn value_edits_can_be_applied_twice() {
        let mut v = list(&["a", "b", "c"]);
        place_value(&mut v, "c", 0);
        place_value(&mut v, "c", 0);
        assert_eq!(v, list(&["c", "a", "b"]));
        // Applied again on a list the engine has added to meanwhile.
        let mut newer = list(&["a", "b", "c", "learned"]);
        place_value(&mut newer, "c", 0);
        assert_eq!(newer, list(&["c", "a", "b", "learned"]));
        place_value(&mut newer, "gone", 0);
        assert_eq!(newer, list(&["c", "a", "b", "learned"]));

        remove_value(&mut newer, "a");
        remove_value(&mut newer, "a");
        assert_eq!(newer, list(&["c", "b", "learned"]));

        add_value(&mut newer, "new");
        add_value(&mut newer, "new");
        assert_eq!(newer, list(&["c", "b", "learned", "new"]));
    }
}
