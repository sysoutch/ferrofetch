//! The startup-warnings banner. Every snapshot carries the engine's warnings again; a
//! line the user dismissed stays dismissed, and only a line not seen before brings the
//! banner back.

use std::collections::HashSet;

#[derive(Default)]
pub struct StartupWarnings {
    dismissed: HashSet<String>,
}

impl StartupWarnings {
    pub fn new() -> Self {
        Self::default()
    }

    /// The lines of `reported` to show: those not dismissed, in their order.
    pub fn shown(&self, reported: &[String]) -> Vec<String> {
        reported
            .iter()
            .filter(|line| !self.dismissed.contains(*line))
            .cloned()
            .collect()
    }

    /// The user closed the banner showing `lines`.
    pub fn dismiss(&mut self, lines: &[String]) {
        self.dismissed.extend(lines.iter().cloned());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn dismissed_lines_stay_dismissed_and_new_ones_show() {
        let mut warnings = StartupWarnings::new();
        let first = lines(&["a row could not be read"]);
        assert_eq!(warnings.shown(&first), first);
        warnings.dismiss(&first);
        assert!(
            warnings.shown(&first).is_empty(),
            "a resync brings the same line again"
        );
        let later = lines(&["a row could not be read", "the last save failed"]);
        assert_eq!(warnings.shown(&later), lines(&["the last save failed"]));
        assert!(warnings.shown(&[]).is_empty());
    }
}
