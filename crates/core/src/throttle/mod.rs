//! Bandwidth limiting. This is the pass-through version; the real limiter replaces it.

/// Shared speed limiter every transfer asks before using the network.
pub struct Limiter;

impl Limiter {
    pub fn unlimited() -> Self {
        Limiter
    }

    /// Waits until `n` bytes may be used. Never waits while unlimited.
    pub async fn take(&self, _n: usize) {}
}
