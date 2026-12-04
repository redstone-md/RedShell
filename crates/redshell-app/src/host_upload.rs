//! Sending a saved SSH host to a RedShell server, so sessions there can
//! reach it too: the host menu's "Send to Server" lists the servers this
//! computer is signed in to.
//!
//! What is sent is the host as this computer connects to it (a host saved
//! over `~/.ssh/config` has the file's entry under it), minus its identity
//! file: that path, and the key in it, are this computer's, and the server
//! connects with its own keys. A host of that name on the server is only
//! replaced once the user says so.
//!
//! This is a child module of `workspace` so it can confirm and show toasts.

use redshell_app::remote::{ApiFailure, runtime};
use redshell_core::settings::SshHost;
use redshell_core::settings::ssh_wire::to_wire;
use redshell_protocol::{self as wire, ErrorCode, HostOrigin};
use redshell_ui::MenuEntry;

use super::*;
use crate::servers::{Server, Servers};
use crate::ssh_hosts::HostBook;

impl Workspace {
    /// The "Send to Server" submenu of host `name`, while signed in to a
    /// server.
    pub(super) fn send_host_menu(&self, name: &str, cx: &mut Context<Self>) -> Option<MenuEntry> {
        let ws = cx.entity().downgrade();
        let servers: Vec<MenuEntry> = Servers::all(cx)
            .iter()
            .filter(|s| s.signed_in())
            .map(|server| {
                let (name, key) = (name.to_owned(), server.key.clone());
                let send = tab_bar::on_workspace(&ws, move |this, window, cx| this.send_host(&name, &key, window, cx));
                MenuEntry::new(server.name.clone(), send)
            })
            .collect();
        (!servers.is_empty()).then(|| MenuEntry::submenu("Send to Server", servers).icon(IconName::Cloud))
    }

    /// Sends host `name` to server `key`, asking before it replaces one.
    fn send_host(&mut self, name: &str, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = sendable(&HostBook::load(cx), name) else { return };
        let Some(api) = Servers::get(key, cx).and_then(Server::api) else { return };
        let sending = runtime::spawn(async move { api.create_host(&host).await.map_err(|err| (err, host)) });
        let key = key.to_owned();
        cx.spawn_in(window, async move |this, cx| {
            let sent = sending.await;
            this.update_in(cx, |this, window, cx| match sent {
                Ok(host) => this.host_sent(&host.name, &key, cx),
                Err((ApiFailure::Refused(error), host)) if error.code == ErrorCode::Conflict => {
                    let server = Servers::get(&key, cx).map(|s| s.name.clone()).unwrap_or_default();
                    this.confirm(
                        format!("Replace “{}” on {server}?", host.name),
                        format!("{server} has a host of that name already. It gets this computer's settings instead."),
                        "Replace",
                        ConfirmAction::ReplaceServerHost { server: key.clone(), host: Box::new(host) },
                        None,
                        window,
                        cx,
                    );
                }
                Err((err, _)) => this.host_not_sent(err, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Replaces the host of that name on server `key` with `host`.
    pub(super) fn replace_server_host(&mut self, key: String, host: wire::SshHost, cx: &mut Context<Self>) {
        let Some(api) = Servers::get(&key, cx).and_then(Server::api) else { return };
        let sending = runtime::spawn(async move { api.replace_host(&host.name, &host).await });
        cx.spawn(async move |this, cx| {
            let sent = sending.await;
            this.update(cx, |this, cx| match sent {
                Ok(host) => this.host_sent(&host.name, &key, cx),
                Err(err) => this.host_not_sent(err, cx),
            })
            .ok();
        })
        .detach();
    }

    fn host_sent(&mut self, name: &str, key: &str, cx: &mut Context<Self>) {
        let server = Servers::get(key, cx).map(|s| s.name.clone()).unwrap_or_default();
        let detail = "It connects with its own keys; nothing secret was sent.".to_owned();
        self.toasts.push(ToastKind::Success, format!("Sent “{name}” to {server}"), Some(detail));
        cx.notify();
    }

    fn host_not_sent(&mut self, err: ApiFailure, cx: &mut Context<Self>) {
        self.toasts.push(ToastKind::Error, "Could not send the host", Some(err.to_string()));
        cx.notify();
    }
}

/// Host `name` as it is sent: as this computer connects to it, without
/// its identity file.
fn sendable(book: &HostBook, name: &str) -> Option<wire::SshHost> {
    let host = SshHost { identity_file: None, ..book.resolved(name)? };
    Some(to_wire(&host, HostOrigin::Redshell))
}
