//! "Browse Files…" in a window: the file browser of an SSH host as an
//! overlay (see [`crate::sftp_view`]), its toasts, the confirmation before a
//! delete and "Terminal Here".
//!
//! A browser lives while it is shown and, once closed, as long as it has
//! transfers running; then it is dropped, which closes its connection.
//! Opening the same host again picks it up with its transfers.
//!
//! This is a child module of `workspace` so it can manage the overlay
//! directly.

use std::path::PathBuf;

use redshell_remote::MuxTarget;

use super::*;
use crate::sftp_view::{FileBrowser, FilesEvent};

impl Workspace {
    /// Shows the file browser of SSH host `name`.
    pub(super) fn browse_files(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let kept = self.files.iter().map(|(browser, _)| browser).find(|b| b.read(cx).host == name).cloned();
        let browser = match kept {
            Some(browser) => browser,
            None => {
                let Some(ssh) = cx.global::<AppState>().ssh.find(name).cloned() else { return };
                cx.new(|cx| FileBrowser::new(ssh, window, cx))
            }
        };
        self.show_files(browser, window, cx);
    }

    /// Shows `browser` as the overlay, listening to it from now on.
    pub(super) fn show_files(&mut self, browser: Entity<FileBrowser>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.files.iter().any(|(kept, _)| *kept == browser) {
            let sub = cx.subscribe_in(&browser, window, Self::on_files_event);
            self.files.push((browser.clone(), sub));
        }
        window.focus(&browser.focus_handle(cx));
        self.set_overlay(Overlay::Files(browser), None, window, cx);
    }

    /// Drops the browsers neither shown nor transferring, closing their
    /// connections. One a confirmation is about holds on through it.
    pub(super) fn prune_files(&mut self, cx: &App) {
        let shown = match &self.overlay {
            Some(Overlay::Files(browser)) => Some(browser.entity_id()),
            _ => None,
        };
        self.files.retain(|(browser, _)| Some(browser.entity_id()) == shown || browser.read(cx).busy());
    }

    fn on_files_event(
        &mut self,
        browser: &Entity<FileBrowser>,
        ev: &FilesEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shown = matches!(&self.overlay, Some(Overlay::Files(b)) if b == browser);
        match ev.clone() {
            FilesEvent::Close if shown => self.close_overlay(window, cx),
            FilesEvent::Close => {}
            FilesEvent::ConfirmDelete { paths, title, body } => {
                let action = ConfirmAction::DeleteFiles { browser: browser.clone(), paths };
                self.confirm(title, body, "Delete", action, None, window, cx);
            }
            FilesEvent::OpenTerminal { dir } => {
                let host = browser.read(cx).host.clone();
                self.close_overlay(window, cx);
                self.open_terminal_in(&host, &dir, window, cx);
            }
            FilesEvent::Notify { kind, title, body, reveal } => {
                self.toasts.push_with_action(kind, title, body, reveal.map(reveal_action));
                cx.notify();
            }
            FilesEvent::Idle => self.prune_files(cx),
        }
    }

    /// Opens a tab on SSH host `host` with a shell in the folder `dir`.
    fn open_terminal_in(&mut self, host: &str, dir: &str, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.global::<AppState>();
        let (Some(ssh), Some(mut profile)) = (state.ssh.find(host), state.find_profile(&format!("ssh:{host}"))) else {
            return;
        };
        profile.command = ssh.shell_in(dir);
        self.open_profile(profile, window, cx);
    }

    /// The SSH host the program of tab `tab_id` runs on, for its menu.
    pub(super) fn tab_host(&self, tab_id: usize, cx: &App) -> Option<String> {
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        let state = cx.global::<AppState>();
        match MuxTarget::of_profile(&tab.active.read(cx).profile, &state.settings.multiplexer, &state.ssh)? {
            MuxTarget::Remote(ssh) => Some(ssh.host.name.clone()),
            _ => None,
        }
    }
}

/// Shows a downloaded file in the system's file manager.
fn reveal_action(path: PathBuf) -> ToastAction {
    ToastAction::new("Show in Folder", move |_, cx| cx.reveal_path(&path))
}
