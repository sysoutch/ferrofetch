//! Live figures of one running transfer: the transfer writes them lock-free, the engine
//! reads them on its progress tick and turns them into a speed and an ETA.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};

use ferrofetch_shared::{LinkInfo, ProgressTick};
use tokio::time::Instant;

use crate::constants::SPEED_SMOOTHING_PERCENT;
use crate::transfer::ProgressSink;

/// Stands for "size unknown" in the atomic total.
const NO_TOTAL: u64 = u64::MAX;
const PERCENT: u64 = 100;

pub(crate) struct LinkProgress {
    bytes: AtomicU64,
    total: AtomicU64,
    connections: AtomicU8,
    /// False until the current attempt reported anything, so a fresh attempt does not
    /// flash the row back to zero before it has re-counted the bytes already on disk.
    reported: AtomicBool,
}

impl LinkProgress {
    pub fn new() -> LinkProgress {
        LinkProgress {
            bytes: AtomicU64::new(0),
            total: AtomicU64::new(NO_TOTAL),
            connections: AtomicU8::new(0),
            reported: AtomicBool::new(false),
        }
    }

    /// Each attempt reports its bytes from zero, including what a resume found on disk.
    pub fn new_attempt(&self) {
        self.bytes.store(0, Ordering::SeqCst);
        self.reported.store(false, Ordering::SeqCst);
    }

    /// Bytes of the current attempt, or `None` while it has reported nothing yet.
    pub fn bytes(&self) -> Option<u64> {
        self.reported.load(Ordering::SeqCst).then(|| self.bytes.load(Ordering::SeqCst))
    }

    pub fn total(&self) -> Option<u64> {
        Some(self.total.load(Ordering::SeqCst)).filter(|t| *t != NO_TOTAL)
    }

    pub fn connections(&self) -> u8 {
        self.connections.load(Ordering::SeqCst)
    }
}

impl ProgressSink for LinkProgress {
    fn add(&self, bytes: u64) {
        self.bytes.fetch_add(bytes, Ordering::SeqCst);
        self.reported.store(true, Ordering::SeqCst);
    }

    fn set_total(&self, total: Option<u64>) {
        self.total.store(total.unwrap_or(NO_TOTAL), Ordering::SeqCst);
        self.reported.store(true, Ordering::SeqCst);
    }

    fn set_connections(&self, n: u8) {
        self.connections.store(n, Ordering::SeqCst);
    }

    fn set_loaded(&self, bytes: u64) {
        self.bytes.store(bytes, Ordering::SeqCst);
        self.reported.store(true, Ordering::SeqCst);
    }
}

/// Smoothed bytes per second from successive byte counts.
pub(crate) struct SpeedMeter {
    last: Option<(u64, Instant)>,
    speed: u64,
}

impl SpeedMeter {
    pub fn new() -> SpeedMeter {
        SpeedMeter { last: None, speed: 0 }
    }

    pub fn sample(&mut self, bytes: u64, now: Instant) -> u64 {
        if let Some((before, at)) = self.last {
            let secs = now.saturating_duration_since(at).as_secs_f64();
            if secs > 0.0 {
                // A new attempt can restart the count lower; that is not negative speed.
                let fresh = (bytes.saturating_sub(before) as f64 / secs) as u64;
                self.speed = (fresh * SPEED_SMOOTHING_PERCENT
                    + self.speed * (PERCENT - SPEED_SMOOTHING_PERCENT))
                    / PERCENT;
            }
        }
        self.last = Some((bytes, now));
        self.speed
    }
}

/// Seconds left at the current speed; unknown without a size or while nothing moves.
pub(crate) fn eta(size: Option<u64>, loaded: u64, speed: u64) -> Option<u64> {
    let size = size?;
    (speed > 0).then(|| size.saturating_sub(loaded).div_ceil(speed))
}

/// Copies the live figures into the link and returns its tick. The second value is true
/// when the size became known or changed, which goes out as a link update, not a tick.
pub(crate) fn update(
    link: &mut LinkInfo,
    live: &LinkProgress,
    meter: &mut SpeedMeter,
    now: Instant,
) -> (ProgressTick, bool) {
    if let Some(bytes) = live.bytes() {
        link.bytes_loaded = bytes;
    }
    let size_changed = match live.total() {
        Some(total) if link.size != Some(total) => {
            link.size = Some(total);
            true
        }
        _ => false,
    };
    link.speed_bps = meter.sample(link.bytes_loaded, now);
    link.eta_secs = eta(link.size, link.bytes_loaded, link.speed_bps);
    link.connections = live.connections();
    let tick = ProgressTick {
        id: link.id,
        bytes_loaded: link.bytes_loaded,
        speed_bps: link.speed_bps,
        eta_secs: link.eta_secs,
        connections: link.connections,
    };
    (tick, size_changed)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn speed_is_smoothed_and_never_negative() {
        let start = Instant::now();
        let mut m = SpeedMeter::new();
        assert_eq!(m.sample(0, start), 0);
        // 1000 bytes in one second: 30 % of 1000.
        assert_eq!(m.sample(1000, start + Duration::from_secs(1)), 300);
        // The count restarting lower counts as no progress.
        assert_eq!(m.sample(10, start + Duration::from_secs(2)), 210);
    }

    #[test]
    fn eta_needs_size_and_speed() {
        assert_eq!(eta(Some(1000), 400, 100), Some(6));
        assert_eq!(eta(Some(1000), 401, 100), Some(6));
        assert_eq!(eta(None, 400, 100), None);
        assert_eq!(eta(Some(1000), 400, 0), None);
    }

    #[test]
    fn a_new_attempt_reports_nothing_until_it_counts() {
        let p = LinkProgress::new();
        p.add(50);
        assert_eq!(p.bytes(), Some(50));
        p.new_attempt();
        assert_eq!(p.bytes(), None);
        p.add(20);
        assert_eq!(p.bytes(), Some(20));
    }

    #[test]
    fn a_set_count_replaces_the_sum_and_counts_as_reported() {
        let p = LinkProgress::new();
        p.add(50);
        p.set_loaded(30);
        assert_eq!(p.bytes(), Some(30));
        p.new_attempt();
        p.set_loaded(0);
        assert_eq!(p.bytes(), Some(0));
    }
}
