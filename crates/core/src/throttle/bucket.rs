//! Token bucket arithmetic. Pure: the caller passes the current time in, so tests need no sleeping.

use std::time::Duration;

/// Tokens are counted in millionths of a byte so refills at any rate stay exact integers.
const MICRO: u128 = 1_000_000;

/// How many bytes a `try_take` granted, or how long to wait before asking again.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Take {
    Granted(usize),
    Wait(Duration),
}

pub(crate) struct Bucket {
    /// Bytes per second.
    rate: u64,
    tokens_micro: u128,
    last: Duration,
}

impl Bucket {
    /// Starts empty: a fresh limit must not grant a free burst on top of the rate, or short
    /// downloads would finish faster than the limit allows.
    pub fn new(rate: u64, now: Duration) -> Bucket {
        Bucket { rate: rate.max(1), tokens_micro: 0, last: now }
    }

    /// One second of the rate, but never below one read block, so a single block can always
    /// be granted eventually even at very low rates.
    pub fn capacity(&self) -> u64 {
        self.rate.max(crate::constants::READ_BLOCK as u64)
    }

    fn capacity_micro(&self) -> u128 {
        u128::from(self.capacity()) * MICRO
    }

    fn refill(&mut self, now: Duration) {
        // A clock that steps back adds nothing instead of underflowing.
        let elapsed = now.saturating_sub(self.last);
        self.last = self.last.max(now);
        let gained = elapsed.as_micros() * u128::from(self.rate);
        self.tokens_micro = (self.tokens_micro + gained).min(self.capacity_micro());
    }

    /// Switches to a new rate without forgetting what was saved up under the old one
    /// (beyond what the new capacity can hold).
    pub fn set_rate(&mut self, rate: u64, now: Duration) {
        self.refill(now);
        self.rate = rate.max(1);
        self.tokens_micro = self.tokens_micro.min(self.capacity_micro());
    }

    /// Whole bytes available at `now`.
    #[cfg(test)]
    pub fn available(&mut self, now: Duration) -> u64 {
        self.refill(now);
        (self.tokens_micro / MICRO) as u64
    }

    /// Takes `n` bytes (at most one capacity's worth, so a request bigger than the bucket
    /// can be served in pieces instead of waiting forever), or says how long until it can.
    pub fn try_take(&mut self, n: usize, now: Duration) -> Take {
        self.refill(now);
        let want = (n as u128).min(u128::from(self.capacity()));
        let want_micro = want * MICRO;
        if self.tokens_micro >= want_micro {
            self.tokens_micro -= want_micro;
            return Take::Granted(want as usize);
        }
        let missing = want_micro - self.tokens_micro;
        let rate = u128::from(self.rate);
        // Round up so the retry finds the tokens there instead of coming a hair early.
        let micros = missing.div_ceil(rate).max(1);
        Take::Wait(Duration::from_micros(u64::try_from(micros).unwrap_or(u64::MAX)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn bucket_refills_at_rate() {
        let mut b = Bucket::new(1000, at(0));
        assert_eq!(b.available(at(0)), 0, "starts empty");
        assert_eq!(b.available(at(500)), 500);
        assert_eq!(b.try_take(500, at(500)), Take::Granted(500));
        assert_eq!(b.available(at(500)), 0);
        assert_eq!(b.available(at(750)), 250);
    }

    #[test]
    fn waits_for_exactly_the_missing_tokens() {
        let mut b = Bucket::new(1000, at(0));
        assert_eq!(b.try_take(100, at(0)), Take::Wait(at(100)));
        assert_eq!(b.try_take(100, at(100)), Take::Granted(100));
    }

    #[test]
    fn capacity_is_one_second_but_at_least_one_block() {
        let fast = Bucket::new(1_000_000, at(0));
        assert_eq!(fast.capacity(), 1_000_000);
        let slow = Bucket::new(10, at(0));
        assert_eq!(slow.capacity(), crate::constants::READ_BLOCK as u64);
    }

    #[test]
    fn idle_time_saves_at_most_one_capacity() {
        let mut b = Bucket::new(1000, at(0));
        assert_eq!(b.available(at(60_000)), b.capacity());
    }

    #[test]
    fn oversized_request_is_granted_in_capacity_sized_pieces() {
        let mut b = Bucket::new(100_000, at(0));
        let cap = b.capacity() as usize;
        assert_eq!(b.try_take(cap * 3, at(1000)), Take::Granted(cap));
    }

    #[test]
    fn changing_the_rate_keeps_savings_up_to_the_new_capacity() {
        let mut b = Bucket::new(1_000_000, at(0));
        assert_eq!(b.available(at(1000)), 1_000_000);
        b.set_rate(100_000, at(1000));
        assert_eq!(b.available(at(1000)), 100_000);
        b.set_rate(200_000, at(1000));
        assert_eq!(b.available(at(1500)), 200_000);
    }

    #[test]
    fn a_clock_stepping_back_does_not_underflow() {
        let mut b = Bucket::new(1000, at(1000));
        assert_eq!(b.available(at(500)), 0);
        assert_eq!(b.available(at(1500)), 500);
    }
}
