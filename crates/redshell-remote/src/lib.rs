//! # redshell-remote
//!
//! * [`askpass`] – RedShell as ssh's askpass helper: protocol, prompts, helper client.
//! * [`ssh`] – SSH hosts (settings + `~/.ssh/config`) as launch profiles.
//! * [`mux`] – native tmux and GNU screen management that works the same
//!   locally, over SSH, and on Windows through WSL or a native tmux build.
//! * [`session_ref`] – the multiplexer session a tab is attached to, as
//!   encoded in its profile id (restoring tabs).
//! * [`tmux_control`] – tmux control mode (`tmux -C`): panes of a tmux
//!   session shown as native RedShell panes.
//! * [`location`] – which machine a tab's program runs on.
//! * [`upload`] – pasted images copied to that machine.
//! * [`install_key`] – a public key added to an SSH host's `authorized_keys`.
//! * [`tunnel`] – port forwards held open by background ssh processes.
//! * [`sftp`] – a host's files over SFTP: listings, transfers, file operations.

pub mod askpass;
pub mod install_key;
pub mod location;
pub mod mux;
mod process;
pub mod session_ref;
pub mod sftp;
pub mod ssh;
pub mod ssh_config;
pub mod tmux_control;
pub mod tunnel;
pub mod upload;

/// Serializes tests that use a real tmux: two clients starting a server on
/// the same idle socket at once can make it exit ("server exited unexpectedly").
#[cfg(all(test, unix))]
static LIVE_TMUX: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

pub use askpass::{Askpass, AskpassBroker, AskpassGrant, AskpassMode, AskpassTarget, HostKey, Prompt};
pub use mux::{
    Multiplexer, MuxClient, MuxListing, MuxSession, MuxTarget, MuxWindow, NotInstalled, Screen, Tmux, mux_for,
    shell_join,
};
pub use session_ref::{GENERATED_SESSION_PREFIX, MuxRef, NativeRef};
pub use ssh::{HostOrigin, SshProfile, SshProvider, forward_args};
pub use tmux_control::{AttachMode, ControlClient, ControlEvent, ControlPane, ControlWindow, Layout, LayoutContent};
pub use tunnel::{Timing, Tunnel, TunnelState};
pub use upload::{ImageType, PastedImage, upload_image};
