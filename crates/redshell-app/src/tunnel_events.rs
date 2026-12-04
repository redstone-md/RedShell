//! The windows' side of the SSH tunnels (see [`crate::tunnels`]): each
//! change repaints every window and its tunnel picker, and the active
//! window announces a tunnel that failed, with ssh's reason, or came up for
//! the first time.
//!
//! This is a child module of `workspace` so it can show toasts.

use futures::StreamExt as _;
use gpui::WindowHandle;
use redshell_remote::TunnelState;

use super::*;
use crate::tunnels::{TunnelKey, Tunnels};

impl Workspace {
    /// Follows the tunnels' changes for as long as the app runs.
    pub fn follow_tunnels(cx: &mut App) {
        let Some(mut changes) = Tunnels::take_changes(cx) else { return };
        cx.spawn(async move |cx| {
            while let Some((key, state)) = changes.next().await {
                if cx.update(|cx| Self::tunnel_changed(&key, state, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn tunnel_changed(key: &TunnelKey, state: TunnelState, cx: &mut App) {
        let windows: Vec<WindowHandle<Workspace>> =
            cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).collect();
        let toast = Self::tunnel_toast(key, state, cx);
        let active = cx.active_window().map(|w| w.window_id());
        let announcer = windows.iter().find(|w| Some(w.window_id()) == active).or(windows.first()).copied();
        for handle in windows {
            let toast = toast.clone().filter(|_| Some(handle) == announcer);
            handle
                .update(cx, |ws, _, cx| {
                    if let Some((kind, title, body)) = toast {
                        ws.toasts.push(kind, title, Some(body));
                    }
                    ws.refresh_tunnel_picker(cx);
                    cx.notify();
                })
                .ok();
        }
    }

    /// What to announce about `key` going to `state`, if anything.
    fn tunnel_toast(key: &TunnelKey, state: TunnelState, cx: &mut App) -> Option<(ToastKind, String, String)> {
        let entry = Tunnels::entries(cx).into_iter().find(|e| e.key == *key)?;
        let what = format!("{} through {}", entry.forward.title(), key.host);
        match state {
            TunnelState::Up if cx.global_mut::<Tunnels>().first_up(key) => {
                Some((ToastKind::Success, "Tunnel up".into(), what))
            }
            TunnelState::Failed(reason) => {
                Some((ToastKind::Error, "Tunnel failed".into(), format!("{what}: {reason}")))
            }
            _ => None,
        }
    }
}
