//! The last known tmux / screen sessions of each multiplexer target
//! (`local`, `ssh:<host>`), shared by the session manager and the sidebar of
//! every window. Both show what is known right away while a listing runs in
//! the background, and a failed listing keeps the sessions listed before it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::App;
use redshell_remote::{MuxListing, NotInstalled};

use crate::state::AppState;

/// How long a target whose listing failed waits before the background
/// timer tries it again (an unreachable host, a key it does not accept).
const FAILURE_BACKOFF: Duration = Duration::from_secs(5 * 60);

/// Why a target's latest listing failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListingError {
    /// The multiplexer is not installed there.
    NotInstalled(String),
    Failed(String),
}

impl ListingError {
    pub fn message(&self) -> &str {
        match self {
            Self::NotInstalled(m) | Self::Failed(m) => m,
        }
    }
}

/// What is known about one target's sessions.
#[derive(Debug, Default)]
pub struct TargetListing {
    /// Sessions of the latest listing that succeeded; `None` until one has.
    pub sessions: Option<Vec<MuxListing>>,
    /// Why the latest listing failed, if it did.
    pub error: Option<ListingError>,
    /// A listing is running.
    pub refreshing: bool,
    /// When the latest listing ended.
    finished: Option<Instant>,
}

impl TargetListing {
    /// Whether a target polled every `interval` is due for a background
    /// listing at `now`. After a failure it waits at least [`FAILURE_BACKOFF`].
    fn due(&self, interval: Duration, now: Instant) -> bool {
        let wait = if self.error.is_some() { interval.max(FAILURE_BACKOFF) } else { interval };
        !self.refreshing && self.finished.is_none_or(|at| now.saturating_duration_since(at) >= wait)
    }
}

#[derive(Default)]
pub struct MuxListings {
    targets: HashMap<String, TargetListing>,
}

impl MuxListings {
    pub fn get(&self, key: &str) -> Option<&TargetListing> {
        self.targets.get(key)
    }

    /// Marks a listing of `key` as running; `false` if one already is.
    fn start(&mut self, key: &str) -> bool {
        let target = self.targets.entry(key.to_owned()).or_default();
        !std::mem::replace(&mut target.refreshing, true)
    }

    fn finish(&mut self, key: &str, result: anyhow::Result<Vec<MuxListing>>, now: Instant) {
        let target = self.targets.entry(key.to_owned()).or_default();
        target.refreshing = false;
        target.finished = Some(now);
        match result {
            Ok(sessions) => {
                target.sessions = Some(sessions);
                target.error = None;
            }
            Err(err) => {
                target.error = Some(match err.downcast_ref::<NotInstalled>() {
                    Some(missing) => ListingError::NotInstalled(missing.to_string()),
                    None => ListingError::Failed(format!("{err:#}")),
                });
            }
        }
    }
}

/// Lists the sessions on `key` in the background, unless that is already
/// happening, and redraws every window when they arrive.
pub fn refresh(key: &str, cx: &mut App) {
    let state = cx.global_mut::<AppState>();
    let Some(client) = state.mux_client(key) else { return };
    if !state.mux_listings.start(key) {
        return;
    }
    let key = key.to_owned();
    let task = cx.background_executor().spawn(async move { client.snapshot() });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            cx.global_mut::<AppState>().mux_listings.finish(&key, result, Instant::now());
            cx.refresh_windows();
        })
        .ok();
    })
    .detach();
}

/// [`refresh`] for the background timer: lists `key` only when a target
/// polled every `interval` is due.
pub fn refresh_if_due(key: &str, interval: Duration, cx: &mut App) {
    let listings = &cx.global::<AppState>().mux_listings;
    if listings.get(key).is_none_or(|target| target.due(interval, Instant::now())) {
        refresh(key, cx);
    }
}

#[cfg(test)]
mod tests {
    use redshell_remote::MuxSession;

    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    fn session(name: &str) -> MuxListing {
        let session = MuxSession { name: name.into(), windows: 1, attached: false, created: None };
        MuxListing { session, windows: Vec::new() }
    }

    #[test]
    fn a_failure_keeps_the_sessions_listed_before_it() {
        let mut listings = MuxListings::default();
        let now = Instant::now();
        assert!(listings.start("ssh:box"));
        assert!(!listings.start("ssh:box"), "one listing at a time");
        listings.finish("ssh:box", Ok(vec![session("main")]), now);
        assert!(listings.start("ssh:box"));
        listings.finish("ssh:box", Err(anyhow::anyhow!("Connection timed out")), now);

        let target = listings.get("ssh:box").unwrap();
        assert_eq!(target.sessions.as_deref(), Some(&[session("main")][..]));
        assert_eq!(target.error, Some(ListingError::Failed("Connection timed out".into())));
        assert!(!target.refreshing);
    }

    #[test]
    fn a_missing_multiplexer_is_told_apart() {
        let mut listings = MuxListings::default();
        let missing = NotInstalled("bash: line 1: tmux: command not found".into());
        listings.finish("ssh:box", Err(missing.into()), Instant::now());
        assert!(matches!(listings.get("ssh:box").unwrap().error, Some(ListingError::NotInstalled(_))));
    }

    #[test]
    fn listings_are_due_after_their_interval_and_failures_back_off() {
        let start = Instant::now();
        let mut target = TargetListing::default();
        assert!(target.due(MINUTE, start), "never listed");

        target.refreshing = true;
        assert!(!target.due(MINUTE, start), "already listing");

        target = TargetListing { finished: Some(start), ..Default::default() };
        assert!(!target.due(MINUTE, start + MINUTE / 2));
        assert!(target.due(MINUTE, start + MINUTE));

        target.error = Some(ListingError::Failed("Permission denied".into()));
        assert!(!target.due(MINUTE, start + 4 * MINUTE));
        assert!(target.due(MINUTE, start + 5 * MINUTE));
    }
}
