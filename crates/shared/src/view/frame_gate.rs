//! At most one pending animation frame for a redraw, and none while the window is
//! hidden. Browsers keep queued frame callbacks while a page is hidden and run them all
//! on its first visible frame; asking for one per data change would pile up thousands.

#[derive(Debug, Default)]
pub struct FrameGate {
    pending: bool,
}

impl FrameGate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Something changed. True: ask the browser for a frame now. False: one is already
    /// pending (it will draw the latest state), or the window is hidden (the redraw on
    /// becoming visible will).
    pub fn want_frame(&mut self, hidden: bool) -> bool {
        if self.pending || hidden {
            return false;
        }
        self.pending = true;
        true
    }

    /// The frame ran (and drew); the next change may ask for another.
    pub fn frame_ran(&mut self) {
        self.pending = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_frame_at_a_time() {
        let mut gate = FrameGate::new();
        assert!(gate.want_frame(false));
        assert!(!gate.want_frame(false), "already pending");
        assert!(!gate.want_frame(false));
        gate.frame_ran();
        assert!(gate.want_frame(false));
    }

    #[test]
    fn nothing_is_queued_while_hidden() {
        let mut gate = FrameGate::new();
        for _ in 0..14_000 {
            assert!(!gate.want_frame(true));
        }
        assert!(gate.want_frame(false), "visible again: one frame");
        assert!(!gate.want_frame(false));
    }
}
