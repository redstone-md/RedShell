//! "Install Key on Server": adds the user's public key to an SSH host's
//! `authorized_keys` (see [`redshell_remote::install_key`]), making the key
//! first when there is none, after asking. The password it takes to get in
//! is asked for in the usual dialog; the outcome is a toast, and a host
//! without a key file gets the installed key as its key file.
//!
//! This is a child module of `workspace` so it can ask and report.

use std::path::PathBuf;

use redshell_remote::SshProfile;
use redshell_remote::install_key::{KeyChoice, choose_key, generate_key, install_key, read_public_key};

use super::*;

impl Workspace {
    /// Installs a key on SSH host `name`: its key file, else the first
    /// default key in `~/.ssh`, else a new one once the user agrees
    /// (`create`: they just did).
    pub(super) fn install_key(&mut self, name: &str, create: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ssh) = cx.global::<AppState>().ssh.find(name).cloned() else { return };
        let ssh_dir = dirs::home_dir().unwrap_or_default().join(".ssh");
        match choose_key(ssh.identity_path().as_deref(), &ssh_dir) {
            Ok(KeyChoice::Existing(key)) => self.run_key_install(ssh, key, false, cx),
            Ok(KeyChoice::Generate(key)) if create => self.run_key_install(ssh, key, true, cx),
            Ok(KeyChoice::Generate(key)) => self.confirm_create_key(name, &key, window, cx),
            Err(err) => self.toasts.push(ToastKind::Error, "Couldn't install a key", Some(format!("{err:#}"))),
        }
        cx.notify();
    }

    fn confirm_create_key(&mut self, name: &str, key: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) {
        let key = PathDisplay::user().tilde(&key.display().to_string()).into_owned();
        self.confirm(
            "Create an SSH key?",
            format!(
                "There is no key in ~/.ssh yet. RedShell creates {key} (ed25519, without a passphrase) and installs it \
                 on “{name}”."
            ),
            "Create & Install",
            ConfirmAction::CreateKey { host: name.to_owned() },
            None,
            window,
            cx,
        );
    }

    /// Installs `key` (made first when `generate`) on `ssh` off the UI
    /// thread and reports how it went.
    fn run_key_install(&mut self, ssh: SshProfile, key: PathBuf, generate: bool, cx: &mut Context<Self>) {
        let name = ssh.host.name.clone();
        let shown = PathDisplay::user().tilde(&key.display().to_string()).into_owned();
        self.toasts.push(ToastKind::Info, format!("Installing {shown}.pub on {name}…"), None);
        let task = cx.background_spawn(async move {
            if generate {
                generate_key(&key)?;
            }
            install_key(&ssh, &read_public_key(&key)?)?;
            anyhow::Ok(key)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(key) => {
                        let body = format!("It signs in with {shown} now.");
                        this.toasts.push(ToastKind::Success, format!("Key installed on {name}"), Some(body));
                        ssh_hosts::set_key_file_if_empty(cx, &name, key);
                    }
                    Err(err) => this.toasts.push(
                        ToastKind::Error,
                        format!("Couldn't install the key on {name}"),
                        Some(format!("{err:#}")),
                    ),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}
