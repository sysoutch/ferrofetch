//! Deterministic content so tests can compare downloaded bytes with the source.

/// Multiplier that spreads neighbouring offsets across the byte range.
const SPREAD: usize = 31;

/// `len` bytes that differ by seed and by position (so a shifted range is detectable).
pub fn pattern_bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(SPREAD) ^ (i >> 8)).wrapping_add(seed as usize) as u8)
        .collect()
}
