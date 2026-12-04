//! The desktop's side of RedShell servers (`redshell-server`), without any
//! window: their addresses ([`ServerUrl`]), the REST API ([`Api`]) and the
//! WebSocket that streams sessions and agent activity ([`ServerClient`]),
//! all running on one tokio thread ([`runtime`]). The app builds the
//! server list, the sign-in dialogs and the tabs on top of this.

pub mod api;
pub mod client;
pub mod runtime;
mod url;

pub use api::{Api, ApiFailure};
pub use client::{AttachmentId, Event, ServerClient, Sink, Status};
pub use url::{ServerUrl, UrlError};

/// What this computer calls itself when it signs in to a server, as the
/// server lists it under the account: `RedShell on <host name>`.
pub fn device_name() -> String {
    let from_command = || {
        let output = std::process::Command::new("hostname").output().ok()?;
        String::from_utf8(output.stdout).ok()
    };
    let host = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(from_command)
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty());
    format!("RedShell on {}", host.as_deref().unwrap_or(platform()))
}

/// This computer's system, as a pairing request shows it.
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(windows) {
        "Windows"
    } else {
        "Linux"
    }
}
