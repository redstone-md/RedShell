//! Exponential backoff after failed sign-ins, per client IP and per user.
//!
//! The first [`FREE_FAILURES`] failures cost nothing; after that each
//! attempt has to wait 1 s, 2 s, 4 s, … (at most [`MAX_DELAY`]) after the
//! previous failure. A success clears the key, and a key with no failure
//! for a day is forgotten. Entries are dropped lazily, so an idle server
//! does no work.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

const FREE_FAILURES: u32 = 3;
const MAX_DELAY: Duration = Duration::from_secs(15 * 60);
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// Beyond this many keys, forgotten ones are swept on the next failure.
const SWEEP_AT: usize = 10_000;

#[derive(Debug, Clone, Copy)]
struct Entry {
    failures: u32,
    last: Instant,
}

impl Entry {
    fn delay(self) -> Duration {
        match self.failures.checked_sub(FREE_FAILURES) {
            None => Duration::ZERO,
            Some(extra) => Duration::from_secs(1u64 << extra.min(20)).min(MAX_DELAY),
        }
    }
}

#[derive(Default)]
pub struct Limiter {
    entries: Mutex<HashMap<String, Entry>>,
}

impl Limiter {
    /// `Err(wait)` while `key` has to wait before the next attempt.
    pub fn check(&self, key: &str, now: Instant) -> Result<(), Duration> {
        let entries = self.entries.lock();
        let Some(entry) = entries.get(key) else { return Ok(()) };
        let ready = entry.last + entry.delay();
        if now < ready { Err(ready - now) } else { Ok(()) }
    }

    pub fn failure(&self, key: &str, now: Instant) {
        let mut entries = self.entries.lock();
        if entries.len() >= SWEEP_AT {
            entries.retain(|_, e| now.duration_since(e.last) < FORGET_AFTER);
        }
        let entry = entries.entry(key.to_owned()).or_insert(Entry { failures: 0, last: now });
        if now.duration_since(entry.last) >= FORGET_AFTER {
            entry.failures = 0;
        }
        entry.failures += 1;
        entry.last = now;
    }

    pub fn success(&self, key: &str) {
        self.entries.lock().remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_exponentially_and_resets() {
        let limiter = Limiter::default();
        let t0 = Instant::now();
        for _ in 0..FREE_FAILURES {
            assert!(limiter.check("ip:a", t0).is_ok());
            limiter.failure("ip:a", t0);
        }
        assert_eq!(limiter.check("ip:a", t0), Err(Duration::from_secs(1)));
        assert!(limiter.check("ip:a", t0 + Duration::from_secs(1)).is_ok());
        limiter.failure("ip:a", t0 + Duration::from_secs(1));
        assert_eq!(limiter.check("ip:a", t0 + Duration::from_secs(1)), Err(Duration::from_secs(2)));
        assert!(limiter.check("ip:b", t0).is_ok(), "keys are independent");
        for _ in 0..40 {
            limiter.failure("ip:a", t0);
        }
        assert_eq!(limiter.check("ip:a", t0), Err(MAX_DELAY));
        assert!(limiter.check("ip:a", t0 + FORGET_AFTER).is_ok());
        limiter.success("ip:a");
        assert!(limiter.check("ip:a", t0).is_ok());
    }
}
