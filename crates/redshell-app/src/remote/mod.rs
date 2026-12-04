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

/// A session on a server, as the profile id of the tab showing it names
/// it (`remote:<server address>#<session id>`), so the tab can be found and
/// attached again after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionRef {
    /// The server's address ([`ServerUrl::as_str`]).
    pub server: String,
    pub session: String,
}

impl SessionRef {
    const PREFIX: &str = "remote:";

    pub fn new(server: &str, session: &str) -> Self {
        Self { server: server.to_owned(), session: session.to_owned() }
    }

    pub fn profile_id(&self) -> String {
        format!("{}{}#{}", Self::PREFIX, self.server, self.session)
    }

    /// The session a profile id names. An address has no `#`, so the first
    /// one ends it.
    pub fn parse(id: &str) -> Option<Self> {
        let (server, session) = id.strip_prefix(Self::PREFIX)?.split_once('#')?;
        (!server.is_empty() && !session.is_empty()).then(|| Self::new(server, session))
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_refs_round_trip_through_profile_ids() {
        let on_a_port = SessionRef::new("http://127.0.0.1:4747", "k3#x");
        assert_eq!(on_a_port.profile_id(), "remote:http://127.0.0.1:4747#k3#x");
        assert_eq!(SessionRef::parse(&on_a_port.profile_id()), Some(on_a_port));
        let behind_a_path = SessionRef::new("https://example.com/redshell", "s1");
        assert_eq!(SessionRef::parse(&behind_a_path.profile_id()), Some(behind_a_path));
        for other in ["ssh:box", "remote:", "remote:https://box", "remote:#s1", "remote:https://box#"] {
            assert_eq!(SessionRef::parse(other), None, "{other}");
        }
    }
}
