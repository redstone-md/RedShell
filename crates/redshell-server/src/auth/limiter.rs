//! Exponential backoff after failed sign-ins, per client IP and per user.
//!
//! The first [`FREE_FAILURES`] failures cost nothing; after that each
//! attempt has to wait 1 s, 2 s, 4 s, … (at most the limiter's
//! `max_delay`) after the previous failure. A success clears the key, and a key with no failure
//! for a day is forgotten. Entries are dropped lazily, so an idle server
//! does no work. At most [`MAX_KEYS`] are kept: when they are all taken,
//! the tenth that failed least recently is forgotten.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

const FREE_FAILURES: u32 = 3;
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// Beyond this many keys, forgotten ones are swept on the next failure; the
/// next sweep waits until there are twice as many as the sweep left.
const SWEEP_AT: usize = 10_000;
/// Most keys kept, whatever their age.
const MAX_KEYS: usize = 100_000;

#[derive(Debug, Clone, Copy)]
struct Entry {
    failures: u32,
    last: Instant,
}

impl Entry {
    fn delay(self, max: Duration) -> Duration {
        match self.failures.checked_sub(FREE_FAILURES) {
            None => Duration::ZERO,
            Some(extra) => Duration::from_secs(1u64 << extra.min(20)).min(max),
        }
    }
}

pub struct Limiter {
    entries: Mutex<Entries>,
    /// The longest wait a key can earn.
    max_delay: Duration,
}

#[derive(Default)]
struct Entries {
    map: HashMap<String, Entry>,
    /// Size at which the next failure sweeps forgotten keys.
    sweep_at: usize,
}

impl Entries {
    /// Makes room for `key` if it is new: forgotten keys go, and with every
    /// place still taken, the stalest tenth too.
    fn make_room(&mut self, key: &str, now: Instant) {
        if self.map.len() >= self.sweep_at.max(SWEEP_AT) {
            self.map.retain(|_, e| now.duration_since(e.last) < FORGET_AFTER);
            self.sweep_at = self.map.len() * 2;
        }
        if self.map.len() >= MAX_KEYS && !self.map.contains_key(key) {
            let mut lasts: Vec<Instant> = self.map.values().map(|e| e.last).collect();
            let (_, cutoff, _) = lasts.select_nth_unstable(MAX_KEYS / 10);
            let cutoff = *cutoff;
            self.map.retain(|_, e| e.last > cutoff);
        }
    }
}

impl Limiter {
    pub fn new(max_delay: Duration) -> Self {
        Self { entries: Mutex::default(), max_delay }
    }

    /// `Err(wait)` while `key` has to wait before the next attempt.
    pub fn check(&self, key: &str, now: Instant) -> Result<(), Duration> {
        let entries = self.entries.lock();
        let Some(entry) = entries.map.get(key) else { return Ok(()) };
        let ready = entry.last + entry.delay(self.max_delay);
        if now < ready { Err(ready - now) } else { Ok(()) }
    }

    pub fn failure(&self, key: &str, now: Instant) {
        let mut entries = self.entries.lock();
        entries.make_room(key, now);
        let entry = entries.map.entry(key.to_owned()).or_insert(Entry { failures: 0, last: now });
        if now.duration_since(entry.last) >= FORGET_AFTER {
            entry.failures = 0;
        }
        entry.failures += 1;
        entry.last = now;
    }

    pub fn success(&self, key: &str) {
        self.entries.lock().map.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backs_off_exponentially_and_resets() {
        const MAX_DELAY: Duration = Duration::from_secs(15 * 60);
        let limiter = Limiter::new(MAX_DELAY);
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

    #[test]
    fn keeps_a_bounded_number_of_keys() {
        let limiter = Limiter::new(Duration::from_secs(60));
        let t0 = Instant::now();
        let at = |i: usize| t0 + Duration::from_millis(i as u64);
        for i in 0..MAX_KEYS {
            limiter.failure(&format!("user:{i}"), at(i));
        }
        let last = MAX_KEYS - 1;
        for _ in 0..FREE_FAILURES {
            limiter.failure(&format!("user:{last}"), at(last));
        }
        limiter.failure("user:new", at(MAX_KEYS));
        let entries = limiter.entries.lock();
        assert!(entries.map.len() < MAX_KEYS && entries.map.len() >= MAX_KEYS * 8 / 10, "{}", entries.map.len());
        assert!(!entries.map.contains_key("user:0"), "the stalest keys made room");
        drop(entries);
        assert!(limiter.check(&format!("user:{last}"), at(last)).is_err(), "a recent backoff stays");
    }
}
