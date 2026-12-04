//! The server's SSH hosts (`/api/hosts`).

use serde::{Deserialize, Serialize};

/// An SSH host as the hosts API lists and takes it: the fields of a
/// `[[ssh.hosts]]` entry in the server's `config.toml`. There is no field
/// for a secret, and a request with any field not listed here is refused:
/// passwords and keys stay on the machine that has them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct SshHost {
    pub name: String,
    /// Address; empty when `name` is a `~/.ssh/config` alias ssh resolves.
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<String>", optional))]
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub port: Option<u16>,
    /// A key file on the server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub identity_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub jump_host: Option<String>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub extra_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub multiplexer: Option<Multiplexer>,
    /// Multiplexer session to attach to (or create) on connect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub attach_session: Option<String>,
    /// Folder it is listed under.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub group: Option<String>,
    /// Forward the SSH agent (`ssh -A`) in the host's terminal sessions.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub forward_agent: bool,
    /// Run after login, before the shell or the attached session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub startup_command: Option<String>,
    /// Port forwards, run as tunnels by the desktop that has the host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(test, ts(as = "Option<Vec<PortForward>>", optional))]
    pub forwards: Vec<PortForward>,
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<Vec<String>>", optional))]
    pub tags: Vec<String>,
    /// Where the host is defined; set by the server, ignored in requests.
    #[serde(default)]
    #[cfg_attr(test, ts(as = "Option<HostOrigin>", optional))]
    pub origin: HostOrigin,
}

/// One port forward of a host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(deny_unknown_fields)]
pub struct PortForward {
    pub kind: ForwardKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub bind_address: Option<String>,
    pub bind_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub target_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub target_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, ts(as = "Option<bool>", optional))]
    pub auto_start: bool,
}

/// What a port forward forwards.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ForwardKind {
    /// A port on the client reaches a target as seen from the host (`-L`).
    #[default]
    Local,
    /// A port on the host reaches a target as seen from the client (`-R`).
    Remote,
    /// A SOCKS proxy on the client (`-D`).
    Dynamic,
}

/// Where a host is defined.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum HostOrigin {
    /// A `[[ssh.hosts]]` entry of the server's `config.toml`.
    #[default]
    Redshell,
    /// Only in the server user's `~/.ssh/config`. Saving it (`PUT` under
    /// its own name) writes an entry with the fields that differ.
    SshConfig,
}

/// Remote multiplexer the server manages on a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum Multiplexer {
    Tmux,
    Screen,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_refuse_fields_they_do_not_have() {
        let host: SshHost =
            serde_json::from_str(r#"{"name": "box", "host": "box.lan", "origin": "ssh_config"}"#).unwrap();
        assert_eq!(host.origin, HostOrigin::SshConfig);
        let secret = serde_json::from_str::<SshHost>(r#"{"name": "box", "host": "box.lan", "password": "hunter2"}"#);
        assert!(secret.is_err());
    }
}
