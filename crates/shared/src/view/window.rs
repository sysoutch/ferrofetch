//! Which rows of a long list exist in the page: those in view plus a few above and
//! below (the overscan), so scrolling never shows a gap before the next rows arrive.

/// The rows to build, `first..=last`, and the empty space above and below them.
/// An empty list gives `first == 1, last == 0`, so `first..=last` is empty.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub first: usize,
    pub last: usize,
    pub pad_top: f64,
    pub pad_bottom: f64,
}

impl Window {
    /// The row indices to build.
    pub fn rows(&self) -> std::ops::RangeInclusive<usize> {
        self.first..=self.last
    }
}

/// The window for a list of `total` rows of `row_h` pixels, scrolled to `scroll_top`
/// in a viewport `viewport_h` high, with `overscan` extra rows on each side.
pub fn visible_window(
    scroll_top: f64,
    viewport_h: f64,
    row_h: f64,
    total: usize,
    overscan: usize,
) -> Window {
    if total == 0 {
        return Window {
            first: 1,
            last: 0,
            pad_top: 0.0,
            pad_bottom: 0.0,
        };
    }
    // Before the styles are read the height may be zero; one pixel keeps the maths sane.
    let row_h = row_h.max(MIN_ROW_HEIGHT);
    let top = scroll_top.max(0.0);
    let last_row = total - 1;
    // A row cut by an edge is visible, so the bottom rounds up.
    let first_seen = ((top / row_h).floor() as usize).min(last_row);
    let last_seen = (((top + viewport_h.max(0.0)) / row_h).ceil() as usize)
        .saturating_sub(1)
        .clamp(first_seen, last_row);
    let first = first_seen.saturating_sub(overscan);
    let last = (last_seen + overscan).min(last_row);
    Window {
        first,
        last,
        pad_top: first as f64 * row_h,
        pad_bottom: (last_row - last) as f64 * row_h,
    }
}

/// Smallest row height the maths accepts, in pixels.
const MIN_ROW_HEIGHT: f64 = 1.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_math() {
        let w = visible_window(0.0, 300.0, 30.0, 10_000, 5);
        assert_eq!((w.first, w.last), (0, 14));
        assert_eq!(w.pad_top, 0.0);
        assert_eq!(w.pad_bottom, (10_000 - 15) as f64 * 30.0);

        // Scrolled to the end: the last row is built and nothing is left below.
        let end = 10_000.0 * 30.0 - 300.0;
        let w = visible_window(end, 300.0, 30.0, 10_000, 5);
        assert_eq!(w.last, 9_999);
        assert_eq!(w.pad_bottom, 0.0);
        assert_eq!(w.first, 9_990 - 5);
        assert_eq!(w.pad_top, w.first as f64 * 30.0);

        // In the middle, a row cut by the top edge still counts as visible.
        let w = visible_window(45.0, 300.0, 30.0, 10_000, 5);
        assert_eq!((w.first, w.last), (0, 16));
        let w = visible_window(3_015.0, 300.0, 30.0, 10_000, 5);
        assert_eq!((w.first, w.last), (95, 115));
    }

    #[test]
    fn window_edges() {
        // Nothing to show.
        let w = visible_window(0.0, 300.0, 30.0, 0, 5);
        assert!(w.rows().is_empty());
        assert_eq!((w.pad_top, w.pad_bottom), (0.0, 0.0));
        // Fewer rows than fit.
        let w = visible_window(0.0, 300.0, 30.0, 3, 5);
        assert_eq!((w.first, w.last, w.pad_bottom), (0, 2, 0.0));
        // Scrolled past the end (the list shrank): the last rows stay built.
        let w = visible_window(99_999.0, 300.0, 30.0, 20, 2);
        assert_eq!(w.last, 19);
        assert!(w.first <= 19);
        // A row height of zero (styles not read yet) does not divide by zero.
        let w = visible_window(0.0, 300.0, 0.0, 50, 5);
        assert!(w.last < 50);
    }
}
