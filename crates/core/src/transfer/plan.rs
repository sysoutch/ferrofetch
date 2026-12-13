//! Splitting a file of known size into byte ranges, one per connection.

use serde::{Deserialize, Serialize};

use crate::constants::MIN_CHUNK_SIZE;

/// One byte range of the file. `end` is inclusive, as in HTTP `Range` headers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChunkRange {
    pub start: u64,
    pub end: u64,
    /// Bytes of this range already on disk, contiguous from `start`.
    pub done: u64,
}

impl ChunkRange {
    /// Bytes the range spans. Saturating, because the single-connection path uses an
    /// open-ended range (`end == u64::MAX`) purely for counting.
    pub fn size(&self) -> u64 {
        self.end.saturating_sub(self.start).saturating_add(1)
    }

    /// Absolute file offset of the first byte still missing.
    pub fn next_offset(&self) -> u64 {
        self.start + self.done
    }

    /// Bytes still missing.
    pub fn remaining(&self) -> u64 {
        self.size().saturating_sub(self.done)
    }

    pub fn is_complete(&self) -> bool {
        self.remaining() == 0
    }
}

pub struct ChunkPlan {
    pub chunks: Vec<ChunkRange>,
}

/// Splits `total` bytes into up to `max_chunks` contiguous ranges of near-equal size,
/// none smaller than `MIN_CHUNK_SIZE` (a smaller file gets one range).
/// An empty file has no ranges at all.
pub fn plan_chunks(total: u64, max_chunks: u8) -> ChunkPlan {
    if total == 0 {
        return ChunkPlan { chunks: Vec::new() };
    }
    let fit = (total / MIN_CHUNK_SIZE).max(1);
    let count = fit.min(u64::from(max_chunks.max(1)));
    let chunks = (0..count)
        .map(|i| ChunkRange {
            start: boundary(total, count, i),
            end: boundary(total, count, i + 1) - 1,
            done: 0,
        })
        .collect();
    ChunkPlan { chunks }
}

/// Start of range `i` of `count`; computed in 128 bits so huge files cannot overflow.
fn boundary(total: u64, count: u64, i: u64) -> u64 {
    (u128::from(total) * u128::from(i) / u128::from(count)) as u64
}

/// True when `chunks` tile `0..total` exactly, in order, with no claimed progress past
/// any range's end. A state file that fails this is not trusted.
pub fn covers_exactly(chunks: &[ChunkRange], total: u64) -> bool {
    let mut next = 0u64;
    for c in chunks {
        if c.start != next || c.end < c.start || c.done > c.size() {
            return false;
        }
        next = match c.end.checked_add(1) {
            Some(n) => n,
            None => return false,
        };
    }
    !chunks.is_empty() && next == total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_layouts() {
        let plan = plan_chunks(5 << 20, 3).chunks;
        assert!(covers_exactly(&plan, 5 << 20));
        assert!(!covers_exactly(&plan, (5 << 20) + 1));
        assert!(!covers_exactly(&[], 0));

        let mut gap = plan.clone();
        gap[1].start += 1;
        assert!(!covers_exactly(&gap, 5 << 20));

        let mut overdone = plan.clone();
        overdone[0].done = overdone[0].size() + 1;
        assert!(!covers_exactly(&overdone, 5 << 20));
    }

    #[test]
    fn range_arithmetic() {
        let c = ChunkRange { start: 10, end: 19, done: 4 };
        assert_eq!((c.size(), c.next_offset(), c.remaining()), (10, 14, 6));
        assert!(!c.is_complete());
        let open = ChunkRange { start: 0, end: u64::MAX, done: 5 };
        assert_eq!(open.size(), u64::MAX);
        assert!(!open.is_complete());
    }
}
