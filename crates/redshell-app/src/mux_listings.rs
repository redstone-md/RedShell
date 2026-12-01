//! The last known tmux / screen sessions of each multiplexer target
//! (`local`, `ssh:<host>`), shared by the session manager and the sidebar of
//! every window. Both show what is known right away while a listing runs in
//! the background, and a failed listing keeps the sessions listed before it.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use gpui::App;
use redshell_core::LaunchProfile;
use redshell_core::settings::MultiplexerSettings;
use redshell_remote::{MuxListing, MuxTarget, NotInstalled, SshProvider};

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
    /// Asked for while a listing ran (say, after a kill), so that one may be
    /// out of date: list again when it ends.
    again: bool,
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

    /// Marks a listing of `key` as running; `false` if one already is, which
    /// then lists again once it ends.
    fn start(&mut self, key: &str) -> bool {
        let target = self.targets.entry(key.to_owned()).or_default();
        target.again = target.refreshing;
        !std::mem::replace(&mut target.refreshing, true)
    }

    /// Records the result of a listing; `true` when it should run again.
    fn finish(&mut self, key: &str, result: anyhow::Result<Vec<MuxListing>>, now: Instant) -> bool {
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
        std::mem::take(&mut target.again)
    }
}

/// Lists the sessions on `key` in the background (after the listing already
/// running, if there is one) and redraws every window when they arrive.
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
            if cx.global_mut::<AppState>().mux_listings.finish(&key, result, Instant::now()) {
                refresh(&key, cx);
            }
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

/// An SSH host whose sessions the sidebar shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarHost {
    pub name: String,
    /// A tab is open on the host, so the timer keeps its listing fresh.
    /// Other hosts are listed only when the user shows the section.
    pub in_use: bool,
}

impl SidebarHost {
    /// Its target key, as [`AppState::mux_client`] takes it.
    pub fn key(&self) -> String {
        format!("ssh:{}", self.name)
    }
}

/// The SSH hosts the sidebar lists sessions for, by name: every host a tab
/// runs on (`open` holds the profiles of all open panes: SSH tabs and tmux
/// or screen sessions there, attached either way), and every host set up
/// to `attach_session`.
pub fn sidebar_hosts<'a>(
    open: impl IntoIterator<Item = &'a LaunchProfile>,
    settings: &MultiplexerSettings,
    ssh: &SshProvider,
) -> Vec<SidebarHost> {
    let configured = ssh.hosts().iter().filter(|p| p.host.attach_session.is_some());
    let mut hosts: BTreeMap<String, bool> = configured.map(|p| (p.host.name.clone(), false)).collect();
    for profile in open {
        if let Some(MuxTarget::Remote(p)) = MuxTarget::of_profile(profile, settings, ssh) {
            hosts.insert(p.host.name, true);
        }
    }
    hosts.into_iter().map(|(name, in_use)| SidebarHost { name, in_use }).collect()
}

#[cfg(test)]
mod tests {
    use redshell_core::settings::{MultiplexerKind, SshHost, SshSettings};
    use redshell_core::{CommandSpec, LaunchKind};
    use redshell_remote::{MuxClient, MuxSession};

    use super::*;

    #[test]
    fn sidebar_hosts_are_those_in_use_and_those_that_attach_a_session() {
        let host = |name: &str, attach: Option<&str>| SshHost {
            name: name.into(),
            host: format!("{name}.example.com"),
            attach_session: attach.map(Into::into),
            ..Default::default()
        };
        let hosts = vec![host("idle", None), host("dev", Some("main")), host("prod", None), host("db", None)];
        let ssh = SshProvider::new(&SshSettings { hosts, import_ssh_config: false, ..Default::default() });
        let settings = MultiplexerSettings::default();
        let profile = |id: &str, kind| LaunchProfile {
            id: id.into(),
            kind,
            command: CommandSpec::new("ssh"),
            ..Default::default()
        };
        let prod =
            MuxClient::new(MuxTarget::Remote(Box::new(ssh.find("prod").unwrap().clone())), MultiplexerKind::Tmux);
        let open = [
            profile("ssh:db", LaunchKind::Ssh),
            prod.attach_profile("work"),
            profile("tmux-native:ssh:db:main", LaunchKind::Multiplexer),
            profile("ssh:gone", LaunchKind::Ssh),
            profile("shell:bash", LaunchKind::Shell),
        ];

        let listed = sidebar_hosts(&open, &settings, &ssh);
        let listed: Vec<_> = listed.iter().map(|h| (h.name.as_str(), h.in_use)).collect();
        assert_eq!(listed, [("db", true), ("dev", false), ("prod", true)]);
    }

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
        assert!(listings.finish("ssh:box", Ok(vec![session("main")]), now), "asked for meanwhile");
        assert!(listings.start("ssh:box"));
        assert!(!listings.finish("ssh:box", Err(anyhow::anyhow!("Connection timed out")), now));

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
