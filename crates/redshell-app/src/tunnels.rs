//! The SSH hosts' port forwards as background tunnels, app-wide (a GPUI
//! global): which run, how each is doing, starting and stopping them.
//!
//! Each tunnel is an `ssh -N` process (see [`redshell_remote::tunnel`]); its
//! password, if it needs one, is asked for in the active window. Tunnels
//! start when the user asks, or with RedShell for forwards marked
//! `auto_start`, and never restart by themselves. A tunnel whose forward is
//! edited or removed is stopped, and quitting stops them all.
//!
//! Windows follow the changes from [`Tunnels::take_changes`] (one consumer)
//! to repaint and announce them. Each change carries the state it is
//! about: by the time it is handled the tunnel may have moved on.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{App, Global};
use redshell_core::settings::PortForward;
use redshell_remote::{Timing, Tunnel, TunnelState, forward_args};

use crate::state::AppState;

/// One forward of one host: the host's name and ssh's arguments for the
/// forward, so a forward edited while it runs no longer matches its tunnel.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TunnelKey {
    pub host: String,
    args: [String; 2],
}

impl TunnelKey {
    pub fn new(host: &str, forward: &PortForward) -> Self {
        Self { host: host.to_owned(), args: forward_args(forward) }
    }

    /// A string naming it, for picker items.
    pub fn id(&self) -> String {
        format!("{} {} {}", self.args[0], self.args[1], self.host)
    }
}

/// A forward of a host and the state of its tunnel.
#[derive(Debug, Clone)]
pub struct TunnelEntry {
    pub key: TunnelKey,
    pub forward: PortForward,
    pub state: TunnelState,
}

pub struct Tunnels {
    running: HashMap<TunnelKey, Tunnel>,
    /// Tunnels that came up at least once: only the first time is announced.
    announced: HashSet<TunnelKey>,
    changes: UnboundedSender<(TunnelKey, TunnelState)>,
    receiver: Option<UnboundedReceiver<(TunnelKey, TunnelState)>>,
}

impl Global for Tunnels {}

impl Tunnels {
    pub fn init(cx: &mut App) {
        let (changes, receiver) = unbounded();
        cx.set_global(Self { running: HashMap::new(), announced: HashSet::new(), changes, receiver: Some(receiver) });
    }

    /// Each tunnel's new states as they come; the first caller gets them.
    pub fn take_changes(cx: &mut App) -> Option<UnboundedReceiver<(TunnelKey, TunnelState)>> {
        cx.global_mut::<Self>().receiver.take()
    }

    pub fn state(&self, key: &TunnelKey) -> TunnelState {
        self.running.get(key).map_or(TunnelState::Stopped, Tunnel::state)
    }

    /// Every forward of every host, in the order of the hosts, with its state.
    pub fn entries(cx: &App) -> Vec<TunnelEntry> {
        let tunnels = cx.global::<Self>();
        cx.global::<AppState>()
            .ssh
            .hosts()
            .iter()
            .flat_map(|profile| profile.host.forwards.iter().map(|forward| (&profile.host.name, forward)))
            .map(|(host, forward)| {
                let key = TunnelKey::new(host, forward);
                TunnelEntry { state: tunnels.state(&key), key, forward: forward.clone() }
            })
            .collect()
    }

    /// The forwards of host `name` and their states.
    pub fn of_host(name: &str, cx: &App) -> Vec<TunnelEntry> {
        Self::entries(cx).into_iter().filter(|e| e.key.host == name).collect()
    }

    /// How many of host `name`'s tunnels are up.
    pub fn up_on(name: &str, cx: &App) -> usize {
        let tunnels = cx.global::<Self>();
        tunnels.running.iter().filter(|(key, tunnel)| key.host == name && tunnel.state() == TunnelState::Up).count()
    }

    /// Stops the tunnel of `key` if it runs, otherwise (re)starts it.
    pub fn toggle(key: &TunnelKey, cx: &mut App) {
        if cx.global::<Self>().state(key).is_active() {
            cx.global_mut::<Self>().stop(key);
        } else if let Some(entry) = Self::entries(cx).into_iter().find(|e| e.key == *key) {
            Self::start(&entry, cx);
        }
    }

    fn start(entry: &TunnelEntry, cx: &mut App) {
        let Some(ssh) = cx.global::<AppState>().ssh.find(&entry.key.host).cloned() else { return };
        let tunnels = cx.global_mut::<Self>();
        let (changes, key) = (tunnels.changes.clone(), entry.key.clone());
        let tunnel = Tunnel::start(ssh, &entry.forward, Timing::default(), move |state| {
            let _ = changes.unbounded_send((key.clone(), state.clone()));
        });
        // A failed or stopped tunnel of the same forward is replaced.
        tunnels.running.insert(entry.key.clone(), tunnel);
        let _ = tunnels.changes.unbounded_send((entry.key.clone(), TunnelState::Starting));
    }

    fn stop(&mut self, key: &TunnelKey) {
        if let Some(tunnel) = self.running.get(key) {
            tunnel.stop();
        }
    }

    /// Stops every tunnel at once: the app is quitting.
    pub fn stop_all(cx: &mut App) {
        cx.global_mut::<Self>().running.clear();
    }

    /// Stops the tunnels whose forward is no longer in the settings (edited,
    /// removed, or its host renamed or deleted).
    pub fn reconcile(cx: &mut App) {
        let current: HashSet<TunnelKey> = Self::entries(cx).into_iter().map(|e| e.key).collect();
        let tunnels = cx.global_mut::<Self>();
        tunnels.running.retain(|key, _| current.contains(key));
        tunnels.announced.retain(|key| current.contains(key));
    }

    /// Whether `key` just came up for the first time, so it is announced.
    pub fn first_up(&mut self, key: &TunnelKey) -> bool {
        self.announced.insert(key.clone())
    }

    /// Starts the forwards marked `auto_start`, off the UI thread, once
    /// their passwords can be asked for: a window is open and the ssh version
    /// is known (askpass needs OpenSSH 8.4), or after a few seconds anyway.
    pub fn auto_start(cx: &mut App) {
        cx.spawn(async move |cx| {
            for _ in 0..40 {
                if cx.update(Self::can_ask).unwrap_or(true) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(250)).await;
            }
            cx.update(|cx| {
                for entry in Self::entries(cx) {
                    if entry.forward.auto_start && !entry.state.is_active() {
                        Self::start(&entry, cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether a tunnel started now could ask for a password.
    fn can_ask(cx: &mut App) -> bool {
        let state = cx.global::<AppState>();
        let probed = match state.askpass.as_ref().filter(|_| state.settings.ssh.askpass) {
            Some(broker) => broker.probed(&state.settings.ssh.program),
            None => true,
        };
        probed && !cx.windows().is_empty()
    }
}
