//! Password checks take turns: one Argon2 hash at a time per queue (each
//! takes 19 MiB, and a burst of guesses must meet the backoff the guess
//! before earned). A queue with too many waiting turns newcomers away at
//! once, so a flood cannot hold the server's memory and tasks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::{Semaphore, SemaphorePermit};

use super::AuthError;

/// What a client turned away is told to wait.
const BUSY_RETRY: Duration = Duration::from_secs(2);

pub struct PasswordQueue {
    turn: Semaphore,
    waiting: AtomicUsize,
    max_waiting: usize,
}

impl PasswordQueue {
    pub fn new(max_waiting: usize) -> Self {
        Self { turn: Semaphore::new(1), waiting: AtomicUsize::new(0), max_waiting }
    }

    /// Waits for this caller's turn, held until the permit drops; refused
    /// (`rate_limited`) while `max_waiting` callers wait already.
    pub async fn enter(&self) -> Result<SemaphorePermit<'_>, AuthError> {
        if self.waiting.fetch_add(1, Ordering::AcqRel) >= self.max_waiting {
            self.waiting.fetch_sub(1, Ordering::AcqRel);
            return Err(AuthError::RateLimited(BUSY_RETRY));
        }
        // Counted out on every exit, a caller that gave up waiting too.
        let _waiting = Waiting(&self.waiting);
        Ok(self.turn.acquire().await.map_err(anyhow::Error::from)?)
    }
}

struct Waiting<'a>(&'a AtomicUsize);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn a_full_queue_turns_newcomers_away() {
        let queue = Arc::new(PasswordQueue::new(2));
        let turn = queue.enter().await.unwrap();
        let waiters: Vec<_> = (0..2)
            .map(|_| {
                let queue = queue.clone();
                tokio::spawn(async move { queue.enter().await.map(drop).is_ok() })
            })
            .collect();
        while queue.waiting.load(Ordering::Acquire) < 2 {
            tokio::task::yield_now().await;
        }
        assert!(matches!(queue.enter().await, Err(AuthError::RateLimited(_))));
        drop(turn);
        for waiter in waiters {
            assert!(waiter.await.unwrap(), "those in line get their turn");
        }
        assert!(queue.enter().await.is_ok());
    }
}
