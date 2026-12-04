//! Fans a session's output out to its attached clients without ever
//! waiting for one.
//!
//! Every client gets a bounded queue. The PTY reader pushes with
//! `try_send`; a client whose queue is full is dropped from the hub, sees
//! its queue end, and comes back with a fresh snapshot. So a slow phone on
//! a bad network never holds up the program or the other clients, and its
//! backlog is bounded.

use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::mpsc;

/// Chunks a client may have queued before it is dropped and resynced.
const QUEUE: usize = 32;

#[derive(Debug, Clone)]
pub enum Feed {
    /// Program output; `end` is the output offset just past these bytes.
    Output {
        end: u64,
        bytes: Arc<[u8]>,
    },
    Resized {
        cols: u16,
        rows: u16,
    },
    /// The program left the alternate screen, after the output that did.
    /// A client that joined while it was up has no normal screen behind it.
    LeftAltScreen,
}

#[derive(Default)]
pub struct OutputHub {
    /// `None` once the session is gone.
    subscribers: Mutex<Option<Vec<mpsc::Sender<Feed>>>>,
}

impl OutputHub {
    pub fn new() -> Self {
        Self { subscribers: Mutex::new(Some(Vec::new())) }
    }

    /// A queue that receives everything published from now on. It ends
    /// when the client falls behind or the session goes away.
    pub fn subscribe(&self) -> mpsc::Receiver<Feed> {
        let (tx, rx) = mpsc::channel(QUEUE);
        if let Some(subscribers) = self.subscribers.lock().as_mut() {
            subscribers.push(tx);
        }
        rx
    }

    pub fn publish(&self, feed: Feed) {
        if let Some(subscribers) = self.subscribers.lock().as_mut() {
            subscribers.retain(|tx| tx.try_send(feed.clone()).is_ok());
        }
    }

    /// Ends every queue for good.
    pub fn close(&self) {
        self.subscribers.lock().take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(end: u64) -> Feed {
        Feed::Output { end, bytes: Arc::from(&b"x"[..]) }
    }

    #[tokio::test]
    async fn a_full_queue_is_dropped_and_others_keep_going() {
        let hub = OutputHub::new();
        let mut slow = hub.subscribe();
        let mut fast = hub.subscribe();
        for end in 1..=QUEUE as u64 + 1 {
            hub.publish(output(end));
            assert!(matches!(fast.recv().await, Some(Feed::Output { end: e, .. }) if e == end));
        }
        let mut drained = 0;
        while slow.recv().await.is_some() {
            drained += 1;
        }
        assert_eq!(drained, QUEUE, "the slow queue ends after what it held");
        hub.close();
        assert!(fast.recv().await.is_none());
        assert!(hub.subscribe().recv().await.is_none(), "nothing after close");
    }
}
